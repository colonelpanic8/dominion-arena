//! A player's games against one opponent (`StatsQuery::vs`): the record and how sure it
//! is, how it runs by length and ending, every game's margin, and each card on their
//! boards from both sides.

use super::stats::{KpiCard, cmp_opt_f64, cmp_u32, fmt_pct, fmt_pct_val, signed_class};
use super::who::{SeatIcon, seat_lines};
use super::{Oval, day};
use crate::app::Route;
use crate::card::CardHover;
use dioxus::prelude::*;
use dominion_protocol::lobby::PastPlayer;
use dominion_protocol::stats::{GameShapeStats, Versus, VersusBucket, VersusCard, VersusOutcome};

/// What a seat is called here: the agent's model and effort, else its name.
pub fn seat_title(p: &PastPlayer) -> String {
    let lines = seat_lines(p);
    match lines.effort {
        Some(e) => format!("{} {e}", lines.title),
        None => lines.title,
    }
}

fn score_of(wins: u32, ties: u32, games: u32) -> Option<f64> {
    (games > 0).then(|| (f64::from(wins) + 0.5 * f64::from(ties)) / f64::from(games))
}

/// How far a p-value goes toward saying the matchup isn't even.
fn verdict(p: f64) -> &'static str {
    match p {
        p if p < 0.01 => "Clearly not even",
        p if p < 0.05 => "Unlikely to be chance",
        p if p < 0.2 => "Suggestive, not settled",
        _ => "Could well be chance",
    }
}

#[component]
pub fn MatchupHead(versus: Versus, overview: GameShapeStats) -> Element {
    let o = &overview;
    let me = seat_title(&versus.player);
    let them = seat_title(&versus.opponent);
    let score = score_of(o.wins, o.ties, o.games);
    let share = |n: u32| {
        format!(
            "width: {:.2}%",
            f64::from(n) * 100.0 / f64::from(o.games.max(1))
        )
    };
    let interval = versus
        .interval
        .map(|(lo, hi)| format!("95% range {:.0}–{:.0}%", lo * 100.0, hi * 100.0))
        .unwrap_or_default();
    let recent: Vec<_> = versus.games.iter().rev().take(10).collect();
    let (rw, rl, rt) = recent
        .iter()
        .fold((0, 0, 0), |(w, l, t), g| match g.outcome {
            VersusOutcome::Win => (w + 1, l, t),
            VersusOutcome::Loss => (w, l + 1, t),
            VersusOutcome::Tie => (w, l, t + 1),
        });
    let rated = (versus.rated_score.zip(versus.expected_score))
        .map(|(actual, expected)| (actual, expected, actual - expected));
    rsx! {
        div { class: "lb-mu-head",
            span { class: "lb-mu-side",
                SeatIcon { played_by: versus.player.played_by.clone() }
                span { class: "lb-mu-name", "{me}" }
            }
            span { class: "lb-mu-score",
                span { class: "won", "{o.wins}" }
                span { class: "dash", "–" }
                span { class: "lost", "{o.losses}" }
                if o.ties > 0 {
                    span { class: "dash", "–" }
                    span { class: "tied", "{o.ties}" }
                }
            }
            span { class: "lb-mu-side lb-mu-them",
                span { class: "lb-mu-name", "{them}" }
                SeatIcon { played_by: versus.opponent.played_by.clone() }
            }
        }
        if let (Some(one), Some(two)) = (versus.player.account.clone(), versus.opponent.account.clone())
            && !one.eq_ignore_ascii_case(&two)
        {
            crate::matches::Meetings { one: one.clone(), two: two.clone() }
            Link { class: "lb-button lb-copper lb-mu-follow", to: Route::Follow { one, two }, "Watch Their Games" }
        }
        div { class: "lb-h2h-bar lb-mu-bar",
            span { class: "won", style: share(o.wins) }
            span { class: "tied", style: share(o.ties) }
            span { class: "lost", style: share(o.losses) }
        }
        div { class: "lb-stats-kpis lb-stats-kpis-compact",
            KpiCard {
                label: "Score",
                value: fmt_pct(score),
                sub: interval,
            }
            KpiCard {
                label: "vs an Even Matchup",
                value: match versus.p_value {
                    Some(p) if p < 0.001 => "p < 0.001".to_string(),
                    Some(p) => format!("p = {p:.2}"),
                    None => "—".to_string(),
                },
                sub: versus.p_value.map(verdict).unwrap_or("No decided games").to_string(),
            }
            if let Some((actual, expected, delta)) = rated {
                KpiCard {
                    label: "Ratings Expected",
                    value: format!("{:.0}%", expected * 100.0),
                    sub: format!(
                        "Scored {:.0}% ({:+.0} pts) in {} rated games",
                        actual * 100.0,
                        delta * 100.0,
                        versus.rated_games
                    ),
                }
            }
            KpiCard {
                label: "Last {recent.len()} Games",
                value: format!("{rw}–{rl}{}", if rt > 0 { format!("–{rt}") } else { String::new() }),
                sub: versus
                    .games
                    .last()
                    .map(|g| format!("Latest {}", day(g.ended).to_lowercase()))
                    .unwrap_or_default(),
            }
        }
    }
}

/// Every game in order, a bar up for each win and down for each loss as long as its
/// VP margin.
#[component]
pub fn MarginStrip(versus: Versus) -> Element {
    let most = (versus.games.iter())
        .map(|g| (g.vp - g.opponent_vp).unsigned_abs())
        .max()
        .unwrap_or(0)
        .max(6);
    let me = seat_title(&versus.player);
    rsx! {
        div { class: "lb-stats-section",
            h4 { class: "lb-stats-subhead",
                "Every Game "
                span { class: "lb-stats-heading-note", "(oldest first · bar height is {me}'s VP margin)" }
            }
            div { class: "lb-mu-strip", role: "list",
                for g in versus.games.clone() {
                    {
                        let margin = g.vp - g.opponent_vp;
                        let height = f64::from(margin.unsigned_abs().max(1)) * 100.0 / f64::from(most);
                        let (cls, word) = match g.outcome {
                            VersusOutcome::Win => ("won", "Won"),
                            VersusOutcome::Loss => ("lost", "Lost"),
                            VersusOutcome::Tie => ("tied", "Tied"),
                        };
                        let how = if g.resigned {
                            " (resigned)"
                        } else if g.opponent_resigned {
                            " (opponent resigned)"
                        } else {
                            ""
                        };
                        let title = format!(
                            "{word} {}–{}{how} · {} turns · {} · {}{}",
                            g.vp,
                            g.opponent_vp,
                            g.turns,
                            g.reason,
                            day(g.ended),
                            if g.first { " · went first" } else { "" },
                        );
                        let bar = rsx! {
                            span { class: "lb-mu-half up",
                                if margin > 0 || g.outcome == VersusOutcome::Win {
                                    span { class: "lb-mu-tick {cls}", style: "height: {height:.1}%" }
                                }
                            }
                            span { class: "lb-mu-half down",
                                if margin < 0 || g.outcome == VersusOutcome::Loss {
                                    span { class: "lb-mu-tick {cls}", style: "height: {height:.1}%" }
                                }
                            }
                        };
                        if g.replayable {
                            rsx! {
                                Link {
                                    key: "{g.id}",
                                    class: "lb-mu-game",
                                    role: "listitem",
                                    title,
                                    to: Route::GameReplay { id: g.id.clone() },
                                    {bar}
                                }
                            }
                        } else {
                            rsx! {
                                span { key: "{g.id}", class: "lb-mu-game", role: "listitem", title, {bar} }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The record in each group of games, as a bar of wins, ties and losses.
#[component]
pub fn RecordBars(title: String, buckets: Vec<VersusBucket>) -> Element {
    let shown: Vec<_> = buckets.into_iter().filter(|b| b.games > 0).collect();
    if shown.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "lb-stats-section lb-mu-records",
            h4 { class: "lb-stats-subhead", "{title}" }
            for b in shown {
                {
                    let share = |n: u32| format!("width: {:.2}%", f64::from(n) * 100.0 / f64::from(b.games));
                    let score = score_of(b.wins, b.ties, b.games).unwrap_or(0.0);
                    rsx! {
                        div { key: "{b.label}", class: "lb-mu-record",
                            span { class: "lb-stats-bar-label", "{b.label}" }
                            span { class: "lb-h2h-bar",
                                span { class: "won", style: share(b.wins) }
                                span { class: "tied", style: share(b.ties) }
                                span { class: "lost", style: share(b.losses) }
                            }
                            span { class: "lb-mu-record-num",
                                "{b.wins}–{b.losses}"
                                if b.ties > 0 { "–{b.ties}" }
                                span { class: "lb-stats-muted", " · {score * 100.0:.0}%" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Card,
    Boards,
    Score,
    Buy,
    Copies,
    More,
}

/// Each Kingdom card and landscape on the matchup's boards: the player's score with it
/// there, and how each side bought it.
#[component]
pub fn VersusCards(cards: Vec<VersusCard>, player: String, opponent: String) -> Element {
    let mut sort = use_signal(|| (Sort::Boards, false));
    let mut search = use_signal(String::new);
    let mut landscapes = use_signal(|| false);
    let q = search().trim().to_ascii_lowercase();
    let (col, asc) = sort();
    let buy_delta = |c: &VersusCard| c.bought_rate - c.opponent_bought_rate;
    let copies_delta = |c: &VersusCard| c.avg_bought - c.opponent_avg_bought;
    let more_rate = |c: &VersusCard| {
        (c.more_copies_mine > 0)
            .then(|| f64::from(c.more_copies_wins) / f64::from(c.more_copies_mine))
    };
    let mut rows: Vec<VersusCard> = cards
        .into_iter()
        .filter(|c| !c.basic && (c.kind != "Card") == landscapes())
        .filter(|c| q.is_empty() || c.card.to_ascii_lowercase().contains(&q))
        .collect();
    rows.sort_by(|a, b| {
        let ord = match col {
            Sort::Card if asc => a.card.cmp(&b.card),
            Sort::Card => b.card.cmp(&a.card),
            Sort::Boards => cmp_u32(a.board_games, b.board_games, asc),
            Sort::Score => cmp_opt_f64(a.score, b.score, asc),
            Sort::Buy => cmp_opt_f64(Some(buy_delta(a)), Some(buy_delta(b)), asc),
            Sort::Copies => cmp_opt_f64(Some(copies_delta(a)), Some(copies_delta(b)), asc),
            Sort::More => cmp_opt_f64(more_rate(a), more_rate(b), asc),
        };
        ord.then_with(|| b.board_games.cmp(&a.board_games))
            .then_with(|| a.card.cmp(&b.card))
    });
    let mut toggle = move |c: Sort| {
        let (cur, cur_asc) = sort();
        sort.set((c, if cur == c { !cur_asc } else { c == Sort::Card }));
    };
    let arrow = |c: Sort| match (col == c, asc) {
        (false, _) => "",
        (true, true) => " ▲",
        (true, false) => " ▼",
    };
    rsx! {
        div { class: "lb-stats-section",
            h4 { class: "lb-stats-subhead",
                "Cards on Their Boards ({rows.len()}) "
                span { class: "lb-stats-heading-note",
                    "Score is {player}'s with the card on the board; buys and copies are {player} / {opponent}"
                }
            }
            div { class: "lb-stats-subfilters",
                div { class: "lb-multibutton",
                    for (l, label) in [(false, "Kingdom"), (true, "Landscapes")] {
                        Oval {
                            key: "{label}",
                            active: landscapes() == l,
                            onclick: move |_| landscapes.set(l),
                            "{label}"
                        }
                    }
                }
                input {
                    class: "lb-input lb-stats-search",
                    r#type: "search",
                    placeholder: "Find card…",
                    value: "{search}",
                    oninput: move |e| search.set(e.value()),
                }
            }
            div { class: "lb-stats-table-wrap lb-mu-cards",
                div { class: "lb-stats-grid lb-mu-cards-grid lb-stats-head",
                    span { class: "lb-stats-sort", onclick: move |_| toggle(Sort::Card), "Card{arrow(Sort::Card)}" }
                    span { class: "lb-stats-sort num", onclick: move |_| toggle(Sort::Boards), "Boards{arrow(Sort::Boards)}" }
                    span { class: "lb-stats-sort num", title: "{player}'s score in games with this on the board (ties count half)", onclick: move |_| toggle(Sort::Score), "Score{arrow(Sort::Score)}" }
                    span { class: "lb-stats-sort num", title: "Share of recorded games each side bought one or more; sorted by the difference", onclick: move |_| toggle(Sort::Buy), "Bought{arrow(Sort::Buy)}" }
                    span { class: "lb-stats-sort num", title: "Copies bought per recorded game; sorted by the difference", onclick: move |_| toggle(Sort::Copies), "Copies{arrow(Sort::Copies)}" }
                    span { class: "lb-stats-sort num", title: "Games {player} gained more copies than {opponent}: how many of those {player} won", onclick: move |_| toggle(Sort::More), "More copies{arrow(Sort::More)}" }
                }
                div { class: "lb-stats-rows",
                    for c in rows {
                        {
                            let d = buy_delta(&c);
                            let cd = copies_delta(&c);
                            let more = more_rate(&c);
                            let detailed = c.detailed_games > 0;
                            let score_cls = c.score.map_or("", |s| signed_class(Some(s - 0.5), 0.1));
                            rsx! {
                                div { key: "{c.card}", class: "lb-stats-grid lb-mu-cards-grid lb-stats-row",
                                    span { class: "lb-stats-card-cell",
                                        CardHover { name: c.card.clone(),
                                            span { class: "lb-stats-card-name", "{c.card}" }
                                        }
                                    }
                                    span { class: "num", "{c.board_games}" }
                                    span { class: "num {score_cls}", "{fmt_pct(c.score)}" }
                                    if detailed {
                                        span { class: "num {signed_class(Some(d), 0.1)}", title: "In {c.detailed_games} recorded games",
                                            "{fmt_pct_val(c.bought_rate)} / {fmt_pct_val(c.opponent_bought_rate)}"
                                        }
                                        span { class: "num {signed_class(Some(cd), 0.5)}",
                                            "{c.avg_bought:.1} / {c.opponent_avg_bought:.1}"
                                        }
                                        span { class: "num", title: "{c.more_copies_mine} of {c.more_copies_games} games where one side gained more",
                                            if c.more_copies_mine > 0 {
                                                "{c.more_copies_wins}/{c.more_copies_mine}"
                                                span { class: "lb-stats-muted", " · {fmt_pct(more)}" }
                                            } else {
                                                "—"
                                            }
                                        }
                                    } else {
                                        span { class: "num lb-stats-muted", "—" }
                                        span { class: "num lb-stats-muted", "—" }
                                        span { class: "num lb-stats-muted", "—" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
