//! Running Claude in tmux: the status strip above the composer, the terminal view, and the New chat dialog.

use leptos::prelude::*;
use leptos::task::spawn_local;
use thekdar_model::{DirListing, Keys, ModelList, NewChat, NewChatReply, OpenRequest, Orchestrator, Screen};

use crate::api;

fn confirm(msg: &str) -> bool {
    web_sys::window().and_then(|w| w.confirm_with_message(msg).ok()).unwrap_or(false)
}

fn copy(text: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.navigator().clipboard().write_text(text);
    }
}

const KEYS: &[(&str, &str, &str)] = &[
    ("Enter", "Enter", "Confirm the highlighted choice"),
    ("Esc", "Escape", "Cancel / interrupt"),
    ("↑", "Up", "Move up"),
    ("↓", "Down", "Move down"),
    ("1", "1", "Choose option 1"),
    ("2", "2", "Choose option 2"),
    ("3", "3", "Choose option 3"),
    ("y", "y", "Answer yes"),
    ("n", "n", "Answer no"),
    ("Ctrl-C", "C-c", "Interrupt Claude"),
];

/// The strip above the composer: is this session running in tmux, and a way to open it, see it, stop it.
#[component]
pub fn Dock(orch: RwSignal<Option<Orchestrator>>, tick: RwSignal<u32>) -> impl IntoView {
    let term = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let msg = RwSignal::new(None::<String>);
    let screen = RwSignal::new(String::new());
    let copied = RwSignal::new(false);
    let term_el = NodeRef::<leptos::html::Pre>::new();

    let id = move || orch.with(|o| o.as_ref().map(|o| o.id.clone()));
    let tmux = move || orch.with(|o| o.as_ref().and_then(|o| o.tmux.clone()));

    let refresh = move || {
        let Some(id) = id() else { return };
        spawn_local(async move {
            if let Some(s) = api::get_json::<Screen>(&format!("/api/sessions/{id}/screen")).await {
                // The last screenful is what matters; the pane keeps 120 lines of history.
                let lines: Vec<&str> = s.text.lines().collect();
                screen.set(lines[lines.len().saturating_sub(40)..].join("\n"));
            }
        });
    };
    Effect::new(move |_| {
        tick.get();
        if term.get() && tmux().is_some() {
            refresh();
        }
    });

    // Keep the newest lines in view: the prompt Claude is waiting on is at the bottom.
    Effect::new(move |_| {
        screen.track();
        if let Some(el) = term_el.get() {
            el.set_scroll_top(el.scroll_height());
        }
    });

    let open = move |_| {
        let Some(id) = id() else { return };
        busy.set(true);
        msg.set(None);
        spawn_local(async move {
            let url = format!("/api/sessions/{id}/open");
            let (mut code, mut body) = api::post_text(&url, &OpenRequest { force: false }).await;
            if code == 409 && confirm(&format!("{body}\n\nOpen it here anyway?")) {
                (code, body) = api::post_text(&url, &OpenRequest { force: true }).await;
            }
            busy.set(false);
            if code == 200 {
                term.set(true); // show it straight away: it may be waiting on a prompt
                tick.update(|t| *t = t.wrapping_add(1));
            } else if code != 409 {
                msg.set(Some(if body.is_empty() {
                    format!("Could not open it (HTTP {code})")
                } else {
                    body
                }));
            }
        });
    };

    let stop = move |_| {
        let Some(id) = id() else { return };
        if !confirm("Stop this Claude session? The tmux window closes. The conversation is kept and you can open it again.") {
            return;
        }
        spawn_local(async move {
            let _ = api::post_text(&format!("/api/sessions/{id}/stop"), &()).await;
            term.set(false);
            tick.update(|t| *t = t.wrapping_add(1));
        });
    };

    let press = move |key: &'static str| {
        let Some(id) = id() else { return };
        spawn_local(async move {
            let _ = api::post_text(
                &format!("/api/sessions/{id}/keys"),
                &Keys {
                    keys: vec![key.to_string()],
                },
            )
            .await;
            gloo_timers::future::TimeoutFuture::new(400).await;
            refresh();
        });
    };

    view! {
        <div class="dock">
            {move || match tmux() {
                Some(name) => {
                    let attach = format!("tmux attach -t {name}");
                    let attach2 = attach.clone();
                    view! {
                        <div class="dock-row">
                            <span class="dock-dot live"></span>
                            <span class="dock-text"><strong>"Running in tmux"</strong>" · survives closing SSH"</span>
                            <button class="dock-btn" title="Copy the command that attaches a terminal to it" on:click=move |_| {
                                copy(&attach2);
                                copied.set(true);
                                gloo_timers::callback::Timeout::new(1400, move || copied.set(false)).forget();
                            }>{move || if copied.get() { "Copied".to_string() } else { "Copy attach command".to_string() }}</button>
                            <button class="dock-btn" class:on=move || term.get() on:click=move |_| {
                                term.update(|t| *t = !*t);
                                if term.get_untracked() { refresh(); }
                            }>{move || if term.get() { "Hide terminal" } else { "Terminal" }}</button>
                            <button class="dock-btn danger" on:click=stop>"Stop"</button>
                        </div>
                        <span class="visually-hidden">{attach}</span>
                    }.into_any()
                }
                None => view! {
                    <div class="dock-row">
                        <span class="dock-dot"></span>
                        <span class="dock-text">"Not running. Messages go to the inbox, which Claude only reads if it is watching it."</span>
                        <button class="dock-btn primary" disabled=move || busy.get() on:click=open>
                            {move || if busy.get() { "Opening…" } else { "Open in tmux" }}
                        </button>
                    </div>
                }.into_any(),
            }}
            {move || msg.get().map(|m| view! { <div class="dock-err">{m}</div> })}
            <Show when=move || term.get() && tmux().is_some()>
                <div class="term-wrap">
                    <pre class="term" node_ref=term_el>{move || screen.get()}</pre>
                    <div class="term-keys">
                        <span class="muted">"Send keys:"</span>
                        {KEYS.iter().map(|(label, key, hint)| {
                            let key: &'static str = key;
                            view! { <button class="key" title=*hint on:click=move |_| press(key)>{*label}</button> }
                        }).collect_view()}
                    </div>
                </div>
            </Show>
        </div>
    }
}

/// "New chat": pick a folder, a model and a permission mode, then start Claude in tmux.
#[component]
pub fn NewChatDialog(show: RwSignal<bool>, on_created: Callback<String>) -> impl IntoView {
    let cwd = RwSignal::new(String::from("~"));
    let listing = RwSignal::new(None::<DirListing>);
    let list_err = RwSignal::new(None::<String>);
    let models = RwSignal::new(None::<ModelList>);
    let model = RwSignal::new(String::new());
    let mode = RwSignal::new(String::from("default"));
    let prompt = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let err = RwSignal::new(None::<String>);

    let load = move |path: String| {
        spawn_local(async move {
            let q = js_sys::encode_uri_component(&path);
            match api::get_json::<DirListing>(&format!("/api/dirs?path={q}")).await {
                Some(l) => {
                    cwd.set(l.path.clone());
                    list_err.set(None);
                    listing.set(Some(l));
                }
                None => list_err.set(Some(format!("Can't open {path}. Only folders inside your home folder work."))),
            }
        });
    };

    // Load the folder list and models each time the dialog opens.
    Effect::new(move |_| {
        if show.get() {
            err.set(None);
            load(cwd.get_untracked());
            if models.get_untracked().is_none() {
                spawn_local(async move {
                    models.set(api::get_json::<ModelList>("/api/models").await);
                });
            }
        }
    });

    let create = move |_| {
        busy.set(true);
        err.set(None);
        let req = NewChat {
            cwd: cwd.get_untracked(),
            model: Some(model.get_untracked()).filter(|m| !m.is_empty()),
            permission_mode: Some(mode.get_untracked()),
            prompt: Some(prompt.get_untracked()).filter(|p| !p.trim().is_empty()),
        };
        spawn_local(async move {
            match api::post_for::<_, NewChatReply>("/api/chats", &req).await {
                Ok(r) => {
                    busy.set(false);
                    prompt.set(String::new());
                    show.set(false);
                    on_created.run(r.id);
                }
                Err((_, m)) => {
                    busy.set(false);
                    err.set(Some(if m.is_empty() { "Could not start the chat".into() } else { m }));
                }
            }
        });
    };

    view! {
        <Show when=move || show.get()>
            <div class="modal-back" on:mousedown=move |_| show.set(false)>
                <div class="modal" on:mousedown=|ev| ev.stop_propagation()
                    on:keydown=move |ev| if ev.key() == "Escape" { show.set(false) }>
                    <div class="modal-head">
                        <h2>"New chat"</h2>
                        <button class="icon-btn" aria-label="Close" on:click=move |_| show.set(false)>"✕"</button>
                    </div>
                    <label class="field">
                        <span>"Working directory"</span>
                        <input class="text mono" prop:value=move || cwd.get()
                            on:input=move |ev| cwd.set(event_target_value(&ev))
                            on:keydown=move |ev| if ev.key() == "Enter" { ev.prevent_default(); load(cwd.get_untracked()) } />
                    </label>
                    {move || list_err.get().map(|e| view! { <div class="dock-err">{e}</div> })}
                    <div class="dirs">
                        {move || listing.get().map(|l| {
                            let base = l.path.clone();
                            let up = l.parent.clone();
                            view! {
                                {up.map(|p| view! { <button class="dir up" on:click=move |_| load(p.clone())>"↑  .."</button> })}
                                {l.dirs.into_iter().map(|d| {
                                    let full = format!("{}/{}", base.trim_end_matches('/'), d);
                                    view! { <button class="dir" on:click=move |_| load(full.clone())>"📁 "{d}</button> }
                                }).collect_view()}
                            }
                        })}
                    </div>
                    <div class="field-row">
                        <label class="field">
                            <span>"Model"</span>
                            <select class="text" on:change=move |ev| model.set(event_target_value(&ev))>
                                <option value="" selected=true>"Default (your Claude Code setting)"</option>
                                {move || models.get().map(|m| m.claude.into_iter().map(|c| view! {
                                    <option value=c.id.clone()>{c.label}</option>
                                }).collect_view())}
                            </select>
                        </label>
                        <label class="field">
                            <span>"Permissions"</span>
                            <select class="text" on:change=move |ev| mode.set(event_target_value(&ev))>
                                <option value="default" selected=true>"Ask before changes"</option>
                                <option value="acceptEdits">"Accept edits"</option>
                                <option value="plan">"Plan only"</option>
                            </select>
                        </label>
                    </div>
                    <label class="field">
                        <span>"First message " <em class="muted">"(optional)"</em></span>
                        <textarea class="text" rows="3" placeholder="What should Claude do?"
                            prop:value=move || prompt.get() on:input=move |ev| prompt.set(event_target_value(&ev))></textarea>
                    </label>
                    {move || err.get().map(|e| view! { <div class="dock-err">{e}</div> })}
                    <div class="modal-foot">
                        <span class="muted">"Runs `claude` in tmux in that folder."</span>
                        <button class="send wide" disabled=move || busy.get() on:click=create>
                            {move || if busy.get() { "Starting…" } else { "Start chat" }}
                        </button>
                    </div>
                </div>
            </div>
        </Show>
    }
}
