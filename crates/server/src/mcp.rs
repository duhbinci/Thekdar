//! `thekdar mcp`: a stdio MCP server exposing the mailbox to Claude Code, OpenCode, or any MCP client.
//!
//! Newline-delimited JSON-RPC. Only the three calls a client needs are implemented: initialize,
//! tools/list and tools/call (plus ping).

use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::mailbox;

const DEFAULT_WAIT_SECS: u64 = 120;
const MAX_WAIT_SECS: u64 = 600;

fn tools() -> Value {
    json!([
        {
            "name": "mailbox_post",
            "description": "Post a message to a Thekdar mailbox channel so another agent (or Claude) can read it and the user can see it in the Thekdar UI. Use kind=task to hand out work, progress to report status while working, question when you are blocked and need an answer, answer to reply to a question, result when you are finished, note for anything else. A channel is the Claude session id, optionally followed by .task-name (for example 5cbaa277-3899-4f2e-a0de-f8b2da3c1692.auth-refactor). Returns the new message id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "channel": {"type": "string", "description": "Channel name: <claude-session-id> or <claude-session-id>.<task-name>"},
                    "kind": {"type": "string", "enum": mailbox::KINDS, "description": "What this message is"},
                    "text": {"type": "string", "description": "The message (markdown is fine), up to 20000 characters"},
                    "from": {"type": "string", "description": "Who you are, for example 'claude' or the agent's name. Default: agent"},
                    "to": {"type": "string", "description": "Who it is for (optional)"}
                },
                "required": ["channel", "kind", "text"]
            }
        },
        {
            "name": "mailbox_wait",
            "description": "Block until a message newer than `after` arrives on the channel, then return the new messages. Pass the id of the last message you have already seen as `after` (0 or omitted returns everything). Set exclude_from to your own name so your own posts do not wake you. Returns an empty list if timeout_secs passes with nothing new; call it again to keep waiting.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "channel": {"type": "string"},
                    "after": {"type": "integer", "minimum": 0, "description": "Last message id already seen"},
                    "timeout_secs": {"type": "integer", "minimum": 1, "maximum": MAX_WAIT_SECS, "description": "How long to wait (default 120, max 600)"},
                    "exclude_from": {"type": "string", "description": "Ignore messages from this sender"},
                    "kinds": {"type": "array", "items": {"type": "string", "enum": mailbox::KINDS}, "description": "Only wake for these kinds"}
                },
                "required": ["channel"]
            }
        },
        {
            "name": "mailbox_read",
            "description": "Return the messages on a channel with an id greater than `after`, without waiting.",
            "inputSchema": {
                "type": "object",
                "properties": {"channel": {"type": "string"}, "after": {"type": "integer", "minimum": 0}},
                "required": ["channel"]
            }
        }
    ])
}

fn text_result(text: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

fn messages_json(msgs: &[mailbox::Msg]) -> String {
    serde_json::to_string_pretty(msgs).unwrap_or_else(|_| "[]".into())
}

fn call(name: &str, args: &Value) -> Value {
    let s = |k: &str| args.get(k).and_then(Value::as_str);
    let n = |k: &str| args.get(k).and_then(Value::as_u64);
    match name {
        "mailbox_post" => {
            let (Some(channel), Some(kind), Some(text)) = (s("channel"), s("kind"), s("text")) else {
                return text_result("channel, kind and text are required".into(), true);
            };
            match mailbox::post(channel, s("from").unwrap_or("agent"), s("to"), kind, text) {
                Ok(id) => text_result(format!("Posted as message {id} on {channel}."), false),
                Err(e) => text_result(e, true),
            }
        }
        "mailbox_read" => {
            let Some(channel) = s("channel") else {
                return text_result("channel is required".into(), true);
            };
            text_result(messages_json(&mailbox::read(channel, n("after").unwrap_or(0))), false)
        }
        "mailbox_wait" => {
            let Some(channel) = s("channel") else {
                return text_result("channel is required".into(), true);
            };
            if !mailbox::valid_channel(channel) {
                return text_result("Bad channel name".into(), true);
            }
            let after = n("after").unwrap_or(0);
            let exclude = s("exclude_from").map(str::to_string);
            let kinds: Vec<String> = args
                .get("kinds")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|k| k.as_str().map(str::to_string))
                .collect();
            let deadline = Instant::now() + Duration::from_secs(n("timeout_secs").unwrap_or(DEFAULT_WAIT_SECS).clamp(1, MAX_WAIT_SECS));
            loop {
                let fresh: Vec<mailbox::Msg> = mailbox::read(channel, after)
                    .into_iter()
                    .filter(|m| exclude.as_deref() != Some(m.from.as_str()) && (kinds.is_empty() || kinds.contains(&m.kind)))
                    .collect();
                if !fresh.is_empty() {
                    return text_result(messages_json(&fresh), false);
                }
                if Instant::now() >= deadline {
                    return text_result("[]".into(), false);
                }
                std::thread::sleep(Duration::from_millis(400));
            }
        }
        other => text_result(format!("Unknown tool {other}"), true),
    }
}

fn reply(out: &mut impl Write, id: &Value, result: Value) {
    let _ = writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    let _ = out.flush();
}

fn error(out: &mut impl Write, id: &Value, code: i64, message: &str) {
    let _ = writeln!(
        out,
        "{}",
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
    );
    let _ = out.flush();
}

pub fn run() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let Ok(req) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(id) = req.get("id").cloned() else { continue }; // notifications get no reply
        let params = req.get("params").cloned().unwrap_or(Value::Null);
        match req.get("method").and_then(Value::as_str).unwrap_or("") {
            "initialize" => {
                let version = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18");
                reply(
                    &mut out,
                    &id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "thekdar", "version": env!("CARGO_PKG_VERSION") },
                        "instructions": "Mailbox for hand-offs between Claude and its agents. Channel = <claude-session-id>[.task-name]. Post tasks, progress, questions and results; wait for replies with mailbox_wait."
                    }),
                );
            }
            "ping" => reply(&mut out, &id, json!({})),
            "tools/list" => reply(&mut out, &id, json!({ "tools": tools() })),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                reply(&mut out, &id, call(name, params.get("arguments").unwrap_or(&Value::Null)));
            }
            other => error(&mut out, &id, -32601, &format!("Method not found: {other}")),
        }
    }
}
