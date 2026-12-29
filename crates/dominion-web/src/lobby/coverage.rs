//! The Leaderboard tab's Cards board: how much of each expansion the bots and agents play.

use super::Oval;
use super::leaderboard::{RANKED, Who};
use crate::api;
use crate::app::Route;
use dioxus::prelude::*;
use dominion_protocol::lobby::{CardCount, Expansion, PlayerCoverage, Ranked};

/// How much of an expansion somebody plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// Every Kingdom pile.
    All,
    /// Three quarters or more: it counts towards their card pools.
    Most,
    Some,
    None,
}

impl Support {
    pub fn of(plays: CardCount, all: CardCount) -> Support {
        match plays.piles {
            0 => Support::None,
            n if n >= all.piles => Support::All,
            _ if plays.is_enough_of(all) => Support::Most,
            _ => Support::Some,
        }
    }

    fn class(self) -> &'static str {
        match self {
            Support::All => "lb-cover-cell all",
            Support::Most => "lb-cover-cell most",
            Support::Some => "lb-cover-cell some",
            Support::None => "lb-cover-cell none",
        }
    }
}

/// The percentage of an expansion's Kingdom piles they play. Only all of it is 100 and only
/// none of it is 0.
pub fn share(plays: CardCount, all: CardCount) -> u32 {
    match Support::of(plays, all) {
        Support::All => 100,
        Support::None => 0,
        _ => (100 * plays.piles / all.piles).clamp(1, 99),
    }
}

/// "Renaissance: 25 of 25 Kingdom piles, 0 of 20 landscapes".
pub fn cell_title(expansion: &Expansion, plays: CardCount) -> String {
    let all = expansion.cards;
    let mut title = format!(
        "{}: {} of {} Kingdom piles",
        expansion.name, plays.piles, all.piles
    );
    if all.landscapes > 0 {
        title += &format!(", {} of {} landscapes", plays.landscapes, all.landscapes);
    }
    title
}

#[component]
pub fn CoverageBoard() -> Element {
    let mut only = use_signal(|| Ranked::Machines);
    let coverage = use_resource(api::card_coverage);
    let shown = move |p: &&PlayerCoverage| match only() {
        Ranked::Agents => p.agent.is_some(),
        Ranked::Bots => p.agent.is_none(),
        _ => true,
    };
    rsx! {
        div { class: "lb-history-filters lb-board-filters",
            div { class: "lb-multibutton", role: "group", "aria-label": "Players shown",
                for (r, label, title) in RANKED {
                    if let Some(r) = r.filter(|r| *r != Ranked::People) {
                        Oval {
                            key: "{label}",
                            active: only() == r,
                            title,
                            "data-ranked": "{label}",
                            onclick: move |_| only.set(r),
                            "{label}"
                        }
                    }
                }
            }
        }
        match &*coverage.read() {
            None => rsx! {},
            Some(Err(e)) => rsx! { p { class: "lb-error", "{e.message}" } },
            Some(Ok(c)) => rsx! {
                CoverageChart {
                    expansions: c.expansions.clone(),
                    players: c.players.iter().filter(shown).cloned().collect::<Vec<_>>(),
                }
            },
        }
    }
}

#[component]
fn CoverageChart(expansions: Vec<Expansion>, players: Vec<PlayerCoverage>) -> Element {
    let piles: u32 = expansions.iter().map(|e| e.cards.piles).sum();
    let columns = format!("--expansions: {}", expansions.len());
    rsx! {
        div { class: "lb-cover", style: columns,
            div { class: "lb-cover-line lb-board-head lb-list-head",
                span { "Player" }
                span { class: "lb-board-num", title: "Kingdom piles they play, of {piles}", "Piles" }
                span { class: "lb-board-num", title: "Expansions they play three quarters of or more", "Sets" }
                for e in expansions.iter() {
                    span { key: "{e.name}", class: "lb-cover-name", span { "{e.name}" } }
                }
            }
            div { class: "lb-list lb-board-list",
                if players.is_empty() {
                    p { class: "lb-note", "No rated bots or agents to show in this group." }
                }
                for p in players {
                    CoverageLine { key: "{p.user.name}", player: p, expansions: expansions.clone() }
                }
            }
        }
        p { class: "lb-board-foot",
            "The share of each expansion’s Kingdom piles a bot’s Allowed cards list has, or that an agent isn’t kept from. "
            strong { "All" }
            " is every pile. A gold edge marks three quarters or more, which is enough for the expansion to count towards a card pool. Point at a square for its piles and landscapes."
        }
    }
}

#[component]
fn CoverageLine(player: PlayerCoverage, expansions: Vec<Expansion>) -> Element {
    let piles = player.piles();
    let PlayerCoverage { user, agent, plays } = player;
    let cells: Vec<(Expansion, CardCount)> = expansions.into_iter().zip(plays).collect();
    let sets = (cells.iter())
        .filter(|(e, c)| c.is_enough_of(e.cards))
        .count();
    rsx! {
        Link {
            class: "lb-cover-line lb-board-player",
            to: Route::User { name: user.name.clone() },
            "data-player": "{user.name}",
            Who { user, agent }
            span { class: "lb-board-num", "{piles}" }
            span { class: "lb-board-num", "{sets}" }
            for (e, plays) in cells {
                Cell { key: "{e.name}", expansion: e, plays }
            }
        }
    }
}

#[component]
fn Cell(expansion: Expansion, plays: CardCount) -> Element {
    let support = Support::of(plays, expansion.cards);
    let share = share(plays, expansion.cards);
    let title = cell_title(&expansion, plays);
    rsx! {
        span { class: support.class(), style: "--share: {share}%", role: "img", title: "{title}", "aria-label": "{title}",
            match support {
                Support::All => "All".to_string(),
                Support::None => "–".to_string(),
                _ => format!("{share}%"),
            }
        }
    }
}
