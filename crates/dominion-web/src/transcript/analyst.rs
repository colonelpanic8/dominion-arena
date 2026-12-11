use crate::notes::AnalystReport;
use dioxus::prelude::*;
use dominion_protocol::transcript::EvaluationStatus;

pub(super) fn title(turn: Option<u64>) -> String {
    turn.map_or_else(
        || "Opening evaluation".into(),
        |n| format!("Turn {n} update"),
    )
}

pub(super) fn status(delivery: EvaluationStatus, seat: u8) -> String {
    let player = u16::from(seat) + 1;
    match delivery {
        EvaluationStatus::Writing => "Writing…".into(),
        EvaluationStatus::NoReply => "No reply".into(),
        EvaluationStatus::NoChange => "No change".into(),
        EvaluationStatus::Delivered => format!("Advice given to P{player}"),
        EvaluationStatus::NotSent => format!("Advice not given to P{player}"),
        EvaluationStatus::Stale => format!("Advice withheld from P{player} · position changed"),
    }
}

fn mark(delivery: EvaluationStatus) -> &'static str {
    match delivery {
        EvaluationStatus::Delivered => "given",
        EvaluationStatus::NoChange => "nochange",
        EvaluationStatus::NoReply => "noreply",
        EvaluationStatus::Stale | EvaluationStatus::NotSent => "withheld",
        EvaluationStatus::Writing => "writing",
    }
}

fn body(report: &AnalystReport) -> &str {
    let text = report.text.trim();
    let text = text.strip_prefix("STRATEGY NOTE:").unwrap_or(text).trim();
    if report.delivery() == EvaluationStatus::NoChange
        && text.trim_end_matches(['.', '!']) == "NO CHANGE"
    {
        ""
    } else {
        text
    }
}

pub(super) fn sheet(text: &str) -> Element {
    rsx! {
        div { class: "analyst-text",
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                p { {emphasis(line)} }
            }
        }
    }
}

fn emphasis(mut text: &str) -> Element {
    let mut spans = Vec::new();
    while let Some((plain, tail)) = text.split_once("**") {
        let Some((bold, rest)) = tail.split_once("**") else {
            break;
        };
        spans.push(rsx! { "{plain}" b { "{bold}" } });
        text = rest;
    }
    rsx! { for span in spans { {span} } "{text}" }
}

fn byline(report: &AnalystReport) -> String {
    let by = report
        .analyst
        .as_deref()
        .unwrap_or("Archived player advice");
    match report.duration_ms {
        Some(ms) => format!("{by} · wrote for {}", super::took(ms)),
        None => by.into(),
    }
}

fn line(report: &AnalystReport) -> Element {
    let state = status(report.delivery(), report.seat);
    let writing = report.delivery() == EvaluationStatus::Writing;
    rsx! {
        p { class: "analyst-line", role: "status",
            span { class: if writing { "dot dot-model" } else { "dot" } }
            "{title(report.turn)} · {state}"
        }
    }
}

fn kind(r: &AnalystReport) -> &'static str {
    if r.turn.is_some() { "turn" } else { "opening" }
}

pub(super) fn evaluation(r: &AnalystReport, caption: &str) -> Element {
    if body(r).is_empty() {
        return line(r);
    }
    rsx! {
        article { class: "analyst-entry", "data-kind": kind(r), "data-status": mark(r.delivery()),
            header { b { class: "analyst-kind", "{title(r.turn)}" } span { class: "analyst-when", "{caption}" } }
            p { class: "analyst-status", span { class: "analyst-mark" } b { "{status(r.delivery(), r.seat)}" } }
            {sheet(body(r))}
            footer { class: "analyst-by", "{byline(r)}" }
        }
    }
}

/// The latest substantive evaluation stays open while the analyst works on another.
pub(super) fn evaluations(reports: &[AnalystReport], seat: u8) -> Element {
    let reports: Vec<_> = reports.iter().rev().filter(|r| r.seat == seat).collect();
    let Some(newest) = reports.first() else {
        return rsx! {};
    };
    let latest = reports.iter().position(|r| !body(r).is_empty());
    let earlier: Vec<_> = reports
        .iter()
        .enumerate()
        .filter_map(|(i, r)| (i != 0 && Some(i) != latest).then_some(*r))
        .collect();
    rsx! {
        section { class: "analyst", "aria-label": "Analyst evaluations",
            header { class: "analyst-head", b { "Analyst" } span { class: "analyst-by", "advising P{u16::from(seat) + 1}" } }
            if latest != Some(0) { {line(newest)} }
            if let Some(r) = latest.map(|i| reports[i]) {
                {evaluation(r, "Latest evaluation")}
            }
            if !earlier.is_empty() {
                span { class: "analyst-earlier-head", "Earlier" }
                ol { class: "analyst-earlier",
                    for r in earlier {
                        li { key: "{r.attempt}-{r.turn:?}", "data-kind": kind(r), "data-status": mark(r.delivery()),
                            if body(r).is_empty() {
                                span { class: "analyst-mark" } span { class: "analyst-kind", "{title(r.turn)}" }
                                span { class: "analyst-says", "{status(r.delivery(), seat)}" }
                            } else {
                                details {
                                    summary { span { class: "analyst-mark" } b { class: "analyst-kind", "{title(r.turn)}" }
                                        span { class: "analyst-says", "{status(r.delivery(), seat)}" }
                                        span { class: "analyst-peek", "{body(r).lines().next().unwrap_or_default()}" }
                                    }
                                    {sheet(body(r))}
                                    span { class: "analyst-by", "{byline(r)}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
