//! Artifacts: files written during the session, listed in the right sidebar and opened in a viewer.

use leptos::prelude::*;
use thekdar_model::{Artifact, ArtifactKind, Orchestrator};

use leptos::task::spawn_local;

use crate::{api, md, time};

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn dir_of(path: &str) -> String {
    match path.rfind('/') {
        // `/home/<user>/x` -> `~/x`, so the list does not repeat the home folder on every row.
        Some(i) => match path[..i].strip_prefix("/home/").and_then(|r| r.split_once('/')) {
            Some((_, rest)) => format!("~/{rest}"),
            None => path[..i].to_string(),
        },
        None => String::new(),
    }
}

fn badge(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Markdown => "MD",
        ArtifactKind::Html => "HTML",
        ArtifactKind::Svg => "SVG",
        ArtifactKind::Code => "CODE",
        ArtifactKind::Text => "TXT",
    }
}

fn renders(kind: ArtifactKind) -> bool {
    matches!(kind, ArtifactKind::Markdown | ArtifactKind::Html | ArtifactKind::Svg)
}

#[component]
pub fn List(orch: RwSignal<Option<Orchestrator>>, open: RwSignal<Option<String>>) -> impl IntoView {
    let items = move || orch.get().map(|o| o.artifacts).unwrap_or_default();
    view! {
        <div class="art-list">
            <Show when=move || items().is_empty()
                fallback=move || view! {
                    <For each=items key=|a| (a.path.clone(), a.at_ms) children=move |a| {
                        let path = a.path.clone();
                        let p2 = a.path.clone();
                        view! {
                            <button class="art" class:active=move || open.get().as_deref() == Some(p2.as_str())
                                on:click=move |_| open.set(Some(path.clone()))>
                                <span class=format!("art-badge k-{}", badge(a.kind).to_lowercase())>{badge(a.kind)}</span>
                                <span class="art-text">
                                    <span class="art-name ellipsis">{file_name(&a.path)}</span>
                                    <span class="art-sub ellipsis">
                                        {a.by.clone().unwrap_or_else(|| "Claude".into())}" · "{dir_of(&a.path)}
                                        {a.at_ms.map(|t| format!(" · {}", time::ago(t)))}
                                    </span>
                                </span>
                            </button>
                        }
                    } />
                }>
                <div class="muted pad">"No files written in this session yet."</div>
            </Show>
        </div>
    }
}

/// The viewer for one artifact, shown in place of the lists while a file is open.
#[component]
pub fn Viewer(orch: RwSignal<Option<Orchestrator>>, open: RwSignal<Option<String>>) -> impl IntoView {
    let art = Memo::new(move |_| -> Option<Artifact> {
        let path = open.get()?;
        orch.get()?.artifacts.into_iter().find(|a| a.path == path)
    });
    let raw = RwSignal::new(false);
    let copied = RwSignal::new(false);
    // The list omits file contents; fetch the one being viewed.
    let loaded = RwSignal::new(None::<Artifact>);
    Effect::new(move |_| {
        let Some(path) = open.get() else { return };
        let Some(id) = orch.with_untracked(|o| o.as_ref().map(|o| o.id.clone())) else {
            return;
        };
        loaded.set(None);
        spawn_local(async move {
            let q = js_sys::encode_uri_component(&path);
            if let Some(a) = api::get_json::<Artifact>(&format!("/api/orchestrator/{id}/artifact?path={q}")).await {
                if open.get_untracked().as_deref() == Some(a.path.as_str()) {
                    loaded.set(Some(a));
                }
            }
        });
    });

    view! {
        <div class="viewer">
            {move || art.get().is_none().then(|| view! { <div class="muted pad">"That file is no longer in this session."</div> })}
            {move || loaded.get().map(|a| {
                let kind = a.kind;
                let content = a.content.clone();
                let for_copy = a.content.clone();
                let name = file_name(&a.path);
                let path = a.path.clone();
                let truncated = a.truncated;
                let by_agent = a.by.is_some();
                view! {
                    <div class="viewer-head">
                        <button class="icon-btn" title="Back to the list" on:click=move |_| open.set(None)>"←"</button>
                        <div class="viewer-title">
                            <div class="ellipsis viewer-name">{name}</div>
                            <div class="ellipsis viewer-path" title=path.clone()>{path.clone()}</div>
                        </div>
                        <Show when=move || renders(kind)>
                            <div class="seg">
                                <button class:on=move || !raw.get() on:click=move |_| raw.set(false)>"Preview"</button>
                                <button class:on=move || raw.get() on:click=move |_| raw.set(true)>"Code"</button>
                            </div>
                        </Show>
                        <button class="tb copy" on:click=move |_| {
                            if let Some(w) = web_sys::window() {
                                let _ = w.navigator().clipboard().write_text(&for_copy);
                            }
                            copied.set(true);
                            gloo_timers::callback::Timeout::new(1400, move || copied.set(false)).forget();
                        }>{move || if copied.get() { "Copied" } else { "Copy" }}</button>
                    </div>
                    <div class="viewer-note info">
                        "As written by the "{if by_agent { "agent" } else { "session" }}". Later edits and patches aren't reflected."
                        {truncated.then_some(" Large file: only the first part is shown.")}
                    </div>
                    <div class="viewer-body">
                        {move || {
                            let content = content.clone();
                            if renders(kind) && !raw.get() {
                                match kind {
                                    ArtifactKind::Markdown => view! { <div class="md doc" inner_html=md::render(&content)></div> }.into_any(),
                                    // No `allow-scripts`: a written page may be previewed, never run.
                                    _ => view! { <iframe class="frame" sandbox="" srcdoc=content></iframe> }.into_any(),
                                }
                            } else {
                                view! { <pre class="code"><code>{content}</code></pre> }.into_any()
                            }
                        }}
                    </div>
                }
            })}
        </div>
    }
}
