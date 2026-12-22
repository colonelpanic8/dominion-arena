//! Compare players by own turn, including turns where they gained nothing.
use super::Oval;
use dioxus::prelude::*;
use dominion_protocol::stats::{GameFlow, HISTORY_STYLES, SeatFlow};

#[derive(Clone, Copy, PartialEq)]
enum Metric {
    Gains,
    Coins,
    Actions,
    Trash,
    Vp,
    Net,
}
use Metric::*;

impl Metric {
    fn label(self) -> &'static str {
        match self {
            Gains => "Gains",
            Coins => "Coins",
            Actions => "Actions",
            Trash => "Trash",
            Vp => "VP",
            Net => "Net cards",
        }
    }

    fn note(self) -> &'static str {
        match self {
            Gains => {
                "Cards gained on own turns. Solid bars show purchases, stripes show other gains."
            }
            Coins => {
                "Most coins available at a Buy decision. The dashed line marks $8. A dash means no recorded decision."
            }
            Actions => "Actions played, including replays. The dashed line marks 6 Actions.",
            Trash => "Cards trashed on own turns, excluding cards from piles.",
            Vp => {
                "Positive printed VP gained and VP tokens earned. Variable scoring and losses are excluded."
            }
            Net => {
                "Change in cards in the player’s zones during their own turn, including returns and exchanges."
            }
        }
    }

    fn value(self, s: &SeatFlow, i: usize) -> Option<i32> {
        if self == Actions {
            return s.actions.get(i).map(|&x| x as i32);
        }
        let t = s.output.get(i)?;
        Some(match self {
            Gains => t.gained.len() as i32,
            Coins => t.coins? as i32,
            Trash => t.trashed as i32,
            Vp => t.vp as i32,
            Net => t.net?,
            Actions => unreachable!(),
        })
    }

    fn summary(self, s: &SeatFlow) -> String {
        let peak = (0..s.actions.len()).filter_map(|i| self.value(s, i)).max();
        let Some(peak) = peak else {
            return "No observations".into();
        };
        match self {
            Coins => {
                let first = s
                    .output
                    .iter()
                    .position(|t| t.coins.is_some_and(|c| c >= 8));
                first.map_or_else(
                    || format!("peak ${peak}"),
                    |i| format!("peak ${peak} · $8 on T{}", i + 1),
                )
            }
            Gains => {
                let n: usize = s.output.iter().map(|t| t.gained.len()).sum();
                format!("{n} own · {} off-turn · peak {peak}", s.off_turn_gains)
            }
            Actions => format!("{} · peak {peak}", s.pattern.label()),
            _ => format!(
                "{} total · peak {peak}",
                (0..s.actions.len())
                    .filter_map(|i| self.value(s, i))
                    .sum::<i32>()
            ),
        }
    }
}

fn turn_label(flow: &GameFlow, names: &[String], m: Metric, i: usize) -> String {
    let detail = names
        .iter()
        .zip(&flow.seats)
        .map(|(name, s)| {
            format!(
                "{name} {}",
                m.value(s, i)
                    .map_or_else(|| "unavailable".into(), |v| v.to_string())
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("Turn {}, {}, {detail}", i + 1, m.label())
}

fn readout(s: &SeatFlow, i: usize) -> String {
    let Some(t) = s.output.get(i) else {
        return "No turn".into();
    };
    let coins = t.coins.map_or_else(|| "—".to_owned(), |v| format!("${v}"));
    let cards = if t.gained.is_empty() {
        "No gains".into()
    } else {
        t.gained.join(", ")
    };
    let net = t.net.map_or_else(String::new, |v| format!(" · {v:+} net"));
    let buys = t
        .purchased
        .map_or_else(String::new, |n| format!(" · {n} bought"));
    format!(
        "{coins} · {} Actions · {} gained{buys} · {} trashed{net} · +{} VP — {cards}",
        s.actions[i],
        t.gained.len(),
        t.trashed,
        t.vp
    )
}

#[component]
pub(super) fn Turns(flow: GameFlow, names: Vec<String>) -> Element {
    let mut metric = use_signal(|| Gains);
    let mut picked = use_signal(|| None::<usize>);
    let m = metric();
    let n = flow
        .seats
        .iter()
        .map(|s| s.actions.len())
        .max()
        .unwrap_or_default();
    let values = |i| flow.seats.iter().filter_map(move |s| m.value(s, i));
    let selected =
        picked().unwrap_or_else(|| (0..n).max_by_key(|&i| values(i).max()).unwrap_or_default());
    let guide = match m {
        Coins => 8,
        Actions => 6,
        _ => 0,
    };
    let high = (0..n)
        .flat_map(values)
        .max()
        .unwrap_or_default()
        .max(guide)
        .max(1);
    let low = (0..n).flat_map(values).min().unwrap_or_default().min(0);
    let unit = 100. / f64::from(high - low);
    let base = f64::from(-low) * unit;
    let width = n * (flow.seats.len() * 7 + 8);
    let tags = flow
        .highlights
        .iter()
        .filter_map(|k| {
            HISTORY_STYLES
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| *v)
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let split = flow
        .seats
        .iter()
        .flat_map(|s| &s.output)
        .any(|t| t.purchased.is_some());
    rsx! {
        section { class: "lb-curve lb-turns",
            div { class: "lb-actions-head",
                strong { "{flow.matchup.map_or(\"Own turns\", |p| p.label())}" }
                span { class: "lb-actions-note", "{tags}" }
            }
            div { class: "lb-multibutton",
                for mode in [Gains, Coins, Actions, Trash, Vp, Net] {
                    if (0..n).any(|i| flow.seats.iter().any(|s| mode.value(s, i).is_some())) {
                        Oval {
                            active: mode == m,
                            onclick: move |_| {
                                metric.set(mode);
                                picked.set(None);
                            },
                            "{mode.label()}"
                        }
                    }
                }
            }
            div { class: "lb-turn-key",
                for (name, s) in names.iter().zip(&flow.seats) {
                    span { style: "--tone:var(--seat-{s.seat})",
                        b { "{name}" }
                        " · {m.summary(s)}"
                    }
                }
            }
            div { class: "lb-turn-scroll",
                div {
                    class: "lb-turn-plot",
                    style: "min-width:{width}px",
                    role: "group",
                    "aria-label": "{m.label()} by own turn",
                    for tick in [low, high] {
                        span {
                            class: "lb-turn-rule",
                            style: "bottom:{f64::from(tick-low)*unit}%",
                            "{tick}"
                        }
                    }
                    if low < 0 {
                        span { class: "lb-turn-rule", style: "bottom:{base}%", "0" }
                    }
                    if guide > 0 && guide != high {
                        span {
                            class: "lb-turn-rule guide",
                            style: "bottom:{base+f64::from(guide)*unit}%",
                            "{guide}"
                        }
                    }
                    for i in 0..n {
                        button {
                            class: "lb-turn-group",
                            "aria-pressed": selected == i,
                            "aria-label": turn_label(&flow, &names, m, i),
                            onmouseenter: move |_| picked.set(Some(i)),
                            onfocus: move |_| picked.set(Some(i)),
                            onclick: move |_| picked.set(Some(i)),
                            for s in &flow.seats {
                                span {
                                    class: "lb-turn-lane",
                                    style: "--tone:var(--seat-{s.seat})",
                                    if let Some(v) = m.value(s, i) {
                                        i {
                                            class: if m == Gains && s.output[i].purchased.is_none() { "unknown" } else { "" },
                                            style: "bottom:{base+f64::from(v.min(0))*unit}%;height:{f64::from(v.abs())*unit}%",
                                            if m == Gains && v > 0 && let Some(bought) = s.output[i].purchased {
                                                em { style: "height:{100.-100.*f64::from(bought.min(v as u32))/f64::from(v)}%" }
                                            }
                                        }
                                    } else if i < s.actions.len() {
                                        small { "–" }
                                    }
                                    if s.first_green == Some(i as u32 + 1) {
                                        b { title: "First Province or Colony", "◆" }
                                    }
                                }
                            }
                            small { class: "lb-turn-index", "{i+1}" }
                        }
                    }
                }
            }
            p { class: "lb-actions-note",
                if m == Gains && !split {
                    "Cards gained on own turns. Purchase breakdown unavailable."
                } else {
                    "{m.note()}"
                }
                " ◆ First Province or Colony."
            }
            div { class: "lb-turn-readout",
                strong { "T{selected+1}" }
                div {
                    for (name, s) in names.iter().zip(&flow.seats) {
                        div { style: "--tone:var(--seat-{s.seat})",
                            b { "{name} " }
                            "{readout(s,selected)}"
                        }
                    }
                }
            }
        }
    }
}
