//! Center pane: the orchestrator's thread, or the focused agent's thread.

use gloo_timers::callback::Timeout;
use leptos::html;
use leptos::prelude::*;
use thekdar_model::{Event, Kind, Orchestrator, Status, Tokens, Who};

use crate::{api, md, time};
use leptos::task::spawn_local;
use thekdar_model::SendRequest;

#[derive(Clone, PartialEq)]
struct Model {
    title: String,
    subtitle: String,
    status: Option<Status>,
    tokens: Option<Tokens>,
    model: Option<String>,
    events: Vec<Event>,
    agent: Option<String>,
    /// (OpenCode session, original instruction) for a failed agent.
    retry: Option<(String, String)>,
}

fn model_for(o: &Orchestrator, focus: Option<&str>) -> Model {
    if let Some(a) = focus.and_then(|k| o.agents.iter().find(|a| a.key == k)) {
        let ids = [a.opencode_session.as_deref(), a.paseo_agent.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        return Model {
            title: a.title.clone(),
            subtitle: ids,
            status: Some(a.status),
            tokens: Some(a.tokens),
            model: a.model.clone(),
            events: a.events.clone(),
            agent: Some(a.title.clone()),
            retry: (a.status == Status::Failed)
                .then(|| {
                    let text = a.events.iter().find(|e| e.kind == Kind::Instruction)?.body.clone();
                    Some((a.opencode_session.clone()?, text))
                })
                .flatten(),
        };
    }
    Model {
        title: o.title.clone(),
        subtitle: o.cwd.clone().unwrap_or_default(),
        status: None,
        tokens: None,
        model: None,
        events: o.events.clone(),
        agent: None,
        retry: None,
    }
}

pub fn status_badge(s: Status) -> impl IntoView {
    let (class, label) = match s {
        Status::Running => ("running", "Running"),
        Status::Done => ("done", "Done"),
        Status::Failed => ("failed", "Failed"),
        Status::Unlinked => ("unlinked", "No session found"),
    };
    view! { <span class=format!("badge {class}")>{label}</span> }
}

#[component]
pub fn Thread(orch: RwSignal<Option<Orchestrator>>, focus: RwSignal<Option<String>>) -> impl IntoView {
    let model = Memo::new(move |_| orch.get().map(|o| model_for(&o, focus.get().as_deref())));
    let items = Memo::new(move |_| {
        model
            .get()
            .map(|m| group(m.events).into_iter().enumerate().collect::<Vec<(usize, Item)>>())
            .unwrap_or_default()
    });
    // Which thread the rows belong to, so rows of another agent are never reused by index.
    let scope = Memo::new(move |_| {
        format!(
            "{}/{}",
            orch.with(|o| o.as_ref().map(|o| o.id.clone()).unwrap_or_default()),
            focus.get().unwrap_or_default()
        )
    });
    let scroller = NodeRef::<html::Div>::new();

    // Whether the reader is at the end, judged on each scroll. Checking after new content has rendered
    // would miss it: one tall message pushes the end further than any threshold.
    let pinned = RwSignal::new(true);

    // Jump to the end when switching threads; follow new messages while pinned to the end.
    Effect::new(move |prev: Option<(Option<String>, usize)>| -> (Option<String>, usize) {
        let key = focus.get();
        let len = model.get().map(|m| m.events.len()).unwrap_or(0);
        let switched = prev.as_ref().map(|(k, _)| k != &key).unwrap_or(true);
        Timeout::new(0, move || {
            if let Some(el) = scroller.get_untracked() {
                if switched || pinned.get_untracked() {
                    el.set_scroll_top(el.scroll_height());
                    pinned.set(true);
                }
            }
        })
        .forget();
        (key, len)
    });

    let copied = RwSignal::new(false);
    let retry_note = RwSignal::new(None::<String>);
    let copy_id = move |_| {
        if let Some(o) = orch.get_untracked() {
            if let Some(w) = web_sys::window() {
                let _ = w.navigator().clipboard().write_text(&o.id);
                copied.set(true);
                Timeout::new(1_500, move || copied.set(false)).forget();
            }
        }
    };

    view! {
        <div class="session-bar">
            {move || orch.get().map(|o| {
                let active = time::is_recent(o.modified_ms, time::ACTIVE_MS);
                let short: String = o.id.chars().take(8).collect();
                view! {
                    <span class="bar-label">"Session"</span>
                    <button class="sid" title="Copy the full session id" on:click=copy_id>
                        <span class="mono">{short}</span>
                        <span class="sid-copy">{move || if copied.get() { "Copied" } else { "Copy ID" }}</span>
                    </button>
                    <span class="bar-spacer"></span>
                    <span class=if active { "state active" } else { "state idle" }>
                        <span class="state-dot"></span>
                        {if active { "Active".to_string() } else { format!("Idle · {}", time::ago(o.modified_ms)) }}
                    </span>
                }
            })}
        </div>
        <header class="thread-head">
            {move || model.get().map(|m| view! {
                <div class="head-main">
                    <div class="head-title">
                        <Show when={let f = m.agent.is_some(); move || f}>
                            <button class="back" on:click=move |_| focus.set(None)>"← Main thread"</button>
                        </Show>
                        <h1 class="ellipsis">{m.title.clone()}</h1>
                        {m.status.map(status_badge)}
                        {m.retry.clone().map(|(session, text)| view! {
                            <button class="retry" on:click=move |_| {
                                let (session, text) = (session.clone(), text.clone());
                                spawn_local(async move {
                                    let code = api::post_json("/api/agents/send", &SendRequest { opencode_session: session, text }).await;
                                    retry_note.set(Some(if code == 202 { "Retry sent".to_string() } else { format!("Retry failed (HTTP {code})") }));
                                });
                            }>"Retry"</button>
                            <span class="muted">{move || retry_note.get()}</span>
                        })}
                    </div>
                    <Show when={let on = m.agent.is_some(); move || on}>
                        <div class="head-sub">
                            {m.model.clone().map(|x| view! { <span class="chip">{x}</span> })}
                            {m.tokens.map(|t| view! { <span class="stat">{time::compact(t.output)}" tokens out"</span> })}
                        </div>
                    </Show>
                </div>
            })}
        </header>
        <div class="thread" node_ref=scroller on:scroll=move |_| {
            if let Some(el) = scroller.get_untracked() {
                pinned.set(el.scroll_height() - el.scroll_top() - el.client_height() < 80);
            }
        }>
            // The <For> lives outside any reactive closure, so an update only builds rows whose key is new.
            <For
                each=move || items.get()
                key=move |(i, it)| (scope.get_untracked(), *i, it.weight())
                children=move |(_, it)| {
                    let agent = model.get_untracked().and_then(|m| m.agent);
                    match it {
                        Item::Msg(e) => event_view(e, agent),
                        Item::Steps(es) => steps_view(es, agent),
                    }
                }
            />
            <Show when=move || items.with(|i| i.is_empty())>
                <div class="muted pad">"Nothing here yet."</div>
            </Show>
        </div>
    }
}

/// First meaningful line of a tool call, for the collapsed row.
fn preview(body: &str) -> String {
    let line = body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    line.chars().take(110).collect()
}

#[derive(Clone, PartialEq)]
enum Item {
    Msg(Event),
    /// A run of tool calls and thinking, folded into one row.
    Steps(Vec<Event>),
}

impl Item {
    fn weight(&self) -> usize {
        match self {
            Item::Msg(e) => e.body.len(),
            Item::Steps(es) => es.iter().map(|e| e.body.len()).sum::<usize>() + es.len(),
        }
    }
}

fn is_step(e: &Event) -> bool {
    matches!(e.kind, Kind::ToolCall | Kind::Reasoning)
}

fn group(events: Vec<Event>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for e in events {
        match (is_step(&e), out.last_mut()) {
            (true, Some(Item::Steps(run))) => run.push(e),
            (true, _) => out.push(Item::Steps(vec![e])),
            (false, _) => out.push(Item::Msg(e)),
        }
    }
    out
}

fn steps_view(events: Vec<Event>, agent: Option<String>) -> AnyView {
    let n = events.len();
    let mut names: Vec<String> = Vec::new();
    for e in &events {
        let label = if e.kind == Kind::Reasoning {
            "thinking".to_string()
        } else {
            e.title.clone()
        };
        if !names.contains(&label) {
            names.push(label);
        }
    }
    let summary = names.into_iter().take(5).collect::<Vec<_>>().join(", ");
    let body: Vec<AnyView> = events.into_iter().map(|e| event_view(e, agent.clone())).collect();
    view! {
        <details class="steps">
            <summary>
                <span class="steps-count">{n}{if n == 1 { " step" } else { " steps" }}</span>
                <span class="steps-preview ellipsis">{summary}</span>
            </summary>
            <div class="steps-body">{body}</div>
        </details>
    }
    .into_any()
}

fn event_view(e: Event, agent: Option<String>) -> AnyView {
    let clock = time::clock(e.at_ms);
    match (e.who, e.kind) {
        (_, Kind::Error) => view! {
            <div class="msg error">
                <div class="avatar">"!"</div>
                <div class="bubble">
                    <div class="msg-head"><span class="msg-name">"Error"</span><span class="clock">{clock}</span></div>
                    <div class="md">{e.body.clone()}</div>
                </div>
            </div>
        }
        .into_any(),
        (_, Kind::ToolCall) => view! {
            <details class="tool">
                <summary>
                    <span class="tool-name">{e.title.clone()}</span>
                    <span class="tool-preview ellipsis">{preview(&e.body)}</span>
                    <span class="clock">{clock}</span>
                </summary>
                <pre class="hl" inner_html=crate::highlight::highlight(&e.body, crate::highlight::tool_lang(&e.title, &e.body))></pre>
            </details>
        }
        .into_any(),
        (_, Kind::Reasoning) => view! {
            <details class="reasoning">
                <summary>"Thinking"<span class="clock">{clock}</span></summary>
                <div class="reasoning-body">{e.body.clone()}</div>
            </details>
        }
        .into_any(),
        (who, _) => {
            let mark = (who == Who::Claude && agent.is_none()).then(|| view! { <span class="claude-mark" inner_html=CLAUDE_MARK></span> });
            let (class, avatar, name) = match who {
                Who::User => ("user", "Y", "You".to_string()),
                Who::Claude => match &agent {
                    Some(a) => ("claude", "C", format!("Claude → {a}")),
                    None => ("claude", "C", "Claude".to_string()),
                },
                Who::Agent => ("agent", "D", agent.clone().unwrap_or_else(|| "Agent".into())),
            };
            let html = md::render(&e.body);
            let class = if who == Who::Claude && agent.is_some() {
                format!("{class} to-agent")
            } else {
                class.to_string()
            };
            view! {
                <div class=format!("msg {class}")>
                    <div class="avatar">{avatar}</div>
                    <div class="bubble">
                        <div class="msg-head">{mark}<span class="msg-name">{name}</span><span class="clock">{clock}</span></div>
                        <div class="md" inner_html=html></div>
                    </div>
                </div>
            }
            .into_any()
        }
    }
}

/// A twelve-ray starburst in the accent colour: an approximation of Claude's look, drawn here
/// rather than the official asset. Swap this one constant to use a different mark.
pub const CLAUDE_MARK: &str = r#"<svg viewBox="0 0 24 24" width="100%" height="100%" aria-hidden="true"><g fill="none" stroke="currentColor" stroke-linecap="round" stroke-width="2.3"><path d="M12 2.5v6" transform="rotate(0 12 12)"/><path d="M12 4.5v4" transform="rotate(30 12 12)"/><path d="M12 2.5v6" transform="rotate(60 12 12)"/><path d="M12 4.5v4" transform="rotate(90 12 12)"/><path d="M12 2.5v6" transform="rotate(120 12 12)"/><path d="M12 4.5v4" transform="rotate(150 12 12)"/><path d="M12 2.5v6" transform="rotate(180 12 12)"/><path d="M12 4.5v4" transform="rotate(210 12 12)"/><path d="M12 2.5v6" transform="rotate(240 12 12)"/><path d="M12 4.5v4" transform="rotate(270 12 12)"/><path d="M12 2.5v6" transform="rotate(300 12 12)"/><path d="M12 4.5v4" transform="rotate(330 12 12)"/></g></svg>"#;
