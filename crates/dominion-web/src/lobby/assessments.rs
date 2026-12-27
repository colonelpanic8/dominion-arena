//! How the models in a running game judge their own games, on the Tables tab: a gauge on
//! each model's seat, and with its cards, every model's judgements across the turns on
//! one chart and what each said with its latest.

use crate::notes::Standing;
use dioxus::prelude::*;
use dominion_protocol::transcript::SeatAssessments;

/// A seat's latest judgement: what it said, and the turn it is from.
pub fn latest(said: &SeatAssessments) -> Option<(Standing, u32)> {
    let last = said.history.last()?;
    Some((Standing::parse(&last.standing)?, last.turn))
}

/// A judgement as a diamond on a rail: in the middle when even, to the right the further
/// ahead the model thinks it is, to the left the further behind.
#[component]
pub fn Lean(standing: Standing, turn: u32) -> Element {
    let said = format!("Thinks it is {} (turn {turn})", standing.word());
    let said = match standing {
        Standing::Unclear => format!("Finds the game unclear (turn {turn})"),
        _ => said,
    };
    let lean = f64::from(standing.level().unwrap_or(0)) / 3.0;
    rsx! {
        span {
            class: "lb-lean {standing.class()}",
            role: "img",
            "aria-label": "{said}",
            "data-standing": "{standing.word()}",
            style: "--lean: {lean:.3}",
        }
    }
}

/// The height of one level's band, in the chart's 100 units.
const BAND: f64 = 100.0 / 7.0;

/// How far apart, in the same units, the lines of seats that agree are drawn.
const APART: f64 = 3.0;

/// A seat's judgements as points of the chart, in its 100 by 100 units: each in the middle
/// of its turn, the game being in turn `now`. One that places the game nowhere has none.
pub fn points(said: &SeatAssessments, now: u32, nudge: f64) -> Vec<(f64, f64)> {
    let point = |turn: u32, level: i8| {
        let x = (f64::from(turn.max(1)) - 0.5) / f64::from(now.max(1)) * 100.0;
        (x, 50.0 - BAND * f64::from(level) + nudge)
    };
    (said.history.iter())
        .filter_map(|h| Some(point(h.turn, Standing::parse(&h.standing)?.level()?)))
        .collect()
}

/// Every model's judgements of one game, with each seat's `names`; `turn` is the one the
/// game is in, where known.
#[component]
pub fn Outlook(said: Vec<SeatAssessments>, names: Vec<String>, turn: Option<u32>) -> Element {
    let judged = said.iter().flat_map(|s| &s.history).map(|h| h.turn).max();
    let now = turn.max(judged).unwrap_or(1).max(1);
    let middle = (said.len() as f64 - 1.0) / 2.0;
    let lines: Vec<(u8, Vec<(f64, f64)>)> = (said.iter().enumerate())
        .map(|(i, s)| (s.seat, points(s, now, (i as f64 - middle) * APART)))
        .filter(|(_, points)| !points.is_empty())
        .collect();
    let heading = match said.len() {
        1 => "How the model rates its own game",
        _ => "How the models rate their own games",
    };
    rsx! {
        section { class: "lb-outlook",
            div { class: "lb-deck-peek-what", "{heading}" }
            if !lines.is_empty() {
                figure { class: "lb-outlook-chart", "aria-hidden": "true",
                    div { class: "lb-outlook-levels",
                        span { "far ahead" }
                        span { "even" }
                        span { "far behind" }
                    }
                    div { class: "lb-outlook-plot",
                        svg { "viewBox": "0 0 100 100", "preserveAspectRatio": "none",
                            for level in Standing::LEVELS.into_iter().filter(|l| *l != Standing::Even) {
                                rect { key: "{level.word()}", class: "standing-band {level.class()}",
                                    x: "0", width: "100", height: "{BAND:.2}",
                                    y: "{50.0 - BAND * (f64::from(level.level().unwrap_or(0)) + 0.5):.2}" }
                            }
                            line { class: "standing-even-line", x1: "0", y1: "50", x2: "100", y2: "50" }
                            for (seat, points) in lines.iter() {
                                polyline { key: "{seat}", stroke: "var(--seat-{seat % 6})",
                                    points: (points.iter())
                                        .map(|(x, y)| format!("{x:.2},{y:.2}"))
                                        .collect::<Vec<_>>()
                                        .join(" ") }
                            }
                        }
                        for (seat, (x, y)) in lines.iter().filter_map(|(s, p)| Some((*s, *p.last()?))) {
                            span { key: "{seat}", class: "lb-outlook-now",
                                style: "left: {x:.2}%; top: {y:.2}%; background: var(--seat-{seat % 6})" }
                        }
                    }
                    div { class: "lb-outlook-turns",
                        span { "Turn 1" }
                        if now > 1 { span { "Turn {now}" } }
                    }
                }
            }
            for s in said.iter() {
                if let Some((standing, at)) = latest(s) {
                    div { key: "{s.seat}", class: "lb-outlook-seat", "data-seat": "{s.seat}",
                        style: "--seat: var(--seat-{s.seat % 6})",
                        header {
                            b { {names.get(s.seat as usize).cloned().unwrap_or_default()} }
                            span { class: "standing {standing.class()}", "{standing.word()}" }
                            span { class: "lb-outlook-when", "turn {at}" }
                        }
                        if !s.read.is_empty() { p { "{s.read}" } }
                    }
                }
            }
        }
    }
}
