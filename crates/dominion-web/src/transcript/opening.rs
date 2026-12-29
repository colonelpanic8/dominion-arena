use super::{Feed, Kind, Show, Timeline, analyst};
use crate::notes::{NoteKind, Notes, preliminary};
use dioxus::prelude::*;

#[component]
pub(super) fn KingdomAnalysis(feed: Feed, show: Show, end: Option<usize>) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        button { class: "opening-button", "aria-haspopup": "dialog",
            onclick: move |e| { e.stop_propagation(); open.set(true); },
            "Kingdom analysis"
        }
        if open() {
            dialog { class: "kingdom-analysis", "aria-label": "Kingdom analysis",
                onmounted: move |_| {
                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                    document::eval("document.querySelector('dialog.kingdom-analysis:not([open])')?.showModal()");
                },
                oncancel: move |_| open.set(false),
                onkeydown: move |e| {
                    e.stop_propagation();
                    if e.key() == Key::Escape { e.prevent_default(); open.set(false); }
                },
                onclick: move |e| e.stop_propagation(),
                header {
                    h2 { "Kingdom analysis" }
                    button { class: "copper", autofocus: true, onclick: move |_| open.set(false), "Close" }
                }
                Openings { feed, show, end }
            }
        }
    }
}

/// A player can write the analysis entirely in the reasoning blocks of its first turn.
fn reasoning(timeline: &Timeline, seat: u8) -> Vec<&str> {
    timeline
        .blocks
        .iter()
        .filter(|b| b.seat == seat)
        .take_while(|b| b.kind != Kind::Action || preliminary(&b.text, false))
        .filter(|b| b.kind == Kind::Reasoning && !b.text.trim().is_empty())
        .map(|b| b.text.as_str())
        .collect()
}

#[component]
pub(super) fn Openings(feed: Feed, show: Show, end: Option<usize>) -> Element {
    let whole = feed.notes.read();
    let past = end.map(|end| whole.before(end));
    let notes = past.as_ref().unwrap_or(&whole);
    let mut seats = notes.agents();
    let timeline = end.is_none().then(|| feed.timeline.read());
    if let Some(timeline) = &timeline {
        seats.extend(super::agents(timeline));
        if let Some(selected) = (show.seat)() {
            seats.retain(|&seat, _| seat == selected);
        }
    }
    rsx! {
        div { class: "opening-seats",
            if seats.is_empty() {
                p { "No opening analysis available yet." }
            }
            for (seat, name) in seats {
                section { key: "{seat}", class: "opening-seat", style: "--seat: var(--seat-{seat % 6})",
                    h3 { class: "trace-agent", span { class: "seat-dot" } "P{seat + 1} · {name}" }
                    {opening(notes, seat, timeline.as_deref())}
                }
            }
        }
    }
}

fn opening(notes: &Notes, seat: u8, timeline: Option<&Timeline>) -> Element {
    let plan = notes
        .of(seat, NoteKind::Plan)
        .next()
        .map(|n| n.text.as_str());
    let reply = notes
        .opening_reply(seat)
        .filter(|text| Some(text.as_ref()) != plan);
    let reports: Vec<_> = notes
        .evaluations
        .iter()
        .filter(|r| r.seat == seat && r.turn.is_none())
        .collect();
    let thoughts = timeline.map(|t| reasoning(t, seat)).unwrap_or_default();
    let longest = plan
        .into_iter()
        .chain(reply.as_deref())
        .chain(reports.iter().map(|r| r.text.as_str()))
        .map(str::len)
        .max();
    let expand = thoughts.iter().map(|s| s.len()).sum::<usize>() > longest.unwrap_or_default();
    rsx! {
        if let Some(plan) = plan {
            h4 { "Opening plan" }
            {analyst::sheet(plan)}
        }
        if let Some(reply) = reply {
            h4 { "Opening remarks" }
            {analyst::sheet(&reply)}
        }
        for report in &reports {
            {analyst::evaluation(report, "Analyst")}
        }
        if !thoughts.is_empty() {
            details { open: expand,
                summary { "Opening reasoning summary" }
                for text in thoughts {
                    {analyst::sheet(text)}
                }
            }
        } else if longest.is_none() {
            p { "No opening analysis recorded for this seat yet." }
        }
    }
}
