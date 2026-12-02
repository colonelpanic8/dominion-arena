//! The Leaderboard tab's dominion.games pane: dominion.games' own leaderboard, read
//! through this server's official accounts.

use super::who::Face;
use super::{Oval, clock};
use crate::api;
use dioxus::prelude::*;
use dominion_protocol::api::{OnlineLeader, OnlineLeaderboard, OnlineRatingType};
use dominion_protocol::lobby::PlayedBy;

#[component]
pub fn OnlineBoard() -> Element {
    let mut blitz = use_signal(|| false);
    let mut three = use_signal(|| false);
    let board = use_resource(move || {
        let kind = match (three(), blitz()) {
            (false, false) => OnlineRatingType::TwoPlayer,
            (true, false) => OnlineRatingType::ThreePlayer,
            (false, true) => OnlineRatingType::TwoPlayerBlitz,
            (true, true) => OnlineRatingType::ThreePlayerBlitz,
        };
        async move { api::online_leaderboard(kind).await }
    });
    rsx! {
        div { class: "lb-history-filters",
            div { class: "lb-multibutton",
                for (b, label) in [(false, "Standard"), (true, "Blitz")] {
                    Oval { key: "{label}", active: blitz() == b, onclick: move |_| blitz.set(b), "{label}" }
                }
            }
            div { class: "lb-multibutton",
                for (t, label) in [(false, "2 players"), (true, "3 players")] {
                    Oval { key: "{label}", active: three() == t, onclick: move |_| three.set(t), "{label}" }
                }
            }
        }
        match &*board.read() {
            None => rsx! {},
            Some(Err(e)) => rsx! { p { class: "lb-error", "{e.message}" } },
            Some(Ok(b)) => rsx! { Standings { board: b.clone() } },
        }
    }
}

#[component]
fn Standings(board: OnlineLeaderboard) -> Element {
    let line = "lb-board-line lb-board-online";
    let scale = Scale::of(&board.players);
    let at = clock(board.fetched);
    rsx! {
        div { class: "{line} lb-board-head lb-list-head",
            span { class: "lb-board-rank", "#" }
            span { "Player" }
            span { class: "lb-board-rating", "Skill" }
            span { class: "lb-board-num", "Level" }
            span { class: "lb-board-num", "Games" }
            span { class: "lb-board-num", "W–L–T" }
            span { class: "lb-board-num", "Win rate" }
        }
        div { class: "lb-list lb-board-list",
            if board.players.is_empty() {
                p { class: "lb-note", "dominion.games listed nobody on this leaderboard." }
            }
            for p in board.players.iter() {
                Standing { key: "{p.name}", leader: p.clone(), class: line, scale }
            }
        }
        p { class: "lb-board-foot",
            "dominion.games' own leaderboard"
            if !at.is_empty() { " as of {at}" }
            ", read through this server's official account. Skill is Glicko-2's mu on dominion.games' scale: the thick bar spans it ± its deviation, the thin line ± twice it. Level and its change since the last rating period are as dominion.games shows them."
        }
    }
}

/// The span of skills the bars are drawn on: every skill ± twice its deviation.
#[derive(Clone, Copy, PartialEq)]
struct Scale {
    lo: f64,
    hi: f64,
}

impl Scale {
    fn of(players: &[OnlineLeader]) -> Scale {
        let (lo, hi) = (players.iter()).fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            (
                lo.min(p.skill - 2.0 * p.deviation),
                hi.max(p.skill + 2.0 * p.deviation),
            )
        });
        if lo < hi {
            Scale { lo, hi }
        } else {
            Scale { lo: 0.0, hi: 1.0 }
        }
    }

    fn at(self, skill: f64) -> f64 {
        ((skill - self.lo) / (self.hi - self.lo) * 100.0).clamp(0.0, 100.0)
    }
}

/// A level as dominion.games shows it: truncated to one decimal.
fn level(level: f64) -> String {
    format!("{:.1}", (level * 10.0 + 1e-6).floor() / 10.0)
}

/// The level's change as dominion.games shows it: none unless it changed the whole level
/// and shows at one decimal.
fn trend(level: f64, change: f64) -> Option<f64> {
    let whole = level.floor() != (level - change).floor();
    (whole && format!("{:.1}", change.abs()) != "0.0").then_some(change)
}

#[component]
fn Standing(leader: OnlineLeader, class: &'static str, scale: Scale) -> Element {
    let place = match leader.rank {
        Some(1) => "lb-board-rank first",
        Some(2) => "lb-board-rank second",
        Some(3) => "lb-board-rank third",
        _ => "lb-board-rank",
    };
    let rank = leader.rank.map_or("—".to_string(), |r| r.to_string());
    let (s, d) = (leader.skill, leader.deviation);
    let bar = |lo: f64, hi: f64| {
        let (lo, hi) = (scale.at(lo), scale.at(hi));
        format!("left: {lo:.2}%; width: {:.2}%", hi - lo)
    };
    let (outer, inner) = (bar(s - 2.0 * d, s + 2.0 * d), bar(s - d, s + d));
    let tick = format!("left: {:.2}%", scale.at(s));
    let played = leader.wins + leader.losses + leader.ties;
    let win_rate = (played > 0).then(|| (leader.wins as f64 / played as f64 * 100.0).round());
    let trend = trend(leader.level, leader.level_change);
    rsx! {
        div {
            class: "{class} lb-board-player",
            title: "{leader.name}",
            "data-leader": "{leader.name}",
            span { class: place, "{rank}" }
            span { class: "lb-board-who",
                Face { user: None, played_by: Some(PlayedBy::Official), size: "calc(4.4 * var(--lu))" }
                span { class: "lb-board-text",
                    span { class: "lb-board-name",
                        span { class: "lb-board-title", "{leader.name}" }
                    }
                    if leader.hosted {
                        span { class: "lb-caption lb-board-caption", "This server's official account" }
                    }
                }
            }
            span { class: "lb-board-rating", title: "{s:.2} ± {d:.2}",
                span { class: "lb-board-score", "{s:.1}" span { class: "lb-board-dev", " ± {d:.1}" } }
                span { class: "lb-board-bar",
                    span { class: "lb-board-whisker", style: outer }
                    span { class: "lb-board-span", style: inner }
                    span { class: "lb-board-tick", style: tick }
                }
            }
            span { class: "lb-board-num lb-board-level",
                {level(leader.level)}
                if let Some(t) = trend {
                    span { class: if t > 0.0 { "lb-board-trend up" } else { "lb-board-trend down" },
                        if t > 0.0 { " ▲ {t.abs():.1}" } else { " ▼ {t.abs():.1}" }
                    }
                }
            }
            span { class: "lb-board-num", "{leader.games}" }
            span { class: "lb-board-num", "{leader.wins}–{leader.losses}–{leader.ties}" }
            span { class: "lb-board-num lb-board-rate",
                if let Some(w) = win_rate { "{w}%" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_and_trend_as_dominion_games_shows_them() {
        assert_eq!(level(41.99), "41.9");
        assert_eq!(level(42.0), "42.0");
        assert_eq!(trend(42.3, 0.5), Some(0.5));
        assert_eq!(trend(42.3, 0.2), None);
        assert_eq!(trend(42.03, 0.04), None);
        assert_eq!(trend(41.8, -0.4), Some(-0.4));
    }
}
