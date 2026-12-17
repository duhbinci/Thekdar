//! Reads a Claude Code transcript (`~/.claude/projects/*/<session-id>.jsonl`) and extracts
//! every call the orchestrator made to a worker: `paseo run`, `paseo send`, `opencode run`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;
use thekdar_model::{Event, Kind, SessionSummary, Who};

#[derive(Debug, Clone)]
pub enum CallKind {
    PaseoRun {
        title: Option<String>,
        provider: Option<String>,
        prompt: String,
    },
    PaseoSend {
        agent: String,
        message: String,
    },
    OpencodeRun {
        title: Option<String>,
        model: Option<String>,
        session: Option<String>,
        prompt: String,
    },
}

#[derive(Debug, Clone)]
pub struct Call {
    pub ts_ms: Option<i64>,
    pub kind: CallKind,
    /// Text the shell printed back to Claude.
    pub output: String,
}

#[derive(Debug, Clone)]
pub struct Transcript {
    pub id: String,
    pub cwd: Option<String>,
    pub title: String,
    pub started_ms: Option<i64>,
    pub modified_ms: i64,
    pub calls: Vec<Call>,
    /// Claude's own thread, in order.
    pub events: Vec<Event>,
    pub artifacts: Vec<thekdar_model::Artifact>,
    /// Model and effort of Claude's latest reply, and when it was written.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub replied_ms: Option<i64>,
}

fn projects_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".claude").join("projects"))
}

/// Session ids are UUIDs; refuse anything else so the id can never escape the projects dir.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

pub fn find(id: &str) -> Option<PathBuf> {
    if !valid_id(id) {
        return None;
    }
    for entry in std::fs::read_dir(projects_dir()?).ok()?.flatten() {
        let candidate = entry.path().join(format!("{id}.jsonl"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn parse_ts(line: &Value) -> Option<i64> {
    let s = line.get("timestamp")?.as_str()?;
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis())
}

fn blocks(line: &Value) -> Vec<&Value> {
    match line.pointer("/message/content") {
        Some(Value::Array(items)) => items.iter().collect(),
        _ => Vec::new(),
    }
}

fn first_prompt(line: &Value) -> Option<String> {
    if line.get("type")?.as_str()? != "user" {
        return None;
    }
    let content = line.pointer("/message/content")?;
    let texts: Vec<&str> = match content {
        Value::String(s) => vec![s.as_str()],
        Value::Array(items) => items
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect(),
        _ => return None,
    };
    texts
        .into_iter()
        .map(str::trim)
        // Harness-injected context (system reminders, command caveats) starts with a tag.
        .find(|t| !t.is_empty() && !t.starts_with('<'))
        .map(|t| t.lines().next().unwrap_or(t).chars().take(100).collect())
}

fn result_text(block: &Value) -> String {
    match block.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Model and effort recorded on one of Claude's own replies. Subagent lines and the client's
/// `<synthetic>` messages say nothing about the session's settings.
fn reply_settings(line: &Value) -> Option<(String, Option<String>)> {
    if line.get("type")?.as_str()? != "assistant" || line.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let model = line.pointer("/message/model")?.as_str().filter(|m| !m.starts_with('<'))?;
    let effort = line.get("effort").and_then(Value::as_str);
    Some((model.to_string(), effort.map(str::to_string)))
}

pub fn load(path: &Path) -> anyhow::Result<Transcript> {
    let raw = std::fs::read_to_string(path)?;
    let modified_ms = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
    let mut cwd = None;
    let (mut model, mut effort, mut replied_ms) = (None, None, None);
    let mut title = None;
    let mut started_ms = None;
    let mut seen: HashSet<String> = HashSet::new();
    let mut pending: Vec<(String, Option<i64>, Vec<CallKind>)> = Vec::new();
    let mut results: HashMap<String, String> = HashMap::new();
    let mut events: Vec<Event> = Vec::new();
    let mut artifacts: Vec<thekdar_model::Artifact> = Vec::new();
    let mut seen_lines: HashSet<String> = HashSet::new();

    for line in raw.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if cwd.is_none() {
            cwd = v.get("cwd").and_then(Value::as_str).map(str::to_string);
        }
        if started_ms.is_none() {
            started_ms = parse_ts(&v);
        }
        if title.is_none() {
            title = first_prompt(&v);
        }
        if let Some((m, e)) = reply_settings(&v) {
            model = Some(m);
            effort = e;
            replied_ms = parse_ts(&v);
        }
        let fresh = v
            .get("uuid")
            .and_then(Value::as_str)
            .is_none_or(|u| seen_lines.insert(u.to_string()));
        if fresh {
            thread_events(&v, &mut events);
        }
        for block in blocks(&v) {
            match block.get("type").and_then(Value::as_str) {
                Some("tool_use") if block.get("name").and_then(Value::as_str) == Some("Bash") => {
                    let Some(tid) = block.get("id").and_then(Value::as_str) else {
                        continue;
                    };
                    if !seen.insert(tid.to_string()) {
                        continue;
                    }
                    let cmd = block.pointer("/input/command").and_then(Value::as_str).unwrap_or("");
                    for (path, body) in crate::artifacts::heredoc_files(cmd) {
                        artifacts.push(crate::artifacts::make(&path, &body, parse_ts(&v), None));
                    }
                    let kinds = parse_command(cmd);
                    if !kinds.is_empty() {
                        pending.push((tid.to_string(), parse_ts(&v), kinds));
                    }
                }
                Some("tool_use") if block.get("name").and_then(Value::as_str) == Some("Write") => {
                    let path = block.pointer("/input/file_path").and_then(Value::as_str);
                    let body = block.pointer("/input/content").and_then(Value::as_str);
                    if let (Some(path), Some(body)) = (path, body) {
                        artifacts.push(crate::artifacts::make(path, body, parse_ts(&v), None));
                    }
                }
                Some("tool_result") => {
                    if let Some(tid) = block.get("tool_use_id").and_then(Value::as_str) {
                        let text = result_text(block);
                        let slot = results.entry(tid.to_string()).or_default();
                        if slot.is_empty() {
                            *slot = text;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let mut calls = Vec::new();
    for (tid, ts_ms, kinds) in pending {
        let output = results.get(&tid).cloned().unwrap_or_default();
        for kind in kinds {
            calls.push(Call {
                ts_ms,
                kind,
                output: output.clone(),
            });
        }
    }
    Ok(Transcript {
        id,
        cwd,
        title: title.unwrap_or_else(|| "(untitled session)".into()),
        started_ms,
        modified_ms,
        calls,
        events,
        artifacts: crate::artifacts::dedupe(artifacts),
        model,
        effort,
        replied_ms,
    })
}

/// Turn one transcript line into thread events: the human's prompts, Claude's text, tool calls.
fn thread_events(v: &Value, out: &mut Vec<Event>) {
    let at_ms = parse_ts(v);
    match v.get("type").and_then(Value::as_str) {
        Some("user") => {
            if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
                return;
            }
            let text = match v.pointer("/message/content") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(items)) => items
                    .iter()
                    .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            let text = text.trim();
            // Skip harness-injected context and task notifications; keep what the human typed.
            if !text.is_empty() && !text.starts_with('<') && !text.starts_with("[SYSTEM") {
                out.push(Event {
                    at_ms,
                    who: Who::User,
                    kind: Kind::Instruction,
                    title: "You".into(),
                    body: text.to_string(),
                });
            }
        }
        Some("assistant") => {
            for b in blocks(v) {
                match b.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let t = b.get("text").and_then(Value::as_str).unwrap_or("").trim();
                        if !t.is_empty() {
                            out.push(Event {
                                at_ms,
                                who: Who::Claude,
                                kind: Kind::Reply,
                                title: "Claude".into(),
                                body: t.to_string(),
                            });
                        }
                    }
                    Some("tool_use") => {
                        let name = b.get("name").and_then(Value::as_str).unwrap_or("tool");
                        let input = b
                            .get("input")
                            .map(|i| {
                                i.get("command")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                                    .unwrap_or_else(|| i.to_string())
                            })
                            .unwrap_or_default();
                        let body: String = input.chars().take(900).collect();
                        out.push(Event {
                            at_ms,
                            who: Who::Claude,
                            kind: Kind::ToolCall,
                            title: name.to_string(),
                            body,
                        });
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

const OPERATORS: [&str; 5] = ["&&", "||", ";", "|", "&"];

/// Split a shell command line into the worker calls it contains.
pub fn parse_command(cmd: &str) -> Vec<CallKind> {
    if !(cmd.contains("paseo") || cmd.contains("opencode")) {
        return Vec::new();
    }
    let Some(tokens) = shlex::split(cmd) else { return Vec::new() };
    let mut out = Vec::new();
    for segment in tokens.split(|t| OPERATORS.contains(&t.as_str())) {
        let Some(pos) = segment.iter().position(|t| {
            let base = t.rsplit('/').next().unwrap_or(t);
            base == "paseo" || base == "opencode"
        }) else {
            continue;
        };
        let tool = segment[pos].rsplit('/').next().unwrap_or("");
        let rest = &segment[pos + 1..];
        let Some(sub) = rest.first() else { continue };
        let args = &rest[1..];
        match (tool, sub.as_str()) {
            ("paseo", "run") => {
                let (flags, pos) = parse_args(
                    args,
                    &[
                        "title",
                        "provider",
                        "model",
                        "thinking",
                        "mode",
                        "new-workspace",
                        "worktree-mode",
                        "worktree-slug",
                        "new-branch",
                        "base",
                        "branch",
                        "pr-number",
                        "forge",
                        "workspace",
                        "image",
                        "cwd",
                        "env",
                        "host",
                    ],
                );
                if let Some(prompt) = pos.last().filter(|_| !flags.contains_key("help")) {
                    out.push(CallKind::PaseoRun {
                        title: flags.get("title").cloned(),
                        provider: flags.get("provider").cloned(),
                        prompt: prompt.clone(),
                    });
                }
            }
            ("paseo", "send") => {
                let (_, pos) = parse_args(args, &["behavior", "host"]);
                if pos.len() >= 2 {
                    out.push(CallKind::PaseoSend {
                        agent: pos[0].clone(),
                        message: pos[1..].join(" "),
                    });
                }
            }
            ("opencode", "run") => {
                let (flags, pos) = parse_args(
                    args,
                    &["model", "m", "title", "session", "s", "file", "f", "agent", "format", "variant"],
                );
                if !pos.is_empty() && !flags.contains_key("help") {
                    out.push(CallKind::OpencodeRun {
                        title: flags.get("title").cloned(),
                        model: flags.get("model").or(flags.get("m")).cloned(),
                        session: flags.get("session").or(flags.get("s")).cloned(),
                        prompt: pos.join(" "),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// Minimal flag parser: `--flag value`, `--flag=value`, `-f value`; flags not listed are boolean.
fn parse_args(args: &[String], value_flags: &[&str]) -> (HashMap<String, String>, Vec<String>) {
    let mut flags = HashMap::new();
    let mut positional = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(name) = a.strip_prefix("--").or_else(|| a.strip_prefix('-').filter(|n| !n.is_empty())) {
            if let Some((k, v)) = name.split_once('=') {
                flags.insert(k.to_string(), v.to_string());
            } else if value_flags.contains(&name) && i + 1 < args.len() {
                flags.insert(name.to_string(), args[i + 1].clone());
                i += 1;
            } else {
                flags.insert(name.to_string(), String::new());
            }
        } else if a.starts_with("2>") || a.starts_with(">") {
            // shell redirection, not an argument
        } else {
            positional.push(a.clone());
        }
        i += 1;
    }
    (flags, positional)
}

/// First UUID-looking token under an `AGENT ID` header (the table `paseo run` prints).
pub fn agent_id_from_output(output: &str) -> Option<String> {
    let mut lines = output.lines();
    while let Some(l) = lines.next() {
        if l.contains("AGENT ID") {
            return lines
                .find(|l| !l.trim().is_empty())
                .and_then(|l| l.split_whitespace().next().map(str::to_string));
        }
    }
    None
}

pub fn recent(limit: usize) -> Vec<SessionSummary> {
    let Some(dir) = projects_dir() else { return Vec::new() };
    let mut files: Vec<(std::time::SystemTime, PathBuf, String)> = Vec::new();
    for project in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = project.file_name().to_string_lossy().to_string();
        for f in std::fs::read_dir(project.path()).into_iter().flatten().flatten() {
            let p = f.path();
            if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                if let Ok(m) = f.metadata().and_then(|m| m.modified()) {
                    files.push((m, p, name.clone()));
                }
            }
        }
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files
        .into_iter()
        .take(limit)
        .filter_map(|(modified, path, project)| {
            let t = load(&path).ok()?;
            let ms = modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64;
            Some(SessionSummary {
                id: t.id,
                project: project_label(&project),
                title: t.title,
                modified_ms: ms,
                agent_calls: t.calls.len() as u32,
                running: false,
            })
        })
        .collect()
}

/// `-home-user-dev-glance` -> `glance`
fn project_label(dir: &str) -> String {
    dir.rsplit('-').next().filter(|s| !s.is_empty()).unwrap_or(dir).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_model_and_effort_from_replies_only() {
        let reply = serde_json::json!({"type": "assistant", "effort": "high", "message": {"model": "claude-opus-5-5"}});
        assert_eq!(reply_settings(&reply), Some(("claude-opus-5-5".into(), Some("high".into()))));
        let synthetic = serde_json::json!({"type": "assistant", "message": {"model": "<synthetic>"}});
        assert_eq!(reply_settings(&synthetic), None);
        let sub = serde_json::json!({"type": "assistant", "isSidechain": true, "message": {"model": "claude-haiku-5-5"}});
        assert_eq!(reply_settings(&sub), None);
    }

    #[test]
    fn parses_paseo_run_with_quoted_prompt() {
        let c = r#"cd /x && paseo run --no-wait --title "A (B)" --provider opencode/m --mode build "do the \"thing\"" 2>&1 | tail -5"#;
        match &parse_command(c)[..] {
            [CallKind::PaseoRun { title, provider, prompt }] => {
                assert_eq!(title.as_deref(), Some("A (B)"));
                assert_eq!(provider.as_deref(), Some("opencode/m"));
                assert_eq!(prompt, "do the \"thing\"");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn ignores_help_and_listing() {
        assert!(parse_command("paseo run --help 2>&1 | head -40").is_empty());
        assert!(parse_command("paseo ls").is_empty());
    }

    #[test]
    fn parses_opencode_run_and_send() {
        let r = parse_command("opencode run -m a/b --title T -s ses_1 hello world");
        assert!(matches!(&r[..], [CallKind::OpencodeRun { session: Some(s), prompt, .. }] if s == "ses_1" && prompt == "hello world"));
        let s = parse_command("paseo send 74b68ac \"go on\"");
        assert!(matches!(&s[..], [CallKind::PaseoSend { agent, message }] if agent == "74b68ac" && message == "go on"));
    }

    #[test]
    fn rejects_traversal_ids() {
        assert!(!valid_id("../../etc/passwd"));
        assert!(valid_id("5cbaa277-3899-4f2e-a0de-f8b2da3c1692"));
    }
}
