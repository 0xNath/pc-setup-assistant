//! Quantized Qwen2 transformer, tuned for low-end CPUs.
//!
//! Adapted from candle-transformers' `quantized_qwen2.rs`
//! (Copyright The candle authors, MIT OR Apache-2.0), with three changes:
//! * **KV-cache truncation**, so a conversation that shares a prefix with the
//!   previous one (the long system prompt) never recomputes it.
//! * **Batched prompt path**: for long inputs, a layer's 4-bit weights are
//!   expanded to f32 just for that call and multiplied with an optimized GEMM.
//!   On CPU this is several times faster than row-by-row quantized dot
//!   products, and only one matrix (≤ ~20 MB) is expanded at a time.
//! * **f16 token embeddings** instead of f32: saves ~270 MB (0.5B model) to
//!   ~470 MB (1.5B model) of RAM, which matters on 2-4 GB machines.

use candle_core::quantized::{QMatMul, gguf_file};
use candle_core::{DType, Device, IndexOp, Module, Result, Tensor};
use candle_nn::Embedding;
use candle_transformers::quantized_nn::RmsNorm;
use candle_transformers::utils::{build_causal_mask, repeat_kv};
use std::collections::HashMap;

/// From this many rows on, expanding the weights beats quantized dot products.
const BATCHED_ROWS: usize = 16;

#[derive(Debug, Clone)]
struct Linear(QMatMul);

impl Linear {
    fn forward(&self, xs: &Tensor) -> Result<Tensor> {
        let rows = xs.elem_count() / xs.dim(candle_core::D::Minus1)?;
        match &self.0 {
            QMatMul::QTensor(q) if rows >= BATCHED_ROWS => {
                let w = q.dequantize(xs.device())?;
                xs.broadcast_matmul(&w.t()?)
            }
            _ => self.0.forward(xs),
        }
    }
}

#[derive(Debug, Clone)]
struct Mlp {
    gate: Linear,
    down: Linear,
    up: Linear,
}

impl Mlp {
    fn forward(&self, xs: &Tensor) -> Result<Tensor> {
        let g = self.gate.forward(xs)?;
        let u = self.up.forward(xs)?;
        self.down.forward(&(candle_nn::ops::silu(&g)? * u)?)
    }
}

#[derive(Debug, Clone)]
struct Layer {
    wq: Linear,
    wk: Linear,
    wv: Linear,
    bq: Tensor,
    bk: Tensor,
    bv: Tensor,
    wo: Linear,
    attention_norm: RmsNorm,
    mlp: Mlp,
    ffn_norm: RmsNorm,
    n_head: usize,
    n_kv_head: usize,
    head_dim: usize,
    cos: Tensor,
    sin: Tensor,
    neg_inf: Tensor,
    kv_cache: Option<(Tensor, Tensor)>,
}

impl Layer {
    fn rope(&self, x: &Tensor, index_pos: usize) -> Result<Tensor> {
        let (_b, _h, seq_len, _d) = x.dims4()?;
        let cos = self.cos.narrow(0, index_pos, seq_len)?;
        let sin = self.sin.narrow(0, index_pos, seq_len)?;
        candle_nn::rotary_emb::rope(&x.contiguous()?, &cos, &sin)
    }

    fn attention(&mut self, x: &Tensor, mask: Option<&Tensor>, index_pos: usize) -> Result<Tensor> {
        let (b, seq_len, n_embd) = x.dims3()?;
        let q = self.wq.forward(x)?.broadcast_add(&self.bq)?;
        let k = self.wk.forward(x)?.broadcast_add(&self.bk)?;
        let v = self.wv.forward(x)?.broadcast_add(&self.bv)?;
        let shape = |t: Tensor, heads| -> Result<Tensor> {
            t.reshape((b, seq_len, heads, self.head_dim))?.transpose(1, 2)?.contiguous()
        };
        let q = self.rope(&shape(q, self.n_head)?, index_pos)?;
        let k = self.rope(&shape(k, self.n_kv_head)?, index_pos)?;
        let v = shape(v, self.n_kv_head)?;

        let (k, v) = match &self.kv_cache {
            Some((kc, vc)) if index_pos > 0 => (Tensor::cat(&[kc, &k], 2)?, Tensor::cat(&[vc, &v], 2)?),
            _ => (k, v),
        };
        self.kv_cache = Some((k.clone(), v.clone()));

        let k = repeat_kv(k, self.n_head / self.n_kv_head)?;
        let v = repeat_kv(v, self.n_head / self.n_kv_head)?;
        let att = (q.matmul(&k.t()?)? / (self.head_dim as f64).sqrt())?;
        let att = match mask {
            None => att,
            Some(m) => {
                let m = m.broadcast_as(att.shape())?;
                m.where_cond(&self.neg_inf.broadcast_as(att.shape().dims())?, &att)?
            }
        };
        let att = candle_nn::ops::softmax_last_dim(&att)?;
        let y = att.matmul(&v.contiguous()?)?;
        let y = y.transpose(1, 2)?.reshape((b, seq_len, n_embd))?;
        self.wo.forward(&y)
    }
}

pub struct Qwen2 {
    embeddings: Embedding,
    layers: Vec<Layer>,
    norm: RmsNorm,
    output: QMatMul,
    masks: HashMap<(usize, usize), Tensor>,
}

fn rope_tables(head_dim: usize, base: f32, ctx: usize, device: &Device) -> Result<(Tensor, Tensor)> {
    let theta: Vec<f32> = (0..head_dim).step_by(2).map(|i| 1f32 / base.powf(i as f32 / head_dim as f32)).collect();
    let n = theta.len();
    let theta = Tensor::new(theta.as_slice(), device)?;
    let idx = Tensor::arange(0, ctx as u32, device)?
        .to_dtype(DType::F32)?
        .reshape((ctx, 1))?
        .matmul(&theta.reshape((1, n))?)?;
    Ok((idx.cos()?, idx.sin()?))
}

impl Qwen2 {
    /// `max_context` caps the rotary tables (and thus memory) below the model's 32k.
    pub fn from_gguf<R: std::io::Seek + std::io::Read>(
        ct: gguf_file::Content,
        reader: &mut R,
        device: &Device,
        max_context: usize,
    ) -> Result<Self> {
        let md = |s: &str| match ct.metadata.get(s) {
            None => candle_core::bail!("cannot find {s} in metadata"),
            Some(v) => Ok(v),
        };
        let n_head = md("qwen2.attention.head_count")?.to_u32()? as usize;
        let n_kv_head = md("qwen2.attention.head_count_kv")?.to_u32()? as usize;
        let n_embd = md("qwen2.embedding_length")?.to_u32()? as usize;
        let ctx = (md("qwen2.context_length")?.to_u32()? as usize).min(max_context);
        let n_layer = md("qwen2.block_count")?.to_u32()? as usize;
        let eps = md("qwen2.attention.layer_norm_rms_epsilon")?.to_f32()? as f64;
        let base = md("qwen2.rope.freq_base").and_then(|m| m.to_f32()).unwrap_or(10000f32);
        let head_dim = n_embd / n_head;
        let neg_inf = Tensor::new(f32::NEG_INFINITY, device)?;

        let emb = ct.tensor(reader, "token_embd.weight", device)?;
        let embeddings = Embedding::new(emb.dequantize_f16(device)?, n_embd);
        let norm = RmsNorm::from_qtensor(ct.tensor(reader, "output_norm.weight", device)?, eps)?;
        let output = match ct.tensor(reader, "output.weight", device) {
            Ok(v) => QMatMul::from_qtensor(v)?,
            Err(_) => QMatMul::from_qtensor(ct.tensor(reader, "token_embd.weight", device)?)?, // tied
        };
        let (cos, sin) = rope_tables(head_dim, base, ctx, device)?;

        let mut layers = Vec::with_capacity(n_layer);
        for i in 0..n_layer {
            let mut t = |name: &str| ct.tensor(reader, &format!("blk.{i}.{name}"), device);
            let lin = |q| -> Result<Linear> { Ok(Linear(QMatMul::from_qtensor(q)?)) };
            layers.push(Layer {
                wq: lin(t("attn_q.weight")?)?,
                wk: lin(t("attn_k.weight")?)?,
                wv: lin(t("attn_v.weight")?)?,
                bq: t("attn_q.bias")?.dequantize(device)?,
                bk: t("attn_k.bias")?.dequantize(device)?,
                bv: t("attn_v.bias")?.dequantize(device)?,
                wo: lin(t("attn_output.weight")?)?,
                attention_norm: RmsNorm::from_qtensor(t("attn_norm.weight")?, eps)?,
                mlp: Mlp {
                    gate: lin(t("ffn_gate.weight")?)?,
                    down: lin(t("ffn_down.weight")?)?,
                    up: lin(t("ffn_up.weight")?)?,
                },
                ffn_norm: RmsNorm::from_qtensor(t("ffn_norm.weight")?, eps)?,
                n_head,
                n_kv_head,
                head_dim,
                cos: cos.clone(),
                sin: sin.clone(),
                neg_inf: neg_inf.clone(),
                kv_cache: None,
            });
        }
        Ok(Self { embeddings, layers, norm, output, masks: HashMap::new() })
    }

    /// Keeps only the first `len` positions of the KV cache.
    pub fn truncate_kv_cache(&mut self, len: usize) -> Result<()> {
        for l in &mut self.layers {
            l.kv_cache = match (&l.kv_cache, len) {
                (_, 0) | (None, _) => None,
                (Some((k, v)), n) => Some((k.narrow(2, 0, n)?, v.narrow(2, 0, n)?)),
            };
        }
        Ok(())
    }

    /// Runs `x` (token ids, shape `(1, seq)`) starting at position `index_pos`
    /// and returns the logits for the last position.
    pub fn forward(&mut self, x: &Tensor, index_pos: usize) -> Result<Tensor> {
        let (_b, seq_len) = x.dims2()?;
        let mask = if seq_len == 1 {
            None
        } else {
            let key = (seq_len, index_pos + seq_len);
            if let std::collections::hash_map::Entry::Vacant(e) = self.masks.entry(key) {
                e.insert(build_causal_mask(seq_len, index_pos, x.device())?);
            }
            self.masks.get(&key).cloned()
        };
        let mut h = self.embeddings.forward(x)?.to_dtype(DType::F32)?;
        for layer in &mut self.layers {
            let attn = layer.attention(&layer.attention_norm.forward(&h)?, mask.as_ref(), index_pos)?;
            let h2 = (attn + &h)?;
            h = (layer.mlp.forward(&layer.ffn_norm.forward(&h2)?)? + h2)?;
        }
        let last = self.norm.forward(&h)?.i((.., seq_len - 1, ..))?;
        self.output.forward(&last)
    }
}
