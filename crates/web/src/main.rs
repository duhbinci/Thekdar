//! Thekdar web UI: sessions on the left, the selected thread in the middle, the agent graph on the right.

mod api;
mod composer;
mod graph;
mod md;
mod thread;
mod time;

use gloo_timers::callback::Interval;
use leptos::prelude::*;
use leptos::task::spawn_local;
use thekdar_model::{Orchestrator, SessionSummary};

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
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
    let tick = RwSignal::new(0u32);
    Interval::new(3_000, move || tick.update(|t| *t = t.wrapping_add(1))).forget();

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

    let pick = move |id: String| {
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

    view! {
        <div class="app">
            <aside class="left">
                <div class="brand"><span class="logo">"T"</span><span>"Thekdar"</span></div>
                <input class="search" placeholder="Filter sessions…"
                    on:input=move |ev| filter.set(event_target_value(&ev)) />
                <div class="section-label">"Claude sessions"</div>
                <div class="session-list">
                    <For
                        each=move || {
                            let q = filter.get().to_lowercase();
                            sessions.get().into_iter()
                                .filter(|s| q.is_empty() || s.title.to_lowercase().contains(&q) || s.project.to_lowercase().contains(&q))
                                .collect::<Vec<_>>()
                        }
                        key=|s| (s.id.clone(), s.modified_ms, s.agent_calls)
                        children=move |s| {
                            let id = s.id.clone();
                            let id2 = s.id.clone();
                            let live = time::is_recent(s.modified_ms, 5 * 60_000);
                            view! {
                                <button class="session" class:active=move || selected.get().as_deref() == Some(id.as_str())
                                    on:click=move |_| pick(id2.clone())>
                                    <div class="session-title">
                                        <span class="live" class:on=live></span>
                                        <span class="ellipsis">{s.title.clone()}</span>
                                    </div>
                                    <div class="session-meta">
                                        <span class="chip">{s.project.clone()}</span>
                                        <span>{time::ago(s.modified_ms)}</span>
                                        <Show when=move || { s.agent_calls > 0 }>
                                            <span class="count">{s.agent_calls}" calls"</span>
                                        </Show>
                                    </div>
                                </button>
                            }
                        }
                    />
                </div>
            </aside>

            <main class="center">
                <Show when=move || orch.get().is_some()
                    fallback=move || view! {
                        <div class="empty">
                            <div class="empty-title">{move || if selected.get().is_some() { "Loading session…" } else { "Select a session" }}</div>
                            <div class="empty-sub">"Pick a Claude session on the left to see its thread and the agents it started."</div>
                        </div>
                    }>
                    <thread::Thread orch=orch focus=focus />
                    <composer::Composer orch=orch focus=focus />
                </Show>
            </main>

            <aside class="right">
                <Show when=move || orch.get().is_some()
                    fallback=|| view! { <div class="section-label">"Agents"</div><div class="muted pad">"No session selected."</div> }>
                    <graph::Graph orch=orch focus=focus />
                </Show>
            </aside>
        </div>
    }
}
