//! Tables: the lobby's tables as dominion.games lists them (host, seats, status, and
//! Join where a seat is open), then the running games played without one, with Play for a
//! seat held here and Watch where watching is allowed. Finished games are History's.
//! A running game's seats show whose turn it is and, where anyone may watch it, each
//! seat's VP and how the model playing it judges its game, and while its seats are hovered,
//! the cards each one owns side by side beside what the models say.

use super::assessments::{Lean, Outlook, latest};
use super::home::TableStarter;
use super::rules::TableStatus;
use super::store;
use super::who::{Face, agent_title};
use super::{LobbyFrame, Oval, Tab, join_table, match_running, use_lobby, use_toast};
use crate::account::use_account;
use crate::api;
use crate::app::{Route, use_cards};
use crate::game::board::side_by_side;
use crate::game::counts::{CardCounts, CountsColumn, DecksSort};
use crate::platform;
use crate::session;
use dioxus::prelude::*;
use dominion_protocol::api::{GameSummary, Progress};
use dominion_protocol::lobby::{
    HouseModel, Lobby, PlayedBy, SeatAgent, SeatKind, Source, TableSpec, UserKind, UserRef,
    house_choice, official_game_id,
};
use dominion_protocol::transcript::{Assessments, SeatAssessments};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

const REFRESH_MS: u32 = 3000;

/// Who sits in a seat, as its icon shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SeatMark {
    You,
    Player(String),
    /// A seat played by token.
    Token(String),
    /// One of the server's agents.
    Agent(String),
    Open,
}

/// What a line's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Sit down at the table.
    Join,
    /// Join the table to watch: it has no open seat.
    Spectate,
    /// Go to My Table: it is yours.
    Open,
    /// Go to the game: this browser holds a seat in it.
    Play,
    Watch,
    None,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Action::Join => "Join",
            Action::Spectate => "Spectate",
            Action::Open => "Open",
            Action::Play => "Play",
            Action::Watch => "Watch",
            Action::None => "",
        }
    }
}

/// A seat on a line: who sits in it, and what draws their face.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seat {
    pub mark: SeatMark,
    pub user: Option<UserRef>,
    pub agent: Option<SeatAgent>,
}

impl Seat {
    fn of(mark: SeatMark) -> Seat {
        Seat {
            mark,
            user: None,
            agent: None,
        }
    }

    pub fn name(&self) -> Option<&str> {
        match &self.mark {
            SeatMark::You => self.user.as_ref().map(|u| u.name.as_str()),
            SeatMark::Player(n) | SeatMark::Token(n) | SeatMark::Agent(n) => Some(n),
            SeatMark::Open => None,
        }
    }

    /// How to display this seat's name: a server agent is shown by its versioned model.
    pub fn display_name(&self) -> Option<String> {
        let name = self.name()?;
        Some(match &self.agent {
            Some(a) => a.display_name(name),
            None => name.to_string(),
        })
    }

    /// What its face says while hovered.
    fn title(&self) -> String {
        let name = self.name().unwrap_or_default();
        match (&self.mark, &self.agent, &self.user) {
            (SeatMark::Open, _, _) => "Empty Slot".into(),
            (_, Some(a), _) => {
                let display = a.display_name(name);
                let detail = agent_title(a);
                if detail.to_lowercase().starts_with(&display.to_lowercase()) {
                    detail
                } else {
                    format!("{display}: {detail}")
                }
            }
            (SeatMark::You, _, _) => "You".into(),
            (_, _, Some(u)) if u.kind == UserKind::Bot => match &u.owner {
                Some(owner) => format!("{name}: {owner}'s bot"),
                None => format!("{name}: a bot"),
            },
            (SeatMark::Token(_), _, _) => format!("{name}: played with a seat token"),
            _ => name.to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// A table's host; a game's players.
    pub title: String,
    /// A table's host, crowned among its seats.
    pub host: Option<String>,
    pub table: Option<String>,
    pub game: Option<String>,
    pub seats: Vec<Seat>,
    pub status: TableStatus,
    pub note: String,
    pub action: Action,
    /// The official account whose dominion.games game this is.
    pub official: Option<String>,
    /// When its running game started, in milliseconds since the Unix epoch.
    pub started: Option<u64>,
    /// Where its running game stands.
    pub progress: Option<Progress>,
    /// The seat its running game waits for.
    pub deciding: Option<u8>,
}

/// How the Tables tab orders its lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TableSort {
    #[default]
    Default,
    Turn,
    Vp,
    Started,
    Rating,
    Players,
    Status,
}

impl TableSort {
    pub const ALL: [TableSort; 7] = [
        TableSort::Default,
        TableSort::Turn,
        TableSort::Vp,
        TableSort::Started,
        TableSort::Rating,
        TableSort::Players,
        TableSort::Status,
    ];

    pub fn key(self) -> &'static str {
        match self {
            TableSort::Default => "default",
            TableSort::Turn => "turn",
            TableSort::Vp => "vp",
            TableSort::Started => "started",
            TableSort::Rating => "rating",
            TableSort::Players => "players",
            TableSort::Status => "status",
        }
    }

    pub fn from_key(key: &str) -> Option<TableSort> {
        TableSort::ALL.into_iter().find(|s| s.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            TableSort::Default => "Default",
            TableSort::Turn => "Turn",
            TableSort::Vp => "VP",
            TableSort::Started => "Started",
            TableSort::Rating => "Rating",
            TableSort::Players => "Players",
            TableSort::Status => "Status",
        }
    }

    /// Natural starting direction when picked.
    pub fn default_ascending(self) -> bool {
        matches!(
            self,
            TableSort::Default | TableSort::Players | TableSort::Status
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TablesOrder {
    pub by: TableSort,
    pub ascending: bool,
}

impl Default for TablesOrder {
    fn default() -> Self {
        Self::for_key(TableSort::Default)
    }
}

impl TablesOrder {
    pub fn for_key(by: TableSort) -> Self {
        Self {
            by,
            ascending: by.default_ascending(),
        }
    }

    pub fn flip(self) -> Self {
        Self {
            by: self.by,
            ascending: !self.ascending,
        }
    }

    fn direction_title(self) -> &'static str {
        match (self.by, self.ascending) {
            (TableSort::Default, true) => "Tables first, A–Z — click to reverse",
            (TableSort::Default, false) => "Reversed — click for default order",
            (TableSort::Turn, false) => "Furthest along first — click for earliest first",
            (TableSort::Turn, true) => "Earliest first — click for furthest along first",
            (TableSort::Vp, false) => "Highest VP first — click for lowest first",
            (TableSort::Vp, true) => "Lowest VP first — click for highest first",
            (TableSort::Started, false) => "Newest first — click for oldest first",
            (TableSort::Started, true) => "Oldest first — click for newest first",
            (TableSort::Rating, false) => "Highest rated first — click for lowest first",
            (TableSort::Rating, true) => "Lowest rated first — click for highest first",
            (TableSort::Players, true) => "Fewest players first — click for most first",
            (TableSort::Players, false) => "Most players first — click for fewest first",
            (TableSort::Status, true) => "New first — click to reverse",
            (TableSort::Status, false) => "Post-game first — click to reverse",
        }
    }
}

fn phase_rank(phase: &str) -> u8 {
    match phase {
        "start" => 0,
        "action" => 1,
        "buy" => 2,
        "night" => 3,
        "cleanup" => 4,
        "end" => 5,
        _ => 6,
    }
}

fn progress_key(line: &Line) -> Option<(u32, u8, bool, u8)> {
    line.progress
        .as_ref()
        .map(|p| (p.turn, p.player, p.extra.is_some(), phase_rank(&p.phase)))
}

fn vp_key(line: &Line) -> Option<(i32, i32)> {
    let seats = &line.progress.as_ref()?.seats;
    let max = seats.iter().map(|s| s.vp).max()?;
    let total: i32 = seats.iter().map(|s| s.vp).sum();
    Some((max, total))
}

fn rating_key(line: &Line) -> Option<(i64, usize, i32)> {
    let mut sum = 0i64;
    let mut count = 0usize;
    let mut max = i32::MIN;
    for r in line
        .seats
        .iter()
        .filter_map(|s| s.user.as_ref().and_then(|u| u.main_rating()))
        .map(|(_, r)| r)
    {
        sum += i64::from(r);
        count += 1;
        max = max.max(r);
    }
    (count > 0).then_some((sum, count, max))
}

fn cmp_opt<T>(
    a: Option<T>,
    b: Option<T>,
    ascending: bool,
    cmp: impl FnOnce(&T, &T) -> Ordering,
) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => {
            let ord = cmp(&a, &b);
            if ascending { ord } else { ord.reverse() }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn status_rank(status: TableStatus) -> u8 {
    match status {
        TableStatus::New => 0,
        TableStatus::Running => 1,
        TableStatus::PostGame => 2,
    }
}

fn default_tiebreak(a: &Line, b: &Line) -> Ordering {
    a.table
        .is_none()
        .cmp(&b.table.is_none())
        .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        .then_with(|| a.key().cmp(&b.key()))
}

/// Orders the Tables tab's lines according to `order`. Lines missing the chosen key (for
/// example, non-running tables when sorting by turn, VP, started time or rating) always
/// sort after lines that have it.
pub fn sort_lines(lines: &mut [Line], order: TablesOrder) {
    lines.sort_by(|a, b| {
        let primary = match order.by {
            TableSort::Default => {
                let ord = default_tiebreak(a, b);
                return if order.ascending { ord } else { ord.reverse() };
            }
            TableSort::Turn => cmp_opt(progress_key(a), progress_key(b), order.ascending, Ord::cmp),
            TableSort::Vp => cmp_opt(vp_key(a), vp_key(b), order.ascending, Ord::cmp)
                .then_with(|| cmp_opt(progress_key(a), progress_key(b), order.ascending, Ord::cmp)),
            TableSort::Started => cmp_opt(a.started, b.started, order.ascending, Ord::cmp),
            TableSort::Rating => cmp_opt(
                rating_key(a),
                rating_key(b),
                order.ascending,
                |&(sa, ca, ma), &(sb, cb, mb)| {
                    (sa * cb as i64)
                        .cmp(&(sb * ca as i64))
                        .then_with(|| ma.cmp(&mb))
                },
            ),
            TableSort::Players => {
                let ord = a.seats.len().cmp(&b.seats.len());
                if order.ascending { ord } else { ord.reverse() }
            }
            TableSort::Status => {
                let ord = status_rank(a.status).cmp(&status_rank(b.status));
                let ord = if order.ascending { ord } else { ord.reverse() };
                ord.then_with(|| cmp_opt(progress_key(a), progress_key(b), false, Ord::cmp))
            }
        };
        primary.then_with(|| default_tiebreak(a, b))
    });
}

impl Line {
    pub fn marks(&self) -> Vec<SeatMark> {
        self.seats.iter().map(|s| s.mark.clone()).collect()
    }

    fn key(&self) -> String {
        match &self.official {
            Some(account) => format!("official-{account}"),
            None => (self.table.clone().or(self.game.clone())).unwrap_or_default(),
        }
    }

    /// What the models at its seats have said of its game.
    pub fn assessments(&self, all: &Assessments) -> Vec<SeatAssessments> {
        let said = match (&self.official, &self.game) {
            (Some(_), Some(game)) => all.get(&official_game_id(game)),
            (None, Some(game)) => all.get(game),
            (_, None) => None,
        };
        said.cloned().unwrap_or_default()
    }
}

/// A running game's seats: each one's account, agent or token.
fn game_seats(g: &GameSummary, me: Option<&str>, models: &[HouseModel]) -> Vec<Seat> {
    (g.names.iter().enumerate())
        .map(|(i, name)| {
            let user = g.users.get(i).cloned().flatten();
            let agent = g.agents.get(i).cloned().flatten().map(|a| {
                if a.model.is_none()
                    && let Some((m, c)) = house_choice(models, &a.agent)
                {
                    SeatAgent {
                        runner_strategy: a.runner_strategy,
                        speed: a.speed.or(c
                            .fast_mode
                            .then_some(dominion_protocol::lobby::InferenceSpeed::Fast)),
                        ..SeatAgent::from_house(m, c)
                    }
                } else {
                    a
                }
            });
            let mark = match (&user, &agent) {
                (Some(u), _) if Some(u.name.as_str()) == me => SeatMark::You,
                (_, Some(_)) => SeatMark::Agent(name.clone()),
                (Some(u), None) => SeatMark::Player(u.name.clone()),
                (None, None) => SeatMark::Token(name.clone()),
            };
            Seat { mark, user, agent }
        })
        .collect()
}

/// A game's kingdom as kingdom text.
pub fn kingdom_code(game: &GameSummary) -> String {
    let names = game.kingdom.iter().chain(&game.landscapes);
    let names: Vec<String> = names.map(|n| n.to_lowercase()).collect();
    names.join(", ")
}

/// What everyone sees of a table's rules, in a few words.
fn spec_note(spec: &TableSpec, rated: bool, playing: bool) -> String {
    let mut parts = vec![if rated { "Rated" } else { "Unrated" }.to_string()];
    if let Some(m) = spec.match_settings.filter(|_| !playing) {
        parts.insert(0, format!("Match of {} games", m.games));
    }
    if let Some(clock) = spec.clock {
        parts.push(format!("clock {}", clock.label()));
    } else if !spec.timed {
        parts.push("untimed".into());
    }
    let chosen = spec.kingdom.len() + spec.landscapes.len();
    if chosen > 0 {
        parts.push(format!("{chosen} chosen"));
    }
    if !spec.sets.is_empty() {
        parts.push(spec.sets.join(", "));
    }
    if !spec.removed_from.is_empty() {
        parts.push(format!(
            "removed cards from {}",
            spec.removed_from.join(", ")
        ));
    }
    parts.join(" · ")
}

/// The Tables tab's lines: every table, then the running games no listed table is
/// playing (`held` says which this browser holds a seat in).
pub fn listing(lobby: &Lobby, games: &[GameSummary], held: &dyn Fn(&str) -> bool) -> Vec<Line> {
    let me = lobby.you.as_ref().map(|y| y.user.name.as_str());
    let mine = lobby.table.as_ref().map(|t| t.id.as_str());
    let watchable = |game: &str| games.iter().any(|g| g.game_id == game && g.watchable);
    let running = |game: &Option<String>| {
        let game = game.as_deref()?;
        games.iter().find(|g| g.game_id == game && g.running)
    };
    let mut lines: Vec<Line> = vec![];
    for t in &lobby.tables {
        let summary = running(&t.game);
        let seats = match summary {
            Some(g) => game_seats(g, me, &lobby.house.models),
            None => (t.seats.iter())
                .map(|s| {
                    let mark = match (s.kind, &s.user) {
                        (SeatKind::Player, Some(u)) if Some(u.name.as_str()) == me => SeatMark::You,
                        (SeatKind::Player, Some(u)) => SeatMark::Player(u.name.clone()),
                        (SeatKind::Token, _) => SeatMark::Token(s.name.clone().unwrap_or_default()),
                        (SeatKind::Agent, Some(u)) => SeatMark::Agent(u.name.clone()),
                        _ => SeatMark::Open,
                    };
                    let bot = s.user.as_ref().is_some_and(|u| u.owner.is_some());
                    let agent = (s.kind == SeatKind::Agent && !bot).then(|| {
                        let account = s.user.as_ref().map(|u| u.name.clone()).unwrap_or_default();
                        match house_choice(&lobby.house.models, &account) {
                            Some((m, c)) => SeatAgent {
                                runner_strategy: s.options.strategy,
                                speed: s.options.speed.or(c
                                    .fast_mode
                                    .then_some(dominion_protocol::lobby::InferenceSpeed::Fast)),
                                ..SeatAgent::from_house(m, c)
                            },
                            None => SeatAgent {
                                runner_strategy: s.options.strategy,
                                speed: s.options.speed,
                                agent: account,
                                ..SeatAgent::default()
                            },
                        }
                    });
                    Seat {
                        mark,
                        user: s.user.clone(),
                        agent,
                    }
                })
                .collect(),
        };
        let open = t.seats.iter().any(|s| s.kind == SeatKind::Open);
        let action = match &t.game {
            _ if Some(t.id.as_str()) == mine => Action::Open,
            Some(game) if held(game) => Action::Play,
            Some(game) if watchable(game) => Action::Watch,
            None if open => Action::Join,
            None if t.spec.watchable => Action::Spectate,
            _ => Action::None,
        };
        lines.push(Line {
            title: t.host.clone(),
            host: Some(t.host.clone()),
            table: Some(t.id.clone()),
            game: t.game.clone(),
            seats,
            status: TableStatus::of(t),
            note: {
                let rated = summary.map_or(t.spec.rated && t.pool.is_some(), |g| g.rated);
                match match_running(t) {
                    Some(m) => format!(
                        "{} · {}",
                        crate::matches::line(m),
                        spec_note(&t.spec, rated, true)
                    ),
                    None => spec_note(&t.spec, rated, false),
                }
            },
            action,
            official: None,
            started: summary.and_then(|g| g.started),
            progress: summary.and_then(|g| g.progress.clone()),
            deciding: summary.and_then(|g| g.deciding),
        });
    }
    let at_table = |game: &str| {
        let of = |g: &Option<String>| g.as_deref() == Some(game);
        lobby.tables.iter().any(|t| of(&t.game) || of(&t.last_game))
    };
    for g in games {
        if !g.running || at_table(&g.game_id) {
            continue;
        }
        let seats = game_seats(g, me, &lobby.house.models);
        // Seats played by token are the usual case: only another origin is worth saying.
        let source = match g.source {
            Source::Automatch => Some("Automatch"),
            Source::Table => Some("Table"),
            Source::Direct => None,
            Source::Official => Some("dominion.games"),
            Source::Series => Some("Series"),
        };
        let rated = if g.rated { "Rated" } else { "Unrated" };
        lines.push(Line {
            title: (0..g.names.len())
                .map(|i| g.seat_display_name(i))
                .collect::<Vec<_>>()
                .join(", "),
            host: None,
            table: None,
            game: Some(g.game_id.clone()),
            seats,
            status: TableStatus::Running,
            note: match source {
                Some(source) => format!("{source} · {rated}"),
                None => rated.into(),
            },
            action: if held(&g.game_id) {
                Action::Play
            } else if g.watchable {
                Action::Watch
            } else {
                Action::None
            },
            official: None,
            started: g.started,
            progress: g.progress.clone(),
            deciding: g.deciding,
        });
    }
    for a in &lobby.official {
        let Some(g) = a.game.as_ref().filter(|g| g.running) else {
            continue;
        };
        let seats = (g.players.iter().enumerate())
            .map(|(i, name)| match &a.agent {
                Some(agent) if g.seat == Some(i as u8) => {
                    let seat_agent = house_choice(&lobby.house.models, agent)
                        .map(|(m, c)| SeatAgent::from_house(m, c))
                        .unwrap_or_else(|| SeatAgent {
                            agent: agent.clone(),
                            ..SeatAgent::default()
                        });
                    Seat {
                        agent: Some(seat_agent),
                        ..Seat::of(SeatMark::Agent(agent.clone()))
                    }
                }
                _ => Seat::of(SeatMark::Player(name.clone())),
            })
            .collect();
        let rated = if g.rated { "rated" } else { "unrated" };
        lines.push(Line {
            title: g.players.join(", "),
            host: None,
            table: None,
            game: Some(g.id.clone()),
            seats,
            status: TableStatus::Running,
            note: format!("As {} · {rated}", a.account),
            action: Action::Watch,
            official: Some(a.id.clone()),
            started: g.started,
            progress: None,
            deciding: None,
        });
    }
    lines
}

#[component]
pub fn TablesTab() -> Element {
    let ctx = use_lobby();
    let account = use_account();
    let toast = use_toast();
    let nav = navigator();
    let mut games = use_signal(|| None::<Result<Vec<GameSummary>, String>>);
    let mut assessments = use_signal(Assessments::default);
    let load = move || async move {
        let listed = api::running_games().await.map_err(|e| e.to_string());
        if *games.peek() != Some(listed.clone()) {
            games.set(Some(listed));
        }
        // The list stands without them.
        if let Ok(said) = api::assessments().await
            && *assessments.peek() != said
        {
            assessments.set(said);
        }
    };
    use_future(move || async move {
        loop {
            load().await;
            platform::sleep(REFRESH_MS).await;
        }
    });
    // A table's game starting or ending changes the lobby.
    use_effect(move || {
        let _ = ctx.lobby.read();
        spawn(load());
    });
    let mut host = use_signal(String::new);
    let mut players = use_signal(|| [true; 3]);
    let mut statuses = use_signal(|| [true; 3]);
    let mut sort = use_signal(store::tables_sort);
    let mut peek = use_signal(|| None::<Peek>);

    let held = session::all();
    let listed = games().and_then(|g| g.ok()).unwrap_or_default();
    let mut lines = match ctx.lobby.read().as_ref() {
        Some(lobby) => listing(lobby, &listed, &|game| held.contains_key(game)),
        None => vec![],
    };
    let error = match games() {
        Some(Err(e)) => Some(e),
        _ => None,
    };
    let prefix = host().to_lowercase();
    let p = players();
    let st = statuses();
    lines.retain(|l| {
        let size = match l.seats.len() {
            2 => p[0],
            3 => p[1],
            _ => p[2],
        };
        let status = st[TableStatus::ALL
            .iter()
            .position(|s| *s == l.status)
            .unwrap_or(0)];
        let matches = prefix.is_empty()
            || l.title.to_lowercase().starts_with(&prefix)
            || l.seats.iter().any(|s| {
                s.display_name()
                    .is_some_and(|n| n.to_lowercase().contains(&prefix))
            });
        matches && size && status
    });
    let order = sort();
    sort_lines(&mut lines, order);
    let sort_class = if order == TablesOrder::default() {
        "lb-sorter"
    } else if order.ascending {
        "lb-sorter sort-up"
    } else {
        "lb-sorter sort-down"
    };
    let empty = lines.is_empty();
    let peeked = lines.clone();
    rsx! {
        LobbyFrame { tab: Tab::Tables,
            div { class: "lb-tables-page",
                div { class: "lb-sort-line",
                    TableStarter {}
                    input {
                        class: "lb-host-input",
                        placeholder: "Host",
                        "aria-label": "Filter by host",
                        value: "{host}",
                        oninput: move |e| host.set(e.value()),
                    }
                    button {
                        class: "lb-refresh",
                        title: "Refresh",
                        "aria-label": "Refresh tables",
                        onclick: move |_| {
                            spawn(async move {
                                ctx.refresh().await;
                                load().await;
                            });
                        },
                        svg { view_box: "0 0 24 24", "aria-hidden": "true",
                            path { d: "M20 4v6h-6 M20 10a8 8 0 1 0-1 7" }
                        }
                    }
                    div { class: "lb-sort-control",
                        select {
                            class: "lb-sort-select",
                            "aria-label": "Sort tables by",
                            title: "Sort by",
                            value: "{order.by.key()}",
                            onchange: move |e| {
                                if let Some(by) = TableSort::from_key(&e.value()) {
                                    let next = TablesOrder::for_key(by);
                                    sort.set(next);
                                    store::set_tables_sort(next);
                                }
                            },
                            for kind in TableSort::ALL {
                                option {
                                    key: "{kind.key()}",
                                    value: "{kind.key()}",
                                    selected: order.by == kind,
                                    "{kind.label()}"
                                }
                            }
                        }
                        button {
                            class: sort_class,
                            "aria-label": "{order.direction_title()}",
                            title: "{order.direction_title()}",
                            onclick: move |_| {
                                let next = order.flip();
                                sort.set(next);
                                store::set_tables_sort(next);
                            },
                            svg { view_box: "0 0 24 24", "aria-hidden": "true",
                                if order == TablesOrder::default() {
                                    path { d: "M7 20V4L3 8 M7 4l4 4 M17 4v16l4-4 M17 20l-4-4" }
                                } else {
                                    path { d: "M12 20V4 M5 11l7-7 7 7" }
                                }
                            }
                        }
                    }
                    for (i, label) in ["2P", "3P", "4P+"].into_iter().enumerate() {
                        Oval {
                            key: "{label}",
                            active: p[i],
                            onclick: move |_| players.write()[i] ^= true,
                            "{label}"
                        }
                    }
                    for (i, s) in TableStatus::ALL.into_iter().enumerate() {
                        Oval {
                            key: "{s.label()}",
                            active: st[i],
                            onclick: move |_| statuses.write()[i] ^= true,
                            "{s.label()}"
                        }
                    }
                }
                if let Some(e) = error {
                    p { class: "lb-error", "{e}" }
                }
                div { class: "lb-tables-list",
                    if empty {
                        p { class: "lb-note lb-tables-empty", "No tables. Create one, or search for a game on the Automatch tab." }
                    }
                    for l in lines {
                        {
                            let key = l.key();
                            let (table, game, action) = (l.table.clone(), l.game.clone(), l.action);
                            let official = l.official.clone();
                            let turn = l.progress.as_ref().map(turn_text);
                            let said = l.assessments(&assessments.read());
                            let peekable = !said.is_empty()
                                || l.progress.as_ref().is_some_and(|p| !p.seats.is_empty());
                            let line = key.clone();
                            rsx! {
                                div {
                                    key: "{key}",
                                    class: if l.progress.is_some() { "lb-table-line running" } else { "lb-table-line" },
                                    "data-table": l.table.clone().unwrap_or_default(),
                                    "data-game": l.game.clone().unwrap_or_default(),
                                    title: l.game.clone().map(|i| format!("Game {i}")).unwrap_or_default(),
                                    div {
                                        class: "lb-table-players",
                                        onmouseenter: move |e: MouseEvent| {
                                            if peekable {
                                                let c = e.client_coordinates();
                                                peek.set(Some((line.clone(), (c.x, c.y))));
                                            }
                                        },
                                        onmouseleave: move |_| peek.set(None),
                                        for (s, seat) in l.seats.iter().enumerate() {
                                            SeatChip {
                                                key: "{s}",
                                                seat: seat.clone(),
                                                index: s as u8,
                                                host: l.host.is_some() && seat.name() == l.host.as_deref(),
                                                progress: l.progress.clone(),
                                                deciding: l.deciding,
                                                said: said.iter().find(|a| a.seat == s as u8).cloned(),
                                                peekable,
                                            }
                                        }
                                    }
                                    div { class: "lb-table-status",
                                        match turn {
                                            Some(turn) => rsx! { span { class: "lb-table-state lb-table-turn", "{turn}" } },
                                            None => rsx! { span { class: "lb-table-state", "{l.status.label()}" } },
                                        }
                                        span { class: "lb-table-rules", "{l.note}" }
                                    }
                                    if action != Action::None {
                                        button {
                                            class: "lb-button lb-copper lb-table-play",
                                            "data-action": "{action.label().to_lowercase()}",
                                            onclick: move |_| {
                                                let (table, game) = (table.clone(), game.clone());
                                                if let Some(account) = official.clone() {
                                                    nav.push(Route::OnlineAccount { account });
                                                    return;
                                                }
                                                match (action, table, game) {
                                                    (Action::Join | Action::Spectate, Some(id), _) => {
                                                        let watch = action == Action::Spectate;
                                                        spawn(async move {
                                                            if join_table(ctx, account, toast, nav, id, watch).await {
                                                                nav.push(Route::MyTable {});
                                                            }
                                                        });
                                                    }
                                                    (Action::Open, _, _) => { nav.push(Route::MyTable {}); }
                                                    (Action::Play | Action::Watch, _, Some(id)) => { nav.push(Route::Game { id }); }
                                                    _ => {}
                                                }
                                            },
                                            "{action.label()}"
                                        }
                                    } else {
                                        div { class: "lb-button lb-copper lb-table-play none" }
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some((line, at)) = peek() {
                    if let Some(l) = peeked.iter().find(|l| l.key() == line) {
                        GamePeek { line: l.clone(), said: l.assessments(&assessments.read()), at }
                    }
                }
            }
        }
    }
}

/// The game whose cards are shown: its line's key, and where the pointer entered its seats.
type Peek = (String, (f64, f64));

/// "Turn 7 · Buy".
fn turn_text(p: &Progress) -> String {
    let mut phase = p.phase.clone();
    if let Some(first) = phase.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let turn = match &p.extra {
        Some(card) => format!("Turn {} [{card}]", p.turn),
        None => format!("Turn {}", p.turn),
    };
    match p.phase.as_str() {
        "" | "start" | "end" => turn,
        "cleanup" => format!("{turn} · Clean-up"),
        _ => format!("{turn} · {phase}"),
    }
}

/// A seat's face: the account's picture, an agent's maker's logo, a bot, a token or an
/// open seat.
#[component]
fn SeatFace(seat: Seat) -> Element {
    let played_by = match (&seat.mark, &seat.agent, &seat.user) {
        (SeatMark::Open, _, _) => None,
        (_, Some(a), _) => Some(PlayedBy::Agent(a.clone())),
        (_, _, Some(u)) if u.kind == UserKind::Bot => Some(PlayedBy::Bot {
            owner: u.owner.clone(),
        }),
        (SeatMark::Token(_), _, None) => Some(PlayedBy::Token),
        _ => Some(PlayedBy::Person),
    };
    rsx! { Face { user: seat.user.clone(), played_by, size: "var(--seat-face)" } }
}

/// A seat of a line; `peekable`: hovering it shows the game, so it needs no tooltip.
#[component]
fn SeatChip(
    seat: Seat,
    index: u8,
    host: bool,
    progress: Option<Progress>,
    deciding: Option<u8>,
    said: Option<SeatAssessments>,
    peekable: bool,
) -> Element {
    let turn = progress.as_ref().is_some_and(|p| p.player == index);
    let waits = progress.is_some() && deciding == Some(index) && !turn;
    let known = progress.and_then(|p| p.seats.get(index as usize).cloned());
    let mut class = String::from("lb-tseat");
    if turn {
        class.push_str(" turn");
    }
    if waits {
        class.push_str(" deciding");
    }
    let mut title = seat.title();
    if host {
        title.push_str(" (host)");
    }
    if turn {
        title.push_str(" — their turn");
    } else if waits {
        title.push_str(" — deciding");
    }
    let name = seat.display_name().unwrap_or_default();
    let judged = said.as_ref().and_then(latest);
    rsx! {
        div {
            class,
            title: if peekable { String::new() } else { title.clone() },
            "data-seat": "{index}",
            SeatFace { seat: seat.clone() }
            if !name.is_empty() {
                span { class: "lb-tseat-who",
                    span { class: "lb-tseat-name", "{name}" }
                    if let Some((standing, turn)) = judged {
                        Lean { standing, turn }
                    }
                }
            }
            if host {
                span { class: "lb-tseat-host", title: "Host" }
            }
            if let Some(k) = known {
                span { class: "lb-tseat-vp", title: "Victory points if the game ended now", "{k.vp}" }
            }
        }
    }
}

/// The widths of the popup's two parts, in its --vh: a card column with a column per seat,
/// and what the models say.
const CARD_COLUMN: f64 = 16.0;
const SEAT_COLUMN: f64 = 15.0;
const OUTLOOK: f64 = 42.0;

/// The cards each seat owns, side by side, and what the models say of their games, beside
/// the pointer, as of the latest listing.
#[component]
fn GamePeek(line: Line, said: Vec<SeatAssessments>, at: (f64, f64)) -> Element {
    let cards = use_cards();
    let known = (line.progress.as_ref())
        .map(|p| p.seats.as_slice())
        .unwrap_or_default();
    let owned: Vec<Vec<(&str, u32)>> = known
        .iter()
        .map(|s| s.owned.iter().map(|(c, &n)| (c.as_str(), n)).collect())
        .collect();
    let rows = side_by_side(&owned, &cards);
    let names: Vec<String> = (line.seats.iter())
        .map(|s| s.display_name().unwrap_or_default())
        .collect();
    let columns: Vec<CountsColumn> = known
        .iter()
        .enumerate()
        .map(|(i, known)| {
            let name = names.get(i).cloned().unwrap_or_default();
            let cards: u32 = known.owned.values().sum();
            CountsColumn {
                seat: i as u8,
                note: line.seats.get(i).and_then(|w| plays(w, &name)),
                sub: format!("{} VP · {cards} cards", known.vp),
                name,
                cards,
            }
        })
        .collect();
    let turn = (line.progress.as_ref()).and_then(|p| {
        let name = names.get(p.player as usize)?;
        Some(format!("{name}'s turn · {}", turn_text(p)))
    });
    let (vw, vh) = platform::viewport();
    let unit = vh * 0.01;
    // Each part's size in --vh, without the popup's padding.
    let counts = (!columns.is_empty()).then(|| {
        let n = columns.len() + usize::from(columns.len() == 2);
        (
            CARD_COLUMN + SEAT_COLUMN * n as f64,
            9.0 + 3.6 * rows.len() as f64,
        )
    });
    let outlook = (!said.is_empty()).then(|| {
        let lines: usize = said.iter().map(|s| 3 + (s.read.len() / 46).min(8)).sum();
        (OUTLOOK, 20.0 + 2.2 * lines as f64)
    });
    let parts = || counts.iter().chain(&outlook);
    let stacked = unit * (3.0 + parts().map(|p| p.0).sum::<f64>()) > vw - 8.0;
    let (width, height) = parts().fold((0.0_f64, 0.0_f64), |(w, h), p| match stacked {
        true => (w.max(p.0), h + p.1),
        false => (w + p.0, h.max(p.1)),
    });
    let width = (unit * (width + 3.0)).min(vw - 8.0);
    let height = unit * (height + 3.0);
    let (x, y) = at;
    let left = if x + 16.0 + width <= vw {
        x + 16.0
    } else if x - 16.0 - width >= 4.0 {
        x - 16.0 - width
    } else {
        vw - width - 4.0
    };
    let top = (y - height / 2.0).clamp(4.0, (vh - height - 4.0).max(4.0));
    rsx! {
        div {
            class: "lb-deck-peek",
            class: if stacked { "stacked" },
            style: "left: {left}px; top: {top}px; width: {width}px;",
            if !columns.is_empty() {
                section { class: "lb-deck-peek-cards",
                    if let Some(turn) = turn {
                        div { class: "lb-deck-peek-what", "{turn}" }
                    }
                    CardCounts { columns, rows, sort: DecksSort::default() }
                }
            }
            if !said.is_empty() {
                Outlook { said, names, turn: line.progress.as_ref().map(|p| p.turn) }
            }
        }
    }
}

/// What plays a seat, when its name doesn't say: "Antigravity · gemini-4-hydrogen-high".
fn plays(seat: &Seat, name: &str) -> Option<String> {
    let what = seat.title();
    let mut what = what
        .strip_prefix(&format!("{name}: "))
        .unwrap_or(&what)
        .to_string();
    if let Some(first) = what.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    (what != name).then_some(what)
}
