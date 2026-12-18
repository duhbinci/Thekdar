//! Thekdar server: JSON API over Claude transcripts + OpenCode sessions, plus the static web UI.

mod artifacts;
mod commands;
mod inbox;
mod mailbox;
mod mcp;
mod opencode;
mod phone;
mod platform;
mod runtime;
mod transcript;
mod usage;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path as UrlPath, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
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
    usage: HashMap<u32, (Instant, thekdar_model::Usage)>,
    /// When Thekdar last stopped each session, so reopening it is not mistaken for "open in another terminal".
    closed: HashMap<String, Instant>,
    /// Model and effort picked in Thekdar, shown until a later reply records the real ones.
    picked: HashMap<String, Picked>,
}

#[derive(Default)]
struct Picked {
    at_ms: i64,
    model: Option<String>,
    effort: Option<String>,
}

impl Cache {
    fn pick(&mut self, id: &str, model: Option<String>, effort: Option<String>) {
        let p = self.picked.entry(id.to_string()).or_default();
        p.at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        p.model = model.filter(|m| !m.is_empty()).or(p.model.take());
        p.effort = effort.filter(|e| !e.is_empty()).or(p.effort.take());
    }
}

type Shared = Arc<Mutex<Cache>>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // `thekdar mcp` is the mailbox as an MCP server on stdio; it never starts the web server.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        return Ok(tokio::task::spawn_blocking(mcp::run).await?);
    }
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
        .route("/api/sessions/{id}/open", post(open_session))
        .route("/api/sessions/{id}/stop", post(stop_session))
        .route("/api/sessions/{id}/keys", post(press_keys))
        .route("/api/sessions/{id}/model", post(switch_model))
        .route("/api/sessions/{id}/screen", get(screen))
        .route("/api/chats", post(new_chat))
        .route("/api/dirs", get(dirs))
        .route("/api/models", get(models))
        .route("/api/usage", get(usage_report))
        .route("/api/phone/devices", get(phone_devices))
        .route("/api/phone/apks", get(phone_apks))
        .route("/api/phone/{serial}/screen.png", get(phone_screen))
        .route("/api/phone/{serial}/tap", post(phone_tap))
        .route("/api/phone/{serial}/swipe", post(phone_swipe))
        .route("/api/phone/{serial}/key", post(phone_key))
        .route("/api/phone/{serial}/text", post(phone_text))
        .route("/api/phone/{serial}/install", post(phone_install))
        .route("/api/phone/{serial}/uninstall", post(phone_uninstall))
        .route("/api/phone/{serial}/launch", post(phone_launch))
        .route("/api/phone/{serial}/stop", post(phone_stop))
        .route("/api/phone/{serial}/clear-data", post(phone_clear_data))
        .route("/api/phone/{serial}/grant", post(phone_grant))
        .route("/api/phone/{serial}/revoke", post(phone_revoke))
        .route("/api/phone/{serial}/logcat", get(phone_logcat))
        .route("/api/phone/{serial}/logcat/clear", post(phone_logcat_clear))
        .fallback_service(ServeDir::new(&dist).fallback(ServeFile::new(index)))
        .with_state(Shared::default());

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!("Thekdar listening on http://{addr}  (serving {})", dist.display());
    axum::serve(listener, app).await?;
    Ok(())
}

async fn sessions() -> Json<Vec<SessionSummary>> {
    let mut list = tokio::task::spawn_blocking(|| transcript::recent(40)).await.unwrap_or_default();
    let running = runtime::running_ids().await;
    for s in &mut list {
        s.running = running.contains(&s.id);
    }
    // A chat started from Thekdar has no transcript until its first message; list it anyway.
    let pending: Vec<String> = running.iter().filter(|id| !list.iter().any(|s| &s.id == *id)).cloned().collect();
    for id in &pending {
        let cwd = runtime::pane_path(id).await;
        let project = cwd.rsplit('/').next().unwrap_or("").to_string();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        list.insert(
            0,
            SessionSummary {
                id: id.to_string(),
                project,
                title: "New chat".into(),
                modified_ms: now,
                agent_calls: 0,
                running: true,
            },
        );
    }
    Json(list)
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
    let tmux = runtime::alive(&id).await.then(|| runtime::name(&id));
    let mut out = match built(&cache, &id).await {
        Ok(o) => (*o).clone(),
        // A chat started from Thekdar has no transcript until its first message is sent.
        Err(StatusCode::NOT_FOUND) if tmux.is_some() => Orchestrator {
            id: id.clone(),
            cwd: Some(runtime::pane_path(&id).await),
            title: "New chat".into(),
            started_ms: None,
            modified_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0),
            events: Vec::new(),
            artifacts: Vec::new(),
            tmux: None,
            model: None,
            effort: None,
            replied_ms: None,
            agents: Vec::new(),
        },
        Err(e) => return Err(e),
    };
    out.tmux = tmux;
    {
        let mut guard = cache.lock().await;
        if guard.picked.get(&id).is_some_and(|p| out.replied_ms.is_some_and(|r| r > p.at_ms)) {
            guard.picked.remove(&id);
        }
        if let Some(p) = guard.picked.get(&id) {
            out.model = p.model.clone().or(out.model);
            out.effort = p.effort.clone().or(out.effort);
        }
    }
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
    o.artifacts
        .iter()
        .find(|a| a.path == q.path)
        .cloned()
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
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
                    s.paseo_agent
                        .as_deref()
                        .is_some_and(|id| id.starts_with(agent.as_str()) || agent.starts_with(id))
                }) {
                    s.prompts.push(message.clone());
                }
            }
            CallKind::OpencodeRun {
                title,
                model,
                session,
                prompt,
            } => {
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
        events.insert(
            pos,
            Event {
                at_ms: Some(at),
                who: Who::User,
                kind: Kind::Instruction,
                title: "You (Thekdar)".into(),
                body: text,
            },
        );
    }
    for msg in mailbox::read_session(&t.id) {
        let at = msg.at_ms;
        let who = if msg.from.eq_ignore_ascii_case("claude") {
            Who::Claude
        } else {
            Who::Agent
        };
        let to = msg.to.as_deref().map(|t| format!(" → `{t}`")).unwrap_or_default();
        let task = msg
            .channel
            .split_once('.')
            .map(|(_, task)| format!(" · {task}"))
            .unwrap_or_default();
        let body = format!("**{}**{task} · `{}`{to}\n\n{}", msg.kind, msg.from, msg.text);
        let pos = events.iter().position(|e| e.at_ms.is_some_and(|x| x > at)).unwrap_or(events.len());
        events.insert(
            pos,
            Event {
                at_ms: Some(at),
                who,
                kind: Kind::Reply,
                title: format!("Mailbox · {}", msg.kind),
                body,
            },
        );
    }
    let ctx = Ctx {
        cache,
        sessions,
        claimed: Mutex::new(HashSet::new()),
        artifacts: Mutex::new(Vec::new()),
    };
    let mut agents = Vec::new();
    expand(&ctx, seeds, None, 0, &mut agents).await;
    let mut all = t.artifacts;
    all.extend(ctx.artifacts.lock().await.drain(..));
    let artifacts = artifacts::dedupe(all);
    Orchestrator {
        id: t.id,
        cwd: t.cwd,
        title: t.title,
        started_ms: t.started_ms,
        modified_ms: t.modified_ms,
        events,
        artifacts,
        tmux: None,
        model: t.model,
        effort: t.effort,
        replied_ms: t.replied_ms,
        agents,
    }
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
                        p.files
                            .iter()
                            .map(|(path, body, at)| artifacts::make(path, body, *at, Some(seed.title.clone()))),
                    );
                    if depth < MAX_DEPTH {
                        let calls: Vec<Call> = p
                            .commands
                            .iter()
                            .flat_map(|(ts, cmd, output)| {
                                transcript::parse_command(cmd).into_iter().map(move |kind| Call {
                                    ts_ms: *ts,
                                    kind,
                                    output: output.clone(),
                                })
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
                        .map(|body| Event {
                            at_ms: seed.ts_ms,
                            who: Who::Claude,
                            kind: Kind::Instruction,
                            title: "Instruction".into(),
                            body,
                        })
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
async fn message(
    State(cache): State<Shared>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<SendMessage>,
) -> StatusCode {
    let text = req.text.trim();
    if !same_origin(&headers) || text.is_empty() || text.len() > 20_000 {
        return StatusCode::FORBIDDEN;
    }
    if runtime::alive(&id).await {
        if req.interrupt {
            let _ = runtime::send_keys(&id, &["Escape".to_string()]).await;
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        }
        return match runtime::send_text(&id, text).await {
            Ok(()) => {
                // Drop the cached thread so the next poll shows the message at once.
                cache.lock().await.built.remove(&id);
                StatusCode::ACCEPTED
            }
            Err(_) => StatusCode::BAD_GATEWAY,
        };
    }
    if transcript::find(&id).is_none() {
        return StatusCode::NOT_FOUND;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    match inbox::append(&id, now, text) {
        Ok(()) => StatusCode::ACCEPTED,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// Follow-up to a worker: `opencode run -s <session> <text>`, detached so the UI returns at once.
async fn send(State(cache): State<Shared>, headers: HeaderMap, Json(req): Json<SendRequest>) -> StatusCode {
    let text = req.text.trim();
    if !same_origin(&headers) || text.is_empty() || text.len() > 20_000 {
        return StatusCode::FORBIDDEN;
    }
    if !req.opencode_session.starts_with("ses_") || !req.opencode_session.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return StatusCode::BAD_REQUEST;
    }
    let model = req.model.as_deref().filter(|m| !m.is_empty());
    if model.is_some_and(|m| !runtime::valid_model(m)) {
        return StatusCode::BAD_REQUEST;
    }
    let mut cmd = platform::command("opencode").tokio();
    cmd.args(["run", "-s", &req.opencode_session]);
    if let Some(m) = model {
        cmd.args(["-m", m]);
    }
    match cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            use tokio::io::AsyncWriteExt;
            let text = text.to_string();
            tokio::spawn(async move {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes()).await;
                }
            });
            cache.lock().await.built.clear();
            StatusCode::ACCEPTED
        }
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

type Reply<T> = Result<Json<T>, (StatusCode, String)>;

fn guard(headers: &HeaderMap) -> Result<(), (StatusCode, String)> {
    if same_origin(headers) {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, "Cross-origin request refused".into()))
    }
}

fn bad(code: StatusCode, msg: impl Into<String>) -> (StatusCode, String) {
    (code, msg.into())
}

/// Open an existing Claude session in tmux (`claude --resume`), so it keeps running after you disconnect.
async fn open_session(
    State(cache): State<Shared>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<thekdar_model::OpenRequest>,
) -> Reply<serde_json::Value> {
    guard(&headers)?;
    if !runtime::valid_id(&id) {
        return Err(bad(StatusCode::BAD_REQUEST, "Bad session id"));
    }
    if runtime::alive(&id).await {
        return Ok(Json(serde_json::json!({ "tmux": runtime::name(&id), "started": false })));
    }
    let path = transcript::find(&id).ok_or_else(|| bad(StatusCode::NOT_FOUND, "Unknown session"))?;
    // Two Claude processes on one session would interleave their writes, so refuse when another
    // terminal looks like it is using it (the transcript changed a moment ago).
    let idle = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|e| e.as_secs())
        .unwrap_or(u64::MAX);
    let we_closed_it = cache
        .lock()
        .await
        .closed
        .get(&id)
        .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(300));
    if idle < 45 && !req.force && !we_closed_it {
        return Err(bad(
            StatusCode::CONFLICT,
            format!("This session was active {idle}s ago, so it is probably open in another terminal. Opening it here as well can interleave the two."),
        ));
    }
    let load_path = path.clone();
    let cwd = tokio::task::spawn_blocking(move || transcript::load(&load_path).ok().and_then(|t| t.cwd))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| bad(StatusCode::INTERNAL_SERVER_ERROR, "Could not tell which folder this session ran in"))?;
    let dir = runtime::resolve_dir(&cwd).map_err(|e| bad(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    runtime::resume(&id, &dir).await.map_err(|e| bad(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(serde_json::json!({ "tmux": runtime::name(&id), "started": true })))
}

async fn new_chat(
    State(cache): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<thekdar_model::NewChat>,
) -> Reply<thekdar_model::NewChatReply> {
    guard(&headers)?;
    if req.prompt.as_ref().is_some_and(|p| p.len() > 20_000) {
        return Err(bad(StatusCode::PAYLOAD_TOO_LARGE, "Prompt is too long"));
    }
    let id = runtime::create(
        &req.cwd,
        req.model.as_deref(),
        req.permission_mode.as_deref(),
        req.effort.as_deref(),
        req.prompt.as_deref(),
    )
    .await
    .map_err(|e| bad(StatusCode::BAD_REQUEST, e))?;
    cache.lock().await.pick(&id, req.model, req.effort);
    Ok(Json(thekdar_model::NewChatReply { id }))
}

async fn stop_session(
    State(cache): State<Shared>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    guard(&headers)?;
    if runtime::stop(&id).await {
        cache.lock().await.closed.insert(id, Instant::now());
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(bad(StatusCode::NOT_FOUND, "That session is not running in tmux"))
    }
}

async fn switch_model(
    State(cache): State<Shared>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<thekdar_model::SwitchModel>,
) -> Result<StatusCode, (StatusCode, String)> {
    guard(&headers)?;
    runtime::switch(&id, req.model.as_deref(), req.effort.as_deref())
        .await
        .map_err(|e| bad(StatusCode::BAD_REQUEST, e))?;
    cache.lock().await.pick(&id, req.model, req.effort);
    Ok(StatusCode::NO_CONTENT)
}

async fn press_keys(
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<thekdar_model::Keys>,
) -> Result<StatusCode, (StatusCode, String)> {
    guard(&headers)?;
    runtime::send_keys(&id, &req.keys)
        .await
        .map_err(|e| bad(StatusCode::BAD_REQUEST, e))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn screen(UrlPath(id): UrlPath<String>) -> Reply<thekdar_model::Screen> {
    let text = runtime::screen(&id)
        .await
        .ok_or_else(|| bad(StatusCode::NOT_FOUND, "That session is not running in tmux"))?;
    Ok(Json(thekdar_model::Screen { text }))
}

#[derive(serde::Deserialize)]
struct DirQuery {
    path: Option<String>,
}

async fn dirs(axum::extract::Query(q): axum::extract::Query<DirQuery>) -> Reply<thekdar_model::DirListing> {
    let raw = q.path.unwrap_or_else(|| "~".into());
    runtime::list_dir(&raw).map(Json).map_err(|e| bad(StatusCode::BAD_REQUEST, e))
}

async fn models() -> Json<thekdar_model::ModelList> {
    Json(runtime::models().await)
}

#[derive(serde::Deserialize)]
struct UsageQuery {
    days: Option<u32>,
}

/// Scanning every transcript is slow, so a result is reused for a minute.
async fn usage_report(
    State(cache): State<Shared>,
    axum::extract::Query(q): axum::extract::Query<UsageQuery>,
) -> Json<thekdar_model::Usage> {
    let days = q.days.unwrap_or(7).clamp(1, 90);
    if let Some((at, u)) = cache.lock().await.usage.get(&days) {
        if at.elapsed() < std::time::Duration::from_secs(60) {
            return Json(u.clone());
        }
    }
    let u = usage::collect(days).await;
    cache.lock().await.usage.insert(days, (Instant::now(), u.clone()));
    Json(u)
}

// ---- phone (adb) ----

async fn phone_devices() -> Reply<Vec<thekdar_model::Device>> {
    phone::devices().await.map(Json).map_err(|e| bad(StatusCode::BAD_GATEWAY, e))
}

async fn phone_apks() -> Json<Vec<thekdar_model::ApkInfo>> {
    Json(tokio::task::spawn_blocking(phone::list_apks).await.unwrap_or_default())
}

async fn phone_screen(UrlPath(serial): UrlPath<String>) -> Result<impl axum::response::IntoResponse, (StatusCode, String)> {
    if !phone::valid_serial(&serial) {
        return Err(bad(StatusCode::BAD_REQUEST, "Bad device serial"));
    }
    let png = phone::screenshot(&serial).await.map_err(|e| bad(StatusCode::BAD_GATEWAY, e))?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "image/png"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        png,
    ))
}

type PhoneReply = Reply<thekdar_model::PhoneOutput>;

async fn phone_tap(headers: HeaderMap, UrlPath(s): UrlPath<String>, Json(t): Json<thekdar_model::Tap>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::tap(&s, t.x, t.y).await))
}

async fn phone_swipe(headers: HeaderMap, UrlPath(s): UrlPath<String>, Json(w): Json<thekdar_model::Swipe>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::swipe(&s, w.x1, w.y1, w.x2, w.y2, w.ms).await))
}

async fn phone_key(headers: HeaderMap, UrlPath(s): UrlPath<String>, Json(k): Json<thekdar_model::PhoneKey>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::key(&s, &k.key).await))
}

async fn phone_text(headers: HeaderMap, UrlPath(s): UrlPath<String>, Json(t): Json<thekdar_model::PhoneText>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::text(&s, &t.text).await))
}

async fn phone_install(headers: HeaderMap, UrlPath(s): UrlPath<String>, Json(r): Json<thekdar_model::InstallApk>) -> PhoneReply {
    guard(&headers)?;
    let apk = phone::resolve_apk(&r.apk).map_err(|e| bad(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(phone::install(&s, &apk).await))
}

async fn phone_uninstall(headers: HeaderMap, UrlPath(s): UrlPath<String>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::uninstall(&s).await))
}

async fn phone_launch(headers: HeaderMap, UrlPath(s): UrlPath<String>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::launch(&s).await))
}

async fn phone_stop(headers: HeaderMap, UrlPath(s): UrlPath<String>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::force_stop(&s).await))
}

async fn phone_clear_data(headers: HeaderMap, UrlPath(s): UrlPath<String>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::clear_data(&s).await))
}

async fn phone_grant(headers: HeaderMap, UrlPath(s): UrlPath<String>, Json(g): Json<thekdar_model::GrantPermission>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::grant(&s, &g.permission, true).await))
}

async fn phone_revoke(headers: HeaderMap, UrlPath(s): UrlPath<String>, Json(g): Json<thekdar_model::GrantPermission>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::grant(&s, &g.permission, false).await))
}

#[derive(serde::Deserialize)]
struct LogQuery {
    all: Option<bool>,
}

async fn phone_logcat(UrlPath(s): UrlPath<String>, axum::extract::Query(q): axum::extract::Query<LogQuery>) -> PhoneReply {
    Ok(Json(phone::logcat(&s, q.all.unwrap_or(false)).await))
}

async fn phone_logcat_clear(headers: HeaderMap, UrlPath(s): UrlPath<String>) -> PhoneReply {
    guard(&headers)?;
    Ok(Json(phone::clear_logcat(&s).await))
}
