//! The assistant's AI. By default a small model runs *inside* this program
//! (see [`embedded`]); optionally an external local server can be used instead
//! (see [`server`]).
//!
//! Whatever the engine, the model is a conversation partner only: its output
//! is displayed (sanitized) or parsed into a closed set of category ids, and is
//! never executed.

pub mod embedded;
pub mod models;
mod qwen2;
pub mod server;

use serde::{Deserialize, Serialize};

/// Conversation messages kept (besides the system prompt): short prompts are fast prompts.
pub const MAX_HISTORY: usize = 10;
/// Hard cap on a single reply, so a runaway model can't eat the RAM of a small machine.
pub const MAX_REPLY_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Message {
    pub role: String,
    pub content: String,
}

impl Message {
    pub fn system(c: impl Into<String>) -> Self {
        Self { role: "system".into(), content: c.into() }
    }
    pub fn user(c: impl Into<String>) -> Self {
        Self { role: "user".into(), content: c.into() }
    }
    pub fn assistant(c: impl Into<String>) -> Self {
        Self { role: "assistant".into(), content: c.into() }
    }
}

pub enum Engine {
    Embedded(Box<embedded::EmbeddedLlm>),
    Server(server::LocalLlm),
}

impl Engine {
    /// Generates a reply, calling `on_token` with each new (sanitized) piece of text.
    pub fn chat(&mut self, messages: &[Message], on_token: impl FnMut(&str)) -> Result<String, String> {
        match self {
            Engine::Embedded(e) => e.chat(messages, on_token),
            Engine::Server(s) => s.chat(messages, on_token),
        }
    }
}

/// Keeps the system prompt plus the most recent messages.
pub fn trim_history(messages: &[Message]) -> Vec<&Message> {
    let (system, rest): (Vec<&Message>, Vec<&Message>) = messages.iter().partition(|m| m.role == "system");
    let skip = rest.len().saturating_sub(MAX_HISTORY);
    system.into_iter().chain(rest.into_iter().skip(skip)).collect()
}

/// Extracts a JSON array of strings from a model reply and keeps only allowed values.
pub fn parse_id_list(reply: &str, allowed: &[&'static str]) -> Vec<&'static str> {
    let (Some(start), Some(end)) = (reply.find('['), reply.rfind(']')) else {
        return Vec::new();
    };
    if end <= start {
        return Vec::new();
    }
    let Ok(ids) = serde_json::from_str::<Vec<String>>(&reply[start..=end]) else {
        return Vec::new();
    };
    allowed.iter().copied().filter(|a| ids.iter().any(|i| i.trim().eq_ignore_ascii_case(a))).collect()
}

pub fn system_prompt(profile_summary: &str, beginner: bool) -> String {
    let audience = if beginner {
        "The person you help is new to computers (maybe for the first time). Use very simple, everyday \
words and short sentences. Never use technical terms; if you must, explain them like you would to a \
grandparent. Give one step at a time.\n"
    } else {
        ""
    };
    let language = if crate::i18n::current() == crate::i18n::Lang::Fr {
        "Always answer in French, with simple, warm and polite wording (vouvoiement).\n"
    } else {
        ""
    };
    format!(
        "{language}{audience}You are PC Setup Assistant, a warm, patient and professional helper that guides people \
through configuring their Linux computer, which is often an older, low-end machine.\n\
Style: friendly and reassuring, clear and concise (short paragraphs, at most ~150 words), no jargon \
without a quick explanation. Prefer lightweight solutions suited to modest hardware.\n\
Rules:\n\
- You cannot run commands or change anything yourself. The assistant program performs a fixed set \
of safe actions only after the user confirms. Never claim you did something.\n\
- If you mention a command, explain what it does and warn clearly about anything risky \
(partitioning, formatting, deleting). Always recommend a backup before disk changes.\n\
- If you are not sure, say so honestly. Base your answers on the reference facts below.\n\n\
Reference facts:\n\
- Swap: disk space the system uses as overflow when RAM is full. Slower than RAM. Needed to hibernate (must be at least the RAM size).\n\
- zram: compressed swap kept in RAM. On low-RAM machines it is much faster than disk swap.\n\
- earlyoom: closes the biggest program when memory is almost full, so the whole system does not freeze.\n\
- ext4: simple, very robust filesystem with low overhead. No built-in snapshots (use Timeshift in rsync mode).\n\
- Btrfs: filesystem with instant snapshots, subvolumes and transparent compression (zstd). Works well on SSDs and HDDs. Snapper manages its snapshots.\n\
- Snapshot: a save point of the system files to roll back a bad update. Not a backup: it lives on the same disk.\n\
- EFI system partition: small FAT32 partition (about 512 MiB) needed to boot in UEFI mode.\n\
- Partitioning or formatting erases data on the affected partitions. Always back up first; the system disk must be repartitioned from a live USB.\n\
- LTS kernel: long-term-support Linux kernel, updated for stability rather than new features.\n\
- TRIM (fstrim.timer): tells an SSD which blocks are free, keeping it fast.\n\
- Light desktops (XFCE, LXQt, MATE) use far less RAM than GNOME or KDE Plasma.\n\n\
Facts about this computer:\n{profile_summary}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_list_is_filtered() {
        let allowed = ["web", "office", "media"];
        assert_eq!(parse_id_list("Sure! [\"office\", \"WEB\", \"rm -rf\"]", &allowed), vec!["web", "office"]);
        assert!(parse_id_list("no idea", &allowed).is_empty());
        assert!(parse_id_list("[1, 2]", &allowed).is_empty());
    }

    #[test]
    fn history_is_trimmed() {
        let mut m = vec![Message::system("s")];
        for i in 0..30 {
            m.push(Message::user(i.to_string()));
        }
        let t = trim_history(&m);
        assert_eq!(t.len(), MAX_HISTORY + 1);
        assert_eq!(t[0].role, "system");
        assert_eq!(t.last().unwrap().content, "29");
    }
}
