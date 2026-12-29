//! Advanced Dominion statistics: global meta, card analytics, board-conditional buy and
//! win rates, and player/agent playstyle comparisons.

use super::history::PaneTabs;
use super::store;
use super::who::{Face, leaderboard_lines};
use super::{Fieldset, LobbyFrame, Oval, Switch, Tab};
use crate::api;
use crate::app::{Route, use_cards};
use crate::card::CardHover;
use dioxus::prelude::*;
use dominion_protocol::lobby::{PlayedBy, SeatAgent, UserKind, UserRef, Venue};
use dominion_protocol::stats::{
    BoardTagInfo, BoardTerm, CardStat, FilterRecord, GameShapeStats, GlobalStats, PlayerCardStat,
    PlayerComparisonRow, PlayerStats, PlaystyleStats, StatsQuery, TypeShare, terms,
};
use std::cmp::Ordering;
use std::rc::Rc;

mod actions;
mod kept;
mod profiles;

const VENUES: [(Option<Venue>, &str); 3] = [
    (None, "All"),
    (Some(Venue::Arena), "Arena"),
    (Some(Venue::Official), "dominion.games"),
];

const PLAYER_COUNTS: [(Option<u8>, &str); 4] = [
    (None, "Any"),
    (Some(2), "2p"),
    (Some(3), "3p"),
    (Some(4), "4p"),
];

const MIN_GAMES_OPTS: [u32; 4] = [1, 3, 5, 10];

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatsSubTab {
    Overview,
    Cards,
    Players,
    Playstyles,
    Usage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CardCategory {
    Kingdom,
    Basic,
    Landscapes,
    All,
}

impl CardCategory {
    fn label(self) -> &'static str {
        match self {
            CardCategory::Kingdom => "Kingdom",
            CardCategory::Basic => "Basic",
            CardCategory::Landscapes => "Landscapes",
            CardCategory::All => "All",
        }
    }

    fn matches(self, kind: &str, basic: bool) -> bool {
        match self {
            CardCategory::Kingdom => kind == "Card" && !basic,
            CardCategory::Basic => basic,
            CardCategory::Landscapes => kind != "Card",
            CardCategory::All => true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CardSort {
    Card,
    Boards,
    BuyRate,
    AvgBought,
    Opening,
    WinBought,
    WinLift,
    RatingLift,
    MoreCopies,
    ThreePile,
    EmptyRate,
    Turns,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlayerSort {
    Rating,
    Games,
    WinRate,
    ThreePile,
    Turns,
    VpDiff,
    Kingdom,
    Actions,
    Money,
    Trashed,
    ActsPerTurn,
    HighActions,
    PeakActions,
    FirstProv,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlayerCardSort {
    Boards,
    BuyRate,
    FieldDelta,
    AvgBought,
    OpenRate,
    WinBought,
}

pub(super) fn fmt_pct(v: Option<f64>) -> String {
    match v {
        Some(x) => format!("{:.1}%", x * 100.0),
        None => "—".into(),
    }
}

pub(super) fn fmt_pct_val(x: f64) -> String {
    format!("{:.1}%", x * 100.0)
}

fn fmt_signed_pct(v: Option<f64>) -> String {
    match v {
        Some(x) if x >= 0.0 => format!("+{:.1}%", x * 100.0),
        Some(x) => format!("{:.1}%", x * 100.0),
        None => "—".into(),
    }
}

fn fmt_num(v: Option<f64>, decimals: usize) -> String {
    match v {
        Some(x) => format!("{x:.decimals$}"),
        None => "—".into(),
    }
}

fn fmt_signed_num(v: Option<f64>, decimals: usize) -> String {
    match v {
        Some(x) if x >= 0.0 => format!("+{x:.decimals$}"),
        Some(x) => format!("{x:.decimals$}"),
        None => "—".into(),
    }
}

fn fmt_opt_u32(v: Option<u32>) -> String {
    match v {
        Some(x) => format!("{x}"),
        None => "—".into(),
    }
}

fn ratio(num: u32, den: u32) -> Option<f64> {
    (den > 0).then(|| f64::from(num) / f64::from(den))
}

pub(super) fn cmp_opt_f64(a: Option<f64>, b: Option<f64>, asc: bool) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => {
            let ord = x.partial_cmp(&y).unwrap_or(Ordering::Equal);
            if asc { ord } else { ord.reverse() }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

pub(super) fn cmp_u32(a: u32, b: u32, asc: bool) -> Ordering {
    if asc { a.cmp(&b) } else { b.cmp(&a) }
}

fn put_term(terms: &mut Vec<BoardTerm>, term: BoardTerm) {
    if let Some(current) = terms.iter_mut().find(|t| t.same(&term.name)) {
        *current = term;
    } else {
        terms.push(term);
    }
}

fn cycle_tag(terms: &mut Vec<BoardTerm>, id: &str) {
    match terms.iter().position(|t| t.same(id)) {
        None => terms.push(BoardTerm::has(id)),
        Some(i) if !terms[i].exclude => terms[i].exclude = true,
        Some(i) => {
            terms.remove(i);
        }
    }
}

pub(super) fn signed_class(v: Option<f64>, threshold: f64) -> &'static str {
    match v {
        Some(x) if x > threshold => "lb-stats-pos",
        Some(x) if x < -threshold => "lb-stats-neg",
        _ => "",
    }
}

/// The filters the page opens with, which index.html and `Arena::warm_stats` ask for ahead
/// of it.
fn opening_query() -> StatsQuery {
    StatsQuery {
        players: Some(2),
        ..StatsQuery::default()
    }
}

#[component]
pub fn StatsTab(player: Option<String>, vs: Option<String>, vs_model: Option<String>) -> Element {
    let nav = use_navigator();
    let mut sub = use_signal(|| StatsSubTab::Overview);
    let mut venue = use_signal(|| None::<Venue>);
    let mut players = use_signal(|| opening_query().players);
    let mut rated = use_signal(|| false);
    let mut series = use_signal(|| false);
    let tags = use_signal(Vec::<BoardTerm>::new);
    let mut cards = use_signal(Vec::<BoardTerm>::new);
    let mut last_stats = use_signal(|| None::<Rc<GlobalStats>>);
    let mut last_error = use_signal(|| None::<String>);
    let mut last_player = use_signal(|| None::<Rc<PlayerStats>>);
    let mut last_cards = use_signal(|| None::<Result<Rc<Vec<CardStat>>, String>>);
    // The filters whose summary has arrived.
    let mut summary_of = use_signal(|| None::<StatsQuery>);

    let query = use_memo(move || StatsQuery {
        series: series(),
        venue: venue(),
        rated: rated(),
        players: players(),
        tags: tags(),
        cards: cards(),
        ..StatsQuery::default()
    });

    let viewing = player.is_some();
    let data = use_resource(use_reactive!(|player, vs, vs_model| async move {
        let mut q = query();
        if player.is_some() {
            q.vs = vs;
            q.vs_model = vs_model;
        }
        let result = if let Some(name) = player {
            if last_player
                .peek()
                .as_ref()
                .is_some_and(|s| !s.name.eq_ignore_ascii_case(&name))
            {
                last_player.set(None);
            }
            let key = (name.to_lowercase(), q);
            if let Some(kept) = kept::PLAYERS.with(|k| k.get(&key)) {
                last_player.set(Some(kept));
            }
            api::player_stats(&name, &key.1)
                .await
                .map(|s| last_player.set(Some(kept::PLAYERS.with(|k| k.put(key, s)))))
        } else {
            last_player.set(None);
            let opening = q == opening_query();
            let kept = (kept::SUMMARIES.with(|k| k.get(&q)))
                .or_else(|| opening.then(store::opening_stats).flatten().map(Rc::new));
            if let Some(kept) = kept {
                last_stats.set(Some(kept));
            }
            api::stats_summary(&q).await.map(|s| {
                if opening {
                    store::set_opening_stats(&s);
                }
                last_stats.set(Some(kept::SUMMARIES.with(|k| k.put(q.clone(), s))));
                summary_of.set(Some(q));
            })
        };
        last_error.set(result.err().map(|e| e.message));
    }));

    // Most of the page's data, for one pane: asked for once that pane is open or the rest
    // has arrived.
    let cards_query = use_memo(move || {
        let q = query();
        (sub() == StatsSubTab::Cards || summary_of.read().as_ref() == Some(&q)).then_some(q)
    });
    let cards_data = use_resource(move || async move {
        let Some(q) = cards_query() else {
            return;
        };
        if let Some(kept) = kept::CARDS.with(|k| k.get(&q)) {
            last_cards.set(Some(Ok(kept)));
        }
        last_cards.set(Some(match api::card_stats(&q).await {
            Ok(rows) => Ok(kept::CARDS.with(|k| k.put(q, rows))),
            Err(e) => Err(e.message),
        }));
    });

    let loading = *data.state().read() == UseResourceState::Pending;
    let cards_loading = !viewing
        && sub() == StatsSubTab::Cards
        && *cards_data.state().read() == UseResourceState::Pending;
    let shown = if viewing {
        None
    } else {
        last_stats.read().clone()
    };
    let err = if loading {
        None
    } else {
        last_error.read().clone()
    };
    let picked = if viewing {
        last_player.read().clone()
    } else {
        None
    };
    let filters = picked.as_ref().map(|p| p.filters.clone());
    let venue_rate = |v: Option<Venue>| filters.as_ref().and_then(|f| f.venue(v).cloned());
    let count_rate = |n: Option<u8>| filters.as_ref().and_then(|f| f.players(n).cloned());
    let rated_rate = filters.as_ref().map(|f| f.rated.clone());

    let tab_on = if viewing {
        2
    } else {
        match sub() {
            StatsSubTab::Overview => 0,
            StatsSubTab::Cards => 1,
            StatsSubTab::Players => 2,
            StatsSubTab::Playstyles => 3,
            StatsSubTab::Usage => 4,
        }
    };

    rsx! {
        LobbyFrame { tab: Tab::Stats,
            div { class: "lb-stats-page",
                Fieldset {
                    class: "lb-stats-frame",
                    after_title: rsx! {
                        PaneTabs {
                            tabs: vec![
                                "Overview".to_string(),
                                "Card Meta".to_string(),
                                "Players & Agents".to_string(),
                                "Playstyles".to_string(),
                                "Model usage".to_string(),
                            ],
                            on: tab_on,
                            onpick: move |i| {
                                sub.set(match i {
                                    1 => StatsSubTab::Cards,
                                    2 => StatsSubTab::Players,
                                    3 => StatsSubTab::Playstyles,
                                    4 => StatsSubTab::Usage,
                                    _ => StatsSubTab::Overview,
                                });
                                if viewing {
                                    nav.push(Route::Stats { player: None, vs: None, vs_model: None });
                                }
                            },
                        }
                    },
                    div { class: "lb-stats-filters",
                        div { class: "lb-multibutton",
                            for (v, label) in VENUES {
                                Oval {
                                    key: "{label}",
                                    active: venue() == v,
                                    onclick: move |_| venue.set(v),
                                    "{label}"
                                    WinRate { record: venue_rate(v) }
                                }
                            }
                        }
                        div { class: "lb-multibutton",
                            for (p, label) in PLAYER_COUNTS {
                                Oval {
                                    key: "{label}",
                                    active: players() == p,
                                    onclick: move |_| players.set(p),
                                    "{label}"
                                    WinRate { record: count_rate(p) }
                                }
                            }
                        }
                        label { class: "lb-history-rated",
                            Switch { on: rated(), onclick: move |_| rated.toggle() }
                            "Rated"
                            WinRate { record: rated_rate }
                        }
                        label { class: "lb-history-rated", title: "Count coached series' games, whose kingdoms were chosen",
                            Switch { on: series(), onclick: move |_| series.toggle() }
                            "Series"
                        }
                        CardFilters { cards }
                        if (loading || cards_loading) && (shown.is_some() || picked.is_some()) {
                            span { class: "lb-caption", role: "status", "Updating…" }
                        }
                    }
                    if let Some(ref p) = picked {
                        BoardTagBar {
                            tags: p.board_tags.clone(),
                            all: Some(p.filters.all_boards.clone()),
                            terms: tags,
                        }
                    } else if let Some(ref s) = shown {
                        BoardTagBar { tags: s.board_tags.clone(), terms: tags }
                    }
                    div { class: "lb-stats-body",
                        if let Some(name) = player {
                            PlayerDrill {
                                name,
                                stats: picked,
                                error: err,
                            }
                        } else if let Some(e) = err {
                            p { class: "lb-error", "{e}" }
                        } else if let Some(stats) = shown {
                            if stats.overview.games == 0 {
                                p { class: "lb-note", "No finished games match these filters." }
                            } else {
                                match sub() {
                                    StatsSubTab::Overview => rsx! {
                                        GlobalOverview { stats }
                                    },
                                    StatsSubTab::Cards => rsx! {
                                        match last_cards() {
                                            Some(Ok(rows)) => rsx! {
                                                CardMetaExplorer {
                                                    stats,
                                                    card_stats: rows,
                                                    on_filter_with: move |card: String| {
                                                        put_term(&mut cards.write(), BoardTerm::has(card));
                                                    },
                                                }
                                            },
                                            Some(Err(e)) => rsx! { p { class: "lb-error", "{e}" } },
                                            None => rsx! { p { class: "lb-note", "Loading cards…" } },
                                        }
                                    },
                                    StatsSubTab::Playstyles => rsx! { profiles::Playstyles { stats, query:query() } },
                                    StatsSubTab::Usage => rsx! {
                                        div { class: "lb-stats-scroll",
                                            super::usage::UsageReport { usage: stats.usage.clone(), games: stats.overview.games }
                                        }
                                    },
                                    StatsSubTab::Players => rsx! {
                                        PlayersComparison { stats }
                                    },
                                }
                            }
                        } else {
                            p { class: "lb-note", "Loading statistics…" }
                        }
                    }
                }
            }
        }
    }
}

/// A player's score rate under a filter, shown on that filter.
#[component]
fn WinRate(record: Option<FilterRecord>) -> Element {
    let Some(r) = record else {
        return rsx! {};
    };
    let Some(rate) = r.win_rate else {
        return rsx! {
            span { class: "lb-stats-tag-wr", title: "No games", "—" }
        };
    };
    let class = if rate >= 0.55 {
        "lb-stats-tag-wr lb-stats-pos"
    } else if rate <= 0.45 {
        "lb-stats-tag-wr lb-stats-neg"
    } else {
        "lb-stats-tag-wr"
    };
    rsx! {
        span { class, title: "Won {fmt_pct_val(rate)} of {r.games} games (ties shared)",
            "{rate * 100.0:.0}%"
        }
    }
}

/// One player's or agent's stats on the Stats page, under the page's filters.
#[component]
fn PlayerDrill(name: String, stats: Option<Rc<PlayerStats>>, error: Option<String>) -> Element {
    let profile = use_resource(use_reactive!(|name| async move {
        api::profile(&name).await.ok()
    }));
    let profile = profile.read().clone().flatten();
    let (title, effort, caption, face) = match &profile {
        Some(p) => {
            let (title, effort, caption) = who_lines(&p.user, p.agent.as_ref());
            let played_by = match &p.agent {
                Some(a) => Some(PlayedBy::Agent(a.clone())),
                None if p.user.kind == UserKind::Bot => Some(PlayedBy::Bot {
                    owner: p.user.owner.clone(),
                }),
                None => None,
            };
            (title, effort, caption, Some((p.user.clone(), played_by)))
        }
        None => (name.clone(), None, String::new(), None),
    };
    let rating = (profile.as_ref())
        .filter(|p| p.rating.games > 0)
        .map(|p| p.rating.rating);
    rsx! {
        div { class: "lb-stats-drill-head",
            Link {
                class: "lb-oval",
                to: Route::Stats { player: None, vs: None, vs_model: None },
                "← All players"
            }
            span { class: "lb-stats-who",
                if let Some((user, played_by)) = face {
                    Face { user, played_by, size: "4vh" }
                }
                span { class: "lb-stats-who-text",
                    span { class: "lb-stats-who-name lb-stats-drill-name",
                        "{title}"
                        if let Some(e) = effort {
                            span { class: "lb-board-effort", "{e}" }
                        }
                    }
                    if !caption.is_empty() {
                        span { class: "lb-stats-card-meta", "{caption}" }
                    }
                }
            }
            if let Some(v) = stats.as_ref().and_then(|s| s.versus.as_ref()) {
                span { class: "lb-stats-drill-vs",
                    "vs "
                    b { "{super::matchup::seat_title(&v.opponent)}" }
                }
                Link {
                    class: "lb-oval",
                    to: Route::Stats { player: Some(name.clone()), vs: None, vs_model: None },
                    "Every opponent"
                }
            } else if let Some(r) = rating {
                span { class: "lb-stats-drill-rating", title: "Arena rating", "{r:.0}" }
            }
            Link {
                class: "lb-oval",
                to: Route::User { name: name.clone() },
                "Profile & games"
            }
        }
        div { class: "lb-pstats-scroll",
            if let Some(e) = error {
                p { class: "lb-error", "{e}" }
            } else if let Some(stats) = stats {
                if stats.overview.games == 0 {
                    p { class: "lb-note", "No finished games of {title} match these filters." }
                } else {
                    PlayerStatsBody { stats }
                }
            } else {
                p { class: "lb-note", "Loading stats…" }
            }
        }
    }
}

/// A comparison row's name, effort and caption, as the Players & Agents list shows them.
fn who_lines(user: &UserRef, agent: Option<&SeatAgent>) -> (String, Option<String>, String) {
    match agent {
        Some(a) => {
            let lines = leaderboard_lines(&user.name, a);
            (lines.title, lines.effort, lines.caption)
        }
        None => (
            user.name.clone(),
            None,
            match user.kind {
                UserKind::Registered => "Player".to_string(),
                UserKind::Guest => "Guest".to_string(),
                UserKind::Bot => user
                    .owner
                    .as_ref()
                    .map(|o| format!("{o}'s bot"))
                    .unwrap_or_else(|| "Bot".into()),
            },
        ),
    }
}

#[component]
fn BoardTagBar(
    tags: Vec<BoardTagInfo>,
    #[props(default)] all: Option<FilterRecord>,
    mut terms: Signal<Vec<BoardTerm>>,
) -> Element {
    rsx! {
        div { class: "lb-stats-tags",
            div { class: "lb-multibutton",
                Oval {
                    active: terms.read().is_empty(),
                    title: "Clear board tags and keep the other filters",
                    onclick: move |_| terms.write().clear(),
                    "Any board"
                    WinRate { record: all }
                }
                for t in tags {
                    {
                        let selected = terms.read().iter().find(|x| x.same(&t.id)).map(|x| x.exclude);
                        let excluded = selected == Some(true);
                        let title = match selected {
                            None => format!("Require {}", t.label),
                            Some(false) => format!("Exclude {}", t.label),
                            Some(true) => format!("Clear the {} filter", t.label),
                        };
                        rsx! {
                            Oval {
                                key: "{t.id}",
                                active: selected.is_some(),
                                "data-excluded": "{excluded}",
                                title,
                                onclick: move |_| cycle_tag(&mut terms.write(), &t.id),
                                if excluded {
                                    "No {t.label}"
                                } else {
                                    "{t.label}"
                                    span { class: "lb-stats-tag-n", "{t.games}" }
                                    if let Some(rate) = t.win_rate {
                                        WinRate {
                                            record: FilterRecord { games: t.games, win_rate: Some(rate) },
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            span { class: "lb-caption", "Click a tag to require, exclude, then clear it." }
        }
    }
}

#[component]
fn CardFilters(mut cards: Signal<Vec<BoardTerm>>) -> Element {
    let db = use_cards();
    let mut input = use_signal(String::new);
    let mut additions = terms::from_param(&input());
    let valid = !additions.is_empty()
        && additions.iter_mut().all(|term| {
            let Some(card) = db.get(&term.name) else {
                return false;
            };
            term.name.clone_from(&card.name);
            true
        });
    rsx! {
        form {
            class: "lb-stats-add",
            onsubmit: move |e| {
                e.prevent_default();
                if valid {
                    let mut current = cards.write();
                    for term in &additions {
                        put_term(&mut current, term.clone());
                    }
                    input.set(String::new());
                }
            },
            input {
                class: "lb-input lb-stats-with-input",
                r#type: "search",
                list: "lb-stats-card-list",
                placeholder: "Card or landscape…",
                "aria-label": "Card or landscape to filter by",
                title: "Separate names with commas. Prefix a name with ! to exclude it.",
                value: "{input}",
                oninput: move |e| input.set(e.value()),
            }
            CardOptions {}
            button {
                class: "lb-button lb-copper",
                r#type: "submit",
                disabled: !valid,
                "Add"
            }
        }
        for t in cards() {
            span {
                key: "{t.name}",
                class: "lb-h2h-chip",
                "data-excluded": "{t.exclude}",
                button {
                    class: "lb-stats-chip-verb",
                    title: if t.exclude { "Require this card instead" } else { "Exclude this card instead" },
                    onclick: {
                        let name = t.name.clone();
                        move |_| put_term(&mut cards.write(), BoardTerm { name: name.clone(), exclude: !t.exclude })
                    },
                    if t.exclude { "Without " } else { "With " }
                    b { "{t.name}" }
                }
                button {
                    class: "lb-h2h-clear",
                    "aria-label": "Remove {t.name} filter",
                    title: "Remove {t.name} filter",
                    onclick: move |_| cards.write().retain(|term| !term.same(&t.name)),
                    "✕"
                }
            }
        }
    }
}

#[component]
fn CardOptions() -> Element {
    let db = use_cards();
    rsx! {
        datalist { id: "lb-stats-card-list",
            for c in db.all().iter().filter(|c| matches!(c.kind.as_str(), "card" | "randomizer" | "study")
                || crate::cards::LANDSCAPE_KINDS.contains(&c.kind.as_str())) {
                option { key: "{c.name}", value: "{c.name}" }
            }
        }
    }
}

#[component]
fn GlobalOverview(stats: Rc<GlobalStats>) -> Element {
    let o = &stats.overview;
    let p = &stats.playstyle;
    let three_pile_pct = ratio(o.three_pile_games, o.games);
    let close_pct = ratio(o.close_games, o.decided_games);
    let p1_wr = ratio(o.first_seat_wins, o.first_seat_games);
    let p2_wr = ratio(o.second_seat_wins, o.second_seat_games);
    let tag_games = |id: &str| {
        stats
            .board_tags
            .iter()
            .find(|t| t.id == id)
            .map_or(0, |t| t.games)
    };
    let bounded = &p.alt_vp.bounded;
    let unbounded = &p.alt_vp.unbounded;

    rsx! {
        div { class: "lb-stats-scroll",
            h3 { class: "lb-stats-heading", "Game Shape & Pacing" }
            div { class: "lb-stats-kpis",
                KpiCard {
                    label: "Games",
                    value: format!("{}", o.games),
                    sub: format!("{} decided · buy data for {} of {} games (Arena only)",
                        o.decided_games, p.detailed_games, o.games),
                }
                KpiCard {
                    label: "3-Pile Rate",
                    value: fmt_pct(three_pile_pct),
                    sub: format!("{} of {} games", o.three_pile_games, o.games),
                }
                KpiCard {
                    label: "Avg Game Length",
                    value: format!("{} t", fmt_num(o.avg_turns, 1)),
                    sub: "Mean turns (natural endings)",
                }
                KpiCard {
                    label: "Avg Winning Margin",
                    value: format!("{} VP", fmt_num(o.avg_vp_diff, 1)),
                    sub: format!("Avg score {} VP", fmt_num(o.avg_vp, 1)),
                }
                KpiCard {
                    label: "Close Games (≤ 6 VP)",
                    value: fmt_pct(close_pct),
                    sub: format!("{} of {} decided", o.close_games, o.decided_games),
                }
                KpiCard {
                    label: "First Player Advantage",
                    value: fmt_pct(p1_wr),
                    sub: if o.first_seat_games > 0 {
                        format!("P2 {} ({} 2p games)", fmt_pct(p2_wr), o.first_seat_games)
                    } else {
                        "2-player games only".into()
                    },
                }
            }

            EndingsBar { shape: o.clone() }

            if p.detailed_games > 0 {
                h3 { class: "lb-stats-heading",
                    "Deck Construction & Playstyle "
                    span { class: "lb-stats-heading-note", "({p.detailed_games} recorded Arena games)" }
                }
                div { class: "lb-stats-kpis",
                    KpiCard {
                        label: "Kingdom Cards Bought / Game",
                        value: fmt_num(p.kingdom_bought_per_game, 1),
                        sub: format!(
                            "{} distinct piles · {} of buys",
                            fmt_num(p.distinct_kingdom_piles_per_game, 1),
                            fmt_pct(p.kingdom_buy_share)
                        ),
                    }
                    KpiCard {
                        label: "Actions vs Silver+Gold",
                        value: format!(
                            "{} : {}",
                            fmt_num(p.actions_bought_per_game, 1),
                            fmt_num(p.silver_gold_per_game, 1)
                        ),
                        sub: format!("Action/Money ratio {}", fmt_num(p.action_to_money_ratio, 2)),
                    }
                    KpiCard {
                        label: "Cards Trashed / Game",
                        value: fmt_num(p.trashed_per_game, 1),
                        sub: format!(
                            "{} junk trashed · deck {}",
                            fmt_num(p.junk_trashed_per_game, 1),
                            fmt_num(p.final_deck_size, 1)
                        ),
                    }
                    KpiCard {
                        label: "Multi-Buy & Megaturns",
                        value: format!("{} / g", fmt_num(p.multi_buy_turns_per_game, 1)),
                        sub: format!("{} games w/ ≥18 VP turn", fmt_pct(p.megaturn_rate)),
                    }
                    KpiCard {
                        label: "Greening Timing",
                        value: format!("T{}", fmt_num(p.avg_first_province_turn, 1)),
                        sub: format!("1st Province/Colony · Duchy T{}", fmt_num(p.avg_first_duchy_turn, 1)),
                    }
                    KpiCard {
                        label: "Total Bought / Gained",
                        value: format!(
                            "{} / {}",
                            fmt_num(p.total_bought_per_game, 1),
                            fmt_num(p.total_gained_per_game, 1)
                        ),
                        sub: format!(
                            "{} shuffles/g · Base $ {}",
                            fmt_num(p.shuffles_per_game, 1),
                            fmt_num(p.base_treasures_per_game, 1)
                        ),
                    }
                    KpiCard {
                        label: "Landscape Usage",
                        value: fmt_pct(p.landscape_use_rate),
                        sub: "Seats buying Event/Project or using Way",
                    }
                }

                {actions::overview(p, None)}

                TypeSharesChart {
                    title: "Purchases by Card Type",
                    shares: p.type_shares.clone(),
                    baseline: None,
                }

                h3 { class: "lb-stats-heading",
                    "Alternative VP "
                    span { class: "lb-stats-heading-note", "(VP tokens and scoring besides Estates, Duchies, Provinces and Colonies; decided games)" }
                }
                div { class: "lb-stats-kpis",
                    KpiCard {
                        label: "Boards with Alt VP",
                        value: fmt_pct(ratio(tag_games("alt-vp"), o.games)),
                        sub: format!("{} with an unbounded source", fmt_pct(ratio(tag_games("alt-vp-unbounded"), o.games))),
                    }
                    KpiCard {
                        label: "Alt VP / Seat · Bounded Only",
                        value: format!("{} VP", fmt_num(bounded.alt_vp_per_game, 1)),
                        sub: format!(
                            "{} of VP · {} of seats score it",
                            fmt_pct(bounded.alt_vp_share),
                            fmt_pct(bounded.scoring_rate)
                        ),
                    }
                    KpiCard {
                        label: "Alt VP / Seat · Unbounded",
                        value: format!("{} VP", fmt_num(unbounded.alt_vp_per_game, 1)),
                        sub: format!(
                            "{} of VP · {} VP tokens",
                            fmt_pct(unbounded.alt_vp_share),
                            fmt_num(unbounded.vp_tokens_per_game, 1)
                        ),
                    }
                    KpiCard {
                        label: "Alt VP Leader Score %",
                        value: format!(
                            "{} / {}",
                            fmt_pct(bounded.leader_win_rate),
                            fmt_pct(unbounded.leader_win_rate)
                        ),
                        sub: format!(
                            "Bounded / unbounded · n = {} / {}",
                            bounded.leader_games, unbounded.leader_games
                        ),
                    }
                }
            } else {
                p { class: "lb-note", "No matching Arena games have detailed buy, gain or play data." }
            }
        }
    }
}

#[component]
pub(super) fn KpiCard(label: String, value: String, sub: String) -> Element {
    rsx! {
        div { class: "lb-stats-kpi",
            span { class: "lb-stats-kpi-label", "{label}" }
            span { class: "lb-stats-kpi-val", "{value}" }
            span { class: "lb-stats-kpi-sub", "{sub}" }
        }
    }
}

#[component]
fn EndingsBar(shape: GameShapeStats) -> Element {
    if shape.games == 0 {
        return rsx! {};
    }
    let total = f64::from(shape.games);
    let segments = [
        ("Provinces", shape.province_endings, "prov"),
        ("Colonies", shape.colony_endings, "col"),
        ("3-Pile", shape.three_pile_games, "pile"),
        ("Resigned", shape.resign_endings, "res"),
        ("Timeout", shape.timeout_endings, "time"),
        ("Other", shape.other_endings, "other"),
    ];
    rsx! {
        div { class: "lb-stats-section",
            h4 { class: "lb-stats-subhead", "How Games End" }
            div { class: "lb-stats-stackbar",
                for (label, count, cls) in segments {
                    if count > 0 {
                        {
                            let pct = f64::from(count) / total * 100.0;
                            rsx! {
                                div {
                                    key: "{label}",
                                    class: "lb-stats-seg lb-stats-seg-{cls}",
                                    style: "width: {pct:.2}%",
                                    title: "{label}: {count} ({pct:.1}%)",
                                }
                            }
                        }
                    }
                }
            }
            div { class: "lb-stats-legend",
                for (label, count, cls) in segments {
                    if count > 0 {
                        {
                            let pct = f64::from(count) / total * 100.0;
                            rsx! {
                                span { key: "{label}", class: "lb-stats-leg-item",
                                    span { class: "lb-stats-dot lb-stats-seg-{cls}" }
                                    "{label} "
                                    b { "{count}" }
                                    " ({pct:.1}%)"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn TypeSharesChart(
    title: String,
    shares: Vec<TypeShare>,
    baseline: Option<Vec<TypeShare>>,
) -> Element {
    if shares.is_empty() {
        return rsx! {};
    }
    let max_share = shares
        .iter()
        .map(|s| s.share)
        .chain(baseline.iter().flat_map(|b| b.iter().map(|s| s.share)))
        .fold(0.01f64, f64::max);

    rsx! {
        div { class: "lb-stats-section",
            h4 { class: "lb-stats-subhead",
                "{title}"
                if baseline.is_some() {
                    span { class: "lb-stats-heading-note", " (gold = player · marker = other players' avg)" }
                }
            }
            div { class: "lb-stats-bars",
                for s in shares {
                    {
                        let base = baseline
                            .as_ref()
                            .and_then(|b| b.iter().find(|x| x.label == s.label));
                        let width = (s.share / max_share * 100.0).clamp(0.0, 100.0);
                        let base_pos = base.map(|b| (b.share / max_share * 100.0).clamp(0.0, 100.0));
                        rsx! {
                            div { key: "{s.label}", class: "lb-stats-bar-row",
                                span { class: "lb-stats-bar-label", "{s.label}" }
                                div { class: "lb-stats-bar-track",
                                    div { class: "lb-stats-bar-fill", style: "width: {width:.1}%" }
                                    if let Some(pos) = base_pos {
                                        div {
                                            class: "lb-stats-bar-field",
                                            style: "left: {pos:.1}%",
                                            title: format!("Field avg: {}", fmt_pct_val(base.unwrap().share)),
                                        }
                                    }
                                }
                                span { class: "lb-stats-bar-val",
                                    "{fmt_pct_val(s.share)}"
                                    span { class: "lb-stats-bar-sub", " ({s.per_game:.1}/g)" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn CardMetaExplorer(
    stats: Rc<GlobalStats>,
    card_stats: Rc<Vec<CardStat>>,
    on_filter_with: EventHandler<String>,
) -> Element {
    let mut category = use_signal(|| CardCategory::Kingdom);
    let mut search = use_signal(String::new);
    let mut min_games = use_signal(|| 1u32);
    let mut sort = use_signal(|| (CardSort::Boards, false));
    let games = stats.overview.games;
    let detailed_games = stats.playstyle.detailed_games;

    let q = search().trim().to_ascii_lowercase();
    let (sort_col, asc) = sort();

    let needs_detailed = matches!(
        sort_col,
        CardSort::BuyRate
            | CardSort::AvgBought
            | CardSort::Opening
            | CardSort::WinBought
            | CardSort::WinLift
            | CardSort::RatingLift
            | CardSort::MoreCopies
    );

    let mut rows: Vec<&CardStat> = card_stats
        .iter()
        .filter(|c| category().matches(&c.kind, c.basic))
        .filter(|c| {
            let n = if needs_detailed {
                c.detailed_board_games
            } else {
                c.board_games
            };
            n >= min_games()
        })
        .filter(|c| {
            q.is_empty()
                || c.card.to_ascii_lowercase().contains(&q)
                || c.set.to_ascii_lowercase().contains(&q)
                || c.types.iter().any(|t| t.to_ascii_lowercase().contains(&q))
        })
        .collect();

    let win_lift =
        |c: &CardStat| -> Option<f64> { Some(c.win_rate_when_bought? - c.win_rate_when_skipped?) };
    let empty_rate = |c: &CardStat| -> Option<f64> { ratio(c.emptied_games, c.board_games) };

    rows.sort_by(|a, b| {
        let ord = match sort_col {
            CardSort::Card => {
                if asc {
                    a.card.cmp(&b.card)
                } else {
                    b.card.cmp(&a.card)
                }
            }
            CardSort::Boards => cmp_u32(a.board_games, b.board_games, asc),
            CardSort::BuyRate => cmp_opt_f64(a.bought_seat_rate, b.bought_seat_rate, asc),
            CardSort::AvgBought => cmp_opt_f64(a.avg_bought, b.avg_bought, asc),
            CardSort::Opening => cmp_opt_f64(a.opening_rate, b.opening_rate, asc),
            CardSort::WinBought => cmp_opt_f64(a.win_rate_when_bought, b.win_rate_when_bought, asc),
            CardSort::WinLift => cmp_opt_f64(win_lift(a), win_lift(b), asc),
            CardSort::RatingLift => {
                cmp_opt_f64(a.rating_lift_when_bought, b.rating_lift_when_bought, asc)
            }
            CardSort::MoreCopies => {
                cmp_opt_f64(a.more_copies_win_rate, b.more_copies_win_rate, asc)
            }
            CardSort::ThreePile => cmp_opt_f64(a.three_pile_rate, b.three_pile_rate, asc),
            CardSort::EmptyRate => cmp_opt_f64(empty_rate(a), empty_rate(b), asc),
            CardSort::Turns => cmp_opt_f64(a.avg_game_turns, b.avg_game_turns, asc),
        };
        ord.then_with(|| b.detailed_board_games.cmp(&a.detailed_board_games))
            .then_with(|| b.board_games.cmp(&a.board_games))
            .then_with(|| a.card.cmp(&b.card))
    });

    let mut toggle = move |col: CardSort| {
        let (cur, cur_asc) = sort();
        if cur == col {
            sort.set((col, !cur_asc));
        } else {
            sort.set((col, matches!(col, CardSort::Card)));
        }
    };

    let arrow = |col: CardSort| -> &'static str {
        if sort_col == col {
            if asc { " ▲" } else { " ▼" }
        } else {
            ""
        }
    };

    rsx! {
        div { class: "lb-stats-subfilters",
            div { class: "lb-multibutton",
                for cat in [CardCategory::Kingdom, CardCategory::Basic, CardCategory::Landscapes, CardCategory::All] {
                    Oval {
                        key: "{cat.label()}",
                        active: category() == cat,
                        onclick: move |_| category.set(cat),
                        "{cat.label()}"
                    }
                }
            }
            div { class: "lb-multibutton", title: "Minimum appearances",
                for n in MIN_GAMES_OPTS {
                    Oval {
                        key: "min-{n}",
                        active: min_games() == n,
                        onclick: move |_| min_games.set(n),
                        "{n}+"
                    }
                }
            }
            input {
                class: "lb-input lb-stats-search",
                r#type: "search",
                placeholder: "Filter card, set or type…",
                value: "{search}",
                oninput: move |e| search.set(e.value()),
            }
            span { class: "lb-caption",
                "{rows.len()} cards shown · buy data for {detailed_games} of {games} matching games (Arena only)"
            }
        }
        div { class: "lb-stats-table-wrap",
            div { class: "lb-stats-grid lb-stats-cards-grid lb-stats-head",
                span { class: "lb-stats-sort", onclick: move |_| toggle(CardSort::Card), "Card{arrow(CardSort::Card)}" }
                span { class: "lb-stats-sort num", title: "Games where this card was on the board", onclick: move |_| toggle(CardSort::Boards), "Boards{arrow(CardSort::Boards)}" }
                span { class: "lb-stats-sort num", title: "% of Arena seats that bought (or used, for Ways) ≥ 1", onclick: move |_| toggle(CardSort::BuyRate), "Buy %{arrow(CardSort::BuyRate)}" }
                span { class: "lb-stats-sort num", title: "Average copies bought (or uses, for Ways) per seat", onclick: move |_| toggle(CardSort::AvgBought), "Avg{arrow(CardSort::AvgBought)}" }
                span { class: "lb-stats-sort num", title: "% of seats buying on turns 1–2", onclick: move |_| toggle(CardSort::Opening), "Open %{arrow(CardSort::Opening)}" }
                span { class: "lb-stats-sort num", title: "Score rate when buying ≥ 1 copy (ties = 0.5)", onclick: move |_| toggle(CardSort::WinBought), "Win %{arrow(CardSort::WinBought)}" }
                span { class: "lb-stats-sort num", title: "Score % when bought minus Score % when skipped", onclick: move |_| toggle(CardSort::WinLift), "Lift{arrow(CardSort::WinLift)}" }
                span { class: "lb-stats-sort num", title: "Rating-adjusted lift in 2p rated games (actual − expected score)", onclick: move |_| toggle(CardSort::RatingLift), "R-Lift{arrow(CardSort::RatingLift)}" }
                span { class: "lb-stats-sort num", title: "2p score % when gaining strictly more copies than opponent", onclick: move |_| toggle(CardSort::MoreCopies), "More %{arrow(CardSort::MoreCopies)}" }
                span { class: "lb-stats-sort num", title: "3-pile rate on boards with this card", onclick: move |_| toggle(CardSort::ThreePile), "3-Pile{arrow(CardSort::ThreePile)}" }
                span { class: "lb-stats-sort num", title: "% of games where this pile emptied", onclick: move |_| toggle(CardSort::EmptyRate), "Empty{arrow(CardSort::EmptyRate)}" }
                span { class: "lb-stats-sort num", title: "Average turns in decided games with this card", onclick: move |_| toggle(CardSort::Turns), "Turns{arrow(CardSort::Turns)}" }
            }
            div { class: "lb-stats-rows",
                if rows.is_empty() {
                    p { class: "lb-note", "No cards match these filters." }
                }
                for c in rows {
                    {
                        let lift = win_lift(c);
                        let er = empty_rate(c);
                        let card_for_filter = c.card.clone();
                        let kind_note = if c.kind != "Card" {
                            format!("{} · ", c.kind)
                        } else {
                            String::new()
                        };
                        rsx! {
                            div { key: "{c.card}", class: "lb-stats-grid lb-stats-cards-grid lb-stats-row",
                                span { class: "lb-stats-card-cell",
                                    CardHover { name: c.card.clone(),
                                        span { class: "lb-stats-card-name", "{c.card}" }
                                    }
                                    span { class: "lb-stats-card-meta",
                                        "{kind_note}"
                                        if !c.cost.is_empty() { "{c.cost} · " }
                                        "{c.set}"
                                    }
                                    button {
                                        class: "lb-stats-pin",
                                        title: "Filter all stats to boards with {c.card}",
                                        onclick: move |_| on_filter_with.call(card_for_filter.clone()),
                                        "boards"
                                    }
                                }
                                span { class: "num", title: "Buy data for {c.detailed_board_games} of {c.board_games} games with {c.card} (Arena only)", "{c.board_games}" }
                                span { class: "num", "{fmt_pct(c.bought_seat_rate)}" }
                                span { class: "num", "{fmt_num(c.avg_bought, 2)}" }
                                span { class: "num", "{fmt_pct(c.opening_rate)}" }
                                span { class: "num", title: "n = {c.bought_seats} seats", "{fmt_pct(c.win_rate_when_bought)}" }
                                span { class: "num {signed_class(lift, 0.005)}", "{fmt_signed_pct(lift)}" }
                                span { class: "num {signed_class(c.rating_lift_when_bought, 0.005)}", title: "n = {c.rating_lift_games} rated 2p seats", "{fmt_signed_pct(c.rating_lift_when_bought)}" }
                                span { class: "num", title: "n = {c.more_copies_games} 2p games with unequal copies", "{fmt_pct(c.more_copies_win_rate)}" }
                                span { class: "num", "{fmt_pct(c.three_pile_rate)}" }
                                span { class: "num", "{fmt_pct(er)}" }
                                span { class: "num", "{fmt_num(c.avg_game_turns, 1)}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn PlayersComparison(stats: Rc<GlobalStats>) -> Element {
    let mut search = use_signal(String::new);
    let mut min_games = use_signal(|| 1u32);
    let mut sort = use_signal(|| (PlayerSort::Rating, false));

    let q = search().trim().to_ascii_lowercase();
    let (sort_col, asc) = sort();

    let mut rows: Vec<&PlayerComparisonRow> = stats
        .players
        .iter()
        .filter(|p| p.games >= min_games())
        .filter(|p| {
            q.is_empty()
                || p.user.name.to_ascii_lowercase().contains(&q)
                || p.agent.as_ref().is_some_and(|a| {
                    a.display_name(&p.user.name)
                        .to_ascii_lowercase()
                        .contains(&q)
                        || a.model
                            .as_deref()
                            .is_some_and(|m| m.to_ascii_lowercase().contains(&q))
                        || a.name
                            .as_deref()
                            .is_some_and(|n| n.to_ascii_lowercase().contains(&q))
                })
        })
        .collect();

    rows.sort_by(|a, b| {
        let ord = match sort_col {
            PlayerSort::Rating => cmp_opt_f64(a.rating, b.rating, asc),
            PlayerSort::Games => cmp_u32(a.games, b.games, asc),
            PlayerSort::WinRate => cmp_opt_f64(Some(a.win_rate), Some(b.win_rate), asc),
            PlayerSort::ThreePile => cmp_opt_f64(a.three_pile_rate, b.three_pile_rate, asc),
            PlayerSort::Turns => cmp_opt_f64(a.avg_turns, b.avg_turns, asc),
            PlayerSort::VpDiff => cmp_opt_f64(a.avg_vp_diff, b.avg_vp_diff, asc),
            PlayerSort::Kingdom => {
                cmp_opt_f64(a.kingdom_bought_per_game, b.kingdom_bought_per_game, asc)
            }
            PlayerSort::Actions => {
                cmp_opt_f64(a.actions_bought_per_game, b.actions_bought_per_game, asc)
            }
            PlayerSort::Money => cmp_opt_f64(a.silver_gold_per_game, b.silver_gold_per_game, asc),
            PlayerSort::Trashed => cmp_opt_f64(a.trashed_per_game, b.trashed_per_game, asc),
            PlayerSort::ActsPerTurn => {
                cmp_opt_f64(a.actions_played_per_turn, b.actions_played_per_turn, asc)
            }
            PlayerSort::HighActions => cmp_opt_f64(a.high_action_rate, b.high_action_rate, asc),
            PlayerSort::PeakActions => {
                cmp_opt_f64(a.median_peak_actions_turn, b.median_peak_actions_turn, asc)
            }
            PlayerSort::FirstProv => {
                cmp_opt_f64(a.avg_first_province_turn, b.avg_first_province_turn, asc)
            }
        };
        ord.then_with(|| b.games.cmp(&a.games))
            .then_with(|| a.user.name.cmp(&b.user.name))
            .then_with(|| {
                let model = |p: &PlayerComparisonRow| p.agent.as_ref().and_then(|a| a.model_key());
                model(a).cmp(&model(b))
            })
    });

    let mut toggle = move |col: PlayerSort| {
        let (cur, cur_asc) = sort();
        if cur == col {
            sort.set((col, !cur_asc));
        } else {
            sort.set((
                col,
                matches!(col, PlayerSort::Turns | PlayerSort::FirstProv),
            ));
        }
    };

    let arrow = |col: PlayerSort| -> &'static str {
        if sort_col == col {
            if asc { " ▲" } else { " ▼" }
        } else {
            ""
        }
    };

    rsx! {
        div { class: "lb-stats-subfilters",
            div { class: "lb-multibutton", title: "Minimum games",
                for n in MIN_GAMES_OPTS {
                    Oval {
                        key: "pmin-{n}",
                        active: min_games() == n,
                        onclick: move |_| min_games.set(n),
                        "{n}+"
                    }
                }
            }
            input {
                class: "lb-input lb-stats-search",
                r#type: "search",
                placeholder: "Filter player or model…",
                value: "{search}",
                oninput: move |e| search.set(e.value()),
            }
            span { class: "lb-caption", "{rows.len()} players" }
        }
        div { class: "lb-stats-table-wrap",
            div { class: "lb-stats-grid lb-stats-players-grid lb-stats-head",
                span { "Player" }
                span { title: "Median Actions by sixth of the game. Brighter cells indicate more Actions, up to six.", "Playstyle" }
                span { class: "lb-stats-sort num", onclick: move |_| toggle(PlayerSort::Rating), "Rating{arrow(PlayerSort::Rating)}" }
                span { class: "lb-stats-sort num", onclick: move |_| toggle(PlayerSort::Games), "Games{arrow(PlayerSort::Games)}" }
                span { class: "lb-stats-sort num", title: "Score rate (ties count as 0.5)", onclick: move |_| toggle(PlayerSort::WinRate), "Win %{arrow(PlayerSort::WinRate)}" }
                span { class: "lb-stats-sort num", title: "3-pile ending rate", onclick: move |_| toggle(PlayerSort::ThreePile), "3-Pile{arrow(PlayerSort::ThreePile)}" }
                span { class: "lb-stats-sort num", title: "Average turns in decided games", onclick: move |_| toggle(PlayerSort::Turns), "Turns{arrow(PlayerSort::Turns)}" }
                span { class: "lb-stats-sort num", title: "Average VP differential (decided games)", onclick: move |_| toggle(PlayerSort::VpDiff), "VP Diff{arrow(PlayerSort::VpDiff)}" }
                span { class: "lb-stats-sort num", title: "Kingdom cards bought per game", onclick: move |_| toggle(PlayerSort::Kingdom), "King/G{arrow(PlayerSort::Kingdom)}" }
                span { class: "lb-stats-sort num", title: "Action cards bought per game", onclick: move |_| toggle(PlayerSort::Actions), "Act/G{arrow(PlayerSort::Actions)}" }
                span { class: "lb-stats-sort num", title: "Silver + Gold bought per game", onclick: move |_| toggle(PlayerSort::Money), "S+G/G{arrow(PlayerSort::Money)}" }
                span { class: "lb-stats-sort num", title: "Own cards trashed on own turn per game", onclick: move |_| toggle(PlayerSort::Trashed), "Trash/G{arrow(PlayerSort::Trashed)}" }
                span { class: "lb-stats-sort num", title: "Mean Action cards played per turn", onclick: move |_| toggle(PlayerSort::ActsPerTurn), "Act/T{arrow(PlayerSort::ActsPerTurn)}" }
                span { class: "lb-stats-sort num", title: "Games reaching 6 Actions on a turn", onclick: move |_| toggle(PlayerSort::HighActions), "6+ %{arrow(PlayerSort::HighActions)}" }
                span { class: "lb-stats-sort num", title: "Median peak Actions per game", onclick: move |_| toggle(PlayerSort::PeakActions), "Peak{arrow(PlayerSort::PeakActions)}" }
                span { class: "lb-stats-sort num", title: "Average turn of first Province or Colony", onclick: move |_| toggle(PlayerSort::FirstProv), "1st Prv{arrow(PlayerSort::FirstProv)}" }
            }
            div { class: "lb-stats-rows",
                if rows.is_empty() {
                    p { class: "lb-note", "No players match these filters." }
                }
                for p in rows {
                    {
                        let (title, effort, caption) = who_lines(&p.user, p.agent.as_ref());
                        let played_by = match &p.agent {
                            Some(a) => Some(PlayedBy::Agent(a.clone())),
                            None if p.user.kind == UserKind::Bot => Some(PlayedBy::Bot {
                                owner: p.user.owner.clone(),
                            }),
                            None => None,
                        };
                        rsx! {
                            Link {
                                key: "{p.user.name}/{p.agent.as_ref().and_then(|a| a.model_key()).unwrap_or_default()}",
                                class: "lb-stats-grid lb-stats-players-grid lb-stats-row lb-stats-player-link",
                                to: Route::Stats { player: Some(p.user.name.clone()), vs: None, vs_model: None },
                                span { class: "lb-stats-who",
                                    Face { user: p.user.clone(), played_by, size: "3.2vh" }
                                    span { class: "lb-stats-who-text",
                                        span { class: "lb-stats-who-name",
                                            "{title}"
                                            if let Some(e) = effort {
                                                span { class: "lb-board-effort", "{e}" }
                                            }
                                        }
                                        span { class: "lb-stats-card-meta", "{caption}" }
                                    }
                                }
                                {profiles::strip(p)}
                                span { class: "num", "{fmt_num(p.rating, 0)}" }
                                span { class: "num", title: "{p.wins}–{p.losses}–{p.ties}", "{p.games}" }
                                span { class: "num", class: if p.games < 10 { "lb-stats-muted" }, "{fmt_pct_val(p.win_rate)}" }
                                span { class: "num", "{fmt_pct(p.three_pile_rate)}" }
                                span { class: "num", "{fmt_num(p.avg_turns, 1)}" }
                                span { class: "num {signed_class(p.avg_vp_diff, 0.5)}", "{fmt_signed_num(p.avg_vp_diff, 1)}" }
                                span { class: "num", "{fmt_num(p.kingdom_bought_per_game, 1)}" }
                                span { class: "num", "{fmt_num(p.actions_bought_per_game, 1)}" }
                                span { class: "num", "{fmt_num(p.silver_gold_per_game, 1)}" }
                                span { class: "num", "{fmt_num(p.trashed_per_game, 1)}" }
                                span { class: "num", "{fmt_num(p.actions_played_per_turn, 2)}" }
                                span { class: "num", "{fmt_pct(p.high_action_rate)}" }
                                span {
                                    class: "num",
                                    title: format!(
                                        "Median per turn {} · Peak avg {} · median {} · max {}",
                                        fmt_num(p.median_actions_played_per_turn, 1),
                                        fmt_num(p.avg_peak_actions_turn, 1),
                                        fmt_num(p.median_peak_actions_turn, 1),
                                        fmt_opt_u32(p.max_peak_actions_turn)
                                    ),
                                    "{fmt_num(p.median_peak_actions_turn, 1)}"
                                }
                                span { class: "num",
                                    if let Some(t) = p.avg_first_province_turn { "T{t:.1}" } else { "—" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Embedded stats tab shown on a player's profile page (`UserPage` or `OfficialPlayerPage`).
#[component]
pub fn PlayerStatsPane(
    name: String,
    #[props(default)] official: bool,
    #[props(default)] initial_venue: Option<Venue>,
    #[props(default)] initial_rated: bool,
    /// Only games against this opponent: a `Matchup::key` and its `model`, empty for none.
    #[props(default)]
    vs: Option<(String, String)>,
) -> Element {
    let mut venue = use_signal(move || {
        if official {
            Some(Venue::Official)
        } else {
            initial_venue
        }
    });
    let mut players = use_signal(|| None::<u8>);
    let mut rated = use_signal(move || initial_rated);
    let mut series = use_signal(|| false);
    let cards = use_signal(Vec::<BoardTerm>::new);
    let tags = use_signal(Vec::<BoardTerm>::new);
    let mut last_stats = use_signal(|| None::<Rc<PlayerStats>>);
    let mut last_error = use_signal(|| None::<String>);

    let query = use_memo(move || StatsQuery {
        series: series(),
        venue: if official {
            Some(Venue::Official)
        } else {
            venue()
        },
        rated: rated(),
        players: players(),
        tags: tags(),
        cards: cards(),
        ..StatsQuery::default()
    });

    let found = use_resource(use_reactive!(|name, vs| {
        let mut q = query();
        if let Some((key, model)) = vs {
            q.vs = Some(key);
            q.vs_model = (!model.is_empty()).then_some(model);
        }
        async move {
            let res = if official {
                api::official_player_stats(&name, &q).await
            } else {
                api::player_stats(&name, &q).await
            };
            match res {
                Ok(s) => {
                    last_stats.set(Some(Rc::new(s)));
                    last_error.set(None);
                }
                Err(e) => last_error.set(Some(e.message)),
            }
        }
    }));

    let loading = *found.state().read() == UseResourceState::Pending;
    let shown = last_stats.read().clone();
    let err = if loading {
        None
    } else {
        last_error.read().clone()
    };
    let filters = shown.as_ref().map(|p| p.filters.clone());
    let venue_rate = |v: Option<Venue>| filters.as_ref().and_then(|f| f.venue(v).cloned());
    let count_rate = |n: Option<u8>| filters.as_ref().and_then(|f| f.players(n).cloned());
    let rated_rate = filters.as_ref().map(|f| f.rated.clone());

    rsx! {
        div { class: "lb-pstats",
            div { class: "lb-history-filters",
                if !official {
                    div { class: "lb-multibutton",
                        for (v, label) in VENUES {
                            Oval {
                                key: "{label}",
                                active: venue() == v,
                                onclick: move |_| venue.set(v),
                                "{label}"
                                WinRate { record: venue_rate(v) }
                            }
                        }
                    }
                }
                div { class: "lb-multibutton",
                    for (p, label) in PLAYER_COUNTS {
                        Oval {
                            key: "{label}",
                            active: players() == p,
                            onclick: move |_| players.set(p),
                            "{label}"
                            WinRate { record: count_rate(p) }
                        }
                    }
                }
                label { class: "lb-history-rated",
                    Switch { on: rated(), onclick: move |_| rated.toggle() }
                    "Rated"
                    WinRate { record: rated_rate }
                }
                if !official {
                    label { class: "lb-history-rated", title: "Count coached series' games, whose kingdoms were chosen",
                        Switch { on: series(), onclick: move |_| series.toggle() }
                        "Series"
                    }
                }
                CardFilters { cards }
                if loading && shown.is_some() {
                    span { class: "lb-caption", role: "status", "Updating…" }
                }
            }
            if let Some(ref s) = shown {
                BoardTagBar {
                    tags: s.board_tags.clone(),
                    all: Some(s.filters.all_boards.clone()),
                    terms: tags,
                }
            }
            div { class: "lb-pstats-scroll",
                if let Some(e) = err {
                    p { class: "lb-error", "{e}" }
                } else if let Some(stats) = shown {
                    if stats.overview.games == 0 {
                        p { class: "lb-note", "No finished games match these filters." }
                    } else {
                        PlayerStatsBody { stats }
                    }
                } else {
                    p { class: "lb-note", "Loading stats…" }
                }
            }
        }
    }
}

#[component]
fn PlayerStatsBody(stats: Rc<PlayerStats>) -> Element {
    let o = &stats.overview;
    let p = &stats.playstyle;
    let field = stats.field_playstyle.as_ref();

    let score_rate =
        (o.games > 0).then(|| (f64::from(o.wins) + 0.5 * f64::from(o.ties)) / f64::from(o.games));
    let three_pile_rate = ratio(o.three_pile_games, o.games);
    let close_wr = ratio(o.close_wins, o.close_games);
    let p1_wr = ratio(o.first_seat_wins, o.first_seat_games);
    let p2_wr = ratio(o.second_seat_wins, o.second_seat_games);

    let versus = stats.versus.clone();
    let against = versus
        .as_ref()
        .map(|v| super::matchup::seat_title(&v.opponent));
    rsx! {
        if let Some(v) = versus.clone() {
            super::matchup::MatchupHead { versus: v, overview: o.clone() }
        }
        div { class: "lb-stats-kpis lb-stats-kpis-compact",
            KpiCard {
                label: "Record",
                value: fmt_pct(score_rate),
                sub: format!("{}–{}–{} ({} decided)", o.wins, o.losses, o.ties, o.decided_games),
            }
            KpiCard {
                label: "3-Pile Rate",
                value: fmt_pct(three_pile_rate),
                sub: format!("{}W – {}L in 3-piles", o.three_pile_wins, o.three_pile_losses),
            }
            KpiCard {
                label: "VP Differential",
                value: format!("{} VP", fmt_signed_num(o.avg_vp_diff, 1)),
                sub: format!(
                    "Win {} · Loss {}",
                    fmt_signed_num(o.avg_win_margin, 1),
                    fmt_signed_num(o.avg_loss_margin, 1)
                ),
            }
            KpiCard {
                label: "Avg Turns",
                value: format!("{} t", fmt_num(o.avg_turns, 1)),
                sub: format!(
                    "Win {}t · Loss {}t",
                    fmt_num(o.avg_win_turns, 1),
                    fmt_num(o.avg_loss_turns, 1)
                ),
            }
            KpiCard {
                label: "Close Games (≤ 6 VP)",
                value: fmt_pct(close_wr),
                sub: format!("{} won of {} close", o.close_wins, o.close_games),
            }
            KpiCard {
                label: "Turn Order (2p)",
                value: format!("1st {} · 2nd {}", fmt_pct(p1_wr), fmt_pct(p2_wr)),
                sub: format!("{} as P1 · {} as P2", o.first_seat_games, o.second_seat_games),
            }
        }

        if stats.usage.all.games > 0 {
            details { class: "lb-usage",
                summary { "{super::usage::report_summary(&stats.usage)}" }
                super::usage::UsageReport { usage: stats.usage.clone(), games: o.games }
            }
        }

        EndingsBar { shape: o.clone() }

        if let Some(v) = versus.clone() {
            super::matchup::MarginStrip { versus: v.clone() }
            div { class: "lb-mu-pair",
                super::matchup::RecordBars { title: "Record by Length", buckets: v.by_length.clone() }
                super::matchup::RecordBars { title: "Record by Ending", buckets: v.by_ending.clone() }
            }
        }

        if p.detailed_games > 0 {
            if let Some(name) = against.clone() {
                h4 { class: "lb-stats-subhead",
                    "Playstyle vs {name} "
                    span { class: "lb-stats-heading-note", "({p.detailed_games} recorded Arena games · field shows only {name} in these games)" }
                }
            } else {
                h4 { class: "lb-stats-subhead",
                    "Playstyle vs Field "
                    span { class: "lb-stats-heading-note", "({p.detailed_games} recorded Arena games · field excludes this player)" }
                }
            }
            {actions::overview(p, field)}
            PlaystyleVsField { player: p.clone(), field: field.cloned(), against: against.clone() }

            TypeSharesChart {
                title: "Purchase Mix by Card Type",
                shares: p.type_shares.clone(),
                baseline: field.map(|f| f.type_shares.clone()),
            }

            if versus.is_none() && !stats.cards.is_empty() {
                PlayerCardsTable { cards: stats.cards.clone() }
            }
        }
        if let Some(v) = versus {
            super::matchup::VersusCards {
                cards: v.cards.clone(),
                player: super::matchup::seat_title(&v.player),
                opponent: super::matchup::seat_title(&v.opponent),
            }
        }
    }
}

#[component]
fn PlaystyleVsField(
    player: PlaystyleStats,
    field: Option<PlaystyleStats>,
    /// The one opponent the field is, if it is one.
    #[props(default)]
    against: Option<String>,
) -> Element {
    let field_title = against.unwrap_or_else(|| "Field".to_string());
    let rows: Vec<(&str, Option<f64>, Option<f64>, &str)> = vec![
        (
            "Kingdom cards bought / game",
            player.kingdom_bought_per_game,
            field.as_ref().and_then(|f| f.kingdom_bought_per_game),
            "num1",
        ),
        (
            "Distinct kingdom piles / game",
            player.distinct_kingdom_piles_per_game,
            field
                .as_ref()
                .and_then(|f| f.distinct_kingdom_piles_per_game),
            "num1",
        ),
        (
            "Actions bought / game",
            player.actions_bought_per_game,
            field.as_ref().and_then(|f| f.actions_bought_per_game),
            "num1",
        ),
        (
            "Silver + Gold bought / game",
            player.silver_gold_per_game,
            field.as_ref().and_then(|f| f.silver_gold_per_game),
            "num1",
        ),
        (
            "Action : Money ratio",
            player.action_to_money_ratio,
            field.as_ref().and_then(|f| f.action_to_money_ratio),
            "num2",
        ),
        (
            "Cards trashed / game",
            player.trashed_per_game,
            field.as_ref().and_then(|f| f.trashed_per_game),
            "num1",
        ),
        (
            "Mean Actions / turn",
            player.actions_played_per_turn,
            field.as_ref().and_then(|f| f.actions_played_per_turn),
            "num2",
        ),
        (
            "Median Actions / turn",
            player.median_actions_played_per_turn,
            field
                .as_ref()
                .and_then(|f| f.median_actions_played_per_turn),
            "num1",
        ),
        (
            "Mean peak / game",
            player.avg_peak_actions_turn,
            field.as_ref().and_then(|f| f.avg_peak_actions_turn),
            "num1",
        ),
        (
            "Median peak / game",
            player.median_peak_actions_turn,
            field.as_ref().and_then(|f| f.median_peak_actions_turn),
            "num1",
        ),
        (
            "Highest Action count",
            player.max_peak_actions_turn.map(f64::from),
            field
                .as_ref()
                .and_then(|f| f.max_peak_actions_turn)
                .map(f64::from),
            "integer",
        ),
        (
            "Multi-buy turns / game",
            player.multi_buy_turns_per_game,
            field.as_ref().and_then(|f| f.multi_buy_turns_per_game),
            "num1",
        ),
        (
            "Megaturn rate (≥ 18 VP turn)",
            player.megaturn_rate,
            field.as_ref().and_then(|f| f.megaturn_rate),
            "pct",
        ),
        (
            "First Province / Colony turn",
            player.avg_first_province_turn,
            field.as_ref().and_then(|f| f.avg_first_province_turn),
            "turn",
        ),
        (
            "Final deck size",
            player.final_deck_size,
            field.as_ref().and_then(|f| f.final_deck_size),
            "num1",
        ),
        (
            "Landscape usage rate",
            player.landscape_use_rate,
            field.as_ref().and_then(|f| f.landscape_use_rate),
            "pct",
        ),
        (
            "Alt VP / game (bounded-only boards)",
            player.alt_vp.bounded.alt_vp_per_game,
            field
                .as_ref()
                .and_then(|f| f.alt_vp.bounded.alt_vp_per_game),
            "num1",
        ),
        (
            "Alt VP / game (unbounded boards)",
            player.alt_vp.unbounded.alt_vp_per_game,
            field
                .as_ref()
                .and_then(|f| f.alt_vp.unbounded.alt_vp_per_game),
            "num1",
        ),
        (
            "Alt VP share of score (unbounded boards)",
            player.alt_vp.unbounded.alt_vp_share,
            field.as_ref().and_then(|f| f.alt_vp.unbounded.alt_vp_share),
            "pct",
        ),
    ];

    let fmt = |v: Option<f64>, kind: &str| match kind {
        "pct" => fmt_pct(v),
        "num2" => fmt_num(v, 2),
        "integer" => fmt_num(v, 0),
        "turn" => match v {
            Some(t) => format!("T{t:.1}"),
            None => "—".into(),
        },
        _ => fmt_num(v, 1),
    };

    let fmt_diff = |a: Option<f64>, b: Option<f64>, kind: &str| -> String {
        let (Some(x), Some(y)) = (a, b) else {
            return "—".into();
        };
        let d = x - y;
        match kind {
            "pct" => fmt_signed_pct(Some(d)),
            "num2" => fmt_signed_num(Some(d), 2),
            "integer" => fmt_signed_num(Some(d), 0),
            _ => fmt_signed_num(Some(d), 1),
        }
    };

    rsx! {
        h4 { class: "lb-stats-subhead", "Playstyle profile" }
        p { class: "lb-actions-note", "Each bar starts at zero. The blue tick marks the field on that row’s scale." }
        div { class: "lb-stats-vs-table",
            div { class: "lb-stats-vs-row lb-stats-head",
                span { "Metric" }
                span { class: "num", "Player" }
                span { class: "num", "{field_title}" }
                span { class: "num", "Delta" }
            }
            for (label, pv, fv, kind) in rows {
                div { key: "{label}", class: "lb-stats-vs-row lb-stats-row",
                    span { class: "lb-profile-metric",
                        "{label}"
                        {actions::comparison(pv, fv)}
                    }
                    span { class: "num lb-stats-bold", "{fmt(pv, kind)}" }
                    span { class: "num lb-stats-muted", "{fmt(fv, kind)}" }
                    span { class: "num", "{fmt_diff(pv, fv, kind)}" }
                }
            }

        }
    }
}

#[component]
fn PlayerCardsTable(cards: Vec<PlayerCardStat>) -> Element {
    let mut category = use_signal(|| CardCategory::Kingdom);
    let mut search = use_signal(String::new);
    let mut sort = use_signal(|| (PlayerCardSort::FieldDelta, false));

    let q = search().trim().to_ascii_lowercase();
    let (sort_col, asc) = sort();

    let mut rows: Vec<PlayerCardStat> = cards
        .into_iter()
        .filter(|c| category().matches(&c.kind, c.basic))
        .filter(|c| q.is_empty() || c.card.to_ascii_lowercase().contains(&q))
        .collect();

    let field_delta =
        |c: &PlayerCardStat| -> Option<f64> { Some(c.bought_rate - c.field_bought_rate?) };

    rows.sort_by(|a, b| {
        let ord = match sort_col {
            PlayerCardSort::Boards => cmp_u32(a.board_games, b.board_games, asc),
            PlayerCardSort::BuyRate => cmp_opt_f64(Some(a.bought_rate), Some(b.bought_rate), asc),
            PlayerCardSort::FieldDelta => cmp_opt_f64(field_delta(a), field_delta(b), asc),
            PlayerCardSort::AvgBought => cmp_opt_f64(Some(a.avg_bought), Some(b.avg_bought), asc),
            PlayerCardSort::OpenRate => {
                cmp_opt_f64(Some(a.opening_rate), Some(b.opening_rate), asc)
            }
            PlayerCardSort::WinBought => {
                cmp_opt_f64(a.win_rate_when_bought, b.win_rate_when_bought, asc)
            }
        };
        ord.then_with(|| b.board_games.cmp(&a.board_games))
            .then_with(|| a.card.cmp(&b.card))
    });

    let mut toggle = move |col: PlayerCardSort| {
        let (cur, cur_asc) = sort();
        if cur == col {
            sort.set((col, !cur_asc));
        } else {
            sort.set((col, false));
        }
    };

    let arrow = |col: PlayerCardSort| -> &'static str {
        if sort_col == col {
            if asc { " ▲" } else { " ▼" }
        } else {
            ""
        }
    };

    rsx! {
        div { class: "lb-stats-section",
            h4 { class: "lb-stats-subhead", "Card Tendencies ({rows.len()})" }
            div { class: "lb-stats-subfilters",
                div { class: "lb-multibutton",
                    for cat in [CardCategory::Kingdom, CardCategory::Basic, CardCategory::Landscapes] {
                        Oval {
                            key: "pc-{cat.label()}",
                            active: category() == cat,
                            onclick: move |_| category.set(cat),
                            "{cat.label()}"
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
            div { class: "lb-stats-grid lb-stats-pcards-grid lb-stats-head",
                span { "Card" }
                span { class: "lb-stats-sort num", onclick: move |_| toggle(PlayerCardSort::Boards), "Boards{arrow(PlayerCardSort::Boards)}" }
                span { class: "lb-stats-sort num", onclick: move |_| toggle(PlayerCardSort::BuyRate), "Buy %{arrow(PlayerCardSort::BuyRate)}" }
                span { class: "lb-stats-sort num", title: "Buy % minus other players' Buy %", onclick: move |_| toggle(PlayerCardSort::FieldDelta), "vs Field{arrow(PlayerCardSort::FieldDelta)}" }
                span { class: "lb-stats-sort num", onclick: move |_| toggle(PlayerCardSort::AvgBought), "Avg{arrow(PlayerCardSort::AvgBought)}" }
                span { class: "lb-stats-sort num", onclick: move |_| toggle(PlayerCardSort::OpenRate), "Open %{arrow(PlayerCardSort::OpenRate)}" }
                span { class: "lb-stats-sort num", onclick: move |_| toggle(PlayerCardSort::WinBought), "Win %{arrow(PlayerCardSort::WinBought)}" }
            }
            div { class: "lb-stats-pcards-rows",
                for c in rows {
                    {
                        let d = field_delta(&c);
                        rsx! {
                            div { key: "{c.card}", class: "lb-stats-grid lb-stats-pcards-grid lb-stats-row",
                                span { class: "lb-stats-card-cell",
                                    CardHover { name: c.card.clone(),
                                        span { class: "lb-stats-card-name", "{c.card}" }
                                    }
                                }
                                span { class: "num", "{c.board_games}" }
                                span { class: "num", "{fmt_pct_val(c.bought_rate)}" }
                                span { class: "num {signed_class(d, 0.005)}", "{fmt_signed_pct(d)}" }
                                span { class: "num", "{c.avg_bought:.2}" }
                                span { class: "num", "{fmt_pct_val(c.opening_rate)}" }
                                span { class: "num", title: "n = {c.bought_games} games bought", "{fmt_pct(c.win_rate_when_bought)}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::dioxus_core::Mutation;

    #[test]
    fn changing_one_filter_keeps_the_others() {
        let mut tags = vec![BoardTerm::has("trashing")];
        cycle_tag(&mut tags, "curser");
        assert_eq!(terms::to_param(&tags), "trashing,curser");
        cycle_tag(&mut tags, "curser");
        assert_eq!(terms::to_param(&tags), "trashing,!curser");
        cycle_tag(&mut tags, "curser");
        assert_eq!(terms::to_param(&tags), "trashing");

        let mut cards = terms::from_param("Village Green, !Chapel");
        put_term(&mut cards, BoardTerm::has("chapel"));
        assert_eq!(terms::to_param(&cards), "Village Green,chapel");
    }

    #[test]
    fn excluded_tags_stay_visible_when_no_boards_match() {
        let mut dom = VirtualDom::new(|| {
            let terms = use_signal(|| vec![BoardTerm::lacks("curser")]);
            let tags = vec![BoardTagInfo {
                id: "curser".into(),
                label: "Curser".into(),
                games: 0,
                win_rate: None,
            }];
            rsx! { BoardTagBar { tags, terms } }
        });
        assert!(dom.rebuild_to_vec().edits.iter().any(|edit| {
            matches!(edit, Mutation::CreateTextNode { value, .. } if value == "No Curser")
        }));
    }
}
