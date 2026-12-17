//! Bottom chat box: markdown toolbar, preview, and sending a follow-up to the focused agent.

use js_sys::JsString;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use thekdar_model::{Orchestrator, SendRequest};
use web_sys::HtmlTextAreaElement;

use crate::{api, md};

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
    let next = format!("{}{}{}", String::from(js.substring(0, start)), replacement, String::from(js.substring(end, len)));
    ta.set_value(&next);
    text.set(next);
    let a = start + replacement.encode_utf16().count() as u32;
    let _ = ta.focus();
    let _ = ta.set_selection_range(a, a);
}

fn prefix_lines(s: &str, p: &str) -> String {
    s.lines().map(|l| format!("{p}{l}")).collect::<Vec<_>>().join("\n")
}

#[component]
pub fn Composer(orch: RwSignal<Option<Orchestrator>>, focus: RwSignal<Option<String>>) -> impl IntoView {
    let text = RwSignal::new(String::new());
    let preview = RwSignal::new(false);
    let note = RwSignal::new(None::<(bool, String)>);
    let area = NodeRef::<html::Textarea>::new();

    // The agent we can message: the focused one, if it has a linked OpenCode session.
    let target = Memo::new(move |_| {
        let key = focus.get()?;
        orch.get()?
            .agents
            .into_iter()
            .find(|a| a.key == key)
            .and_then(|a| a.opencode_session.map(|s| (s, a.title)))
    });

    let send = move || {
        let body = text.get_untracked();
        let Some((session, title)) = target.get_untracked() else { return };
        if body.trim().is_empty() {
            return;
        }
        spawn_local(async move {
            let status = api::post_json("/api/agents/send", &SendRequest { opencode_session: session, text: body }).await;
            if status == 202 {
                text.set(String::new());
                note.set(Some((true, format!("Sent to {title}. It will appear in the thread shortly."))));
            } else {
                note.set(Some((false, format!("Could not send (HTTP {status})."))));
            }
        });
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
            <div class="composer-bar">
                <div class="tabs">
                    <button class="tab" class:active=move || !preview.get() on:click=move |_| preview.set(false)>"Write"</button>
                    <button class="tab" class:active=move || preview.get() on:click=move |_| preview.set(true)>"Preview"</button>
                </div>
                <div class="toolbar">
                    {tool("B", "Bold", |ta, t| transform(ta, t, "bold", |s| format!("**{s}**")))}
                    {tool("I", "Italic", |ta, t| transform(ta, t, "italic", |s| format!("*{s}*")))}
                    {tool("S", "Strikethrough", |ta, t| transform(ta, t, "text", |s| format!("~~{s}~~")))}
                    {tool("</>", "Inline code", |ta, t| transform(ta, t, "code", |s| format!("`{s}`")))}
                    {tool("{ }", "Code block", |ta, t| transform(ta, t, "code", |s| format!("\n```\n{s}\n```\n")))}
                    {tool("Link", "Link", |ta, t| transform(ta, t, "text", |s| format!("[{s}](https://)")))}
                    {tool("❝", "Quote", |ta, t| transform(ta, t, "quote", |s| prefix_lines(s, "> ")))}
                    {tool("• List", "Bulleted list", |ta, t| transform(ta, t, "item", |s| prefix_lines(s, "- ")))}
                </div>
            </div>
            <Show when=move || !preview.get()
                fallback=move || view! { <div class="preview md" inner_html=move || md::render(&text.get())></div> }>
                <textarea class="input" node_ref=area rows="4"
                    placeholder="Write a message… Markdown works: **bold**, `code`, lists, links. Ctrl+Enter sends."
                    prop:value=move || text.get()
                    on:input=move |ev| text.set(event_target_value(&ev))
                    on:keydown=move |ev| {
                        if ev.key() == "Enter" && (ev.ctrl_key() || ev.meta_key()) {
                            ev.prevent_default();
                            send();
                        }
                    }></textarea>
            </Show>
            <div class="composer-foot">
                <div class="target">
                    {move || match target.get() {
                        Some((_, title)) => view! { <span>"To "<strong>{title}</strong></span> }.into_any(),
                        None if focus.get().is_some() => view! { <span class="muted">"This agent has no linked OpenCode session, so it can't be messaged."</span> }.into_any(),
                        None => view! { <span class="muted">"Select an agent in the graph to message it. Messaging the Claude orchestrator needs the mailbox, which isn't built yet."</span> }.into_any(),
                    }}
                    {move || note.get().map(|(ok, m)| view! { <span class=if ok { "note ok" } else { "note err" }>{m}</span> })}
                </div>
                <button class="send" disabled=move || target.get().is_none() || text.get().trim().is_empty()
                    on:click=move |_| send()>"Send"</button>
            </div>
        </div>
    }
}
