//! The event's cross-table and the schedule. Standings move, but the two sides
//! of each meeting stay in the same order as on its series page.

use super::{Fieldset, Oval, SeatIcon, Shown, clock, day, points, use_series};
use crate::api;
use crate::app::Route;
use dioxus::prelude::*;
use dominion_protocol::lobby::HouseModel;
use dominion_protocol::round_robin::{
    Meeting, Pairing, RoundRobinStage, RoundRobinSummary, RoundRobinView,
};
use dominion_protocol::series::SeriesStage;

fn status(s: &RoundRobinSummary) -> String {
    match s.stage {
        RoundRobinStage::Running => format!("Round {} of {}", s.round, s.total_rounds),
        RoundRobinStage::Finished => "Finished".into(),
        RoundRobinStage::Cancelled => "Cancelled".into(),
    }
}

fn progress(s: &RoundRobinSummary) -> String {
    if s.stage == RoundRobinStage::Finished {
        return format!("{} rounds, {} meetings", s.total_rounds, s.completed);
    }
    let n = s.contestants.len();
    format!("{} of {} meetings finished", s.completed, n * (n - 1) / 2)
}

fn field(s: &RoundRobinSummary, models: &[HouseModel]) -> Vec<Shown> {
    s.contestants.iter().map(|c| Shown::of(models, c)).collect()
}

#[component]
pub(super) fn Lines(models: Vec<HouseModel>) -> Element {
    let list = use_series(api::round_robins);
    rsx! {
        div { class: "lb-list lb-history-list",
            match &*list.read() {
                None => rsx! {},
                Some(Err(e)) => rsx! { p { class: "lb-error", "{e.message}" } },
                Some(Ok(l)) if l.round_robins.is_empty() => rsx! {
                    p { class: "lb-note", "No round robins yet." }
                },
                Some(Ok(l)) => rsx! {
                    for s in &l.round_robins {
                        Link { key: "{s.id}", class: "lb-series-line lb-robin-line",
                            to: Route::RoundRobin { id: s.id.clone() },
                            strong {
                                "Round robin {s.id}"
                                span {
                                    if s.stage == RoundRobinStage::Running {
                                        span { class: "lb-series-dot", "aria-hidden": "true" }
                                    }
                                    "{status(s)}"
                                }
                            }
                            span { class: "lb-robin-entrants",
                                for (i, player) in field(s, &models).iter().enumerate() {
                                    span { key: "{i}", title: "{player.coaching}",
                                        SeatIcon { played_by: player.played_by.clone() }
                                        "{player.name}"
                                    }
                                }
                            }
                            span { class: "lb-caption", "{progress(s)}" }
                            span { class: "lb-caption",
                                "{day(s.created)} at {clock(s.created)}"
                                if let Some(host) = &s.host { ", started by {host}" }
                            }
                        }
                    }
                },
            }
        }
    }
}

#[component]
pub(super) fn Page(id: String, models: Vec<HouseModel>) -> Element {
    let view = use_series(move || {
        let id = id.clone();
        async move { api::round_robin(&id).await }
    });
    rsx! {
        div { class: "lb-robin",
            Link { class: "lb-match-back", to: Route::RoundRobins {}, "All round robins" }
            match &*view.read() {
                None => rsx! { p { "Loading standings…" } },
                Some(Err(e)) => rsx! { p { class: "lb-error", "{e.message}" } },
                Some(Ok(v)) => rsx! { Event { view: v.clone(), players: field(&v.summary, &models) } },
            }
        }
    }
}

#[component]
fn Event(view: RoundRobinView, players: Vec<Shown>) -> Element {
    let s = &view.summary;
    let mut picked = use_signal(|| None::<usize>);
    let mut by_opponent = use_signal(|| false);
    let round = picked().unwrap_or(s.round);
    let schedule = &view.rounds[round - 1];
    let rules = &s.settings;
    let names = super::names(&players);
    let leaders: Vec<_> = view
        .standings
        .iter()
        .take_while(|r| r.rank == 1)
        .map(|r| names[r.contestant].as_str())
        .collect();
    rsx! {
        header { class: "lb-robin-head", "data-round-robin": "{s.id}",
            div {
                h1 { "Round robin {s.id}" }
                p { role: "status",
                    if s.stage == RoundRobinStage::Running {
                        span { class: "lb-series-dot", "aria-hidden": "true" }
                    }
                    "{status(s)}. {progress(s)}."
                }
            }
            if s.stage == RoundRobinStage::Finished {
                p { class: "lb-robin-winners",
                    if leaders.len() == 1 { "{leaders[0]} won" }
                    else { "Shared first place — {leaders.join(\", \")}" }
                }
            }
        }
        div { class: "lb-robin-layout",
            Fieldset { title: "Standings", class: "lb-robin-board",
                "data-by-opponent": "{by_opponent}",
                after_title: rsx! {
                    span { class: "lb-robin-toggle",
                        Oval { active: by_opponent(), onclick: move |_| by_opponent.toggle(), "By opponent" }
                    }
                },
                div { class: "lb-robin-scroll", tabindex: "0", role: "region", "aria-label": "Standings and results by opponent",
                    table {
                        thead { tr {
                            th { scope: "col", "Contestant" }
                            th { scope: "col", class: "lb-robin-stat", "Points" }
                            th { scope: "col", class: "lb-robin-stat", "Games" }
                            for row in &view.standings {
                                th { key: "{row.contestant}", scope: "col", class: "lb-robin-column", title: "{names[row.contestant]}",
                                    span { "{names[row.contestant]}" }
                                }
                            }
                        } }
                        tbody {
                            for row in &view.standings {
                                tr { key: "{row.contestant}",
                                    "data-first": row.rank == 1 && s.completed > 0,
                                    th { scope: "row",
                                        div { class: "lb-robin-player",
                                            b { if s.completed > 0 { "{row.rank}" } else { "–" } }
                                            SeatIcon { played_by: players[row.contestant].played_by.clone() }
                                            div {
                                                span { "{players[row.contestant].name}" }
                                                small { "{players[row.contestant].coaching}" }
                                                if row.head_to_head > 0.0 {
                                                    small { "{points(row.head_to_head)} head-to-head" }
                                                }
                                            }
                                        }
                                    }
                                    td { class: "lb-robin-stat lb-robin-total", "{points(row.points)}" }
                                    td { class: "lb-robin-stat", "{row.played}" }
                                    for opponent in &view.standings {
                                        td { key: "{opponent.contestant}", class: "lb-robin-cell",
                                            {square(&view, &names, row.contestant, opponent.contestant)}
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                p { class: "lb-note",
                    span { class: "lb-robin-guide", "Read scores across each row. " }
                    "A win earns 1 point and a tie ½. Tied contestants are ranked by points against each other, then share the place."
                }
            }
            Fieldset { title: "Schedule", class: "lb-robin-schedule",
                div { class: "lb-robin-rounds", role: "group", "aria-label": "Event round",
                    for i in 1..=s.total_rounds {
                        button { key: "{i}",
                            "aria-label": "Round {i}",
                            "aria-pressed": round == i,
                            "aria-current": (s.round == i && s.stage == RoundRobinStage::Running).then_some("step"),
                            onclick: {
                                let current = s.round;
                                move |_| picked.set((i != current).then_some(i))
                            },
                            "{i}"
                        }
                    }
                }
                h3 { "Round {round}" }
                for (i, pair) in schedule.pairings.iter().enumerate() {
                    div { key: "{round}-{i}",
                        {pairing(pair, &players, s.stage)}
                    }
                }
                if let Some(bye) = schedule.bye {
                    p { class: "lb-note", "{names[bye]} has a bye." }
                }
                if let Some(work) = super::at_work(&names, &view.studying).filter(|_| round == s.round) {
                    p { class: "lb-note", role: "status", "{work}" }
                }
            }
        }
        footer { class: "lb-robin-foot",
            div {
                p {
                    "{rules.games_per_meeting} games per meeting. Each coach chooses half the kingdoms. The picker goes second."
                }
                p {
                    "Coaches can scout completed rounds. Players’ clock {rules.clock.label()}."
                }
                p {
                    "{day(s.created)} at {clock(s.created)}"
                    if let Some(host) = &s.host { ", started by {host}" }
                }
                if rules.downtime && s.stage != RoundRobinStage::Running {
                    p { Link { to: Route::Coaches { id: s.id.clone() }, "What the coaches did between meetings" } }
                }
            }
            if view.manage { Cancel { id: s.id.clone() } }
        }
    }
}

fn square(v: &RoundRobinView, names: &[String], row: usize, column: usize) -> Element {
    if row == column {
        return rsx! { span { class: "lb-robin-self", "aria-hidden": "true" } };
    }
    let Some((round, pair)) = v.rounds.iter().enumerate().find_map(|(i, r)| {
        r.pairings
            .iter()
            .find(|p| p.contestants.contains(&row) && p.contestants.contains(&column))
            .map(|p| (i + 1, p))
    }) else {
        return rsx! {};
    };
    let label = format!("{} against {}, round {round}", names[row], names[column]);
    let Some(m) = &pair.series else {
        return rsx! { span { class: "lb-robin-future", title: "{label}",
            if v.summary.stage == RoundRobinStage::Cancelled { "–" } else { "R{round}" }
        } };
    };
    let side = usize::from(pair.contestants[1] == row);
    let (a, b) = (m.score[side], m.score[1 - side]);
    let result = match m.stage {
        SeriesStage::Cancelled => "cancelled",
        SeriesStage::Finished if a > b => "win",
        SeriesStage::Finished if b > a => "loss",
        SeriesStage::Finished => "draw",
        _ => "live",
    };
    let score = if m.stage.running() && m.games.is_empty() {
        "Live".into()
    } else if m.stage == SeriesStage::Cancelled {
        "Ended".into()
    } else {
        format!("{}–{}", points(a), points(b))
    };
    let title = format!("{label}, {score}. Open series {}", m.id);
    rsx! {
        Link { to: Route::Series { id: m.id.clone() }, title: "{title}", "aria-label": "{title}",
            "data-result": result, "{score}"
        }
    }
}

fn phase(m: &Meeting) -> &str {
    match m.stage {
        SeriesStage::Pick => "Choosing kingdoms",
        SeriesStage::Respond => "Writing briefs",
        SeriesStage::Play => "Playing",
        SeriesStage::Finished => "Finished",
        SeriesStage::Cancelled => "Cancelled",
    }
}

fn pairing(pair: &Pairing, players: &[Shown], stage: RoundRobinStage) -> Element {
    let content = rsx! {
        for (side, &i) in pair.contestants.iter().enumerate() {
            span { key: "{i}", class: "lb-series-side",
                SeatIcon { played_by: players[i].played_by.clone() }
                span { class: "lb-robin-identity",
                    "{players[i].name}"
                    small { "{players[i].coaching}" }
                }
                if let Some(m) = &pair.series {
                    span { class: "lb-series-points", "{points(m.score[side])}" }
                }
            }
        }
        if let Some(m) = &pair.series {
            span { class: "lb-caption",
                if m.stage.running() {
                    span { class: "lb-series-dot", "aria-hidden": "true" }
                }
                "{phase(m)}"
                if let Some(reason) = &m.waiting { " — {reason}" }
            }
        }
    };
    match &pair.series {
        Some(m) => rsx! {
            Link { class: "lb-series-line", to: Route::Series { id: m.id.clone() },
                "data-meeting": "{m.id}", {content}
            }
        },
        None => rsx! {
            div { class: "lb-series-line",
                {content}
                span { class: "lb-caption",
                    if stage == RoundRobinStage::Cancelled { "Cancelled" } else { "Upcoming" }
                }
            }
        },
    }
}

#[component]
fn Cancel(id: String) -> Element {
    let mut sure = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    rsx! {
        div { class: "lb-robin-cancel",
            if sure() {
                p { "Stop all active meetings? Finished meetings keep their ratings." }
                button { class: "lb-button lb-stone", disabled: busy(), onclick: move |_| sure.set(false), "Keep playing" }
            }
            button { class: "lb-button lb-copper", "data-action": "cancel-round-robin", disabled: busy(),
                onclick: move |_| {
                    if !sure() {
                        sure.set(true);
                        return;
                    }
                    let id = id.clone();
                    busy.set(true);
                    spawn(async move {
                        if let Err(e) = api::cancel_round_robin(&id).await {
                            error.set(e.message);
                        }
                        busy.set(false);
                        sure.set(false);
                    });
                },
                if sure() { "Stop all meetings" } else { "Cancel round robin" }
            }
            if !error().is_empty() { p { class: "lb-error", role: "alert", "{error}" } }
        }
    }
}
