//! Thekdar web UI: sessions on the left, the selected thread in the middle, the agent graph on the right.
//! Both sidebars collapse to an icon rail, like Teams.

mod api;
mod artifacts;
mod composer;
mod graph;
mod highlight;
mod md;
mod runtime;
mod settings;
mod thread;
mod time;

use gloo_timers::callback::Interval;
use leptos::prelude::*;
use leptos::task::spawn_local;
use thekdar_model::{Orchestrator, SessionSummary};
use wasm_bindgen::prelude::Closure;
use wasm_bindgen::JsCast;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

fn store_get(key: &str) -> Option<String> {
    web_sys::window()?.local_storage().ok()??.get_item(key).ok()?
}

fn store_set(key: &str, value: &str) {
    if let Some(Ok(Some(s))) = web_sys::window().map(|w| w.local_storage()) {
        let _ = s.set_item(key, value);
    }
}

fn panel_icon() -> impl IntoView {
    view! {
        <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2"
            stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="3" y="4" width="18" height="16" rx="2"></rect>
            <path d="M9 4v16"></path>
        </svg>
    }
}

#[derive(Clone, PartialEq)]
enum Row {
    Header(&'static str),
    Session(SessionSummary),
}

fn is_live(s: &SessionSummary) -> bool {
    // A session open in tmux stays live while it waits for input, attached or not.
    s.running || time::is_recent(s.modified_ms, time::ACTIVE_MS)
}

fn session_button(s: SessionSummary, selected: RwSignal<Option<String>>, pick: impl Fn(String) + Copy + 'static) -> impl IntoView {
    let id = s.id.clone();
    let id2 = s.id.clone();
    let live = is_live(&s);
    let calls = s.agent_calls;
    view! {
        <button class="session" class:active=move || selected.get().as_deref() == Some(id.as_str())
            on:click=move |_| pick(id2.clone())>
            <div class="session-title">
                <span class="live" class:on=live></span>
                <span class="ellipsis">{s.title.clone()}</span>
                <Show when=move || live><span class="live-tag">"Live"</span></Show>
            </div>
            <div class="session-meta">
                {s.running.then(|| view! { <span class="chip tmux">"tmux"</span> })}
                <span class="chip">{s.project.clone()}</span>
                <span>{time::ago(s.modified_ms)}</span>
                <Show when=move || { calls > 0 }><span class="count">{calls}" agents"</span></Show>
            </div>
        </button>
    }
}

#[component]
fn App() -> impl IntoView {
    let sessions = RwSignal::new(Vec::<SessionSummary>::new());
    // `#<session-id>` deep-links to a session and survives reloads.
    let from_hash = web_sys::window()
        .and_then(|w| w.location().hash().ok())
        .map(|h| h.trim_start_matches('#').to_string())
        .filter(|h| !h.is_empty());
    let selected = RwSignal::new(from_hash);
    let orch = RwSignal::new(None::<Orchestrator>);
    // None = the orchestrator's own thread; Some(key) = that agent's thread.
    let focus = RwSignal::new(None::<String>);
    let filter = RwSignal::new(String::new());
    let agents_only = RwSignal::new(store_get("thekdar.agents_only").as_deref() == Some("1"));
    let history_open = RwSignal::new(store_get("thekdar.history").as_deref() == Some("1"));
    let left_open = RwSignal::new(store_get("thekdar.left").as_deref() != Some("0"));
    let show_new = RwSignal::new(false);
    let show_settings = RwSignal::new(false);
    let right_tab = RwSignal::new(false); // false: Agents, true: Files
    let art_open = RwSignal::new(None::<String>);
    let right_open = RwSignal::new(store_get("thekdar.right").as_deref() != Some("0"));
    let tick = RwSignal::new(0u32);
    // Skip polling while the tab is hidden: nobody sees the result and the server does real work per poll.
    Interval::new(3_000, move || {
        let hidden = web_sys::window().and_then(|w| w.document()).is_some_and(|d| d.hidden());
        if !hidden {
            tick.update(|t| *t = t.wrapping_add(1));
        }
    })
    .forget();

    Effect::new(move |_| store_set("thekdar.history", if history_open.get() { "1" } else { "0" }));
    Effect::new(move |_| store_set("thekdar.left", if left_open.get() { "1" } else { "0" }));
    Effect::new(move |_| store_set("thekdar.right", if right_open.get() { "1" } else { "0" }));
    Effect::new(move |_| store_set("thekdar.agents_only", if agents_only.get() { "1" } else { "0" }));

    Effect::new(move |_| {
        tick.get();
        spawn_local(async move {
            if let Some(list) = api::get_json::<Vec<SessionSummary>>("/api/sessions").await {
                sessions.set(list);
            }
        });
    });

    Effect::new(move |_| {
        tick.get();
        let Some(id) = selected.get() else { return };
        spawn_local(async move {
            if let Some(o) = api::get_json::<Orchestrator>(&format!("/api/orchestrator/{id}")).await {
                // Ignore a reply for a session the user has already navigated away from.
                if selected.get_untracked().as_deref() == Some(o.id.as_str()) && orch.get_untracked().as_ref() != Some(&o) {
                    orch.set(Some(o));
                }
            }
        });
    });

    // Browser Back/Forward changes the hash; follow it so the screen matches the address.
    {
        let on_hash = Closure::<dyn FnMut()>::new(move || {
            let id = web_sys::window()
                .and_then(|w| w.location().hash().ok())
                .map(|h| h.trim_start_matches('#').to_string())
                .filter(|h| !h.is_empty());
            show_new.set(false);
            show_settings.set(false);
            if selected.get_untracked() != id {
                orch.set(None);
                focus.set(None);
                selected.set(id);
                tick.update(|t| *t = t.wrapping_add(1));
            }
        });
        if let Some(w) = web_sys::window() {
            let _ = w.add_event_listener_with_callback("hashchange", on_hash.as_ref().unchecked_ref());
        }
        on_hash.forget();
    }

    let pick = move |id: String| {
        show_settings.set(false);
        show_new.set(false);
        if selected.get_untracked().as_deref() != Some(id.as_str()) {
            orch.set(None);
            focus.set(None);
            if let Some(w) = web_sys::window() {
                let _ = w.location().set_hash(&id);
            }
            selected.set(Some(id));
            tick.update(|t| *t = t.wrapping_add(1));
        }
    };

    let matches_filter = move |s: &SessionSummary| {
        let q = filter.get().to_lowercase();
        q.is_empty() || s.title.to_lowercase().contains(&q) || s.project.to_lowercase().contains(&q)
    };

    let active_rows = move || {
        tick.get();
        sessions
            .get()
            .into_iter()
            .filter(|s| is_live(s) && matches_filter(s))
            .collect::<Vec<_>>()
    };

    let history_rows = move || {
        tick.get();
        let only = agents_only.get();
        let mut rows: Vec<Row> = Vec::new();
        let mut last = "";
        for s in sessions
            .get()
            .into_iter()
            .filter(|s| !is_live(s) && matches_filter(s) && (!only || s.agent_calls > 0))
        {
            let label = time::day_label(s.modified_ms);
            if label != last {
                rows.push(Row::Header(label));
                last = label;
            }
            rows.push(Row::Session(s));
        }
        rows
    };

    let rail_sessions = move || {
        tick.get();
        let all = sessions.get();
        let (live, old): (Vec<_>, Vec<_>) = all.into_iter().partition(is_live);
        live.into_iter().chain(old.into_iter().take(12)).collect::<Vec<_>>()
    };

    view! {
        <div class="app" class:left-collapsed=move || !left_open.get() class:right-collapsed=move || !right_open.get() class:viewing=move || right_tab.get() && art_open.get().is_some()>
            <aside class="left">
                <div class="side-top">
                    <div class="brand"><span class="logo">"T"</span><span class="brand-name">"Thekdar"</span></div>
                    <button class="icon-btn" title=move || if left_open.get() { "Collapse sidebar" } else { "Expand sidebar" }
                        on:click=move |_| left_open.update(|o| *o = !*o)>{panel_icon()}</button>
                </div>
                <button class="new-chat" title="Start a new Claude chat in tmux" on:click=move |_| {
                    show_settings.set(false);
                    show_new.set(true);
                }>
                    <span class="nc-plus">"+"</span><span class="nc-label">"New chat"</span>
                </button>
                <Show when=move || left_open.get()
                    fallback=move || view! {
                        <div class="rail">
                            <For each=rail_sessions key=|s| (s.id.clone(), s.modified_ms)
                                children=move |s| {
                                    let id = s.id.clone();
                                    let id2 = s.id.clone();
                                    let live = is_live(&s);
                                    let letter = s.title.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
                                    view! {
                                        <button class="rail-btn" class:active=move || selected.get().as_deref() == Some(id.as_str())
                                            class:old=!live title=s.title.clone() on:click=move |_| pick(id2.clone())>
                                            <span class="rail-letter">{letter}</span>
                                            <Show when=move || live><span class="rail-dot dot running"></span></Show>
                                        </button>
                                    }
                                } />
                        </div>
                    }>
                    <input class="search" placeholder="Filter sessions…" on:input=move |ev| filter.set(event_target_value(&ev)) />

                    <div class="section-label">"Active"<span class="section-aside">{move || active_rows().len()}</span></div>
                    <div class="session-list">
                        <For each=active_rows key=|s| (s.id.clone(), s.modified_ms, s.agent_calls)
                            children=move |s| session_button(s, selected, pick) />
                        <Show when=move || active_rows().is_empty()>
                            <div class="muted pad-sm">"No active sessions. A session is active while it is open in tmux or its transcript changes."</div>
                        </Show>
                    </div>

                    <button class="section-toggle" on:click=move |_| history_open.update(|o| *o = !*o)>
                        <span class="chev" class:open=move || history_open.get()>"▸"</span>
                        "History"
                        <span class="section-aside">{move || { tick.get(); sessions.get().iter().filter(|s| !is_live(s)).count() }}</span>
                    </button>
                    <Show when=move || history_open.get()>
                        <label class="toggle pad-sm">
                            <input type="checkbox" prop:checked=move || agents_only.get()
                                on:change=move |ev| agents_only.set(event_target_checked(&ev)) />
                            "Only sessions with agents"
                        </label>
                        <div class="session-list">
                            <For each=history_rows
                                key=|r| match r { Row::Header(h) => (h.to_string(), 0, 0), Row::Session(s) => (s.id.clone(), s.modified_ms, s.agent_calls) }
                                children=move |r| match r {
                                    Row::Header(h) => view! { <div class="day-label">{h}</div> }.into_any(),
                                    Row::Session(s) => session_button(s, selected, pick).into_any(),
                                } />
                        </div>
                    </Show>
                </Show>
                <button class="settings-link" class:on=move || show_settings.get() title="Settings and usage"
                    on:click=move |_| {
                        show_new.set(false);
                        show_settings.update(|s| *s = !*s);
                    }>
                    <span>"⚙"</span><span class="sl-label">"Settings & usage"</span>
                </button>
            </aside>

            <main class="center">
                <Show when=move || show_settings.get()>
                    <settings::Page show=show_settings />
                </Show>
                <Show when=move || !show_settings.get() && orch.get().is_some()
                    fallback=move || view! {
                        <Show when=move || !show_settings.get()>
                            <div class="empty">
                                <div class="empty-title">{move || if selected.get().is_some() { "Loading session…" } else { "Select a session" }}</div>
                                <div class="empty-sub">"Pick a Claude session on the left to see its thread and the agents it started."</div>
                            </div>
                        </Show>
                    }>
                    <runtime::Dock orch=orch tick=tick />
                    <thread::Thread orch=orch focus=focus />
                    <composer::Composer orch=orch focus=focus tick=tick />
                </Show>
                <runtime::NewChatDialog show=show_new on_created=Callback::new(move |id: String| pick(id)) />
            </main>

            <aside class="right">
                <div class="side-top right-top">
                    <button class="icon-btn flip" title=move || if right_open.get() { "Collapse agents" } else { "Expand agents" }
                        on:click=move |_| right_open.update(|o| *o = !*o)>{panel_icon()}</button>
                    <Show when=move || right_open.get()>
                        <div class="seg tabs2">
                            <button class:on=move || !right_tab.get() on:click=move |_| right_tab.set(false)>"Agents"</button>
                            <button class:on=move || right_tab.get() on:click=move |_| right_tab.set(true)>
                                "Files"
                                <span class="mini-count">{move || orch.get().map(|o| o.artifacts.len()).unwrap_or(0)}</span>
                            </button>
                        </div>
                    </Show>
                </div>
                {move || {
                    if orch.get().is_none() {
                        view! { <div class="muted pad">{move || if right_open.get() { "No session selected." } else { "" }}</div> }.into_any()
                    } else if !right_open.get() {
                        view! { <graph::Rail orch=orch focus=focus /> }.into_any()
                    } else if right_tab.get() {
                        if art_open.get().is_some() {
                            view! { <artifacts::Viewer orch=orch open=art_open /> }.into_any()
                        } else {
                            view! { <artifacts::List orch=orch open=art_open /> }.into_any()
                        }
                    } else {
                        view! { <graph::Graph orch=orch focus=focus /> }.into_any()
                    }
                }}
            </aside>
        </div>
    }
}
