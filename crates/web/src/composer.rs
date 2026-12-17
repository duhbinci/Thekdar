//! Bottom chat box: markdown toolbar, preview, and sending a follow-up to the focused agent.

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use thekdar_model::{CommandInfo, ModelList, Orchestrator, SendMessage, SendRequest, Status, SwitchModel};

use crate::{api, md};

#[derive(Clone, PartialEq)]
enum Target {
    Agent(String, String),
    Main(String),
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum State {
    Pending,
    Sending,
    Failed(u16),
}

/// A message waiting to be delivered. The target is captured when it is queued, so changing
/// the focused thread afterwards does not redirect it.
#[derive(Clone, PartialEq)]
struct Queued {
    id: u32,
    target: Target,
    text: String,
    model: Option<String>,
    /// Send without waiting for the agent to be idle (and interrupt Claude first).
    now: bool,
    state: State,
}

impl Target {
    fn label(&self) -> String {
        match self {
            Target::Agent(_, title) => title.clone(),
            Target::Main(_) => "Claude".into(),
        }
    }
}

fn agent_running(orch: RwSignal<Option<Orchestrator>>, session: &str) -> bool {
    orch.get_untracked().is_some_and(|o| {
        o.agents
            .iter()
            .any(|a| a.opencode_session.as_deref() == Some(session) && a.status == Status::Running)
    })
}

/// Deliver queued messages one at a time, oldest first. A message for an agent waits until that
/// agent is idle, because two `opencode run` calls on one session would overlap.
fn pump(queue: RwSignal<Vec<Queued>>, orch: RwSignal<Option<Orchestrator>>, note: RwSignal<Option<(bool, String)>>, tick: RwSignal<u32>) {
    let items = queue.get_untracked();
    if items.iter().any(|q| q.state == State::Sending) {
        return;
    }
    let Some(next) = items.into_iter().find(|q| {
        q.state == State::Pending
            && match &q.target {
                Target::Agent(session, _) => q.now || !agent_running(orch, session),
                Target::Main(_) => true,
            }
    }) else {
        return;
    };
    queue.update(|v| {
        if let Some(q) = v.iter_mut().find(|q| q.id == next.id) {
            q.state = State::Sending;
        }
    });
    spawn_local(async move {
        let status = match &next.target {
            Target::Agent(session, _) => {
                api::post_json(
                    "/api/agents/send",
                    &SendRequest {
                        opencode_session: session.clone(),
                        text: next.text.clone(),
                        model: next.model.clone(),
                    },
                )
                .await
            }
            Target::Main(id) => {
                api::post_json(
                    &format!("/api/sessions/{id}/message"),
                    &SendMessage {
                        text: next.text.clone(),
                        interrupt: next.now,
                    },
                )
                .await
            }
        };
        if status == 202 {
            queue.update(|v| v.retain(|q| q.id != next.id));
            // Fetch the thread now and again shortly after, instead of waiting for the next poll.
            tick.update(|t| *t = t.wrapping_add(1));
            for ms in [500, 1500] {
                gloo_timers::callback::Timeout::new(ms, move || tick.update(|t| *t = t.wrapping_add(1))).forget();
            }
            note.set(Some((
                true,
                match next.target {
                    Target::Agent(..) => format!("Sent to {}.", next.target.label()),
                    Target::Main(_) if orch.get_untracked().is_some_and(|o| o.tmux.is_some()) => {
                        "Typed into Claude's tmux session.".to_string()
                    }
                    Target::Main(_) => "Saved to Claude's inbox. Claude only sees it if it is watching the inbox.".to_string(),
                },
            )));
        } else {
            queue.update(|v| {
                if let Some(q) = v.iter_mut().find(|q| q.id == next.id) {
                    q.state = State::Failed(status);
                }
            });
        }
        pump(queue, orch, note, tick);
    });
}

#[component]
pub fn Composer(orch: RwSignal<Option<Orchestrator>>, focus: RwSignal<Option<String>>, tick: RwSignal<u32>) -> impl IntoView {
    let text = RwSignal::new(String::new());
    let note = RwSignal::new(None::<(bool, String)>);
    let queue = RwSignal::new(Vec::<Queued>::new());
    let next_id = RwSignal::new(0u32);
    let area = NodeRef::<html::Textarea>::new();
    let commands = RwSignal::new(Vec::<CommandInfo>::new());
    let sel = RwSignal::new(0usize);
    let dismissed = RwSignal::new(false);
    let models = RwSignal::new(None::<ModelList>);
    let agent_model = RwSignal::new(String::new());
    let live = move || orch.with(|o| o.as_ref().is_some_and(|o| o.tmux.is_some()));
    Effect::new(move |_| {
        if orch.with(|o| o.is_some()) && models.get_untracked().is_none() {
            spawn_local(async move {
                models.set(api::get_json::<ModelList>("/api/models").await);
            });
        }
    });
    // (model, effort) in use, "" while unknown: no reply yet and nothing picked.
    let current = Memo::new(move |_| {
        orch.with(|o| {
            o.as_ref()
                .map(|o| (o.model.clone().unwrap_or_default(), o.effort.clone().unwrap_or_default()))
                .unwrap_or_default()
        })
    });
    let model_el = NodeRef::<html::Select>::new();
    let effort_el = NodeRef::<html::Select>::new();
    let resync = RwSignal::new(0u32);
    // Set the value once the options exist; `resync` also puts it back after a refused switch.
    Effect::new(move |_| {
        resync.track();
        models.track();
        let (model, effort) = current.get();
        let els = (model_el.get(), effort_el.get());
        gloo_timers::callback::Timeout::new(0, move || {
            if let Some(el) = els.0 {
                el.set_value(&model);
            }
            if let Some(el) = els.1 {
                el.set_value(&effort);
            }
        })
        .forget();
    });
    // Switch the running session's model or effort by typing Claude's own slash command into it.
    let switch = move |model: Option<String>, effort: Option<String>| {
        let Some(id) = orch.with_untracked(|o| o.as_ref().map(|o| o.id.clone())) else {
            return;
        };
        spawn_local(async move {
            let (code, body) = api::post_text(&format!("/api/sessions/{id}/model"), &SwitchModel { model, effort }).await;
            if code != 204 && code != 200 {
                note.set(Some((
                    false,
                    if body.is_empty() {
                        format!("Could not switch (HTTP {code})")
                    } else {
                        body
                    },
                )));
                resync.update(|n| *n = n.wrapping_add(1));
            } else {
                tick.update(|t| *t = t.wrapping_add(1));
            }
        });
    };

    // Slash commands for this session's project, fetched when the session changes.
    Effect::new(move |prev: Option<Option<String>>| -> Option<String> {
        let id = orch.with(|o| o.as_ref().map(|o| o.id.clone()));
        if prev.as_ref() != Some(&id) {
            if let Some(id) = id.clone() {
                spawn_local(async move {
                    if let Some(list) = api::get_json::<Vec<CommandInfo>>(&format!("/api/sessions/{id}/commands")).await {
                        commands.set(list);
                    }
                });
            }
        }
        id
    });

    // Menu rows while the text is a lone `/word`.
    let matches = Memo::new(move |_| {
        if dismissed.get() {
            return Vec::new();
        }
        let t = text.get();
        let Some(rest) = t.strip_prefix('/') else { return Vec::new() };
        if rest.contains(char::is_whitespace) {
            return Vec::new();
        }
        commands
            .get()
            .into_iter()
            .filter(|c| c.name.starts_with(rest))
            .take(8)
            .collect::<Vec<_>>()
    });

    let menu_rows = move || matches.get().into_iter().enumerate().collect::<Vec<_>>();

    // Main thread (Claude) unless an agent is focused; an agent needs a linked OpenCode session.
    // `pick` is the footer's own choice and wins over the focused thread: "" is Claude, otherwise an agent key.
    let pick = RwSignal::new(None::<String>);
    Effect::new(move |prev: Option<Option<String>>| -> Option<String> {
        let id = orch.with(|o| o.as_ref().map(|o| o.id.clone()));
        if prev.as_ref().is_some_and(|p| p != &id) {
            pick.set(None);
        }
        id
    });
    // Following the focused thread again whenever the user opens another one.
    Effect::new(move |_| {
        focus.track();
        pick.set(None);
    });
    let chosen = move || match pick.get() {
        Some(k) if k.is_empty() => None,
        Some(k) => Some(k),
        None => focus.get(),
    };
    let reachable = move || {
        orch.with(|o| {
            o.as_ref()
                .map(|o| {
                    o.agents
                        .iter()
                        .filter(|a| a.opencode_session.is_some())
                        .map(|a| (a.key.clone(), a.title.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    };
    let target = Memo::new(move |_| match chosen() {
        None => orch.get().map(|o| Target::Main(o.id)),
        Some(key) => orch
            .get()?
            .agents
            .into_iter()
            .find(|a| a.key == key)
            .and_then(|a| a.opencode_session.map(|s| Target::Agent(s, a.title))),
    });

    // `provider/model` means this tmux session runs OpenCode, which has no `/model <id>` or `/effort` to type.
    let is_opencode = move || current.with(|c| c.0.contains('/'));
    let can_switch = Memo::new(move |_| live() && !is_opencode() && matches!(target.get(), Some(Target::Main(_))));

    // An agent finishing its turn is what lets its queued messages go out.
    Effect::new(move |_| {
        orch.track();
        pump(queue, orch, note, tick);
    });

    let send = move |now: bool| {
        let body = text.get_untracked();
        let Some(target) = target.get_untracked() else { return };
        if body.trim().is_empty() {
            return;
        }
        // Terminal-only built-ins cannot be run by Claude, so say so instead of sending them.
        if let Some(word) = body
            .trim_start()
            .strip_prefix('/')
            .map(|r| r.split_whitespace().next().unwrap_or(""))
        {
            if !live() && commands.get_untracked().iter().any(|c| c.name == word && !c.runnable) {
                note.set(Some((
                    false,
                    format!("/{word} is run by the Claude Code terminal. Press Open in tmux first, then it can be typed into the session."),
                )));
                return;
            }
        }
        let id = next_id.get_untracked();
        next_id.set(id + 1);
        queue.update(|v| {
            v.push(Queued {
                id,
                model: matches!(target, Target::Agent(..))
                    .then(|| agent_model.get_untracked())
                    .filter(|m| !m.is_empty()),
                target,
                text: body,
                now,
                state: State::Pending,
            })
        });
        text.set(String::new());
        note.set(None);
        pump(queue, orch, note, tick);
    };

    // A live preview appears by itself once the draft uses markdown; plain text needs none.
    let has_markdown = move || {
        let t = text.get();
        t.contains("```")
            || t.contains("**")
            || t.contains('`')
            || t.contains("](")
            || t.lines().any(|l| {
                let l = l.trim_start();
                l.starts_with("# ")
                    || l.starts_with("## ")
                    || l.starts_with("- ")
                    || l.starts_with("* ")
                    || l.starts_with("> ")
                    || l.starts_with("1. ")
            })
    };

    view! {
        <div class="composer">
            <Show when=move || !matches.get().is_empty()>
                <div class="cmd-menu">
                    <For each=menu_rows
                        key=|(i, c)| (*i, c.name.clone())
                        children=move |(i, c)| {
                            let name = c.name.clone();
                            view! {
                                <button class="cmd" class:active=move || sel.get() == i class:dead=move || !c.runnable && !live() type="button"
                                    on:mousedown=move |ev| {
                                        ev.prevent_default();
                                        text.set(format!("/{name} "));
                                    }>
                                    <span class="cmd-name">"/"{c.name.clone()}</span>
                                    <span class="cmd-desc ellipsis">{c.description.clone()}</span>
                                </button>
                            }
                        } />
                </div>
            </Show>
            <div class="composer-card">
            <Show when=move || !queue.get().is_empty()>
                <div class="queue">
                    <For each=move || queue.get() key=|q| (q.id, q.state.clone())
                        children=move |q| {
                            let qid = q.id;
                            let waiting = match (&q.state, &q.target) {
                                (State::Pending, Target::Agent(s, _)) => agent_running(orch, s),
                                _ => false,
                            };
                            let (label, class) = match &q.state {
                                State::Pending if waiting => ("Waiting for the agent to finish".to_string(), "q-wait"),
                                State::Pending => ("Queued".to_string(), "q-wait"),
                                State::Sending => ("Sending…".to_string(), "q-send"),
                                State::Failed(c) => (format!("Failed (HTTP {c})"), "q-fail"),
                            };
                            let failed = matches!(q.state, State::Failed(_));
                            let preview: String = q.text.lines().next().unwrap_or("").chars().take(80).collect();
                            view! {
                                <div class=format!("q-item {class}")>
                                    <span class="q-to">"To "{q.target.label()}</span>
                                    <span class="q-text ellipsis">{preview}</span>
                                    <span class="q-state">{label}</span>
                                    <Show when=move || failed>
                                        <button class="q-btn" on:click=move |_| {
                                            queue.update(|v| if let Some(x) = v.iter_mut().find(|x| x.id == qid) { x.state = State::Pending; });
                                            pump(queue, orch, note, tick);
                                        }>"Retry"</button>
                                    </Show>
                                    <Show when=move || !matches!(queue.get().iter().find(|x| x.id == qid).map(|x| x.state.clone()), Some(State::Sending))>
                                        <button class="q-btn" title="Remove from the queue"
                                            on:click=move |_| queue.update(|v| v.retain(|x| x.id != qid))>"✕"</button>
                                    </Show>
                                </div>
                            }
                        } />
                </div>
            </Show>
            <Show when=has_markdown>
                <div class="preview md" inner_html=move || md::render(&text.get())></div>
            </Show>
                <textarea class="input" node_ref=area rows="3"
                    placeholder="Message… Enter sends, Shift+Enter adds a line. Markdown works."
                    prop:value=move || text.get()
                    on:input=move |ev| {
                        dismissed.set(false);
                        sel.set(0);
                        text.set(event_target_value(&ev));
                    }
                    on:keydown=move |ev| {
                        let rows = matches.get_untracked();
                        if !rows.is_empty() {
                            let n = rows.len();
                            match ev.key().as_str() {
                                "ArrowDown" => { ev.prevent_default(); sel.update(|s| *s = (*s + 1) % n); return; }
                                "ArrowUp" => { ev.prevent_default(); sel.update(|s| *s = (*s + n - 1) % n); return; }
                                "Escape" => { ev.prevent_default(); dismissed.set(true); return; }
                                "Tab" | "Enter" if !ev.shift_key() && !ev.is_composing() => {
                                    ev.prevent_default();
                                    if let Some(c) = rows.get(sel.get_untracked().min(n - 1)) {
                                        text.set(format!("/{} ", c.name));
                                    }
                                    return;
                                }
                                _ => {}
                            }
                        }
                        // Enter sends; Shift+Enter falls through to the textarea's newline.
                        // Ignore Enter while an IME is composing (it confirms the candidate).
                        if ev.key() == "Enter" && !ev.shift_key() && !ev.is_composing() {
                            ev.prevent_default();
                            send(ev.ctrl_key() || ev.meta_key());
                        }
                    }></textarea>
                <div class="composer-row">
                    <span class="composer-spacer"></span>
                    <button class="send-now" type="button" title="Send immediately: interrupts Claude, or skips the wait for an agent (Ctrl+Enter)"
                        disabled=move || target.get().is_none() || text.get().trim().is_empty()
                        on:click=move |_| send(true)>"Send now"</button>
                    <button class="send round" title="Send (Enter)" aria-label="Send"
                        disabled=move || target.get().is_none() || text.get().trim().is_empty()
                        on:click=move |_| send(false)>
                        <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.4"
                            stroke-linecap="round" stroke-linejoin="round"><path d="M12 19V5"></path><path d="M5 12l7-7 7 7"></path></svg>
                    </button>
                </div>
            </div>
            <div class="composer-foot">
                <div class="target">
                    <Show when=move || !reachable().is_empty()>
                        <select class="under-sel" title="Who to message"
                            on:change=move |ev| pick.set(Some(event_target_value(&ev)))
                            prop:value=move || chosen().unwrap_or_default()>
                            <option value="">"Claude"</option>
                            {move || reachable().into_iter().map(|(k, t)| view! { <option value=k>"OpenCode · "{t}</option> }).collect_view()}
                        </select>
                    </Show>
                    <Show when=move || matches!(target.get(), Some(Target::Agent(..)))>
                        <select class="under-sel" title="Run this follow-up with another OpenCode model"
                            on:change=move |ev| agent_model.set(event_target_value(&ev))
                            prop:value=move || agent_model.get()>
                            <option value="">"Agent's model"</option>
                            {move || models.get().map(|m| m.opencode.into_iter().map(|id| view! {
                                <option value=id.clone()>{id.clone()}</option>
                            }).collect_view())}
                        </select>
                    </Show>
                    {move || match target.get() {
                        Some(Target::Agent(_, title)) => view! { <span>"To "<strong>{title}</strong></span> }.into_any(),
                        Some(Target::Main(_)) => {
                            let live = orch.with(|o| o.as_ref().is_some_and(|o| o.tmux.is_some()));
                            let who = if is_opencode() { format!("OpenCode · {}", current.get().0) } else { "Claude".to_string() };
                            view! { <span>"To "<strong>{who}</strong>{if live { " · live in tmux" } else { " · inbox only" }}</span> }.into_any()
                        }
                        None => view! { <span class="muted">"This agent has no linked OpenCode session, so it can't be messaged."</span> }.into_any(),
                    }}
                    {move || note.get().map(|(ok, m)| view! { <span class=if ok { "note ok" } else { "note err" }>{m}</span> })}
                </div>
                <Show when=move || can_switch.get()
                    fallback=move || view! { <span class="hint">"Enter to send · Shift+Enter for a new line · / for commands"</span> }>
                    <div class="under">
                        <select class="under-sel" title="This session's model" node_ref=model_el
                            on:change=move |ev| switch(Some(event_target_value(&ev)), None)>
                            {move || current.get().0.is_empty().then(|| view! { <option value="" disabled=true>"Default model"</option> })}
                            {move || {
                                let now = current.get().0;
                                let list = models.get().map(|m| m.claude).unwrap_or_default();
                                // A model that is not in the list (an older one, say) still has to be shown.
                                let extra = (!now.is_empty() && !list.iter().any(|c| c.id == now))
                                    .then(|| view! { <option value=now.clone()>{now.clone()}</option> });
                                view! {
                                    {extra}
                                    {list.into_iter().map(|c| view! { <option value=c.id.clone()>{c.label}</option> }).collect_view()}
                                }
                            }}
                        </select>
                        <select class="under-sel" title="This session's effort" node_ref=effort_el
                            on:change=move |ev| switch(None, Some(event_target_value(&ev)))>
                            {move || current.get().1.is_empty().then(|| view! { <option value="" disabled=true>"Default effort"</option> })}
                            <option value="low">"Low"</option>
                            <option value="medium">"Medium"</option>
                            <option value="high">"High"</option>
                            <option value="xhigh">"Extra high"</option>
                            <option value="max">"Max"</option>
                        </select>
                    </div>
                </Show>
            </div>
        </div>
    }
}
