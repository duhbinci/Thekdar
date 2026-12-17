//! Bottom chat box: markdown toolbar, preview, and sending a follow-up to the focused agent.

use js_sys::JsString;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use thekdar_model::{CommandInfo, Orchestrator, SendMessage, SendRequest, Status};
use web_sys::HtmlTextAreaElement;

use crate::{api, md};

#[derive(Clone, PartialEq)]
enum Target {
    Agent(String, String),
    Main(String),
}

/// Replace the textarea selection with `f(selection)`, then re-select the replacement.
/// Offsets are UTF-16 code units, which is what the DOM selection API uses.
fn transform(ta: &HtmlTextAreaElement, text: RwSignal<String>, placeholder: &str, f: impl Fn(&str) -> String) {
    let js = JsString::from(ta.value().as_str());
    let len = js.length();
    let start = ta.selection_start().ok().flatten().unwrap_or(len).min(len);
    let end = ta.selection_end().ok().flatten().unwrap_or(len).clamp(start, len);
    let selected = String::from(js.substring(start, end));
    let inner = if selected.is_empty() { placeholder.to_string() } else { selected };
    let replacement = f(&inner);
    let next = format!(
        "{}{}{}",
        String::from(js.substring(0, start)),
        replacement,
        String::from(js.substring(end, len))
    );
    ta.set_value(&next);
    text.set(next);
    let a = start + replacement.encode_utf16().count() as u32;
    let _ = ta.focus();
    let _ = ta.set_selection_range(a, a);
}

fn prefix_lines(s: &str, p: &str) -> String {
    s.lines().map(|l| format!("{p}{l}")).collect::<Vec<_>>().join("\n")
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
fn pump(queue: RwSignal<Vec<Queued>>, orch: RwSignal<Option<Orchestrator>>, note: RwSignal<Option<(bool, String)>>) {
    let items = queue.get_untracked();
    if items.iter().any(|q| q.state == State::Sending) {
        return;
    }
    let Some(next) = items.into_iter().find(|q| {
        q.state == State::Pending
            && match &q.target {
                Target::Agent(session, _) => !agent_running(orch, session),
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
                    },
                )
                .await
            }
            Target::Main(id) => api::post_json(&format!("/api/sessions/{id}/message"), &SendMessage { text: next.text.clone() }).await,
        };
        if status == 202 {
            queue.update(|v| v.retain(|q| q.id != next.id));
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
        pump(queue, orch, note);
    });
}

#[component]
pub fn Composer(orch: RwSignal<Option<Orchestrator>>, focus: RwSignal<Option<String>>) -> impl IntoView {
    let text = RwSignal::new(String::new());
    let preview = RwSignal::new(false);
    let note = RwSignal::new(None::<(bool, String)>);
    let queue = RwSignal::new(Vec::<Queued>::new());
    let next_id = RwSignal::new(0u32);
    let area = NodeRef::<html::Textarea>::new();
    let commands = RwSignal::new(Vec::<CommandInfo>::new());
    let sel = RwSignal::new(0usize);
    let dismissed = RwSignal::new(false);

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
    let target = Memo::new(move |_| match focus.get() {
        None => orch.get().map(|o| Target::Main(o.id)),
        Some(key) => orch
            .get()?
            .agents
            .into_iter()
            .find(|a| a.key == key)
            .and_then(|a| a.opencode_session.map(|s| Target::Agent(s, a.title))),
    });

    // An agent finishing its turn is what lets its queued messages go out.
    Effect::new(move |_| {
        orch.track();
        pump(queue, orch, note);
    });

    let send = move || {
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
            if commands.get_untracked().iter().any(|c| c.name == word && !c.runnable) {
                note.set(Some((
                    false,
                    format!("/{word} only works in the Claude Code terminal. Claude can't run it."),
                )));
                return;
            }
        }
        let id = next_id.get_untracked();
        next_id.set(id + 1);
        queue.update(|v| {
            v.push(Queued {
                id,
                target,
                text: body,
                state: State::Pending,
            })
        });
        text.set(String::new());
        note.set(None);
        pump(queue, orch, note);
    };

    let tool = move |label: &'static str, hint: &'static str, f: fn(&HtmlTextAreaElement, RwSignal<String>)| {
        view! {
            <button class="tb" title=hint type="button" on:click=move |_| {
                if let Some(ta) = area.get_untracked() {
                    f(&ta, text);
                }
            }>{label}</button>
        }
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
                                <button class="cmd" class:active=move || sel.get() == i class:dead=!c.runnable type="button"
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
                                            pump(queue, orch, note);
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
            <Show when=move || !preview.get()
                fallback=move || view! { <div class="preview md" inner_html=move || md::render(&text.get())></div> }>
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
                            send();
                        }
                    }></textarea>
            </Show>
                <div class="composer-row">
                    <div class="toolbar">
                    {tool("B", "Bold", |ta, t| transform(ta, t, "bold", |s| format!("**{s}**")))}
                    {tool("I", "Italic", |ta, t| transform(ta, t, "italic", |s| format!("*{s}*")))}
                    {tool("S", "Strikethrough", |ta, t| transform(ta, t, "text", |s| format!("~~{s}~~")))}
                    {tool("</>", "Inline code", |ta, t| transform(ta, t, "code", |s| format!("`{s}`")))}
                    {tool("{ }", "Code block", |ta, t| transform(ta, t, "code", |s| format!("\n```\n{s}\n```\n")))}
                    {tool("Link", "Link", |ta, t| transform(ta, t, "text", |s| format!("[{s}](https://)")))}
                    {tool("❝", "Quote", |ta, t| transform(ta, t, "quote", |s| prefix_lines(s, "> ")))}
                    {tool("• List", "Bulleted list", |ta, t| transform(ta, t, "item", |s| prefix_lines(s, "- ")))}
                        <button class="tb preview-toggle" class:on=move || preview.get() type="button"
                            title="Preview the formatted message" on:click=move |_| preview.update(|p| *p = !*p)>"Preview"</button>
                    </div>
                    <button class="send round" title="Send (Enter)" aria-label="Send"
                        disabled=move || target.get().is_none() || text.get().trim().is_empty()
                        on:click=move |_| send()>
                        <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.4"
                            stroke-linecap="round" stroke-linejoin="round"><path d="M12 19V5"></path><path d="M5 12l7-7 7 7"></path></svg>
                    </button>
                </div>
            </div>
            <div class="composer-foot">
                <div class="target">
                    {move || match target.get() {
                        Some(Target::Agent(_, title)) => view! { <span>"To "<strong>{title}</strong></span> }.into_any(),
                        Some(Target::Main(_)) => {
                            let live = orch.with(|o| o.as_ref().is_some_and(|o| o.tmux.is_some()));
                            view! { <span>"To "<strong>"Claude"</strong>{if live { " · live in tmux" } else { " · inbox only" }}</span> }.into_any()
                        }
                        None => view! { <span class="muted">"This agent has no linked OpenCode session, so it can't be messaged."</span> }.into_any(),
                    }}
                    {move || note.get().map(|(ok, m)| view! { <span class=if ok { "note ok" } else { "note err" }>{m}</span> })}
                </div>
                <span class="hint">"Enter to send · Shift+Enter for a new line · / for commands"</span>
            </div>
        </div>
    }
}
