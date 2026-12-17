//! Thekdar server: JSON API over Claude transcripts + OpenCode sessions, plus the static web UI.

mod artifacts;
mod commands;
mod inbox;
mod opencode;
mod transcript;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use thekdar_model::{Agent, Event, Kind, Orchestrator, SendMessage, SendRequest, SessionSummary, Status, Tokens, Who};
use tokio::sync::Mutex;
use tower_http::services::{ServeDir, ServeFile};
use transcript::{Call, CallKind};

const CACHE_TTL: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Cache {
    exports: HashMap<String, (Instant, Option<serde_json::Value>)>,
    /// Finished sessions, kept briefly so rapid polls and file opens do not rebuild everything.
    built: HashMap<String, (Instant, Arc<Orchestrator>)>,
}

type Shared = Arc<Mutex<Cache>>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let addr = std::env::var("THEKDAR_ADDR").unwrap_or_else(|_| "127.0.0.1:4747".into());
    let dist = PathBuf::from(std::env::var("THEKDAR_DIST").unwrap_or_else(|_| "crates/web/dist".into()));
    let index = dist.join("index.html");

    let app = Router::new()
        .route("/api/sessions", get(sessions))
        .route("/api/orchestrator/{id}", get(orchestrator))
        .route("/api/orchestrator/{id}/artifact", get(artifact))
        .route("/api/agents/send", post(send))
        .route("/api/sessions/{id}/message", post(message))
        .route("/api/sessions/{id}/commands", get(commands_for))
        .fallback_service(ServeDir::new(&dist).fallback(ServeFile::new(index)))
        .with_state(Shared::default());

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!("Thekdar listening on http://{addr}  (serving {})", dist.display());
    axum::serve(listener, app).await?;
    Ok(())
}

async fn sessions() -> Json<Vec<SessionSummary>> {
    Json(tokio::task::spawn_blocking(|| transcript::recent(40)).await.unwrap_or_default())
}

const BUILT_TTL: std::time::Duration = std::time::Duration::from_millis(2500);

async fn built(cache: &Shared, id: &str) -> Result<Arc<Orchestrator>, StatusCode> {
    if let Some((at, o)) = cache.lock().await.built.get(id) {
        if at.elapsed() < BUILT_TTL {
            return Ok(o.clone());
        }
    }
    let path = transcript::find(id).ok_or(StatusCode::NOT_FOUND)?;
    let t = tokio::task::spawn_blocking(move || transcript::load(&path))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let o = Arc::new(build(t, cache.clone()).await);
    let mut guard = cache.lock().await;
    guard.built.retain(|_, (at, _)| at.elapsed() < BUILT_TTL * 4);
    guard.built.insert(id.to_string(), (Instant::now(), o.clone()));
    Ok(o)
}

/// The session without file contents: those are large and only needed when a file is opened.
async fn orchestrator(State(cache): State<Shared>, UrlPath(id): UrlPath<String>) -> Result<Json<Orchestrator>, StatusCode> {
    let o = built(&cache, &id).await?;
    let mut out = (*o).clone();
    for a in &mut out.artifacts {
        a.content.clear();
    }
    Ok(Json(out))
}

#[derive(serde::Deserialize)]
struct ArtifactQuery {
    path: String,
}

async fn artifact(
    State(cache): State<Shared>,
    UrlPath(id): UrlPath<String>,
    axum::extract::Query(q): axum::extract::Query<ArtifactQuery>,
) -> Result<Json<thekdar_model::Artifact>, StatusCode> {
    let o = built(&cache, &id).await?;
    o.artifacts.iter().find(|a| a.path == q.path).cloned().map(Json).ok_or(StatusCode::NOT_FOUND)
}

struct Seed {
    key: String,
    title: String,
    provider: Option<String>,
    model_hint: Option<String>,
    paseo_agent: Option<String>,
    opencode_session: Option<String>,
    ts_ms: Option<i64>,
    prompts: Vec<String>,
}

fn seeds_from(calls: &[Call]) -> Vec<Seed> {
    let mut seeds: Vec<Seed> = Vec::new();
    for call in calls {
        match &call.kind {
            CallKind::PaseoRun { title, provider, prompt } => {
                let title = title.clone().unwrap_or_else(|| prompt.chars().take(48).collect());
                seeds.push(Seed {
                    key: format!("paseo-{}", seeds.len()),
                    title,
                    provider: provider.clone(),
                    model_hint: provider.clone(),
                    paseo_agent: transcript::agent_id_from_output(&call.output),
                    opencode_session: None,
                    ts_ms: call.ts_ms,
                    prompts: vec![prompt.clone()],
                });
            }
            CallKind::PaseoSend { agent, message } => {
                if let Some(s) = seeds.iter_mut().rev().find(|s| {
                    s.paseo_agent.as_deref().is_some_and(|id| id.starts_with(agent.as_str()) || agent.starts_with(id))
                }) {
                    s.prompts.push(message.clone());
                }
            }
            CallKind::OpencodeRun { title, model, session, prompt } => {
                if let Some(existing) = session
                    .as_ref()
                    .and_then(|sid| seeds.iter_mut().rev().find(|s| s.opencode_session.as_deref() == Some(sid)))
                {
                    existing.prompts.push(prompt.clone());
                    continue;
                }
                seeds.push(Seed {
                    key: format!("opencode-{}", seeds.len()),
                    title: title.clone().unwrap_or_else(|| prompt.chars().take(48).collect()),
                    provider: Some("opencode".into()),
                    model_hint: model.clone(),
                    paseo_agent: None,
                    opencode_session: session.clone(),
                    ts_ms: call.ts_ms,
                    prompts: vec![prompt.clone()],
                });
            }
        }
    }
    seeds
}

async fn cached_export(cache: &Shared, id: &str) -> Option<serde_json::Value> {
    if let Some((at, v)) = cache.lock().await.exports.get(id) {
        if at.elapsed() < CACHE_TTL {
            return v.clone();
        }
    }
    let fresh = opencode::export(id).await;
    cache.lock().await.exports.insert(id.to_string(), (Instant::now(), fresh.clone()));
    fresh
}

const MAX_DEPTH: usize = 4;

struct Ctx {
    cache: Shared,
    sessions: Vec<opencode::SessionInfo>,
    claimed: Mutex<HashSet<String>>,
    artifacts: Mutex<Vec<thekdar_model::Artifact>>,
}

async fn build(t: transcript::Transcript, cache: Shared) -> Orchestrator {
    let seeds = seeds_from(&t.calls);
    let sessions = match (&t.cwd, seeds.is_empty()) {
        (Some(cwd), false) => opencode::list(Path::new(cwd)).await,
        _ => Vec::new(),
    };
    let mut events = t.events;
    for (at, text) in inbox::read(&t.id) {
        let pos = events.iter().position(|e| e.at_ms.is_some_and(|x| x > at)).unwrap_or(events.len());
        events.insert(pos, Event { at_ms: Some(at), who: Who::User, kind: Kind::Instruction, title: "You (Thekdar)".into(), body: text });
    }
    let ctx = Ctx { cache, sessions, claimed: Mutex::new(HashSet::new()), artifacts: Mutex::new(Vec::new()) };
    let mut agents = Vec::new();
    expand(&ctx, seeds, None, 0, &mut agents).await;
    let mut all = t.artifacts;
    all.extend(ctx.artifacts.lock().await.drain(..));
    let artifacts = artifacts::dedupe(all);
    Orchestrator { id: t.id, cwd: t.cwd, title: t.title, started_ms: t.started_ms, modified_ms: t.modified_ms, events, artifacts, agents }
}

/// Link each seed to its OpenCode session, then look inside that session for agents it started.
fn expand<'a>(
    ctx: &'a Ctx,
    seeds: Vec<Seed>,
    parent: Option<String>,
    depth: usize,
    out: &'a mut Vec<Agent>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        for mut seed in seeds {
            if parent.is_some() {
                seed.key = format!("{}/{}", parent.as_deref().unwrap_or(""), seed.key);
            }
            // An explicit session id wins; otherwise match on title, nearest start after the call.
            let sid = {
                let mut claimed = ctx.claimed.lock().await;
                let sid = seed.opencode_session.clone().or_else(|| {
                    let after = seed.ts_ms.unwrap_or(0) - 30_000;
                    ctx.sessions
                        .iter()
                        .filter(|s| s.title == seed.title && s.created >= after && !claimed.contains(&s.id))
                        .min_by_key(|s| s.created)
                        .map(|s| s.id.clone())
                });
                if let Some(id) = &sid {
                    if !claimed.insert(id.clone()) && seed.opencode_session.is_none() {
                        continue;
                    }
                }
                sid
            };
            let export = match &sid {
                Some(id) => cached_export(&ctx.cache, id).await,
                None => None,
            };
            let mut children = Vec::new();
            let agent = match export {
                Some(v) => {
                    let p = opencode::parse(&v);
                    ctx.artifacts.lock().await.extend(
                        p.files.iter().map(|(path, body, at)| artifacts::make(path, body, *at, Some(seed.title.clone()))),
                    );
                    if depth < MAX_DEPTH {
                        let calls: Vec<Call> = p
                            .commands
                            .iter()
                            .flat_map(|(ts, cmd, output)| {
                                transcript::parse_command(cmd)
                                    .into_iter()
                                    .map(move |kind| Call { ts_ms: *ts, kind, output: output.clone() })
                            })
                            .collect();
                        children = seeds_from(&calls);
                    }
                    Agent {
                        key: seed.key.clone(),
                        parent: parent.clone(),
                        title: seed.title,
                        provider: p.provider.or(seed.provider),
                        model: p.model.or(seed.model_hint),
                        opencode_session: sid,
                        paseo_agent: seed.paseo_agent,
                        status: p.status,
                        created_ms: p.created_ms,
                        updated_ms: p.updated_ms,
                        tokens: p.tokens,
                        events: p.events,
                    }
                }
                None => Agent {
                    key: seed.key.clone(),
                    parent: parent.clone(),
                    title: seed.title,
                    provider: seed.provider,
                    model: seed.model_hint,
                    opencode_session: sid,
                    paseo_agent: seed.paseo_agent,
                    status: Status::Unlinked,
                    created_ms: seed.ts_ms,
                    updated_ms: seed.ts_ms,
                    tokens: Tokens::default(),
                    events: seed
                        .prompts
                        .into_iter()
                        .map(|body| Event { at_ms: seed.ts_ms, who: Who::Claude, kind: Kind::Instruction, title: "Instruction".into(), body })
                        .collect(),
                },
            };
            let key = agent.key.clone();
            out.push(agent);
            if !children.is_empty() {
                expand(ctx, children, Some(key), depth + 1, out).await;
            }
        }
    })
}

/// These endpoints start or steer agents that can run tools, so they only accept same-origin
/// posts: the `Origin` host must match `Host`, which stops other websites driving a local server.
fn same_origin(headers: &HeaderMap) -> bool {
    match (headers.get("origin"), headers.get("host")) {
        (Some(origin), Some(host)) => origin
            .to_str()
            .ok()
            .and_then(|o| o.split_once("://").map(|(_, rest)| rest))
            .zip(host.to_str().ok())
            .is_some_and(|(o, h)| o == h),
        _ => false,
    }
}

/// Message for the Claude orchestrator: appended to the session's inbox file.
async fn message(headers: HeaderMap, UrlPath(id): UrlPath<String>, Json(req): Json<SendMessage>) -> StatusCode {
    let text = req.text.trim();
    if !same_origin(&headers) || text.is_empty() || text.len() > 20_000 {
        return StatusCode::FORBIDDEN;
    }
    if transcript::find(&id).is_none() {
        return StatusCode::NOT_FOUND;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    match inbox::append(&id, now, text) {
        Ok(()) => StatusCode::ACCEPTED,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// Follow-up to a worker: `opencode run -s <session> <text>`, detached so the UI returns at once.
async fn send(headers: HeaderMap, Json(req): Json<SendRequest>) -> StatusCode {
    let text = req.text.trim();
    if !same_origin(&headers) || text.is_empty() || text.len() > 20_000 {
        return StatusCode::FORBIDDEN;
    }
    if !req.opencode_session.starts_with("ses_") || !req.opencode_session.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return StatusCode::BAD_REQUEST;
    }
    match tokio::process::Command::new("opencode")
        .args(["run", "-s", &req.opencode_session, "--", text])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_) => StatusCode::ACCEPTED,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

async fn commands_for(UrlPath(id): UrlPath<String>) -> Result<Json<Vec<thekdar_model::CommandInfo>>, StatusCode> {
    let path = transcript::find(&id).ok_or(StatusCode::NOT_FOUND)?;
    let cwd = tokio::task::spawn_blocking(move || transcript::load(&path).ok().and_then(|t| t.cwd))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(commands::list(cwd.as_deref())))
}
