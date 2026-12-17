//! Token usage per provider, from what is on this machine: Claude Code transcripts and `opencode stats`.
//!
//! These are tokens used, not plan limits. Neither tool exposes "how much is left" locally.

use std::collections::{BTreeMap, HashMap};
use std::io::BufRead;
use std::time::{Duration, SystemTime};

use serde_json::Value;
use thekdar_model::{DayUsage, ModelUsage, ProviderUsage, TokenTotals, Usage};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn add(t: &mut TokenTotals, input: u64, output: u64, cache_read: u64, cache_write: u64) {
    t.input += input;
    t.output += output;
    t.cache_read += cache_read;
    t.cache_write += cache_write;
    t.requests += 1;
}

fn u(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// Claude Code: every assistant message in transcripts touched within `days`, counted once.
pub fn claude(days: u32) -> ProviderUsage {
    let Some(root) = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".claude").join("projects")) else {
        return unavailable("Claude Code", "HOME is not set");
    };
    let cutoff_ms = now_ms() - i64::from(days) * 86_400_000;
    let cutoff_time = SystemTime::now() - Duration::from_secs(u64::from(days) * 86_400 + 3600);
    // One message is written several times while it streams; keep the last copy of each id.
    let mut last: HashMap<String, (String, String, [u64; 4])> = HashMap::new();
    for project in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        for file in std::fs::read_dir(project.path()).into_iter().flatten().flatten() {
            let path = file.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            if file.metadata().and_then(|m| m.modified()).map(|m| m < cutoff_time).unwrap_or(true) {
                continue;
            }
            let Ok(f) = std::fs::File::open(&path) else { continue };
            for line in std::io::BufReader::new(f).lines().map_while(Result::ok) {
                if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                let (Some(msg), Some(ts)) = (v.get("message"), v.get("timestamp").and_then(Value::as_str)) else {
                    continue;
                };
                let (Some(id), Some(model), Some(usage)) = (
                    msg.get("id").and_then(Value::as_str),
                    msg.get("model").and_then(Value::as_str),
                    msg.get("usage"),
                ) else {
                    continue;
                };
                if model.starts_with('<') {
                    continue; // synthetic placeholder messages
                }
                last.insert(
                    id.to_string(),
                    (
                        ts.to_string(),
                        model.to_string(),
                        [
                            u(usage, "input_tokens"),
                            u(usage, "output_tokens"),
                            u(usage, "cache_read_input_tokens"),
                            u(usage, "cache_creation_input_tokens"),
                        ],
                    ),
                );
            }
        }
    }
    let mut total = TokenTotals::default();
    let mut by_model: HashMap<String, TokenTotals> = HashMap::new();
    let mut by_day: BTreeMap<String, u64> = BTreeMap::new();
    for (ts, model, [i, o, cr, cw]) in last.into_values() {
        let at = chrono::DateTime::parse_from_rfc3339(&ts).map(|d| d.timestamp_millis()).unwrap_or(0);
        if at < cutoff_ms {
            continue;
        }
        add(&mut total, i, o, cr, cw);
        add(by_model.entry(model).or_default(), i, o, cr, cw);
        *by_day.entry(ts.chars().take(10).collect()).or_default() += i + o;
    }
    ProviderUsage {
        name: "Claude Code".into(),
        available: true,
        note: Some("Tokens used. Your plan's remaining 5-hour and weekly allowance is not available on this machine.".into()),
        total,
        by_model: sorted(by_model),
        by_day: by_day.into_iter().map(|(date, tokens)| DayUsage { date, tokens }).collect(),
    }
}

fn sorted(m: HashMap<String, TokenTotals>) -> Vec<ModelUsage> {
    let mut v: Vec<ModelUsage> = m.into_iter().map(|(model, totals)| ModelUsage { model, totals }).collect();
    v.sort_by_key(|m| std::cmp::Reverse(m.totals.input + m.totals.output + m.totals.reasoning));
    v
}

fn unavailable(name: &str, why: &str) -> ProviderUsage {
    ProviderUsage {
        name: name.into(),
        available: false,
        note: Some(why.into()),
        total: TokenTotals::default(),
        by_model: Vec::new(),
        by_day: Vec::new(),
    }
}

fn totals_from(v: &Value, steps: u64, cost: Option<f64>) -> TokenTotals {
    let tokens = v.get("tokens").unwrap_or(&Value::Null);
    TokenTotals {
        input: u(tokens, "input"),
        output: u(tokens, "output"),
        reasoning: u(tokens, "reasoning"),
        cache_read: tokens.pointer("/cache/read").and_then(Value::as_u64).unwrap_or(0),
        cache_write: tokens.pointer("/cache/write").and_then(Value::as_u64).unwrap_or(0),
        requests: steps,
        cost_usd: cost,
    }
}

/// OpenCode: its own `stats --json`.
pub async fn opencode(days: u32) -> ProviderUsage {
    let out = tokio::process::Command::new("opencode")
        .args(["stats", "--days", &days.to_string(), "--models", "--cost", "--json"])
        .output()
        .await;
    let Ok(out) = out else {
        return unavailable("OpenCode", "The opencode command could not be run");
    };
    if !out.status.success() {
        return unavailable("OpenCode", "opencode stats failed");
    }
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        return unavailable("OpenCode", "opencode stats gave unreadable output");
    };
    let total = totals_from(
        &v,
        v.get("steps").and_then(Value::as_u64).unwrap_or(0),
        v.get("cost").and_then(Value::as_f64),
    );
    // The same model can appear once per variant (default, max, …); merge them for display.
    let mut merged: HashMap<String, TokenTotals> = HashMap::new();
    for m in v.get("models").and_then(Value::as_array).into_iter().flatten() {
        let id = m.pointer("/model/id").and_then(Value::as_str).unwrap_or("unknown");
        let provider = m.pointer("/model/providerID").and_then(Value::as_str).unwrap_or("");
        let t = totals_from(
            m,
            m.get("steps").and_then(Value::as_u64).unwrap_or(0),
            m.get("cost").and_then(Value::as_f64),
        );
        let e = merged.entry(format!("{provider}/{id}")).or_default();
        e.input += t.input;
        e.output += t.output;
        e.reasoning += t.reasoning;
        e.cache_read += t.cache_read;
        e.cache_write += t.cache_write;
        e.requests += t.requests;
        e.cost_usd = match (e.cost_usd, t.cost_usd) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
    }
    let by_day = v
        .get("activity")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| {
            Some(DayUsage {
                date: d.get("date")?.as_str()?.to_string(),
                tokens: d.get("steps").and_then(Value::as_u64).unwrap_or(0),
            })
        })
        .collect();
    ProviderUsage {
        name: "OpenCode".into(),
        available: true,
        note: Some("Daily bars show agent steps (OpenCode reports no per-day tokens). Cost is what the provider reports; $0 means it reports none.".into()),
        total,
        by_model: sorted(merged),
        by_day,
    }
}

pub async fn collect(days: u32) -> Usage {
    let claude = tokio::task::spawn_blocking(move || claude(days))
        .await
        .unwrap_or_else(|_| unavailable("Claude Code", "usage scan failed"));
    Usage {
        days,
        generated_ms: now_ms(),
        providers: vec![claude, opencode(days).await],
    }
}
