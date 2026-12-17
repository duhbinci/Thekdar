//! Per-session inbox for messages typed in the web UI. A watcher in the Claude session
//! (`tail -F`) turns each appended line into an event for the orchestrator.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;

fn dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("thekdar").join("inbox"))
}

pub fn path(session_id: &str) -> Option<PathBuf> {
    crate::transcript::valid_id(session_id).then(|| dir().map(|d| d.join(format!("{session_id}.jsonl"))))?
}

pub fn append(session_id: &str, at_ms: i64, text: &str) -> std::io::Result<()> {
    let path = path(session_id).ok_or_else(|| std::io::Error::other("bad session id"))?;
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;
    }
    let line = serde_json::json!({ "at_ms": at_ms, "from": "thekdar-ui", "text": text });
    let mut f = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
    writeln!(f, "{line}")
}

/// Messages sent so far, as (time, text).
pub fn read(session_id: &str) -> Vec<(i64, String)> {
    let Some(path) = path(session_id) else { return Vec::new() };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| Some((v.get("at_ms")?.as_i64()?, v.get("text")?.as_str()?.to_string())))
        .collect()
}
