//! The two-way mailbox: Claude and its agents exchange tasks, progress, questions and results.
//!
//! One append-only JSONL file per channel under `~/.local/share/thekdar/mailbox/`. A channel is a
//! Claude session id, optionally followed by `.task-name` (`<session-id>.auth-refactor`), and the
//! UI shows every channel that starts with the session's id. A message's id is its line number,
//! so "everything after id N" is well defined for waiting.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const KINDS: &[&str] = &["task", "progress", "question", "answer", "result", "note"];
const MAX_TEXT: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Msg {
    pub id: u64,
    pub at_ms: i64,
    pub channel: String,
    pub from: String,
    pub to: Option<String>,
    pub kind: String,
    pub text: String,
}

fn dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("thekdar").join("mailbox"))
}

pub fn valid_channel(c: &str) -> bool {
    !c.is_empty() && c.len() <= 120 && !c.starts_with('.') && c.chars().all(|ch| ch.is_ascii_alphanumeric() || "._-".contains(ch))
}

fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 60 && s.chars().all(|c| c.is_ascii_alphanumeric() || " ._-/:()".contains(c))
}

fn file(channel: &str) -> Option<PathBuf> {
    valid_channel(channel).then(|| dir().map(|d| d.join(format!("{channel}.jsonl"))))?
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Append a message; returns its id.
pub fn post(channel: &str, from: &str, to: Option<&str>, kind: &str, text: &str) -> Result<u64, String> {
    let path = file(channel).ok_or("Channel names use letters, digits, '.', '_' and '-' (up to 120 characters)")?;
    if !KINDS.contains(&kind) {
        return Err(format!("kind must be one of: {}", KINDS.join(", ")));
    }
    if !valid_name(from) || to.is_some_and(|t| !valid_name(t)) {
        return Err("from/to may use letters, digits and ._-/:() and spaces, up to 60 characters".into());
    }
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_TEXT {
        return Err(format!("text must be 1 to {MAX_TEXT} characters"));
    }
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|e| e.to_string())?;
    }
    let line = serde_json::json!({ "at_ms": now_ms(), "from": from, "to": to, "kind": kind, "text": text });
    // One write call per line keeps concurrent writers from interleaving mid-line.
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| e.to_string())?;
    f.write_all(format!("{line}\n").as_bytes()).map_err(|e| e.to_string())?;
    Ok(read(channel, 0).last().map(|m| m.id).unwrap_or(1))
}

/// Messages in a channel with an id greater than `after`.
pub fn read(channel: &str, after: u64) -> Vec<Msg> {
    let Some(path) = file(channel) else { return Vec::new() };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let v: serde_json::Value = serde_json::from_str(l).ok()?;
            Some(Msg {
                id: i as u64 + 1,
                at_ms: v.get("at_ms")?.as_i64()?,
                channel: channel.to_string(),
                from: v.get("from")?.as_str()?.to_string(),
                to: v.get("to").and_then(|t| t.as_str()).map(str::to_string),
                kind: v.get("kind")?.as_str()?.to_string(),
                text: v.get("text")?.as_str()?.to_string(),
            })
        })
        .filter(|m| m.id > after)
        .collect()
}

/// Every message on this session's channels (the session id itself and `<id>.<task>`), oldest first.
pub fn read_session(session_id: &str) -> Vec<Msg> {
    let Some(d) = dir() else { return Vec::new() };
    let mut all: Vec<Msg> = std::fs::read_dir(d)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".jsonl").map(str::to_string))
        .filter(|name| name == session_id || name.strip_prefix(session_id).is_some_and(|r| r.starts_with('.')))
        .flat_map(|name| read(&name, 0))
        .collect();
    all.sort_by_key(|m| m.at_ms);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    /// These tests point XDG_DATA_HOME at a temp dir, which is process-wide, so they run one at a time.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_temp_home<T>(f: impl FnOnce() -> T) -> T {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("thekdar-mailbox-test-{}-{}", std::process::id(), now_ms()));
        std::env::set_var("XDG_DATA_HOME", &dir);
        let out = f();
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    #[test]
    fn rejects_bad_input() {
        assert!(!valid_channel("../x"));
        assert!(!valid_channel(".hidden"));
        assert!(!valid_channel(""));
        assert!(valid_channel("5cbaa277-3899.task-1"));
        assert!(post("a/b", "x", None, "note", "hi").is_err());
        assert!(post("a", "x", None, "bogus", "hi").is_err());
        assert!(post("a", "x", None, "note", "  ").is_err());
        assert!(post("a", "bad;name", None, "note", "hi").is_err());
    }

    #[test]
    fn ids_are_line_numbers_and_after_filters() {
        with_temp_home(|| {
            assert_eq!(post("sess1", "claude", Some("agent"), "task", "do it").unwrap(), 1);
            assert_eq!(post("sess1", "agent", None, "progress", "half way").unwrap(), 2);
            assert_eq!(post("sess1", "agent", None, "result", "done").unwrap(), 3);
            assert_eq!(read("sess1", 0).len(), 3);
            let later = read("sess1", 1);
            assert_eq!(later.iter().map(|m| m.id).collect::<Vec<_>>(), vec![2, 3]);
            assert_eq!(later[1].kind, "result");
            assert!(read("sess1", 3).is_empty());
        });
    }

    #[test]
    fn session_view_merges_task_channels_but_not_lookalikes() {
        with_temp_home(|| {
            post("abc", "claude", None, "note", "main").unwrap();
            post("abc.auth", "agent", None, "progress", "task").unwrap();
            post("abcdef", "other", None, "note", "different session").unwrap();
            let got = read_session("abc");
            assert_eq!(got.len(), 2);
            assert!(got.iter().all(|m| m.from != "other"));
        });
    }
}
