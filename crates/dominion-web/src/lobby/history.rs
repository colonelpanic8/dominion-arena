//! Finished games: the History tab, and the list of games and a game's sheet that a
//! player's page shares with it. Everything here comes from `/api/history` and
//! `/api/users/{name}` as the protocol's `PastGame`s.

mod turns;

use super::rules::{Pick, TableRules, Ternary};
use super::who::{SeatIcon, agent_title, seat_caption, seat_lines};
use super::{
    Fieldset, LobbyCtx, LobbyFrame, Oval, Tab, clock, create_table, day, flash, store, use_lobby,
    use_toast,
};
use crate::account::{Account, use_account};
use crate::api;
use crate::app::{Route, use_cards};
use crate::card::{CardHover, CardSize, CardView};
use crate::platform;
use dioxus::prelude::*;
use dioxus::router::Navigator;
use dominion_protocol::lobby::{
    Arranged, HeadToHeadQuery, History, HistoryQuery, Matchup, PastGame, PastPlayer, PlayedBy,
    Pool, Venue,
};

/// Games asked for at a time.
const PAGE: usize = 30;

const VENUES: [(Option<Venue>, &str); 3] = [
    (None, "All"),
    (Some(Venue::Arena), "Arena"),
    (Some(Venue::Official), "dominion.games"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainPane {
    Game,
    Rivals,
    Stats,
}

fn sheet(shown: Option<PastGame>, side: Option<String>) -> Element {
    match shown {
        Some(g) => rsx! { Sheet { key: "{g.id}", game: g, side } },
        None => rsx! { div { class: "lb-sheet" } },
    }
}

#[component]
pub fn HistoryTab(
    #[props(default)] pattern: Option<String>,
    #[props(default)] focus: Option<String>,
    #[props(default)] model: Option<String>,
    #[props(default)] boards: Option<String>,
) -> Element {
    let account = use_account();
    let me = account.me.read().as_ref().map(|m| m.user.name.clone());
    rsx! {
        LobbyFrame { tab: Tab::History,
            GameBrowser {
                title: "Game History",
                me,
                user: focus,
                pattern,
                model,
                boards,
            }
        }
    }
}

/// Finished games beside the sheet of the one picked: everyone's (`me` may narrow them
/// to their own), only `user`'s, told from their side, or only those with `player` on
/// dominion.games.
#[component]
pub fn GameBrowser(
    title: String,
    #[props(default)] pattern: Option<String>,
    #[props(default)] model: Option<String>,
    #[props(default)] boards: Option<String>,
    #[props(default)] me: Option<String>,
    #[props(default)] user: Option<String>,
    #[props(default)] player: Option<String>,
    // Shown over the games, or with `profile` in a tab of that name beside them.
    #[props(default)] profile: Option<String>,
    #[props(default = VNode::empty())] top: Element,
) -> Element {
    let scoped = pattern.is_some();
    let mut style = use_signal(|| pattern.unwrap_or_default());
    let scope = model
        .as_deref()
        .filter(|m| !m.is_empty())
        .unwrap_or_default()
        .to_owned();
    let mut on_games = use_signal(|| false);
    let mut venue = use_signal(|| None::<Venue>);
    let mut mine = use_signal(|| false);
    let mut rated = use_signal(|| false);
    let mut voided = use_signal(|| false);
    let mut text = use_signal(String::new);
    let mut debounced_text = use_signal(String::new);
    use_resource(move || {
        let value = text();
        async move {
            if !value.trim().is_empty() {
                crate::platform::sleep(250).await;
            }
            if *debounced_text.peek() != value {
                debounced_text.set(value);
            }
        }
    });
    let mut picked = use_signal(|| None::<String>);
    let mut more = use_signal(|| None::<History>);
    let mut loading = use_signal(|| None::<dioxus::core::Task>);
    // A player's page only: right pane tab, with opponent filter state.
    let mut main_pane = use_signal(|| MainPane::Game);
    let mut rivals_venue = use_signal(|| None::<Venue>);
    let mut rivals_rated = use_signal(|| true);
    let mut rivals_sort = use_signal(RivalsOrder::default);
    let mut who = use_signal(String::new);
    // The opponent picked in Head to head: its key, model (empty for none) and name as the
    // chip shows it.
    let mut vs = use_signal(|| None::<(String, String, String)>);
    let fixed = user.clone();
    let me_now = me.clone();
    let named = player.clone();
    let query = use_memo(move || HistoryQuery {
        style: Some(style()).filter(|s| !s.is_empty()),
        model: model.clone(),
        boards: boards.clone(),
        user: fixed.clone().or_else(|| me_now.clone().filter(|_| mine())),
        venue: if named.is_some() {
            Some(Venue::Official)
        } else {
            venue()
        },
        player: named.clone(),
        rated: rated(),
        voided: voided(),
        q: Some(debounced_text()).filter(|t| !t.trim().is_empty()),
        vs: vs().map(|(key, _, _)| key),
        vs_model: vs().map(|(_, model, _)| model),
        limit: Some(PAGE),
        before: None,
        after_id: None,
    });
    let first = use_resource(move || {
        let q = query();
        if let Some(task) = loading.take() {
            task.cancel();
        }
        more.set(None);
        async move { api::history(&q).await }
    });
    let (games, next, error) = match &*first.read() {
        Some(Ok(h)) => {
            let mut games = h.games.clone();
            let more = more.read();
            if let Some(page) = more.as_ref() {
                games.extend(page.games.iter().cloned());
            }
            let last = more.as_ref().unwrap_or(h);
            (games, last.next.map(|t| (t, last.next_id.clone())), None)
        }
        Some(Err(e)) => (vec![], None, Some(e.message.clone())),
        None => (vec![], None, None),
    };
    let has_more = next.is_some();
    let load_more = move |_| {
        let Some((before, after_id)) = next.clone() else {
            return;
        };
        let mut q = query();
        q.before = Some(before);
        q.after_id = after_id;
        if loading.peek().is_some() {
            return;
        }
        loading.set(Some(spawn(async move {
            if let Ok(page) = api::history(&q).await {
                let mut more = more.write();
                let history = more.get_or_insert_with(History::default);
                history.games.extend(page.games);
                history.next = page.next;
                history.next_id = page.next_id;
            }
            loading.set(None);
        })));
    };
    let shown = (picked.read().as_ref())
        .and_then(|id| games.iter().find(|g| &g.id == id))
        .or(games.first())
        .cloned();
    let mut last_day = String::new();
    let items: Vec<(Option<String>, PastGame, bool)> = (games.iter())
        .map(|g| {
            let label = day(g.ended);
            let heading = (label != last_day).then(|| label.clone());
            last_day = label;
            let on = shown.as_ref().is_some_and(|s| s.id == g.id);
            (heading, g.clone(), on)
        })
        .collect();
    rsx! {
        div { class: "lb-history",
            div { class: "lb-history-side",
                if profile.is_none() {
                    {top.clone()}
                }
                Fieldset {
                    class: "lb-history-games",
                    title: if profile.is_none() { title.clone() } else { String::new() },
                    after_title: rsx! {
                        if let Some(name) = profile.clone() {
                            PaneTabs {
                                tabs: vec![name, title.clone()],
                                on: usize::from(on_games()),
                                onpick: move |i| on_games.set(i == 1),
                            }
                        }
                    },
                    if profile.is_some() && !on_games() {
                        {top}
                    } else {
                        div { class: "lb-history-filters", display: if player.is_some() { "none" },
                            div { class: "lb-multibutton",
                                for (v, label) in VENUES {
                                    Oval {
                                        key: "{label}",
                                        active: venue() == v,
                                        "data-venue": "{label}",
                                        onclick: move |_| venue.set(v),
                                        "{label}"
                                    }
                                }
                            }
                        }
                        div { class: "lb-history-filters",
                            if user.is_none() && me.is_some() {
                                div { class: "lb-multibutton",
                                    for (m, label) in [(true, "Mine"), (false, "Everyone")] {
                                        Oval {
                                            key: "{label}",
                                            active: mine() == m,
                                            onclick: move |_| mine.set(m),
                                            "{label}"
                                        }
                                    }
                                }
                            }
                            label { class: "lb-history-rated",
                                super::Switch { on: rated(), onclick: move |_| rated.toggle() }
                                "Rated"
                            }
                            label { class: "lb-history-rated", title: "Show voided games too",
                                super::Switch { on: voided(), onclick: move |_| voided.toggle() }
                                "Voided"
                            }
                            input {
                                class: "lb-input lb-history-search",
                                r#type: "search",
                                placeholder: "Player, agent or card",
                                "aria-label": "Find a player, agent or card",
                                value: "{text}",
                                oninput: move |e| text.set(e.value()),
                            }
                        }
                        div { class: "lb-history-filters",
                            select {
                                class: "lb-input",
                                "aria-label": "Game pattern",
                                value: "{style}",
                                onchange: move |e| style.set(e.value()),
                                option { value: "", "All game patterns" }
                                for &(key, label) in dominion_protocol::stats::HISTORY_STYLES {
                                    option {
                                        key: "{key}",
                                        value: "{key}",
                                        selected: style() == key,
                                        "{label}"
                                    }
                                }
                            }
                            if scoped {
                                span { class: "lb-actions-note",
                                    "{user.as_deref().unwrap_or_default()} {dominion_protocol::lobby::format_model_id(&scope)} · Stats filters"
                                }
                                Link {
                                    class: "lb-style-link",
                                    to: Route::History {},
                                    "Clear filters"
                                }
                            }
                        }
                        if let (Some(name), Some((_, _, against))) = (&user, vs()) {
                            div { class: "lb-h2h-chip", "data-vs": "{against}",
                                "{profile.as_deref().unwrap_or(name)} vs "
                                b { "{against}" }
                                button {
                                    class: "lb-h2h-clear",
                                    title: "Every game",
                                    "aria-label": "Show every game",
                                    onclick: move |_| {
                                        vs.set(None);
                                        picked.set(None);
                                    },
                                    "✕"
                                }
                            }
                        }
                        div { class: "lb-list lb-history-list",
                            if let Some(e) = error {
                                p { class: "lb-error", "{e}" }
                            } else if first.read().is_none() {
                                p { class: "lb-note", "Loading games…" }
                            } else if games.is_empty() {
                                p { class: "lb-note", "No finished games match." }
                            }
                            for (heading, g, on) in items {
                                div { key: "{g.id}", class: "lb-history-item",
                                    if let Some(h) = heading {
                                        div { class: "lb-list-head lb-history-day", "{h}" }
                                    }
                                    Entry {
                                        game: g.clone(),
                                        on,
                                        onpick: {
                                            let id = g.id.clone();
                                            move |_| {
                                                picked.set(Some(id.clone()));
                                                main_pane.set(MainPane::Game);
                                            }
                                        },
                                    }
                                }
                            }
                            if has_more {
                                div { class: "lb-oval lb-history-more", onclick: load_more, "More games" }
                            }
                        }
                    }
                }
            }
            if let Some(name) = user.clone() {
                Fieldset {
                    class: "lb-history-main",
                    after_title: rsx! {
                        PaneTabs {
                            tabs: vec!["Game".to_string(), "Head to head".to_string(), "Stats".to_string()],
                            on: match main_pane() {
                                MainPane::Game => 0,
                                MainPane::Rivals => 1,
                                MainPane::Stats => 2,
                            },
                            onpick: move |i| main_pane.set(match i {
                                1 => MainPane::Rivals,
                                2 => MainPane::Stats,
                                _ => MainPane::Game,
                            }),
                        }
                    },
                    match main_pane() {
                        MainPane::Rivals => rsx! {
                            div { class: "lb-history-filters",
                                div { class: "lb-multibutton",
                                    for (v, label) in VENUES {
                                        Oval {
                                            key: "{label}",
                                            active: rivals_venue() == v,
                                            "data-venue": "{label}",
                                            onclick: move |_| rivals_venue.set(v),
                                            "{label}"
                                        }
                                    }
                                }
                                label { class: "lb-history-rated",
                                    super::Switch { on: rivals_rated(), onclick: move |_| rivals_rated.toggle() }
                                    "Rated"
                                }
                                input {
                                    class: "lb-input lb-history-search",
                                    r#type: "search",
                                    placeholder: "Opponent",
                                    "aria-label": "Find an opponent",
                                    value: "{who}",
                                    oninput: move |e| who.set(e.value()),
                                }
                            }
                            Rivals {
                                name,
                                venue: rivals_venue(),
                                rated: rivals_rated(),
                                who: who(),
                                order: rivals_sort(),
                                onsort: move |by| rivals_sort.set(rivals_sort().toggle(by)),
                                onpick: move |m: Matchup| {
                                    let against = match &m.seat.played_by {
                                        PlayedBy::Agent(a) if m.model.is_some() => {
                                            a.display_name(m.seat.account.as_deref().unwrap_or(&m.seat.name))
                                        }
                                        _ => m.seat.name.clone(),
                                    };
                                    vs.set(Some((m.key, m.model.unwrap_or_default(), against)));
                                    venue.set(rivals_venue());
                                    rated.set(rivals_rated());
                                    text.set(String::new());
                                    picked.set(None);
                                    main_pane.set(MainPane::Stats);
                                    on_games.set(true);
                                },
                            }
                        },
                        MainPane::Stats => rsx! {
                            super::stats::PlayerStatsPane {
                                name,
                                initial_venue: venue(),
                                initial_rated: rated(),
                                vs: vs().map(|(key, model, _)| (key, model)),
                            }
                        },
                        MainPane::Game => sheet(shown, user.clone()),
                    }
                }
            } else if let Some(name) = player.clone() {
                Fieldset {
                    class: "lb-history-main",
                    after_title: rsx! {
                        PaneTabs {
                            tabs: vec!["Game".to_string(), "Stats".to_string()],
                            on: usize::from(main_pane() == MainPane::Stats),
                            onpick: move |i| main_pane.set(if i == 1 {
                                MainPane::Stats
                            } else {
                                MainPane::Game
                            }),
                        }
                    },
                    if main_pane() == MainPane::Stats {
                        super::stats::PlayerStatsPane {
                            name,
                            official: true,
                            initial_venue: Some(Venue::Official),
                            initial_rated: rated(),
                        }
                    } else {
                        {sheet(shown, None)}
                    }
                }
            } else {
                {sheet(shown, None)}
            }
        }
    }
}

/// Tabs in a fieldset's title, in place of its title.
#[component]
pub(super) fn PaneTabs(tabs: Vec<String>, on: usize, onpick: EventHandler<usize>) -> Element {
    rsx! {
        span { class: "lb-pane-tabs", role: "tablist",
            for (i, label) in tabs.into_iter().enumerate() {
                button {
                    key: "{i}",
                    class: if i == on { "lb-pane-tab on" } else { "lb-pane-tab" },
                    role: "tab",
                    "aria-selected": "{i == on}",
                    onclick: move |_| onpick.call(i),
                    "{label}"
                }
            }
        }
    }
}

/// Which column orders a player's head-to-head table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RivalsSort {
    WinRate,
    #[default]
    Games,
}

/// How a player's head-to-head table is ordered: which column and whether smallest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RivalsOrder {
    pub by: RivalsSort,
    pub ascending: bool,
}

impl Default for RivalsOrder {
    fn default() -> Self {
        Self {
            by: RivalsSort::Games,
            ascending: false,
        }
    }
}

impl RivalsOrder {
    /// Click a column header: flip direction if already active, else sort highest first.
    pub fn toggle(self, by: RivalsSort) -> Self {
        if self.by == by {
            Self {
                by,
                ascending: !self.ascending,
            }
        } else {
            Self {
                by,
                ascending: false,
            }
        }
    }
}

/// Score share in percent, ties counting as half a win.
fn win_pct(m: &Matchup) -> f64 {
    (f64::from(m.wins) + f64::from(m.ties) / 2.0) * 100.0 / f64::from(m.games.max(1))
}

/// Exact comparison of `(wins + ties/2) / games`, without floating-point drift.
fn cmp_win_rate(a: &Matchup, b: &Matchup) -> std::cmp::Ordering {
    let score = |m: &Matchup| u128::from(m.wins) * 2 + u128::from(m.ties);
    let denom = |m: &Matchup| u128::from(m.games.max(1));
    (score(a) * denom(b)).cmp(&(score(b) * denom(a)))
}

/// Orders head-to-head matchups by `order`, breaking ties by games played (when sorting
/// by win percentage), latest met, opponent key and model.
pub fn sort_rivals(matchups: &mut [Matchup], order: RivalsOrder) {
    matchups.sort_by(|a, b| {
        let primary = match order.by {
            RivalsSort::WinRate => cmp_win_rate(a, b),
            RivalsSort::Games => a.games.cmp(&b.games),
        };
        let primary = if order.ascending {
            primary
        } else {
            primary.reverse()
        };
        let tie = match order.by {
            RivalsSort::WinRate => b.games.cmp(&a.games),
            RivalsSort::Games => std::cmp::Ordering::Equal,
        };
        primary
            .then(tie)
            .then_with(|| b.last.cmp(&a.last))
            .then_with(|| a.key.cmp(&b.key))
            .then_with(|| a.model.cmp(&b.model))
    });
}

/// Player `name`'s record against each opponent, sortable by win percentage or games
/// played; a pick narrows the games to those against them.
#[component]
fn Rivals(
    name: String,
    venue: Option<Venue>,
    rated: bool,
    who: String,
    order: RivalsOrder,
    onsort: EventHandler<RivalsSort>,
    onpick: EventHandler<Matchup>,
) -> Element {
    let found = use_resource(use_reactive!(|name, venue, rated| async move {
        api::head_to_head(&name, &HeadToHeadQuery { venue, rated }).await
    }));
    let who = who.trim().to_lowercase();
    let mut shown: Vec<Matchup> = match &*found.read() {
        Some(Ok(h)) => (h.opponents.iter())
            .filter(|m| {
                let title = seat_lines(&m.seat).title;
                let shown = m.seat.display_name(Venue::Arena);
                who.is_empty()
                    || [&m.seat.name, &title, &shown]
                        .iter()
                        .any(|n| n.to_lowercase().contains(&who))
            })
            .cloned()
            .collect(),
        _ => vec![],
    };
    sort_rivals(&mut shown, order);
    let total = match &*found.read() {
        Some(Ok(h)) => h.opponents.len(),
        _ => 0,
    };
    let note = match &*found.read() {
        None => None,
        Some(Err(e)) => Some(e.message.clone()),
        Some(Ok(_)) if total == 0 && rated => {
            Some("No rated games yet. Turn off Rated to count every game.".to_string())
        }
        Some(Ok(_)) if total == 0 => Some("No finished games against anyone yet.".to_string()),
        Some(Ok(_)) if shown.is_empty() => Some("No opponent matches.".to_string()),
        Some(Ok(_)) => None,
    };
    let head_sort = |col: RivalsSort, label: &'static str| {
        let active = order.by == col;
        let arrow = if active {
            if order.ascending { "▲" } else { "▼" }
        } else {
            ""
        };
        let aria_sort = if active {
            if order.ascending {
                "ascending"
            } else {
                "descending"
            }
        } else {
            "none"
        };
        let title = match (col, active, order.ascending) {
            (RivalsSort::WinRate, true, false) => {
                "Sorted by win percentage (highest first) — click for lowest first"
            }
            (RivalsSort::WinRate, true, true) => {
                "Sorted by win percentage (lowest first) — click for highest first"
            }
            (RivalsSort::WinRate, false, _) => "Sort by win percentage",
            (RivalsSort::Games, true, false) => {
                "Sorted by games played (most first) — click for fewest first"
            }
            (RivalsSort::Games, true, true) => {
                "Sorted by games played (fewest first) — click for most first"
            }
            (RivalsSort::Games, false, _) => "Sort by games played",
        };
        let data_sort = match col {
            RivalsSort::WinRate => "win-rate",
            RivalsSort::Games => "games",
        };
        let class = if active {
            "lb-h2h-sort on"
        } else {
            "lb-h2h-sort"
        };
        rsx! {
            span { class: "lb-h2h-num", "aria-sort": aria_sort,
                button {
                    r#type: "button",
                    class,
                    title,
                    "data-sort": data_sort,
                    "aria-pressed": "{active}",
                    onclick: move |_| onsort.call(col),
                    "{label}"
                    if !arrow.is_empty() {
                        span { class: "lb-h2h-arrow", "aria-hidden": "true", "{arrow}" }
                    }
                }
            }
        }
    };
    rsx! {
        div { class: "lb-h2h-line lb-h2h-head lb-list-head",
            span {}
            span { "Opponent" }
            span { "Won – Lost – Tied" }
            {head_sort(RivalsSort::WinRate, "Win %")}
            {head_sort(RivalsSort::Games, "Games")}
        }
        div { class: "lb-list lb-h2h-list",
            if let Some(n) = note {
                p { class: "lb-note", "{n}" }
            }
            for m in shown {
                Rival { key: "{m.key}/{m.model.clone().unwrap_or_default()}", matchup: m.clone(), onpick }
            }
        }
        if total > 0 {
            div { class: "lb-h2h-foot",
                if total == 1 { "1 opponent" } else { "{total} opponents" }
            }
        }
    }
}

/// Where an opponent's name leads: their account's page, else their dominion.games page.
pub fn rival_route(seat: &PastPlayer) -> Option<Route> {
    match (&seat.account, &seat.played_by) {
        (Some(name), _) => Some(Route::User { name: name.clone() }),
        (None, PlayedBy::Official) => Some(Route::OfficialPlayer {
            name: seat.name.clone(),
        }),
        (None, _) => None,
    }
}

/// One opponent's row: who they are, the record as numbers and a bar, the share won.
#[component]
fn Rival(matchup: Matchup, onpick: EventHandler<Matchup>) -> Element {
    let Matchup {
        seat,
        games,
        wins,
        losses,
        ties,
        last,
        ..
    } = matchup.clone();
    let share = |n: u32| {
        format!(
            "width: {:.2}%",
            f64::from(n) * 100.0 / f64::from(games.max(1))
        )
    };
    let won = win_pct(&matchup);
    let tone = match won {
        w if w >= 60.0 => "lb-h2h-num lb-h2h-pct high",
        w if w <= 40.0 => "lb-h2h-num lb-h2h-pct low",
        _ => "lb-h2h-num lb-h2h-pct",
    };
    let lines = seat_lines(&seat);
    let met = format!("met {} at {}", day(last).to_lowercase(), clock(last));
    let pick = matchup.clone();
    let key = matchup.clone();
    rsx! {
        div {
            class: "lb-h2h-line lb-h2h-row",
            role: "button",
            tabindex: "0",
            "data-opponent": "{matchup.key}",
            onclick: move |_| onpick.call(pick.clone()),
            onkeydown: move |e: KeyboardEvent| {
                if matches!(e.key(), Key::Enter) || e.key() == Key::Character(" ".into()) {
                    e.prevent_default();
                    onpick.call(key.clone());
                }
            },
            SeatIcon { played_by: seat.played_by.clone() }
            span { class: "lb-h2h-who",
                span { class: "lb-h2h-title",
                    match rival_route(&seat) {
                        Some(to) => rsx! {
                            span {
                                class: "lb-h2h-name-wrap",
                                onclick: |e| e.stop_propagation(),
                                onkeydown: |e| e.stop_propagation(),
                                Link { class: "lb-h2h-name", to, "{lines.title}" }
                            }
                        },
                        None => rsx! { span { class: "lb-h2h-name", "{lines.title}" } },
                    }
                    if let Some(e) = lines.effort {
                        span { class: "lb-board-effort", title: "Reasoning effort", "{e}" }
                    }
                }
                span { class: "lb-caption",
                    "{lines.caption}"
                    span { class: "lb-h2h-met", " · {met}" }
                }
            }
            span { class: "lb-h2h-record",
                span { class: "lb-h2h-score",
                    span { class: "won", "{wins}" }
                    span { class: "dash", "–" }
                    span { class: "lost", "{losses}" }
                    if ties > 0 {
                        span { class: "dash", "–" }
                        span { class: "tied", "{ties}" }
                    }
                }
                span { class: "lb-h2h-bar",
                    span { class: "won", style: share(wins) }
                    span { class: "tied", style: share(ties) }
                    span { class: "lost", style: share(losses) }
                }
            }
            span { class: tone, "{won.round()}%" }
            span { class: "lb-h2h-num lb-h2h-games", "{games}" }
        }
    }
}

/// Where a seat's name leads: a dominion.games seat to that name's page, any other to
/// the page of the account that played it.
pub fn name_route(venue: Venue, p: &PastPlayer) -> Option<Route> {
    match venue {
        Venue::Official => Some(Route::OfficialPlayer {
            name: p.name.clone(),
        }),
        Venue::Arena => (p.account.clone()).map(|name| Route::User { name }),
    }
}

/// The account behind a seat played under another name (an official account's): its
/// caption leads to that account's page.
fn behind(p: &PastPlayer) -> Option<String> {
    p.account.clone().filter(|a| *a != p.name)
}

/// The seat `name`'s account played.
pub fn seat_of<'a>(game: &'a PastGame, name: &str) -> Option<&'a PastPlayer> {
    let theirs = |p: &&PastPlayer| {
        p.account
            .as_deref()
            .is_some_and(|a| a.eq_ignore_ascii_case(name))
    };
    game.players.iter().find(theirs)
}

/// The players by place, ties by seat.
/// The players in seat order, first player first.
fn by_seat(game: &PastGame) -> Vec<&PastPlayer> {
    let mut players: Vec<&PastPlayer> = game.players.iter().collect();
    players.sort_by_key(|p| p.seat);
    players
}

fn standings(game: &PastGame) -> Vec<&PastPlayer> {
    let mut players: Vec<&PastPlayer> = game.players.iter().collect();
    players.sort_by_key(|p| (p.rank, p.seat));
    players
}

/// The seat an official account played the game from.
fn official_seat(game: &PastGame) -> Option<&PastPlayer> {
    let ours = |p: &&PastPlayer| p.played_by != PlayedBy::Official;
    (game.venue == Venue::Official)
        .then(|| game.players.iter().find(ours))
        .flatten()
}

/// How it ended, in words: the server's `provinces-gone` as "Provinces gone".
pub fn reason(code: &str) -> String {
    let words = code.replace('-', " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

const VOIDED: &str = "Voided: taken out of the record, it counts for no rating or tally";

/// Where and how a game was played, in a few words.
fn how(game: &PastGame, pools: &dominion_protocol::lobby::PoolCatalog) -> String {
    let mut parts = vec![];
    match game.venue {
        Venue::Arena => parts.push("Arena".to_string()),
        Venue::Official => parts.push("dominion.games".to_string()),
    }
    match (game.arranged, official_seat(game)) {
        (Some(Arranged::Automatch), _) => parts.push("Automatch".into()),
        (Some(Arranged::Table), _) => parts.push("Table".into()),
        (Some(Arranged::Tokens), _) => parts.push("By token".into()),
        (Some(Arranged::Agents), _) => parts.push("Agents".into()),
        (Some(Arranged::Series), _) => parts.push("Series".into()),
        (None, Some(p)) => parts.push(format!("as {}", p.name)),
        (None, None) => {}
    }
    // A voided game says so in a badge of its own.
    match (game.rated, game.voided) {
        (_, Some(_)) => {}
        (true, None) => parts.push(match narrow_pool(game) {
            Some(pool) => format!("Rated in {}", pools.name(pool)),
            None => "Rated".into(),
        }),
        (false, None) => parts.push("Unrated".into()),
    }
    parts.join(" · ")
}

/// The card pool it is in, if not the widest.
fn narrow_pool(game: &PastGame) -> Option<Pool> {
    game.pool.filter(|p| *p != Pool::Wide)
}

/// The last turn played: its number, and the last seat (in seat order) to take it: the
/// seats up to it have played that turn.
struct LastTurn {
    turn: u32,
    seat: usize,
    of: usize,
}

fn last_turn(seated: &[&PastPlayer]) -> Option<LastTurn> {
    let turn = seated.iter().map(|p| p.turns).max().filter(|t| *t > 0)?;
    let seat = seated.iter().rposition(|p| p.turns == turn)?;
    Some(LastTurn {
        turn,
        seat,
        of: seated.len(),
    })
}

/// How long a game took, from its start to its end.
fn length(game: &PastGame) -> Option<String> {
    let ms = game
        .ended
        .checked_sub(game.started)
        .filter(|_| game.started > 0)?;
    let minutes = (ms + 30_000) / 60_000;
    Some(if minutes >= 60 {
        format!("{}h {:02}m", minutes / 60, minutes % 60)
    } else {
        format!("{minutes} min")
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Glyph {
    Victory,
    Piles,
    Flag,
    Clock,
}

/// How a game ended, as the list's rail says it: a word, its colour and mark, and who
/// left it if someone did.
struct Ending {
    word: String,
    tone: &'static str,
    glyph: Glyph,
    title: String,
    why: Option<String>,
}

fn ending(game: &PastGame) -> Ending {
    let out = game
        .players
        .iter()
        .find(|p| p.resigned)
        .map(|p| p.display_name(game.venue));
    let end = |word: &str, tone, glyph, title: &str| Ending {
        word: word.into(),
        tone,
        glyph,
        title: title.into(),
        why: None,
    };
    match game.reason.as_str() {
        "provinces-gone" => end(
            "Provinces",
            "victory",
            Glyph::Victory,
            "The Provinces ran out",
        ),
        "colonies-gone" => end(
            "Colonies",
            "victory",
            Glyph::Victory,
            "The Colonies ran out",
        ),
        "piles-empty" => end(
            "Three pile",
            "piles",
            Glyph::Piles,
            "Three Supply piles ran out",
        ),
        "turn-limit" => end(
            "Turn limit",
            "other",
            Glyph::Clock,
            "The turn limit was reached",
        ),
        "stalled" => end(
            "Stalled",
            "other",
            Glyph::Clock,
            "No one could do anything any more",
        ),
        "timeout" => Ending {
            why: out.map(|n| format!("{n} ran out of time")),
            ..end("Timeout", "quit", Glyph::Clock, "A player ran out of time")
        },
        "abandoned" => Ending {
            why: out.map(|n| format!("{n} abandoned the game")),
            ..end(
                "Abandoned",
                "quit",
                Glyph::Flag,
                "A player abandoned the game",
            )
        },
        _ if out.is_some() || game.reason == "resigned" => Ending {
            why: out.map(|n| format!("{n} resigned")),
            ..end("Resignation", "quit", Glyph::Flag, "A player resigned")
        },
        // dominion.games says only that the game is over.
        _ if game.venue == Venue::Official => end(
            "Game over",
            "other",
            Glyph::Victory,
            "Finished on dominion.games",
        ),
        code => end(&reason(code), "other", Glyph::Clock, ""),
    }
}

#[component]
fn EndGlyph(glyph: Glyph) -> Element {
    rsx! {
        svg { class: "lb-rail-glyph", view_box: "0 0 16 16", "aria-hidden": "true",
            match glyph {
                Glyph::Victory => rsx! {
                    rect { x: "4", y: "2.5", width: "8", height: "11", rx: "1" }
                    path { d: "M6.5 9.5 8 6l1.5 3.5" }
                },
                Glyph::Piles => rsx! {
                    rect { x: "1.8", y: "9", width: "3.2", height: "4.5" }
                    rect { x: "6.4", y: "9", width: "3.2", height: "4.5" }
                    rect { x: "11", y: "9", width: "3.2", height: "4.5" }
                    path { d: "M1.8 6h12.4" }
                },
                Glyph::Flag => rsx! { path { d: "M4 14V2.5M4 3h7.5l-1.8 2.7 1.8 2.8H4" } },
                Glyph::Clock => rsx! {
                    circle { cx: "8", cy: "8", r: "5.8" }
                    path { d: "M8 4.8V8l2.2 1.6" }
                },
            }
        }
    }
}

/// How the players came together, and who left the game early.
fn facts(game: &PastGame, why: Option<String>) -> String {
    let mut parts = vec![];
    match (game.arranged, official_seat(game)) {
        (Some(Arranged::Automatch), _) => parts.push("Automatch".to_string()),
        (Some(Arranged::Table), _) => parts.push("Table".into()),
        (Some(Arranged::Tokens), _) => parts.push("By token".into()),
        (Some(Arranged::Agents), _) => parts.push("Agents".into()),
        (Some(Arranged::Series), _) => parts.push("Series".into()),
        (None, Some(p)) => parts.push(format!("as {}", p.name)),
        (None, None) => {}
    }
    parts.extend(why);
    parts.join(" · ")
}

/// A seat's rating as the list shows it beside the name, and what its card says.
#[derive(Clone, PartialEq)]
struct SeatRating {
    name: String,
    kind: RatingKind,
    /// The other seats' ratings going in.
    against: Vec<(String, f64)>,
    voided: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum RatingKind {
    /// Arena's Glicko-2 rating before and after.
    Arena(f64, f64),
    /// dominion.games' level as the game began.
    Level(f64),
}

fn seat_rating(game: &PastGame, p: &PastPlayer) -> Option<SeatRating> {
    let kind = match (p.rating, p.level) {
        (Some((before, after)), _) => RatingKind::Arena(before, after),
        (None, Some(level)) => RatingKind::Level(level),
        (None, None) => return None,
    };
    let against = (game.players.iter())
        .filter(|o| o.seat != p.seat)
        .filter_map(|o| {
            let going_in = match kind {
                RatingKind::Arena(..) => o.rating.map(|r| r.0),
                RatingKind::Level(_) => o.level,
            };
            going_in.map(|r| (o.display_name(game.venue), r))
        })
        .collect();
    Some(SeatRating {
        name: p.display_name(game.venue),
        kind,
        against,
        voided: game.voided.is_some(),
    })
}

fn signed(n: f64) -> String {
    let n = n.round();
    match n {
        n if n > 0.0 => format!("+{n:.0}"),
        n if n < 0.0 => format!("−{:.0}", -n),
        _ => "±0".into(),
    }
}

/// A rating beside a seat's name, its card shown while the pointer is over it.
#[component]
fn RatingChip(rating: SeatRating) -> Element {
    let mut at = use_signal(|| None::<(f64, f64)>);
    let popup = at().map(|(x, y)| {
        let (vw, vh) = platform::viewport();
        let lu = vh / 100.0;
        let (width, height, margin) = (30.0 * lu, 22.0 * lu, 8.0);
        let mut left = x + 16.0;
        if left + width > vw - margin {
            left = x - 16.0 - width;
        }
        let left = left.min(vw - width - margin).max(margin);
        let top = (y + 16.0).min(vh - height - margin).max(margin);
        format!("left:{left:.0}px;top:{top:.0}px;")
    });
    let teal = matches!(rating.kind, RatingKind::Level(_));
    rsx! {
        span {
            class: if teal { "lb-rating-chip teal" } else { "lb-rating-chip" },
            onmouseenter: move |e: MouseEvent| {
                let p = e.client_coordinates();
                at.set(Some((p.x, p.y)));
            },
            onmouseleave: move |_| at.set(None),
            match rating.kind {
                RatingKind::Arena(before, after) => rsx! {
                    "{after:.0}"
                    span {
                        class: if rating.voided { "struck" } else if after >= before { "up" } else { "down" },
                        {signed(after - before)}
                    }
                },
                RatingKind::Level(level) => rsx! {
                    span { class: "lv", "Lv" }
                    "{level:.1}"
                },
            }
            if let Some(style) = popup {
                RatingCard { rating: rating.clone(), style }
            }
        }
    }
}

#[component]
fn RatingCard(rating: SeatRating, style: String) -> Element {
    let teal = matches!(rating.kind, RatingKind::Level(_));
    let pill = match (rating.kind, rating.voided) {
        (RatingKind::Level(_), _) => "dominion.games level",
        (RatingKind::Arena(..), true) => "Voided",
        (RatingKind::Arena(..), false) => "Arena · Glicko-2",
    };
    rsx! {
        div { class: if teal { "lb-rating-pop rt rt-teal" } else { "lb-rating-pop rt" }, style,
            div { class: "lb-rating-pop-head",
                span { class: "lb-rating-pop-name", "{rating.name}" }
                span { class: if rating.voided { "lb-rating-pill warn" } else { "lb-rating-pill" }, "{pill}" }
            }
            match rating.kind {
                RatingKind::Arena(before, after) => rsx! {
                    div { class: "lb-rating-hero",
                        span { class: "from", "{before:.0}" }
                        span { class: "arrow", "→" }
                        span { class: "to", "{after:.0}" }
                        span { class: if after >= before { "delta up" } else { "delta down" }, {signed(after - before)} }
                    }
                    span { class: "lb-rating-cap",
                        if rating.voided {
                            "The change was taken back when the game was voided"
                        } else {
                            "Rating here before and after this game"
                        }
                    }
                },
                RatingKind::Level(level) => rsx! {
                    div { class: "lb-rating-hero",
                        span { class: "to", "{level:.2}" }
                    }
                    span { class: "lb-rating-cap", "Level on dominion.games as the game began" }
                },
            }
            if !rating.against.is_empty() {
                div { class: "rt-cells",
                    for (name, r) in rating.against.iter() {
                        div { key: "{name}", class: "rt-cell",
                            span { class: "rt-key", "Against {name}" }
                            span { class: "rt-value",
                                if teal { "{r:.2}" } else { "{r:.0}" }
                            }
                            span { class: "rt-sub",
                                match rating.kind {
                                    RatingKind::Arena(before, _) => format!("{} from {before:.0}, going in", signed(before - r)),
                                    RatingKind::Level(level) => format!("{:+.2} from {level:.2}, going in", level - r),
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// One game in the list: a rail of how it ended (the last turn, who played it, how long
/// it took and why it stopped), the players either side of a box with the score, whether
/// it was rated and where it was played, and under them how they came together.
#[component]
fn Entry(game: PastGame, on: bool, onpick: EventHandler<()>) -> Element {
    let pools = super::use_card_pools();
    let seated = by_seat(&game);
    let class = if on {
        "lb-history-entry on"
    } else {
        "lb-history-entry"
    };
    let (venue, venue_name, venue_short) = match game.venue {
        Venue::Arena => ("arena", "Played on Arena", "Arena"),
        Venue::Official => ("official", "Played on dominion.games", "d.games"),
    };
    let last = last_turn(&seated);
    let last_title = last
        .as_ref()
        .and_then(|t| seated.get(t.seat))
        .map(|p| format!("Turn taken through {}", p.display_name(game.venue)))
        .unwrap_or_default();
    let end = ending(&game);
    let piles =
        Some(game.emptied.clone()).filter(|p| game.reason == "piles-empty" && !p.is_empty());
    let mut tip = use_signal(|| None::<(f64, f64)>);
    let shown = piles.as_ref().map_or(0, Vec::len);
    let tip_style = tip().map(|(x, y)| {
        let (vw, vh) = platform::viewport();
        let lu = (vh / 100.0).min(vw / 200.0);
        let margin = 8.0;
        let width = shown as f64 * 10.6 * lu + 3.0 * lu;
        let height = 13.5 * lu;
        let left = (x + 14.0).min(vw - width - margin).max(margin);
        let top = (y + 14.0).min(vh - height - margin).max(margin);
        format!("left:{left:.0}px;top:{top:.0}px;")
    });
    let (first, rest) = match seated.split_first() {
        Some((f, r)) => (Some((*f).clone()), r.iter().map(|p| (*p).clone()).collect()),
        None => (None, vec![]),
    };
    let rest: Vec<PastPlayer> = rest;
    let at = game.venue;
    let first_rating = first.as_ref().and_then(|p| seat_rating(&game, p));
    let first_usage = first
        .as_ref()
        .map(|p| super::usage::seat_models(&game.usage, p.seat))
        .unwrap_or_default();
    let rest_ratings: Vec<Option<SeatRating>> =
        rest.iter().map(|p| seat_rating(&game, p)).collect();
    let rest_usage: Vec<_> = rest
        .iter()
        .map(|p| super::usage::seat_models(&game.usage, p.seat))
        .collect();
    let facts = facts(&game, end.why.clone());
    let matchup = game
        .flow
        .as_ref()
        .and_then(|f| f.matchup)
        .map(|m| m.label());
    rsx! {
        div {
            class,
            role: "button",
            tabindex: "0",
            "data-game": "{game.id}",
            "data-venue": venue,
            "data-voided": game.voided.is_some().then_some("true"),
            onclick: move |_| onpick.call(()),
            onkeydown: move |e: KeyboardEvent| {
                if matches!(e.key(), Key::Enter) || e.key() == Key::Character(" ".into()) {
                    e.prevent_default();
                    onpick.call(());
                }
            },
            span { class: "lb-history-venue", title: venue_name }
            span { class: "lb-rail",
                if let Some(t) = last {
                    span { class: "lb-rail-key", "Turn" }
                    span { class: "lb-rail-turn", "{t.turn}" }
                    span { class: "lb-rail-pips", title: last_title,
                        for i in 0..t.of {
                            span { key: "{i}", class: if i <= t.seat { "lb-pip took" } else { "lb-pip" } }
                        }
                    }
                }
                if let Some(took) = length(&game) {
                    span { class: "lb-rail-length", title: "How long the game took", "{took}" }
                }
                span {
                    class: if piles.is_some() { "lb-rail-end {end.tone} tipped" } else { "lb-rail-end {end.tone}" },
                    title: if piles.is_none() { end.title.clone() },
                    onmouseenter: move |e: MouseEvent| {
                        let p = e.client_coordinates();
                        tip.set(Some((p.x, p.y)));
                    },
                    onmouseleave: move |_| tip.set(None),
                    EndGlyph { glyph: end.glyph }
                    "{end.word}"
                    if let (Some(piles), Some(style)) = (piles.as_ref(), tip_style) {
                        span { class: "lb-end-tip", style,
                            span { class: "lb-end-tip-key", "Piles that ran out" }
                            span { class: "lb-end-tip-piles",
                                for pile in piles.iter() {
                                    div { key: "{pile}", class: "lb-kcard", CardView { name: pile.clone(), size: CardSize::Mini } }
                                }
                            }
                        }
                    }
                }
            }
            span { class: "lb-history-entry-body",
                span { class: "lb-history-entry-line",
                    span { class: "lb-entry-side",
                        if let Some(p) = first {
                            Seated { won: p.rank == 1, venue: at, player: p, rating: first_rating, usage: first_usage }
                        }
                    }
                    KingdomPeek {
                        kingdom: game.kingdom.clone(),
                        landscapes: game.landscapes.clone(),
                        others: game.others.clone(),
                        match (game.rated, game.voided) {
                            (_, Some(_)) => rsx! { span { class: "lb-history-rated void", title: VOIDED, "Voided" } },
                            (true, None) => match narrow_pool(&game) {
                                Some(pool) => rsx! {
                                    span { class: "lb-history-rated", title: pools.about(pool), {pools.name(pool)} }
                                },
                                None => rsx! { span { class: "lb-history-rated", "Rated" } },
                            },
                            (false, None) => rsx! { span { class: "lb-history-rated no", "Unrated" } },
                        }
                        span { class: "lb-history-score",
                            for (i, p) in seated.iter().enumerate() {
                                span { key: "{p.seat}", class: if p.rank == 1 { "lb-score-won" } else { "lb-score-lost" },
                                    if i > 0 { span { class: "lb-score-dash", "–" } }
                                    {p.vp.to_string().replace('-', "−")}
                                }
                            }
                        }
                        span { class: "lb-history-where", title: venue_name, "{venue_short}" }
                    }
                    span { class: "lb-entry-side right",
                        for ((p, rating), usage) in rest.iter().zip(rest_ratings).zip(rest_usage) {
                            Seated { key: "{p.seat}", player: p.clone(), won: p.rank == 1, venue: at, right: true, rating, usage }
                        }
                    }
                }
                span { class: "lb-history-how",
                    span { class: "lb-history-facts",
                        if let Some(label) = matchup {
                            strong { class: "lb-matchup", "{label} · " }
                        }
                        "{facts}"
                    }
                    span { class: "lb-history-time", "{clock(game.ended)}" }
                }
            }
        }
    }
}

/// The boxed score, which shows the game's kingdom while the pointer is over it.
#[component]
fn KingdomPeek(
    kingdom: Vec<String>,
    landscapes: Vec<String>,
    others: Vec<String>,
    children: Element,
) -> Element {
    let mut at = use_signal(|| None::<(f64, f64)>);
    let popup = at().map(|(x, y)| {
        let (vw, vh) = platform::viewport();
        let lu = (vh / 100.0).min(vw / 200.0);
        let margin = 8.0;
        let side = if landscapes.is_empty() {
            0.0
        } else {
            16.5 * lu
        };
        let width = 5.0 * 10.6 * lu + side + 3.0 * lu;
        let also = if others.is_empty() { 0.0 } else { 12.6 * lu };
        let height = 2.0 * 10.4 * lu + also + 3.0 * lu;
        let mut left = x + 24.0;
        if left + width > vw - margin {
            left = x - 24.0 - width;
        }
        let left = left.min(vw - width - margin).max(margin);
        let top = (y - height / 2.0).min(vh - height - margin).max(margin);
        format!("left:{left:.0}px;top:{top:.0}px;")
    });
    rsx! {
        span {
            class: "lb-history-mid",
            onmouseenter: move |e: MouseEvent| {
                let p = e.client_coordinates();
                at.set(Some((p.x, p.y)));
            },
            onmouseleave: move |_| at.set(None),
            {children}
            if let Some(style) = popup {
                div { class: "lb-peek-pop", style,
                    KingdomCards {
                        kingdom: kingdom.clone(),
                        landscapes: landscapes.clone(),
                        others: others.clone(),
                    }
                }
            }
        }
    }
}

/// The winner's mark, before their name.
#[component]
fn Crown() -> Element {
    rsx! {
        svg { class: "lb-crown", view_box: "0 0 16 16", role: "img", "aria-label": "won",
            path { d: "M2.5 12.5h11M3 12.5 2 5l3.5 3L8 3l2.5 5L14 5l-1 7.5" }
        }
    }
}

/// A seat in the list: an icon for what played it, its name (linking to its page), and
/// under it a caption (linking to the account behind a name played under on
/// dominion.games).
#[component]
fn Seated(
    player: PastPlayer,
    #[props(default)] won: bool,
    venue: Venue,
    /// On the right of the line: aligned to it, its icon outermost.
    #[props(default)]
    right: bool,
    #[props(default)] rating: Option<SeatRating>,
    #[props(default)] usage: Vec<(String, dominion_protocol::transcript::UsageTotals)>,
) -> Element {
    let class = match (won, right) {
        (true, true) => "lb-seat won right",
        (true, false) => "lb-seat won",
        (false, true) => "lb-seat right",
        (false, false) => "lb-seat",
    };
    let to = name_route(venue, &player);
    let behind = behind(&player).filter(|_| venue == Venue::Official);
    let display = player.display_name(venue);
    let cap = seat_caption(venue, &player);
    rsx! {
        span { class,
            SeatIcon { played_by: player.played_by.clone() }
            span { class: "lb-seat-text",
                span { class: "lb-seat-name",
                    if won {
                        Crown {}
                    }
                    match to {
                        Some(to) => rsx! {
                            span {
                                onclick: |e| e.stop_propagation(),
                                onkeydown: |e| e.stop_propagation(),
                                Link { class: "lb-seat-link", to, "{display}" }
                            }
                        },
                        None => rsx! { "{display}" },
                    }
                }
                match behind {
                    Some(name) => rsx! {
                        span {
                            class: "lb-caption lb-seat-caption",
                            onclick: |e| e.stop_propagation(),
                            onkeydown: |e| e.stop_propagation(),
                            Link {
                                class: "lb-seat-link",
                                to: Route::User { name: name.clone() },
                                title: "Played by {name}",
                                "{cap}"
                            }
                        }
                    },
                    None => rsx! { span { class: "lb-caption lb-seat-caption", "{cap}" } },
                }
                if rating.is_some() || !usage.is_empty() {
                    span { class: "lb-seat-rating",
                        if let Some(rating) = rating {
                            RatingChip { rating }
                        }
                        for (model, totals) in usage.iter() {
                            span {
                                key: "{model}",
                                class: "lb-seat-cost",
                                title: format!("{model} · {}", crate::transcript::usage::label(*totals)),
                                if usage.len() > 1 {
                                    "{model}: {super::usage::compact(*totals)}"
                                } else {
                                    "{super::usage::compact(*totals)}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// What a featured pool dealt: "Arcana Preview (3 Kingdom piles, 1 landscape)".
pub fn featured_counts(pool: &dominion_protocol::lobby::FeaturedPool) -> String {
    use dominion_protocol::lobby::FeaturedPool;
    let plural = |n: u8, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let counts = format!(
        "{}, {}",
        plural(
            pool.kingdom.unwrap_or(FeaturedPool::KINGDOM),
            "Kingdom pile",
            "Kingdom piles"
        ),
        plural(
            pool.landscapes.unwrap_or(FeaturedPool::LANDSCAPES),
            "landscape",
            "landscapes"
        )
    );
    match &pool.preset {
        Some(preset) => format!("{preset} ({counts})"),
        None => counts,
    }
}

/// A kingdom as the table lays it out: its piles in two rows, its landscapes beside them
/// and what else it was set up with under them, headed "Also in the game"; each card in
/// full while hovered.
#[component]
pub fn KingdomCards(kingdom: Vec<String>, landscapes: Vec<String>, others: Vec<String>) -> Element {
    rsx! {
        div { class: "lb-setup-cards",
            div { class: "lb-sheet-kingdom",
                div { class: "lb-sheet-piles",
                    for name in kingdom.iter() {
                        KingdomCard { key: "{name}", name: name.clone() }
                    }
                }
                if !landscapes.is_empty() {
                    div { class: "lb-sheet-landscapes",
                        for name in landscapes.iter() {
                            KingdomCard { key: "{name}", name: name.clone(), wide: true }
                        }
                    }
                }
            }
            if !others.is_empty() {
                div { class: "lb-setup-also",
                    span { class: "lb-setup-label", "Also in the game" }
                    div { class: "lb-setup-others",
                        for name in others.iter() {
                            KingdomCard { key: "{name}", name: name.clone() }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn KingdomCard(name: String, #[props(default)] wide: bool) -> Element {
    let class = if wide { "lb-lcard" } else { "lb-kcard" };
    rsx! {
        CardHover { name: name.clone(),
            div { class, CardView { name, size: CardSize::Mini } }
        }
    }
}

/// Who played a seat, beyond its name, and the account to link to.
fn played_by(game: &PastGame, p: &PastPlayer) -> (String, Option<String>) {
    let official = game.venue == Venue::Official;
    match &p.played_by {
        PlayedBy::Agent(a) => (agent_title(a), Some(a.agent.clone())),
        PlayedBy::Bot { owner: Some(owner) } => (format!("{owner}'s bot"), Some(owner.clone())),
        PlayedBy::Bot { owner: None } => ("A user's bot".into(), None),
        PlayedBy::Person if official => match &p.account {
            Some(account) => (account.clone(), Some(account.clone())),
            None => ("Registered player".into(), None),
        },
        PlayedBy::Person => ("Registered player".into(), None),
        PlayedBy::Guest => ("Guest".into(), None),
        PlayedBy::Token => ("Seat token".into(), None),
        PlayedBy::Official => ("dominion.games player".into(), None),
    }
}

/// A game's sheet: what it was, its kingdom, how everyone did, and what can be done with it.
#[component]
fn Sheet(game: PastGame, side: Option<String>) -> Element {
    let ctx = use_lobby();
    let account = use_account();
    let toast = use_toast();
    let nav = navigator();
    let ranked = standings(&game);
    let mine = side.as_deref().and_then(|s| seat_of(&game, s));
    let winners: Vec<&PastPlayer> = ranked.iter().copied().filter(|p| p.rank == 1).collect();
    let losers = ranked
        .iter()
        .filter(|p| p.rank != 1)
        .map(|p| p.vp.to_string())
        .collect::<Vec<_>>();
    let title = match winners.first() {
        _ if winners.len() > 1 => {
            let names = winners
                .iter()
                .map(|p| p.display_name(game.venue))
                .collect::<Vec<_>>()
                .join(" and ");
            format!("{names} tied, {}", winners[0].vp)
        }
        Some(w) if losers.is_empty() => format!("{} won, {}", w.display_name(game.venue), w.vp),
        Some(w) => format!(
            "{} won, {} to {}",
            w.display_name(game.venue),
            w.vp,
            losers.join(" and ")
        ),
        None => String::new(),
    };
    let turns = game.players.iter().map(|p| p.turns).max().unwrap_or(0);
    let mut ending = reason(&game.reason);
    if turns > 0 {
        ending.push_str(&format!(", turn {turns}"));
    }
    let minutes = game.ended.saturating_sub(game.started) / 60_000;
    let pools = super::use_card_pools();
    let mut meta = format!(
        "{} {} · {}",
        day(game.ended),
        clock(game.ended),
        how(&game, &pools)
    );
    if minutes > 0 {
        meta.push_str(&format!(" · {minutes} min"));
    }
    let venue_class = match game.venue {
        Venue::Arena => "lb-venue arena",
        Venue::Official => "lb-venue official",
    };
    let venue_name = match game.venue {
        Venue::Arena => "Arena",
        Venue::Official => "dominion.games",
    };
    let cards = use_cards();
    let replay = {
        // Learning cards bring their Studies.
        let study = |n: &String| cards.get(n).is_some_and(|c| c.kind == "study");
        let setup = (
            game.kingdom.clone(),
            (game.landscapes.iter().filter(|n| !study(n)).cloned()).collect(),
            game.others.clone(),
        );
        move |_| {
            spawn(play_kingdom(ctx, account, toast, nav, setup.clone()));
        }
    };
    rsx! {
        div { class: "lb-sheet", "data-sheet": "{game.id}",
            div { class: "lb-sheet-meta",
                span { class: venue_class, "{venue_name}" }
                if game.voided.is_some() {
                    span { class: "lb-venue voided", title: VOIDED, "Voided" }
                }
                span { "{meta}" }
            }
            h2 { class: "lb-sheet-title", "{title}" }
            div { class: "lb-sheet-ending", "{ending}" }
            if let Some(flow) = &game.flow && !flow.seats.is_empty() {
                turns::Turns {
                    flow: flow.clone(),
                    names: flow.seats
                        .iter()
                        .map(|s| {
                            game
                                .players
                                .iter()
                                .find(|p| p.seat == s.seat)
                                .map(|p| p.display_name(game.venue))
                                .unwrap_or_default()
                        })
                        .collect::<Vec<_>>(),
                }
            }
            KingdomCards {
                kingdom: game.kingdom.clone(),
                landscapes: game.landscapes.clone(),
                others: game.others.clone(),
            }
            if let Some(pool) = &game.featured {
                p { class: "lb-sheet-featured", "data-featured": "{pool.cards.len()}",
                    span { class: "lb-setup-label", "Featured pool" }
                    " {featured_counts(pool)}: {pool.cards.join(\", \")}"
                }
            }
            div { class: "lb-sheet-line lb-sheet-head",
                span { class: "lb-sheet-place", "Place" }
                span { "Player" }
                span { "Played by" }
                span { class: "lb-sheet-num", "VP" }
                span { class: "lb-sheet-num", "Turns" }
                span { class: "lb-sheet-num", "Rating" }
            }
            for p in by_seat(&game) {
                {
                    let (by, link) = played_by(&game, p);
                    let own = name_route(game.venue, p);
                    let seat_usage = super::usage::seat_models(&game.usage, p.seat);
                    let row = if mine.is_some_and(|m| m.seat == p.seat) { "lb-sheet-line mine" } else { "lb-sheet-line" };
                    rsx! {
                        div { key: "{p.seat}", class: row,
                            span { class: "lb-sheet-place", "{p.rank}" }
                            span { class: if p.rank == 1 { "lb-sheet-name won" } else { "lb-sheet-name" },
                                SeatIcon { played_by: p.played_by.clone() }
                                if p.rank == 1 {
                                    Crown {}
                                }
                                match own {
                                    Some(to) => rsx! { Link { to, "{p.display_name(game.venue)}" } },
                                    None => rsx! { "{p.display_name(game.venue)}" },
                                }
                                if p.resigned {
                                    span { class: "lb-sheet-resigned", "resigned" }
                                }
                            }
                            span { class: "lb-sheet-by",
                                match link {
                                    Some(a) => rsx! { Link { to: Route::User { name: a }, "{by}" } },
                                    None => rsx! { "{by}" },
                                }
                                if !seat_usage.is_empty() {
                                    span { class: "lb-sheet-costs",
                                        for (model, totals) in seat_usage.iter() {
                                            span {
                                                key: "{model}",
                                                class: "lb-sheet-cost",
                                                title: format!("{model} · {}", crate::transcript::usage::label(*totals)),
                                                if seat_usage.len() > 1 {
                                                    "{model}: {super::usage::compact(*totals)}"
                                                } else {
                                                    "{super::usage::compact(*totals)}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            span { class: "lb-sheet-num", "{p.vp}" }
                            span { class: "lb-sheet-num", "{p.turns}" }
                            match (p.rating, p.level) {
                                (Some((before, after)), _) => rsx! {
                                    span { class: if after >= before { "lb-sheet-num up" } else { "lb-sheet-num down" },
                                        "{before.round()} → {after.round()}"
                                    }
                                },
                                (None, Some(level)) => rsx! {
                                    span { class: "lb-sheet-num", title: "dominion.games level as the game began", "{level:.2}" }
                                },
                                (None, None) => rsx! { span { class: "lb-sheet-num none", "—" } },
                            }
                        }
                    }
                }
            }
            if !game.usage.is_empty() {
                super::usage::GameUsage { game: game.clone() }
            }
            div { class: "lb-sheet-actions",
                if game.open {
                    Link { class: "lb-button lb-gold", to: Route::Game { id: game.id.clone() }, "Review game" }
                }
                if game.open || game.replayable {
                    Link { class: "lb-button lb-copper", "data-action": "replay", to: Route::GameReplay { id: game.id.clone() }, "Replay" }
                }
                button { class: "lb-button lb-copper", "data-action": "play-kingdom", onclick: replay, "Play this kingdom" }
                if let Some(of) = &game.match_game {
                    Link { class: "lb-button lb-copper", to: Route::Match { id: of.id.clone() }, "Match, game {of.number}" }
                }
                if let Some(series) = &game.series {
                    Link { class: "lb-button lb-copper", to: Route::Series { id: series.id.clone() }, "Series, round {series.round}" }
                }
                if let Some(number) = game.official_id.clone() {
                    span { class: "lb-sheet-official",
                        "dominion.games game "
                        span { class: "lb-sheet-number", "#{number}" }
                    }
                    div {
                        class: "lb-oval",
                        onclick: move |_| {
                            let said = if platform::copy(&number) { "Copied" } else { "Couldn't copy it" };
                            flash(toast, said.into());
                        },
                        "Copy"
                    }
                }
            }
        }
    }
}

/// Sets up a table with a game's kingdom, Colonies and Shelters as it had them: the
/// host's own table if it has no game yet, else a new one from the rules hosted here last.
async fn play_kingdom(
    ctx: LobbyCtx,
    account: Account,
    toast: Signal<Option<String>>,
    nav: Navigator,
    (kingdom, landscapes, others): (Vec<String>, Vec<String>, Vec<String>),
) {
    let has = |names: &[&str]| others.iter().any(|o| names.contains(&o.as_str()));
    let colonies = Ternary::of(Some(has(&["Platinum", "Colony"])));
    let shelters = Ternary::of(Some(has(&["Hovel", "Necropolis", "Overgrown Estate"])));
    let take = move |r: &mut TableRules| {
        r.kingdom = kingdom.iter().cloned().map(Pick::Card).collect();
        r.landscapes = landscapes.clone();
        r.slots.clear();
        r.colonies = colonies;
        r.shelters = shelters;
    };
    match ctx.table_now() {
        Some(table) if ctx.is_host_now() && table.game.is_none() => {
            ctx.edit(take);
            nav.push(Route::MyTable {});
        }
        Some(_) => flash(toast, "Leave your table to play this kingdom.".into()),
        None => {
            let sets = ctx.sets.peek().clone();
            let mut rules = store::rules().unwrap_or_else(|| TableRules::new(&sets));
            take(&mut rules);
            store::set_rules(&rules);
            if create_table(ctx, account, toast, nav).await {
                nav.push(Route::MyTable {});
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(seat: u8, name: &str, turns: u32, resigned: bool) -> PastPlayer {
        PastPlayer {
            seat,
            name: name.into(),
            account: None,
            played_by: PlayedBy::Official,
            vp: 0,
            rank: 1,
            turns,
            resigned,
            rating: None,
            level: None,
            agent: None,
            model: None,
            held_by: None,
        }
    }

    fn game(venue: Venue, reason: &str, players: Vec<PastPlayer>) -> PastGame {
        PastGame {
            flow: None,
            usage: vec![],
            id: "g".into(),
            venue,
            arranged: None,
            series: None,
            match_game: None,
            official_id: None,
            open: false,
            replayable: false,
            started: 1,
            ended: 1 + 14 * 60_000,
            rated: true,
            pool: None,
            voided: None,
            reason: reason.into(),
            kingdom: vec![],
            landscapes: vec![],
            others: vec![],
            featured: None,
            emptied: vec![],
            players,
            seed: None,
            version: None,
        }
    }

    #[test]
    fn the_last_turn_is_the_last_seat_to_take_the_most() {
        let g = game(
            Venue::Arena,
            "provinces-gone",
            vec![player(0, "a", 12, false), player(1, "b", 11, false)],
        );
        let t = last_turn(&by_seat(&g)).unwrap();
        assert_eq!((t.turn, t.seat, t.of), (12, 0, 2));
        let g = game(
            Venue::Arena,
            "provinces-gone",
            vec![player(0, "a", 12, false), player(1, "b", 12, false)],
        );
        assert_eq!(last_turn(&by_seat(&g)).unwrap().seat, 1);
        assert_eq!(length(&g).as_deref(), Some("14 min"));
    }

    #[test]
    fn endings_say_who_left() {
        let official = game(
            Venue::Official,
            "official server result",
            vec![player(0, "a", 4, true), player(1, "b", 4, false)],
        );
        let end = ending(&official);
        assert_eq!(
            (end.word.as_str(), end.why.as_deref()),
            ("Resignation", Some("a resigned"))
        );
        let timed = game(
            Venue::Arena,
            "timeout",
            vec![player(0, "a", 9, false), player(1, "b", 9, true)],
        );
        assert_eq!(ending(&timed).why.as_deref(), Some("b ran out of time"));
        let piles = game(Venue::Arena, "piles-empty", vec![player(0, "a", 9, false)]);
        assert_eq!(ending(&piles).word, "Three pile");
    }

    fn matchup(key: &str, wins: u32, losses: u32, ties: u32, last: u64) -> Matchup {
        Matchup {
            key: key.into(),
            seat: player(1, key, 10, false),
            model: None,
            games: wins + losses + ties,
            wins,
            losses,
            ties,
            last,
        }
    }

    #[test]
    fn rivals_order_toggles_direction_and_resets_on_new_column() {
        let order = RivalsOrder::default();
        assert_eq!(
            order,
            RivalsOrder {
                by: RivalsSort::Games,
                ascending: false
            }
        );
        let asc_games = order.toggle(RivalsSort::Games);
        assert_eq!(
            asc_games,
            RivalsOrder {
                by: RivalsSort::Games,
                ascending: true
            }
        );
        let desc_win = asc_games.toggle(RivalsSort::WinRate);
        assert_eq!(
            desc_win,
            RivalsOrder {
                by: RivalsSort::WinRate,
                ascending: false
            }
        );
        let asc_win = desc_win.toggle(RivalsSort::WinRate);
        assert_eq!(
            asc_win,
            RivalsOrder {
                by: RivalsSort::WinRate,
                ascending: true
            }
        );
        assert_eq!(asc_win.toggle(RivalsSort::Games), order);
    }

    #[test]
    fn sort_rivals_orders_by_games_and_win_rate_in_both_directions() {
        let base = vec![
            // 1/3 = 33.3% (3 games)
            matchup("ada", 1, 2, 0, 100),
            // 2/6 = 33.3% (6 games, exact tie with ada on win rate)
            matchup("bo", 2, 4, 0, 50),
            // (1 + 0.5)/2 = 75% (2 games)
            matchup("cy", 1, 0, 1, 200),
            // 0/4 = 0% (4 games)
            matchup("di", 0, 4, 0, 150),
            // 2/2 = 100% (2 games, older than cy)
            matchup("ed", 2, 0, 0, 80),
        ];
        let keys = |order: RivalsOrder| {
            let mut rows = base.clone();
            sort_rivals(&mut rows, order);
            rows.into_iter().map(|m| m.key).collect::<Vec<_>>()
        };

        // Games descending: 6, 4, 3, then 2 (cy newer than ed).
        assert_eq!(
            keys(RivalsOrder {
                by: RivalsSort::Games,
                ascending: false
            }),
            ["bo", "di", "ada", "cy", "ed"]
        );
        // Games ascending: 2 (cy newer than ed), 3, 4, 6.
        assert_eq!(
            keys(RivalsOrder {
                by: RivalsSort::Games,
                ascending: true
            }),
            ["cy", "ed", "ada", "di", "bo"]
        );
        // Win % descending: 100%, 75%, 33.3% (bo has 6g > ada's 3g), 0%.
        assert_eq!(
            keys(RivalsOrder {
                by: RivalsSort::WinRate,
                ascending: false
            }),
            ["ed", "cy", "bo", "ada", "di"]
        );
        // Win % ascending: 0%, 33.3% (bo has 6g > ada's 3g), 75%, 100%.
        assert_eq!(
            keys(RivalsOrder {
                by: RivalsSort::WinRate,
                ascending: true
            }),
            ["di", "bo", "ada", "cy", "ed"]
        );
    }
}
