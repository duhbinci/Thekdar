//! Right sidebar: the orchestrator at the root and the agents it started (and they started) as a tree.

use leptos::prelude::*;
use thekdar_model::{Orchestrator, Status};

use crate::time;

const ROW_H: i32 = 52;
const PITCH: i32 = 62;
const INDENT: i32 = 24;
const PAD: i32 = 12;

#[derive(Clone, PartialEq)]
struct Node {
    key: Option<String>,
    title: String,
    sub: String,
    status: Option<Status>,
    depth: i32,
    row: i32,
    parent_row: Option<i32>,
}

fn layout(o: &Orchestrator) -> Vec<Node> {
    let mut nodes = vec![Node {
        key: None,
        title: "Claude".into(),
        sub: "Main thread".into(),
        status: None,
        depth: 0,
        row: 0,
        parent_row: None,
    }];
    fn walk(o: &Orchestrator, parent: Option<&str>, parent_row: i32, depth: i32, out: &mut Vec<Node>) {
        for a in o.agents.iter().filter(|a| a.parent.as_deref() == parent) {
            let row = out.len() as i32;
            let model = a.model.clone().unwrap_or_else(|| "unknown model".into());
            out.push(Node {
                key: Some(a.key.clone()),
                title: a.title.clone(),
                sub: format!("{model} · {} out", time::compact(a.tokens.output)),
                status: Some(a.status),
                depth,
                row,
                parent_row: Some(parent_row),
            });
            walk(o, Some(&a.key), row, depth + 1, out);
        }
    }
    walk(o, None, 0, 1, &mut nodes);
    nodes
}

fn dot_class(s: Option<Status>) -> &'static str {
    match s {
        Some(Status::Running) => "dot running",
        Some(Status::Done) => "dot done",
        Some(Status::Failed) => "dot failed",
        Some(Status::Unlinked) => "dot unlinked",
        None => "dot root",
    }
}

#[component]
pub fn Graph(orch: RwSignal<Option<Orchestrator>>, focus: RwSignal<Option<String>>) -> impl IntoView {
    let nodes = Memo::new(move |_| orch.get().map(|o| layout(&o)).unwrap_or_default());

    let summary = move || {
        let o = orch.get();
        let total = o.as_ref().map(|o| o.agents.len()).unwrap_or(0);
        let running = o
            .as_ref()
            .map(|o| o.agents.iter().filter(|a| a.status == Status::Running).count())
            .unwrap_or(0);
        format!("{total} agent{} · {running} running", if total == 1 { "" } else { "s" })
    };

    view! {
        <div class="section-label">"Agents"<span class="section-aside">{summary}</span></div>
        <div class="graph" style=move || format!("height:{}px", nodes.get().len() as i32 * PITCH + PAD)>
            <svg class="edges" width="100%" height="100%">
                {move || {
                    let ns = nodes.get();
                    ns.iter()
                        .filter_map(|n| {
                            let p = ns.get(n.parent_row? as usize)?;
                            let px = PAD + p.depth * INDENT + 14;
                            let py = PAD + p.row * PITCH + ROW_H;
                            let cx = PAD + n.depth * INDENT;
                            let cy = PAD + n.row * PITCH + ROW_H / 2;
                            Some(view! { <path class="edge" d=format!("M{px} {py} V{} Q{px} {cy} {} {cy} H{cx}", cy - 10, px + 10) /> })
                        })
                        .collect_view()
                }}
            </svg>
            <For
                each=move || nodes.get()
                key=|n| (n.key.clone(), n.title.clone(), n.sub.clone(), n.status.map(|s| s as u8))
                children=move |n| {
                    let key = n.key.clone();
                    let key2 = n.key.clone();
                    let style = format!("top:{}px;left:{}px;height:{}px", PAD + n.row * PITCH, PAD + n.depth * INDENT, ROW_H);
                    view! {
                        <button class="node" class:active=move || focus.get() == key style=style
                            on:click=move |_| focus.set(key2.clone())>
                            <span class=dot_class(n.status)></span>
                            <span class="node-text">
                                <span class="node-title ellipsis">{n.title.clone()}</span>
                                <span class="node-sub ellipsis">{n.sub.clone()}</span>
                            </span>
                        </button>
                    }
                }
            />
        </div>
    }
}

/// Collapsed right sidebar: one status dot per agent, like an icon rail.
#[component]
pub fn Rail(orch: RwSignal<Option<Orchestrator>>, focus: RwSignal<Option<String>>) -> impl IntoView {
    let nodes = Memo::new(move |_| orch.get().map(|o| layout(&o)).unwrap_or_default());
    view! {
        <div class="rail">
            <For
                each=move || nodes.get()
                key=|n| (n.key.clone(), n.title.clone(), n.status.map(|s| s as u8))
                children=move |n| {
                    let key = n.key.clone();
                    let key2 = n.key.clone();
                    let letter = n.title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                    view! {
                        <button class="rail-btn" class:active=move || focus.get() == key title=n.title.clone()
                            on:click=move |_| focus.set(key2.clone())>
                            <span class="rail-letter">{letter}</span>
                            <span class=format!("rail-dot {}", dot_class(n.status))></span>
                        </button>
                    }
                }
            />
        </div>
    }
}
