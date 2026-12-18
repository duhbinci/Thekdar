//! The two-way mailbox: Claude and its agents exchange tasks, progress, questions and results.
//!
//! One append-only JSONL file per channel under `~/.local/share/thekdar/mailbox/`. A channel is a
//! Claude session id, optionally followed by `.task-name` (`<session-id>.auth-refactor`), and the
//! UI shows every channel that starts with the session's id. A message's id is its line number,
//! so "everything after id N" is well defined for waiting.

use std::io::Write;
use std::path::{Path, PathBuf};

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
    Some(crate::platform::data_home()?.join("thekdar").join("mailbox"))
}

pub fn valid_channel(c: &str) -> bool {
    !c.is_empty() && c.len() <= 120 && !c.starts_with('.') && c.chars().all(|ch| ch.is_ascii_alphanumeric() || "._-".contains(ch))
}

fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 60 && s.chars().all(|c| c.is_ascii_alphanumeric() || " ._-/:()".contains(c))
}

fn file_in(base: &Path, channel: &str) -> Option<PathBuf> {
    valid_channel(channel).then(|| base.join(format!("{channel}.jsonl")))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn post_in(base: &Path, channel: &str, from: &str, to: Option<&str>, kind: &str, text: &str) -> Result<u64, String> {
    let path = file_in(base, channel).ok_or("Channel names use letters, digits, '.', '_' and '-' (up to 120 characters)")?;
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
        crate::platform::create_private_dir(parent).map_err(|e| e.to_string())?;
    }
    let line = serde_json::json!({ "at_ms": now_ms(), "from": from, "to": to, "kind": kind, "text": text });
    // One write call per line keeps concurrent writers from interleaving mid-line.
    let mut f = crate::platform::open_private_append(&path).map_err(|e| e.to_string())?;
    f.write_all(format!("{line}\n").as_bytes()).map_err(|e| e.to_string())?;
    Ok(read_in(base, channel, 0).last().map(|m| m.id).unwrap_or(1))
}

/// Append a message; returns its id.
pub fn post(channel: &str, from: &str, to: Option<&str>, kind: &str, text: &str) -> Result<u64, String> {
    let base = dir().ok_or("Channel names use letters, digits, '.', '_' and '-' (up to 120 characters)")?;
    post_in(&base, channel, from, to, kind, text)
}

fn read_in(base: &Path, channel: &str, after: u64) -> Vec<Msg> {
    let Some(path) = file_in(base, channel) else { return Vec::new() };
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

/// Messages in a channel with an id greater than `after`.
pub fn read(channel: &str, after: u64) -> Vec<Msg> {
    let Some(base) = dir() else { return Vec::new() };
    read_in(&base, channel, after)
}

fn read_session_in(base: &Path, session_id: &str) -> Vec<Msg> {
    let mut all: Vec<Msg> = std::fs::read_dir(base)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".jsonl").map(str::to_string))
        .filter(|name| name == session_id || name.strip_prefix(session_id).is_some_and(|r| r.starts_with('.')))
        .flat_map(|name| read_in(base, &name, 0))
        .collect();
    all.sort_by_key(|m| m.at_ms);
    all
}

/// Every message on this session's channels (the session id itself and `<id>.<task>`), oldest first.
pub fn read_session(session_id: &str) -> Vec<Msg> {
    let Some(base) = dir() else { return Vec::new() };
    read_session_in(&base, session_id)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    /// Each test gets its own directory, so tests can run in parallel without touching process env vars.
    fn with_temp_dir<T>(f: impl FnOnce(&Path) -> T) -> T {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "thekdar-mailbox-test-{}-{}-{}",
            std::process::id(),
            now_ms(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let out = f(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    #[test]
    fn rejects_bad_input() {
        assert!(!valid_channel("../x"));
        assert!(!valid_channel(".hidden"));
        assert!(!valid_channel(""));
        assert!(valid_channel("5cbaa277-3899.task-1"));
        with_temp_dir(|dir| {
            assert!(post_in(dir, "a/b", "x", None, "note", "hi").is_err());
            assert!(post_in(dir, "a", "x", None, "bogus", "hi").is_err());
            assert!(post_in(dir, "a", "x", None, "note", "  ").is_err());
            assert!(post_in(dir, "a", "bad;name", None, "note", "hi").is_err());
        });
    }

    #[test]
    fn ids_are_line_numbers_and_after_filters() {
        with_temp_dir(|dir| {
            assert_eq!(post_in(dir, "sess1", "claude", Some("agent"), "task", "do it").unwrap(), 1);
            assert_eq!(post_in(dir, "sess1", "agent", None, "progress", "half way").unwrap(), 2);
            assert_eq!(post_in(dir, "sess1", "agent", None, "result", "done").unwrap(), 3);
            assert_eq!(read_in(dir, "sess1", 0).len(), 3);
            let later = read_in(dir, "sess1", 1);
            assert_eq!(later.iter().map(|m| m.id).collect::<Vec<_>>(), vec![2, 3]);
            assert_eq!(later[1].kind, "result");
            assert!(read_in(dir, "sess1", 3).is_empty());
        });
    }

    #[test]
    fn session_view_merges_task_channels_but_not_lookalikes() {
        with_temp_dir(|dir| {
            post_in(dir, "abc", "claude", None, "note", "main").unwrap();
            post_in(dir, "abc.auth", "agent", None, "progress", "task").unwrap();
            post_in(dir, "abcdef", "other", None, "note", "different session").unwrap();
            let got = read_session_in(dir, "abc");
            assert_eq!(got.len(), 2);
            assert!(got.iter().all(|m| m.from != "other"));
        });
    }

    #[test]
    fn parallel_channels_do_not_interfere() {
        with_temp_dir(|dir| {
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let a = scope.spawn(|| {
                    start.wait();
                    for i in 1..=25 {
                        let id = post_in(dir, "chan-a", "claude", None, "note", &format!("a-{i}")).unwrap();
                        assert_eq!(id, i);
                    }
                    read_in(dir, "chan-a", 0)
                });
                let b = scope.spawn(|| {
                    start.wait();
                    for i in 1..=25 {
                        let id = post_in(dir, "chan-b", "agent", None, "progress", &format!("b-{i}")).unwrap();
                        assert_eq!(id, i);
                    }
                    read_in(dir, "chan-b", 0)
                });
                let a = a.join().unwrap();
                let b = b.join().unwrap();
                assert_eq!(a.len(), 25);
                assert_eq!(b.len(), 25);
                assert!(a.iter().all(|m| m.channel == "chan-a" && m.text.starts_with("a-")));
                assert!(b.iter().all(|m| m.channel == "chan-b" && m.text.starts_with("b-")));
            });
        });
    }
}
