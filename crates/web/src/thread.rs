//! Center pane: the orchestrator's thread, or the focused agent's thread.

use gloo_timers::callback::Timeout;
use leptos::html;
use leptos::prelude::*;
use thekdar_model::{Event, Kind, Orchestrator, Status, Tokens, Who};

use crate::{md, time};

#[derive(Clone, PartialEq)]
struct Model {
    title: String,
    subtitle: String,
    status: Option<Status>,
    tokens: Option<Tokens>,
    model: Option<String>,
    events: Vec<Event>,
    agent: Option<String>,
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
        };
    }
    Model {
        title: o.title.clone(),
        subtitle: format!("Claude session {}", o.id),
        status: None,
        tokens: None,
        model: None,
        events: o.events.clone(),
        agent: None,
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
    let scroller = NodeRef::<html::Div>::new();

    // Jump to the end when switching threads; follow new messages only if already near the end.
    Effect::new(move |prev: Option<(Option<String>, usize)>| -> (Option<String>, usize) {
        let key = focus.get();
        let len = model.get().map(|m| m.events.len()).unwrap_or(0);
        let switched = prev.as_ref().map(|(k, _)| k != &key).unwrap_or(true);
        Timeout::new(0, move || {
            if let Some(el) = scroller.get_untracked() {
                let near_end = el.scroll_height() - el.scroll_top() - el.client_height() < 120;
                if switched || near_end {
                    el.set_scroll_top(el.scroll_height());
                }
            }
        })
        .forget();
        (key, len)
    });

    view! {
        <header class="thread-head">
            {move || model.get().map(|m| view! {
                <div class="head-main">
                    <div class="head-title">
                        <Show when={let f = m.agent.is_some(); move || f}>
                            <button class="back" on:click=move |_| focus.set(None)>"← Main thread"</button>
                        </Show>
                        <h1 class="ellipsis">{m.title.clone()}</h1>
                        {m.status.map(status_badge)}
                    </div>
                    <div class="head-sub">
                        <span class="mono ellipsis">{m.subtitle.clone()}</span>
                        {m.model.clone().map(|x| view! { <span class="chip">{x}</span> })}
                        {m.tokens.map(|t| view! {
                            <span class="stat">{time::compact(t.input)}" in"</span>
                            <span class="stat">{time::compact(t.output)}" out"</span>
                            <span class="stat">{time::compact(t.reasoning)}" reasoning"</span>
                        })}
                    </div>
                </div>
            })}
        </header>
        <div class="thread" node_ref=scroller>
            {move || {
                let m = model.get();
                let agent = m.as_ref().and_then(|m| m.agent.clone());
                let events = m.map(|m| m.events).unwrap_or_default();
                let empty = events.is_empty();
                let items: Vec<(usize, Event)> = events.into_iter().enumerate().collect();
                view! {
                    <For
                        each=move || items.clone()
                        key=|(i, e)| (*i, e.body.len())
                        children=move |(_, e)| event_view(e, agent.clone())
                    />
                    <Show when=move || empty>
                        <div class="muted pad">"Nothing here yet."</div>
                    </Show>
                }
            }}
        </div>
    }
}

/// First meaningful line of a tool call, for the collapsed row.
fn preview(body: &str) -> String {
    let line = body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    line.chars().take(110).collect()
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
                <pre>{e.body.clone()}</pre>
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
            let (class, avatar, name) = match who {
                Who::User => ("user", "Y", "You".to_string()),
                Who::Claude => match &agent {
                    Some(a) => ("claude", "C", format!("Claude → {a}")),
                    None => ("claude", "C", "Claude".to_string()),
                },
                Who::Agent => ("agent", "D", agent.clone().unwrap_or_else(|| "Agent".into())),
            };
            let html = md::render(&e.body);
            view! {
                <div class=format!("msg {class}")>
                    <div class="avatar">{avatar}</div>
                    <div class="bubble">
                        <div class="msg-head"><span class="msg-name">{name}</span><span class="clock">{clock}</span></div>
                        <div class="md" inner_html=html></div>
                    </div>
                </div>
            }
            .into_any()
        }
    }
}
