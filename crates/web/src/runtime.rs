//! Running Claude in tmux: the status strip above the composer, the terminal view, and the New chat dialog.

use leptos::prelude::*;
use leptos::task::spawn_local;
use thekdar_model::{DirListing, Keys, ModelList, NewChat, NewChatReply, OpenRequest, Orchestrator, Screen, SwitchModel};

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
    let models = RwSignal::new(None::<ModelList>);
    let term_el = NodeRef::<leptos::html::Pre>::new();

    let id = move || orch.with(|o| o.as_ref().map(|o| o.id.clone()));
    let tmux = move || orch.with(|o| o.as_ref().and_then(|o| o.tmux.clone()));

    Effect::new(move |_| {
        if tmux().is_some() && models.get_untracked().is_none() {
            spawn_local(async move {
                models.set(api::get_json::<ModelList>("/api/models").await);
            });
        }
    });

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

    let switch = move |model: Option<String>, effort: Option<String>| {
        let Some(id) = id() else { return };
        msg.set(None);
        spawn_local(async move {
            let (code, body) = api::post_text(&format!("/api/sessions/{id}/model"), &SwitchModel { model, effort }).await;
            if code == 204 || code == 200 {
                gloo_timers::future::TimeoutFuture::new(900).await;
                term.set(true);
                tick.update(|t| *t = t.wrapping_add(1));
            } else {
                msg.set(Some(if body.is_empty() {
                    format!("Could not switch (HTTP {code})")
                } else {
                    body
                }));
            }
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
                            <select class="dock-btn" title="Switch this session's model"
                                on:change=move |ev| {
                                    let v = event_target_value(&ev);
                                    if !v.is_empty() { switch(Some(v), None); }
                                }>
                                <option value="" selected=true>"Model…"</option>
                                {move || models.get().map(|m| m.claude.into_iter().map(|c| view! {
                                    <option value=c.id.clone()>{c.label}</option>
                                }).collect_view())}
                            </select>
                            <select class="dock-btn" title="Switch this session's effort"
                                on:change=move |ev| {
                                    let v = event_target_value(&ev);
                                    if !v.is_empty() { switch(None, Some(v)); }
                                }>
                                <option value="" selected=true>"Effort…"</option>
                                <option value="low">"Low"</option>
                                <option value="medium">"Medium"</option>
                                <option value="high">"High"</option>
                                <option value="xhigh">"Extra high"</option>
                                <option value="max">"Max"</option>
                            </select>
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
fn greeting() -> &'static str {
    match js_sys::Date::new_0().get_hours() {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        _ => "Good evening",
    }
}

#[component]
pub fn NewChatDialog(show: RwSignal<bool>, on_created: Callback<String>) -> impl IntoView {
    let cwd = RwSignal::new(String::from("~"));
    let listing = RwSignal::new(None::<DirListing>);
    let list_err = RwSignal::new(None::<String>);
    let models = RwSignal::new(None::<ModelList>);
    let model = RwSignal::new(String::new());
    let mode = RwSignal::new(String::from("default"));
    let effort = RwSignal::new(String::new());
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
            effort: Some(effort.get_untracked()).filter(|e| !e.is_empty()),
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

    let opts = RwSignal::new(false);
    let submit = move || {
        if !busy.get_untracked() {
            create(());
        }
    };

    view! {
        <Show when=move || show.get()>
            <div class="landing" on:keydown=move |ev| if ev.key() == "Escape" { show.set(false) }>
                <button class="icon-btn landing-close" aria-label="Close" on:click=move |_| show.set(false)>"✕"</button>
                <div class="landing-inner">
                    <h1 class="landing-title">
                        <span class="claude-mark big" inner_html=crate::thread::CLAUDE_MARK></span>
                        {greeting()}
                    </h1>
                    <div class="card">
                        <textarea class="card-input" rows="2" placeholder="What should Claude do?" autofocus
                            prop:value=move || prompt.get()
                            on:input=move |ev| prompt.set(event_target_value(&ev))
                            on:keydown=move |ev| if ev.key() == "Enter" && !ev.shift_key() {
                                ev.prevent_default();
                                submit();
                            }></textarea>
                        <div class="card-row">
                            <button class="pill-plus" title="Choose a folder" class:on=move || opts.get()
                                on:click=move |_| opts.update(|o| *o = !*o)>"+"</button>
                            <button class="pill-send" aria-label="Start chat" disabled=move || busy.get() on:click=move |_| submit()>
                                {move || if busy.get() { "…" } else { "↑" }}
                            </button>
                        </div>
                    </div>
                    <div class="under">
                        <button class="under-btn" title="Working directory" on:click=move |_| opts.update(|o| *o = !*o)>
                            "📁 "{move || cwd.get().rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("~").to_string()}" ▾"
                        </button>
                        <span class="under-spacer"></span>
                        <select class="under-sel" title="Model" on:change=move |ev| model.set(event_target_value(&ev))>
                            <option value="" selected=true>"Default model"</option>
                            {move || models.get().map(|m| m.claude.into_iter().map(|c| view! {
                                <option value=c.id.clone()>{c.label}</option>
                            }).collect_view())}
                        </select>
                        <select class="under-sel" title="Effort" on:change=move |ev| effort.set(event_target_value(&ev))>
                            <option value="" selected=true>"Default effort"</option>
                            <option value="low">"Low"</option>
                            <option value="medium">"Medium"</option>
                            <option value="high">"High"</option>
                            <option value="xhigh">"Extra high"</option>
                            <option value="max">"Max"</option>
                        </select>
                        <select class="under-sel" title="Permissions" on:change=move |ev| mode.set(event_target_value(&ev))>
                            <option value="default" selected=true>"Ask"</option>
                            <option value="acceptEdits">"Accept edits"</option>
                            <option value="auto">"Auto"</option>
                            <option value="plan">"Plan"</option>
                        </select>
                    </div>
                    {move || err.get().map(|e| view! { <div class="dock-err">{e}</div> })}
                    <Show when=move || opts.get()>
                        <div class="landing-opts">
                            <label class="field">
                                <span>"Working directory"</span>
                                <input class="text mono" list="cwd-options" prop:value=move || cwd.get()
                                    on:input=move |ev| cwd.set(event_target_value(&ev))
                                    on:keydown=move |ev| if ev.key() == "Enter" { ev.prevent_default(); load(cwd.get_untracked()) } />
                            </label>
                            <datalist id="cwd-options">
                                {move || listing.get().map(|l| {
                                    let base = l.path.trim_end_matches('/').to_string();
                                    l.dirs.into_iter().map(|d| view! { <option value=format!("{base}/{d}")></option> }).collect_view()
                                })}
                            </datalist>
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
                        </div>
                    </Show>
                </div>
            </div>
        </Show>
    }
}
