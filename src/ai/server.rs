//! Optional alternative engine: an external, OpenAI-compatible chat server
//! running on this machine (Ollama, llama.cpp server, LM Studio...).
//! Used only when `--llm-url` is given.

use super::{MAX_REPLY_BYTES, Message, trim_history};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

pub struct LocalLlm {
    agent: ureq::Agent,
    base: String,
    pub model: String,
}

/// Accepts only `http://` URLs whose host is the loopback interface.
pub fn validate_local_url(url: &str) -> Result<String, String> {
    let rest = url.strip_prefix("http://").ok_or("the LLM URL must start with http:// and point to this computer")?;
    let authority = rest.split('/').next().unwrap_or("");
    if authority.contains('@') {
        return Err("credentials in the LLM URL are not allowed".into());
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    let local = matches!(host, "localhost" | "::1") || host.starts_with("127.") && host.split('.').count() == 4;
    if !local {
        return Err(format!(
            "'{host}' is not this computer. For your privacy, the assistant only talks to an LLM running locally"
        ));
    }
    Ok(url.trim_end_matches('/').to_string())
}

#[derive(Deserialize)]
struct ModelList {
    data: Vec<ModelEntry>,
}
#[derive(Deserialize)]
struct ModelEntry {
    id: String,
}

#[derive(Debug)]
pub enum Probe {
    Ready,
    ModelMissing(Vec<String>),
    Unreachable(String),
}

impl LocalLlm {
    pub fn new(url: &str, model: &str) -> Result<Self, String> {
        let base = validate_local_url(url)?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(2))
            // Low-end CPUs can take a while before the first token.
            .timeout_read(Duration::from_secs(180))
            .redirects(0) // a redirect could point outside localhost
            .build();
        Ok(Self { agent, base, model: model.to_string() })
    }

    pub fn probe(&self) -> Probe {
        let resp = self.agent.get(&format!("{}/models", self.base)).timeout(Duration::from_secs(3)).call();
        match resp {
            Ok(r) => match r.into_json::<ModelList>() {
                Ok(list) => {
                    let ids: Vec<String> = list.data.into_iter().map(|m| m.id).collect();
                    let wanted = self.model.as_str();
                    let found = ids.iter().any(|id| {
                        id == wanted
                            || id.strip_suffix(":latest") == Some(wanted)
                            || wanted.strip_suffix(":latest") == Some(id)
                    });
                    if found { Probe::Ready } else { Probe::ModelMissing(ids) }
                }
                // Some servers don't list models; assume it works.
                Err(_) => Probe::Ready,
            },
            Err(e) => Probe::Unreachable(e.to_string()),
        }
    }

    /// Streams a chat completion, calling `on_token` for each (sanitized) piece.
    pub fn chat(&self, messages: &[Message], mut on_token: impl FnMut(&str)) -> Result<String, String> {
        let body = serde_json::json!({
            "model": self.model,
            "messages": trim_history(messages),
            "stream": true,
            "temperature": 0.4,
            "max_tokens": 600,
        });
        let resp =
            self.agent.post(&format!("{}/chat/completions", self.base)).send_json(body).map_err(|e| e.to_string())?;

        let reader = BufReader::new(resp.into_reader().take(4 * 1024 * 1024));
        let mut full = String::new();
        for line in reader.lines() {
            let line = line.map_err(|e| e.to_string())?;
            let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
            if data == "[DONE]" {
                break;
            }
            let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else { continue };
            if let Some(piece) = v["choices"][0]["delta"]["content"].as_str() {
                let clean = crate::ui::sanitize(piece);
                on_token(&clean);
                full.push_str(&clean);
                if full.len() >= MAX_REPLY_BYTES {
                    break;
                }
            }
        }
        Ok(full)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_must_be_local() {
        assert!(validate_local_url("http://127.0.0.1:11434/v1").is_ok());
        assert!(validate_local_url("http://localhost:8080/v1/").unwrap().ends_with("/v1"));
        assert!(validate_local_url("http://[::1]:8080/v1").is_ok());
        assert!(validate_local_url("https://api.example.com/v1").is_err());
        assert!(validate_local_url("http://example.com/v1").is_err());
        assert!(validate_local_url("http://localhost.evil.com/v1").is_err());
        assert!(validate_local_url("http://127.0.0.1@evil.com/").is_err());
        assert!(validate_local_url("http://192.168.1.5:11434").is_err());
    }
}
