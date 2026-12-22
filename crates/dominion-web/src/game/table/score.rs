//! The VP windows: where a player's points come from, beside their bar (shown while the
//! pointer is over the bar's VP shield, kept open by a click on it), and every player's
//! side by side.

use super::layout::{Geometry, Rect};
use super::pieces::{TableCard, seat_class};
use super::{Composition, Popup, use_table};
use crate::app::use_cards;
use crate::card::CardSize;
use crate::game::board::{Board, PlayerEntry};
use crate::game::score::{Breakdown, ESTIMATE, Line, Source, UNATTRIBUTED, breakdown, sources};
use dioxus::prelude::*;
use std::rc::Rc;

fn popup(title: String, composition: Composition) -> Popup {
    Popup {
        title,
        stacks: vec![],
        unknown: 0,
        note: None,
        composition: Some(composition),
        played: false,
        heading: None,
    }
}

pub fn score_popup(p: &PlayerEntry) -> Popup {
    popup(
        format!("{}: Victory points", p.name),
        Composition::Score(p.seat),
    )
}

pub fn scores_popup() -> Popup {
    popup("Victory points".into(), Composition::Scores)
}

fn bar_of(board: &Board, g: &Geometry, seat: u8) -> Option<Rect> {
    if board.front().is_some_and(|p| p.seat == seat) {
        return Some(g.your_bar);
    }
    (board.others().iter().zip(&g.opponent_bars))
        .find(|(o, _)| o.seat == seat)
        .map(|(_, r)| *r)
}

/// What scores: a card with how many of it, or what the points are in words.
#[component]
fn What(source: Source, count: u32) -> Element {
    match source {
        Source::Card(card) => rsx! {
            TableCard { name: card, size: CardSize::Micro, count: (count > 0).then_some(count) }
        },
        Source::Tokens => rsx! { span { class: "dt-vpw-words", "VP tokens" } },
        Source::Unattributed => rsx! { span { class: "dt-vpw-words", "{UNATTRIBUTED}" } },
    }
}

#[component]
fn Shield(vp: i32, #[props(default)] total: bool) -> Element {
    rsx! {
        span {
            class: "dt-vpw-shield",
            class: if total { "dt-vpw-total" },
            class: if vp < 0 { "dt-vpw-neg" },
            "{vp}"
        }
    }
}

/// One player's VP, line by line, beside their bar.
#[component]
pub fn ScoreWindow(board: Rc<Board>, g: Rc<Geometry>, seat: u8) -> Element {
    let ctx = use_table();
    let cards = use_cards();
    let Some(p) = board.players().find(|p| p.seat == seat) else {
        return rsx! {};
    };
    let (Some(total), Some(bar)) = (p.vp, bar_of(&board, &g, seat)) else {
        return rsx! {};
    };
    let Breakdown { lines, exact } = breakdown(p, total, &cards, &board.landscapes);
    let kept = ctx.popup.read().as_ref().is_some_and(|(_, kept)| *kept);
    let several = board.players().count() > 1;
    // Beside the bar, growing down from an upper bar and up from a lower one.
    let height = 100.0 * g.vh;
    let place = if bar.y + bar.h / 2.0 < height / 2.0 {
        format!("top:{:.1}px;", bar.y)
    } else {
        format!("bottom:{:.1}px;", g.side.bottom() - bar.bottom())
    };
    rsx! {
        div {
            class: "dt-vpw {seat_class(seat)}",
            style: "left:{bar.right() + 0.8 * g.vh:.1}px;{place}",
            role: "dialog",
            "aria-label": "{p.name}'s Victory points",
            "data-score": "{seat}",
            onclick: move |e| e.stop_propagation(),
            div { class: "dt-vpw-head",
                span { class: "dt-vpw-name", "{p.name}" }
                Shield { vp: total, total: true }
            }
            div { class: "dt-vpw-lines",
                for Line { source, count, vp } in lines {
                    div { key: "{source:?}", class: "dt-vpw-line",
                        div { class: "dt-vpw-what", What { source, count } }
                        div { class: "dt-score-gold" }
                        Shield { vp }
                    }
                }
            }
            if !exact {
                p { class: "dt-vpw-note", "{ESTIMATE}" }
            }
            if kept {
                div { class: "dt-vpw-foot",
                    if several {
                        button {
                            class: "dt-composition-tab", "data-action": "all-scores",
                            onclick: move |_| ctx.open(scores_popup()),
                            "All players"
                        }
                    }
                    button { class: "dt-composition-x", "data-close": "popup", onclick: move |_| ctx.close(), "✕" }
                }
            }
        }
    }
}

/// Every player's VP side by side: a row per source, a column per player.
#[component]
pub fn AllScores(board: Rc<Board>) -> Element {
    let ctx = use_table();
    let cards = use_cards();
    let players: Vec<(&PlayerEntry, i32, Breakdown)> = (board.players())
        .filter_map(|p| Some((p, p.vp?, breakdown(p, p.vp?, &cards, &board.landscapes))))
        .collect();
    let all: Vec<Breakdown> = players.iter().map(|(_, _, b)| b.clone()).collect();
    let rows = sources(&all);
    let exact = all.iter().all(|b| b.exact);
    let n = players.len();
    rsx! {
        div {
            class: "dt-composition dt-scores",
            style: "width: min(calc({22 + 15 * n} * var(--vh)), 94%);",
            role: "dialog",
            "aria-label": "Victory points",
            onclick: move |e| e.stop_propagation(),
            div { class: "dt-composition-head",
                span { "Victory points" }
                div { class: "dt-composition-actions",
                    button { class: "dt-composition-x", "data-close": "popup", onclick: move |_| ctx.close(), "✕" }
                }
            }
            div { class: "dt-composition-body",
                div {
                    class: "dt-scores-grid",
                    style: "grid-template-columns: calc(18 * var(--vh)) repeat({n}, 1fr);",
                    div {}
                    for (p, total, _) in players.iter() {
                        div { key: "{p.seat}", class: "dt-scores-player {seat_class(p.seat)}", "data-seat": "{p.seat}",
                            span { class: "dt-vpw-name", "{p.name}" }
                            Shield { vp: *total, total: true }
                        }
                    }
                    for source in rows {
                        div { key: "{source:?}", class: "dt-vpw-what",
                            What { source: source.clone(), count: 0 }
                        }
                        for (p, _, b) in players.iter() {
                            div { key: "{source:?}{p.seat}", class: "dt-scores-cell",
                                if let Some(line) = b.line(&source) {
                                    if line.count > 0 && matches!(source, Source::Card(_)) {
                                        span { class: "dt-scores-n", "{line.count} ×" }
                                    }
                                    Shield { vp: line.vp }
                                }
                            }
                        }
                    }
                }
                if !exact {
                    p { class: "dt-vpw-note", "{ESTIMATE}" }
                }
            }
        }
    }
}
