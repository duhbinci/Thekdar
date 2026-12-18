//! Adapter over the `opencode` CLI: lists sessions and turns an exported session into events.

use std::path::Path;

use serde_json::Value;
use thekdar_model::{Event, Kind, Status, Tokens, Who};
use tokio::process::Command;

#[derive(Debug, Clone)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub created: i64,
}

async fn run(args: &[&str], cwd: Option<&Path>) -> Option<Vec<u8>> {
    let mut cmd = Command::new(crate::platform::command("opencode"));
    cmd.args(args).kill_on_drop(true);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = tokio::time::timeout(std::time::Duration::from_secs(20), cmd.output())
        .await
        .ok()?
        .ok()?;
    out.status.success().then_some(out.stdout)
}

pub async fn list(cwd: &Path) -> Vec<SessionInfo> {
    let Some(bytes) = run(&["session", "list", "--format", "json", "-n", "300"], Some(cwd)).await else {
        return Vec::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|s| {
            Some(SessionInfo {
                id: s.get("id")?.as_str()?.to_string(),
                title: s.get("title")?.as_str()?.to_string(),
                created: s.get("created")?.as_i64()?,
            })
        })
        .collect()
}

pub async fn export(id: &str) -> Option<Value> {
    if !id.starts_with("ses_") || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    serde_json::from_slice(&run(&["session", "export", id], None).await?).ok()
}

pub struct Parsed {
    pub model: Option<String>,
    pub provider: Option<String>,
    pub status: Status,
    pub created_ms: Option<i64>,
    pub updated_ms: Option<i64>,
    pub tokens: Tokens,
    pub events: Vec<Event>,
    /// Shell commands the worker ran: (time, command, output). Used to find nested agents.
    pub commands: Vec<(Option<i64>, String, String)>,
    /// Files the worker wrote: (path, content, time).
    pub files: Vec<(String, String, Option<i64>)>,
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push_str("\n… (truncated)");
    out
}

pub fn parse(export: &Value) -> Parsed {
    let info = &export["info"];
    let t = |p: &str| info.pointer(p).and_then(Value::as_u64).unwrap_or(0);
    let tokens = Tokens {
        input: t("/tokens/input"),
        output: t("/tokens/output"),
        reasoning: t("/tokens/reasoning"),
        cache_read: t("/tokens/cache/read"),
    };
    let busy = info.pointer("/time/busy").and_then(Value::as_i64);
    let idle = info.pointer("/time/idle").and_then(Value::as_i64);
    let status = match info.get("outcome").and_then(Value::as_str) {
        Some(o) if ["fail", "error", "abort", "cancel"].iter().any(|w| o.contains(w)) => Status::Failed,
        Some(_) => Status::Done,
        None => match (busy, idle) {
            (Some(b), Some(i)) if i >= b => Status::Done,
            _ => Status::Running,
        },
    };

    let mut events = Vec::new();
    let mut commands = Vec::new();
    let mut files: Vec<(String, String, Option<i64>)> = Vec::new();
    for msg in export["messages"].as_array().into_iter().flatten() {
        let at = msg.pointer("/time/created").and_then(Value::as_i64);
        match msg.get("type").and_then(Value::as_str) {
            Some("user") => events.push(Event {
                at_ms: at,
                who: Who::Claude,
                kind: Kind::Instruction,
                title: "Instruction".into(),
                body: msg.get("text").and_then(Value::as_str).unwrap_or_default().to_string(),
            }),
            Some("assistant") => {
                if let Some(err) = msg.get("error") {
                    let text = err
                        .get("message")
                        .and_then(Value::as_str)
                        .or_else(|| err.as_str())
                        .unwrap_or("The agent reported an error.");
                    let status = err
                        .get("status")
                        .and_then(Value::as_u64)
                        .map(|c| format!(" (HTTP {c})"))
                        .unwrap_or_default();
                    events.push(Event {
                        at_ms: at,
                        who: Who::Agent,
                        kind: Kind::Error,
                        title: "Error".into(),
                        body: format!("{text}{status}"),
                    });
                }
                for part in msg["content"].as_array().into_iter().flatten() {
                    let pat = part.pointer("/time/created").and_then(Value::as_i64).or(at);
                    let text = part.get("text").and_then(Value::as_str).unwrap_or_default();
                    match part.get("type").and_then(Value::as_str) {
                        Some("reasoning") if !text.trim().is_empty() => events.push(Event {
                            at_ms: pat,
                            who: Who::Agent,
                            kind: Kind::Reasoning,
                            title: "Thinking".into(),
                            body: clip(text, 2000),
                        }),
                        Some("text") if !text.trim().is_empty() => events.push(Event {
                            at_ms: pat,
                            who: Who::Agent,
                            kind: Kind::Reply,
                            title: "Reply".into(),
                            body: text.to_string(),
                        }),
                        Some("tool") => {
                            let name = part.get("name").and_then(Value::as_str).unwrap_or("tool");
                            let input = part.pointer("/state/input").map(|v| v.to_string()).unwrap_or_default();
                            let output = part
                                .pointer("/state/content")
                                .and_then(Value::as_array)
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|b| b.get("text").and_then(Value::as_str))
                                        .collect::<Vec<_>>()
                                        .join("\n")
                                })
                                .unwrap_or_default();
                            if matches!(name, "shell" | "bash") {
                                if let Some(cmd) = part.pointer("/state/input/command").and_then(Value::as_str) {
                                    commands.push((pat, cmd.to_string(), output.clone()));
                                    for (path, body) in crate::artifacts::heredoc_files(cmd) {
                                        files.push((path, body, pat));
                                    }
                                }
                            }
                            if name == "write" {
                                let path = part.pointer("/state/input/path").and_then(Value::as_str);
                                let body = part.pointer("/state/input/content").and_then(Value::as_str);
                                if let (Some(path), Some(body)) = (path, body) {
                                    files.push((path.to_string(), body.to_string(), pat));
                                }
                            }
                            events.push(Event {
                                at_ms: pat,
                                who: Who::Agent,
                                kind: Kind::ToolCall,
                                title: name.to_string(),
                                body: format!("{}\n\n{}", clip(&input, 600), clip(&output, 1500)).trim().to_string(),
                            });
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    let model = info.pointer("/model/id").and_then(Value::as_str).map(str::to_string);
    let provider = info.pointer("/model/providerID").and_then(Value::as_str).map(str::to_string);
    Parsed {
        model,
        provider,
        status,
        created_ms: info.pointer("/time/created").and_then(Value::as_i64),
        updated_ms: info.pointer("/time/updated").and_then(Value::as_i64),
        tokens,
        events,
        commands,
        files,
    }
}
