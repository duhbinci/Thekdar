//! Settings: token usage per provider, and the models each one offers.

use leptos::prelude::*;
use leptos::task::spawn_local;
use thekdar_model::{ModelList, ProviderUsage, Usage};

use crate::{api, time};

fn n(v: u64) -> String {
    time::compact(v)
}

#[component]
fn Provider(p: ProviderUsage) -> impl IntoView {
    let max_day = p.by_day.iter().map(|d| d.tokens).max().unwrap_or(0).max(1);
    let t = p.total.clone();
    let cost = t.cost_usd.filter(|c| *c > 0.0).map(|c| format!("${c:.2}"));
    view! {
        <section class="card">
            <header class="card-head">
                <h3>{p.name.clone()}</h3>
                <span class=if p.available { "pill ok" } else { "pill off" }>{if p.available { "Connected" } else { "Unavailable" }}</span>
            </header>
            {p.note.clone().map(|note| view! { <p class="card-note">{note}</p> })}
            <Show when={let a = p.available; move || a}>
                <div class="stats">
                    <div class="stat-box"><span class="stat-n">{n(t.output)}</span><span class="stat-l">"output tokens"</span></div>
                    <div class="stat-box"><span class="stat-n">{n(t.input)}</span><span class="stat-l">"input tokens"</span></div>
                    <div class="stat-box"><span class="stat-n">{n(t.cache_read)}</span><span class="stat-l">"cache reads"</span></div>
                    <div class="stat-box"><span class="stat-n">{n(t.requests)}</span><span class="stat-l">"requests"</span></div>
                    <div class="stat-box"><span class="stat-n">{cost.clone().unwrap_or_else(|| "n/a".into())}</span><span class="stat-l">"cost"</span></div>
                </div>
                <div class="bars" role="img" aria-label="Usage per day">
                    {p.by_day.iter().map(|d| {
                        let h = ((d.tokens as f64 / max_day as f64) * 100.0).max(2.0);
                        let tip = format!("{}: {}", d.date, n(d.tokens));
                        let label: String = d.date.chars().skip(5).collect();
                        view! { <div class="bar-col" title=tip><div class="bar" style=format!("height:{h:.0}%")></div><span>{label}</span></div> }
                    }).collect_view()}
                </div>
                <table class="models">
                    <thead><tr><th>"Model"</th><th>"Output"</th><th>"Input"</th><th>"Cache read"</th><th>"Requests"</th></tr></thead>
                    <tbody>
                        {p.by_model.iter().map(|m| view! {
                            <tr><td class="mono">{m.model.clone()}</td><td>{n(m.totals.output + m.totals.reasoning)}</td><td>{n(m.totals.input)}</td>
                                <td>{n(m.totals.cache_read)}</td><td>{n(m.totals.requests)}</td></tr>
                        }).collect_view()}
                    </tbody>
                </table>
            </Show>
        </section>
    }
}

#[component]
pub fn Page(show: RwSignal<bool>) -> impl IntoView {
    let days = RwSignal::new(7u32);
    let usage = RwSignal::new(None::<Usage>);
    let models = RwSignal::new(None::<ModelList>);
    let loading = RwSignal::new(false);

    Effect::new(move |_| {
        let d = days.get();
        loading.set(true);
        spawn_local(async move {
            let u = api::get_json::<Usage>(&format!("/api/usage?days={d}")).await;
            // Ignore an answer for a range the user has already moved off.
            if days.get_untracked() == d {
                usage.set(u);
                loading.set(false);
            }
        });
    });
    spawn_local(async move {
        models.set(api::get_json::<ModelList>("/api/models").await);
    });

    view! {
        <div class="settings">
            <div class="settings-inner">
                <header class="settings-head">
                    <h1>"Settings"</h1>
                    <button class="back" on:click=move |_| show.set(false)>"← Back to chats"</button>
                </header>

                <div class="settings-row">
                    <h2>"Usage"</h2>
                    <div class="seg">
                        {[(1u32, "Today"), (7, "7 days"), (30, "30 days")].into_iter().map(|(d, label)| view! {
                            <button class:on=move || days.get() == d on:click=move |_| days.set(d)>{label}</button>
                        }).collect_view()}
                    </div>
                </div>
                <Show when=move || loading.get() && usage.get().is_none()><p class="muted">"Reading usage…"</p></Show>
                <div class="grid">{move || usage.get().map(|u| u.providers.into_iter().map(|p| view! { <Provider p=p /> }).collect_view())}</div>

                <h2>"Models"</h2>
                <div class="grid">{move || models.get().map(|m| view! {
                    <section class="card">
                        <header class="card-head"><h3>"Claude Code"</h3><span class="pill ok">{m.claude.len()}" models"</span></header>
                        <div class="tags">{m.claude.into_iter().map(|c| view! { <span class="tag" title=c.id.clone()>{c.label}</span> }).collect_view()}</div>
                    </section>
                    <section class="card">
                        <header class="card-head"><h3>"OpenCode"</h3><span class="pill ok">{m.opencode.len()}" models"</span></header>
                        <div class="tags">{m.opencode.into_iter().map(|id| view! { <span class="tag mono">{id}</span> }).collect_view()}</div>
                    </section>
                })}</div>
            </div>
        </div>
    }
}
