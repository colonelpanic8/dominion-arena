//! The Leaderboard tab (the rated players, best first), a player's page (their rating
//! and tallies over their games) and a dominion.games player's page (who played as them
//! here, their record, their games).

use super::history::{GameBrowser, rival_route};
use super::store;
use super::who::{Face, SeatIcon, agent_title, caption, leaderboard_lines, seat_lines};
use super::{Fieldset, LobbyFrame, Oval, Switch, Tab};
use crate::account::use_account;
use crate::api;
use crate::app::Route;
use crate::rating::{OnlineRatingCard, OnlineRatingSelect, RecordedLevelCard};
use dioxus::prelude::*;
use dominion_protocol::api::OnlineRatingType;
use dominion_protocol::lobby::{
    Beyond, HouseModel, Ladder, Leader, Leaderboard, LeaderboardVisibility, Matchup,
    OfficialPlayer, OfficialSkill, PlayedBy, Profile, Ranked, RatingInfo, RecordedLevels, Sitter,
    UserKind,
};
use dominion_protocol::series::Contestant;

const OFFICIAL_TITLE: &str =
    "Skill on dominion.games' scale (mu, not level), read off agents rated on both servers";

/// The leaderboard's filters: which players it ranks.
const RANKED: [(Option<Ranked>, &str, &str); 5] = [
    (None, "Everyone", "Every rated player"),
    (
        Some(Ranked::People),
        "People",
        "Registered players and guests: no bots or agents",
    ),
    (
        Some(Ranked::Machines),
        "Bots & agents",
        "Players' bots and the server's agents",
    ),
    (Some(Ranked::Agents), "Agents", "The server's own agents"),
    (
        Some(Ranked::Bots),
        "Bots",
        "Bots that players run with an API key",
    ),
];

/// The Arena's ladders.
const LADDERS: [(Ladder, &str, &str); 2] = [
    (
        Ladder::General,
        "All expansions",
        "Games dealt from every expansion, or all but three at most",
    ),
    (
        Ladder::Limited,
        "Limited cards",
        "Games dealt from fewer expansions, such as the Base set alone",
    ),
];

/// The Leaderboard tab's boards.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Board {
    Arena,
    Series,
    Online,
}

impl Board {
    fn label(self) -> &'static str {
        match self {
            Board::Arena => "Arena",
            Board::Series => "Coach’s Pick",
            Board::Online => "dominion.games",
        }
    }
}

#[component]
pub fn LeaderboardTab() -> Element {
    const PAGE: usize = 50;
    let mut only = use_signal(|| None::<Ranked>);
    let mut ladder = use_signal(Ladder::default);
    let account = use_account();
    let admin = move || account.me.read().as_ref().is_some_and(|me| me.admin);
    let mut edit = use_signal(|| false);
    let managing = admin() && edit();
    let mut show_hidden = use_signal(|| false);
    let mut offset = use_signal(|| 0u32);
    let mut saving = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut board = use_resource(move || {
        let include = show_hidden() || (edit() && admin());
        let (ladder, only, offset) = (ladder(), only(), offset());
        async move {
            let board = api::leaderboard(ladder, only, include, offset, PAGE + 1).await;
            if let Ok(board) = &board
                && ladder == Ladder::General
                && only.is_none()
                && !include
                && offset == 0
            {
                store::set_opening_board(board);
            }
            board
        }
    });
    let last = use_hook(store::opening_board);
    let change = move |request: LeaderboardVisibility| {
        if saving() {
            return;
        }
        saving.set(true);
        error.set(String::new());
        spawn(async move {
            match api::set_leaderboard_visibility(&request).await {
                Ok(()) => board.restart(),
                Err(e) => error.set(e.message),
            }
            saving.set(false);
        });
    };
    // dominion.games' board is offered when this server keeps an official account.
    let official = use_resource(|| async { api::online_accounts().await });
    let official = matches!(&*official.read(), Some(Ok(a)) if !a.is_empty());
    let mut pick = use_signal(|| Board::Arena);
    let boards: Vec<Board> = [Board::Arena, Board::Series, Board::Online]
        .into_iter()
        .filter(|b| *b != Board::Online || official)
        .collect();
    let on = boards.iter().position(|b| *b == pick()).unwrap_or(0);
    let tabs = boards
        .iter()
        .map(|b| b.label().to_string())
        .collect::<Vec<_>>();
    rsx! {
        LobbyFrame { tab: Tab::Leaderboard,
            div { class: "lb-board-page",
                Fieldset {
                    class: "lb-board",
                    after_title: rsx! {
                        super::history::PaneTabs {
                            tabs,
                            on,
                            onpick: {
                                let boards = boards.clone();
                                move |i: usize| pick.set(boards[i])
                            },
                        }
                    },
                    if boards[on] == Board::Online {
                        super::online_board::OnlineBoard {}
                    } else if boards[on] == Board::Series {
                        SeriesBoard {}
                    } else {
                        div { class: "lb-history-filters lb-board-filters",
                            div { class: "lb-multibutton", role: "group", "aria-label": "Cards played with",
                                for (l, label, title) in LADDERS {
                                    Oval {
                                        key: "{label}",
                                        active: ladder() == l,
                                        title,
                                        "data-ladder": "{label}",
                                        onclick: move |_| { offset.set(0); ladder.set(l); },
                                        "{label}"
                                    }
                                }
                            }
                            div { class: "lb-multibutton", role: "group", "aria-label": "Players ranked",
                                for (r, label, title) in RANKED {
                                    Oval {
                                        key: "{label}",
                                        active: only() == r,
                                        title,
                                        "data-ranked": "{label}",
                                        onclick: move |_| { offset.set(0); only.set(r); },
                                        "{label}"
                                    }
                                }
                            }
                            if !managing {
                                Oval {
                                    active: show_hidden(),
                                    onclick: move |_| { offset.set(0); show_hidden.toggle(); },
                                    "Show hidden"
                                }
                            }
                            if admin() {
                                Oval {
                                    active: managing,
                                    onclick: move |_| { offset.set(0); error.set(String::new()); edit.toggle(); },
                                    "Manage visibility"
                                }
                            }
                        }
                        if managing {
                            p { class: "lb-note", "Choose which accounts everyone sees by default. Changes save immediately. Ratings and games stay intact." }
                        }
                        if !error().is_empty() {
                            p { class: "lb-error", role: "alert", "{error}" }
                        }
                        match (*board.read()).as_ref().map_or(last.as_ref().map(Ok), |b| Some(b.as_ref())) {
                            None => rsx! {},
                            Some(Err(e)) => rsx! { p { class: "lb-error", "{e.message}" } },
                            Some(Ok(Leaderboard { players })) => rsx! {
                                if managing {
                                    div { class: "lb-list lb-board-list",
                                        if players.is_empty() {
                                            p { class: "lb-note", "No rated players in this group." }
                                        }
                                        for p in players.iter().take(PAGE) {
                                            VisibilityRow { key: "{p.user.name}", leader: p.clone(), saving: saving(), onchange: change }
                                        }
                                    }
                                } else {
                                    Standings {
                                        players: players.iter().take(PAGE).cloned().collect(),
                                        ladder: ladder(),
                                        filtered: only().is_some(),
                                    }
                                }
                                if offset() > 0 || players.len() > PAGE {
                                    div { class: "lb-history-filters lb-board-filters",
                                        button { class: "lb-button lb-stone", disabled: offset() == 0,
                                            onclick: move |_| offset.set(offset().saturating_sub(PAGE as u32)), "Previous" }
                                        button { class: "lb-button lb-stone", disabled: players.len() <= PAGE,
                                            onclick: move |_| offset.set(offset() + PAGE as u32), "Next" }
                                    }
                                }
                            },
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn VisibilityRow(
    leader: Leader,
    saving: bool,
    onchange: EventHandler<LeaderboardVisibility>,
) -> Element {
    let name = leader.user.name;
    let shown = (leader.agent.as_ref()).map_or_else(|| name.clone(), |a| a.display_name(&name));
    let account = name.clone();
    let games = leader.rating.games;
    let visible = !leader.hidden;
    rsx! {
        label { class: "lb-board-visibility",
            span { class: "lb-board-text",
                strong { title: "{account}", "{shown}" }
                if let Some(agent) = leader.agent {
                    span { class: "lb-caption", "{agent_title(&agent)}" }
                }
            }
            span { class: "lb-board-num", if games == 1 { "1 game" } else { "{games} games" } }
            span { if visible { "Shown" } else { "Hidden" } }
            Switch { on: visible, fixed: saving,
                onclick: move |_| onchange.call(LeaderboardVisibility { name: name.clone(), visible: !visible })
            }
        }
    }
}

/// The rated players' lines under their heading, and how to read them.
#[component]
fn Standings(players: Vec<Leader>, ladder: Ladder, filtered: bool) -> Element {
    let official = players.iter().any(|p| p.rating.official.is_some());
    let line = if official {
        "lb-board-line lb-board-official"
    } else {
        "lb-board-line"
    };
    let scale = Scale::of(players.iter().map(|p| &p.rating));
    rsx! {
        div { class: "{line} lb-board-head lb-list-head",
            span { class: "lb-board-rank", "#" }
            span { "Player" }
            span { class: "lb-board-rating", "Rating" }
            if official {
                span { class: "lb-board-num", title: OFFICIAL_TITLE, "dominion.games" }
            }
            span { class: "lb-board-num", "Games" }
            span { class: "lb-board-num", title: "Wins – losses – ties", "Record" }
            span { class: "lb-board-num", "Win rate" }
        }
        div { class: "lb-list lb-board-list",
            if players.is_empty() && filtered {
                p { class: "lb-note", "No rated players to show in this group." }
            } else if players.is_empty() && ladder == Ladder::Limited {
                p { class: "lb-note", "No rated games with limited cards yet." }
            } else if players.is_empty() {
                p { class: "lb-note", "No rated players to show. A game is rated when its table or search says so and every seat is a different registered player or bot, or when it is made with a different one of the server's agents in every seat." }
            }
            for p in players.iter() {
                Standing { key: "{p.user.name}", leader: p.clone(), class: line, scale, official }
            }
        }
        p { class: "lb-board-foot",
            if filtered { "Ranked among the players shown. " }
            match ladder {
                Ladder::General => "Rated games dealt from every expansion, or all but three at most; the rest count under Limited cards. ",
                Ladder::Limited => "Rated games dealt without four or more expansions, or on a kingdom from three sets or fewer. They change no rating under All expansions. ",
            }
            "Ratings are Glicko-2: the thick bar spans each rating ± its deviation, the thin line ± twice it (95% likely), and both narrow the more rated games a player has played. Faded players are provisional (deviation over 150)."
        }
    }
}

/// The span of ratings the bars are drawn on: every rating ± twice its deviation.
#[derive(Clone, Copy, PartialEq)]
struct Scale {
    lo: f64,
    hi: f64,
}

impl Scale {
    fn of<'a>(ratings: impl IntoIterator<Item = &'a RatingInfo>) -> Scale {
        let (lo, hi) = ratings
            .into_iter()
            .fold((f64::MAX, f64::MIN), |(lo, hi), r| {
                (
                    lo.min(r.rating - 2.0 * r.deviation),
                    hi.max(r.rating + 2.0 * r.deviation),
                )
            });
        if lo < hi {
            Scale { lo, hi }
        } else {
            Scale {
                lo: 1000.0,
                hi: 2000.0,
            }
        }
    }

    /// Where `rating` lies, in percent of the bar.
    fn at(self, rating: f64) -> f64 {
        ((rating - self.lo) / (self.hi - self.lo) * 100.0).clamp(0.0, 100.0)
    }
}

#[component]
fn Standing(leader: Leader, class: &'static str, scale: Scale, official: bool) -> Element {
    let Leader {
        rank,
        user,
        rating,
        agent,
        hidden,
    } = leader;
    let (title, effort, caption) = match &agent {
        Some(a) => {
            let lines = leaderboard_lines(&user.name, a);
            (lines.title, lines.effort, lines.caption)
        }
        None => {
            let caption = match (user.kind, &user.owner) {
                (UserKind::Registered, _) => "Registered player".to_string(),
                (UserKind::Guest, _) => "Guest".to_string(),
                (UserKind::Bot, Some(owner)) => format!("{owner}'s bot"),
                (UserKind::Bot, None) => "Bot".to_string(),
            };
            (user.name.clone(), None, caption)
        }
    };
    let provisional = rating.deviation > crate::rating::PROVISIONAL;
    rsx! {
        Link {
            class: if provisional { "{class} lb-board-player lb-board-provisional" } else { "{class} lb-board-player" },
            to: Route::User { name: user.name.clone() },
            title: "{user.name}",
            "data-leader": "{user.name}",
            span { class: place(rank as usize), "{rank}" }
            span { class: "lb-board-who",
                Face {
                    user: user.clone(),
                    played_by: match &agent {
                        Some(a) => Some(PlayedBy::Agent(a.clone())),
                        None if user.kind == UserKind::Bot => Some(PlayedBy::Bot { owner: user.owner.clone() }),
                        None => None,
                    },
                    size: "calc(4.4 * var(--lu))",
                }
                span { class: "lb-board-text",
                    span { class: "lb-board-name",
                        span { class: "lb-board-title", "{title}" }
                        if let Some(e) = effort {
                            span { class: "lb-board-effort", title: "Reasoning effort", "{e}" }
                        }
                    }
                    span { class: "lb-caption lb-board-caption",
                        if hidden { strong { "Hidden" } if !caption.is_empty() { " · " } }
                        "{caption}"
                    }
                }
            }
            RatingSpan { rating, scale }
            if official {
                span { class: "lb-board-num", title: OFFICIAL_TITLE,
                    {rating.official.as_ref().map(|o| official_skill(o, false)).unwrap_or_default()}
                }
            }
            Record { rating }
        }
    }
}

/// A line's rating, and where it lies among the others'.
#[component]
fn RatingSpan(rating: RatingInfo, scale: Scale) -> Element {
    let (r, d) = (rating.rating, rating.deviation);
    let bar = |lo: f64, hi: f64| {
        let (lo, hi) = (scale.at(lo), scale.at(hi));
        format!("left: {lo:.2}%; width: {:.2}%", hi - lo)
    };
    let (outer, inner) = (bar(r - 2.0 * d, r + 2.0 * d), bar(r - d, r + d));
    let tick = format!("left: {:.2}%", scale.at(r));
    let provisional = d > crate::rating::PROVISIONAL;
    let (lo, hi) = crate::rating::interval(r, d);
    let (r, d) = (r.round(), d.round());
    rsx! {
        span { class: "lb-board-rating", title: "{r} ± {d}: 95% likely {lo:.0} – {hi:.0}",
            span { class: "lb-board-score", "{r}" span { class: "lb-board-dev", " ± {d}" }
                if provisional { span { class: "lb-board-dev", " · provisional" } }
            }
            span { class: "lb-board-bar",
                span { class: "lb-board-whisker", style: outer }
                span { class: "lb-board-span", style: inner }
                span { class: "lb-board-tick", style: tick }
            }
        }
    }
}

/// A line's last columns: how many were rated, how they went and the share won.
#[component]
fn Record(rating: RatingInfo) -> Element {
    let win_rate =
        (rating.games > 0).then(|| (rating.wins as f64 / rating.games as f64 * 100.0).round());
    let losses = rating.games.saturating_sub(rating.wins + rating.ties);
    rsx! {
        span { class: "lb-board-num", "{rating.games}" }
        span { class: "lb-board-num",
            title: "{rating.wins} won, {losses} lost, {rating.ties} tied",
            "{rating.wins}–{losses}–{rating.ties}"
        }
        span { class: "lb-board-num lb-board-rate",
            if let Some(w) = win_rate { "{w}%" }
        }
    }
}

/// The contestants of coached series by the rating they have from series alone: each
/// player with each coach it had.
#[component]
fn SeriesBoard() -> Element {
    let board = super::series::use_series(api::series_leaderboard);
    let models = super::use_lobby()
        .lobby
        .read()
        .as_ref()
        .map(|l| l.house.models.clone())
        .unwrap_or_default();
    match &*board.read() {
        None => rsx! {},
        Some(Err(e)) => rsx! { p { class: "lb-error", "{e.message}" } },
        Some(Ok(board)) => {
            let rated: Vec<_> = (board.contestants.iter())
                .filter_map(|c| Some((c.clone(), c.rating?)))
                .collect();
            let scale = Scale::of(rated.iter().map(|(_, r)| r));
            rsx! {
                div { class: "lb-board-line lb-board-head lb-list-head",
                    span { class: "lb-board-rank", "#" }
                    span { "Contestant" }
                    span { class: "lb-board-rating", "Rating" }
                    span { class: "lb-board-num", "Series" }
                    span { class: "lb-board-num", title: "Wins – losses – draws", "Record" }
                    span { class: "lb-board-num", "Win rate" }
                }
                div { class: "lb-list lb-board-list",
                    if rated.is_empty() {
                        p { class: "lb-note", "No series has finished yet." }
                    }
                    for (i, (contestant, rating)) in rated.into_iter().enumerate() {
                        SeriesStanding { key: "{contestant.label()}", rank: i + 1, contestant, rating, scale, models: models.clone() }
                    }
                }
                p { class: "lb-board-foot",
                    "Each player and coach pairing has its own rating. Head-to-head series count in full. Round-robin meetings count one third per two games, up to full weight at six games. Faded contestants are provisional (deviation over 150)."
                }
            }
        }
    }
}

#[component]
fn SeriesStanding(
    rank: usize,
    contestant: Contestant,
    rating: RatingInfo,
    scale: Scale,
    models: Vec<HouseModel>,
) -> Element {
    let shown = super::series::Shown::of(&models, &contestant);
    let provisional = rating.deviation > crate::rating::PROVISIONAL;
    let class = match provisional {
        true => "lb-board-line lb-board-player lb-board-provisional",
        false => "lb-board-line lb-board-player",
    };
    rsx! {
        Link { class, to: Route::User { name: contestant.player.clone() }, title: "{contestant.label()}",
            span { class: place(rank), "{rank}" }
            span { class: "lb-board-who",
                Face { user: None, played_by: Some(shown.played_by), size: "calc(4.4 * var(--lu))" }
                span { class: "lb-board-text",
                    span { class: "lb-board-name", span { class: "lb-board-title", "{shown.name}" } }
                    span { class: "lb-caption lb-board-caption", "{shown.coaching}" }
                }
            }
            RatingSpan { rating, scale }
            Record { rating }
        }
    }
}

/// The class of a line's place.
fn place(rank: usize) -> &'static str {
    match rank {
        1 => "lb-board-rank first",
        2 => "lb-board-rank second",
        3 => "lb-board-rank third",
        _ => "lb-board-rank",
    }
}

/// A rating on dominion.games' scale: "38.2", with its deviation "38.2 ± 1.5", or
/// "< 30.0" beyond the anchors.
pub fn official_skill(o: &OfficialSkill, deviation: bool) -> String {
    match o.beyond {
        None if deviation => format!("{:.1} ± {:.1}", o.skill, o.deviation),
        None => format!("{:.1}", o.skill),
        Some(Beyond::Below) => format!("< {:.1}", o.skill),
        Some(Beyond::Above) => format!("> {:.1}", o.skill),
    }
}

#[component]
fn ProfileCard(profile: Profile) -> Element {
    let Profile {
        user,
        rating,
        stats,
        official_games,
        official_names,
        agent,
        about,
        rating_history,
        limited,
        limited_history,
        ..
    } = profile;
    let general = rating.games > 0;
    let unrated = !general && limited.is_none();
    let record = format!("{} won of {} Arena games", stats.wins, stats.games);
    let limited_stats = (!general).then(|| stats.clone());
    let what = match (user.kind, &user.owner, &agent) {
        (_, _, Some(a)) => agent_title(a),
        (UserKind::Registered, _, _) => "Registered player".to_string(),
        (UserKind::Guest, _, _) => "Playing as a guest".to_string(),
        (UserKind::Bot, Some(owner), _) => format!("{owner}'s bot"),
        (UserKind::Bot, None, _) => "One of the server's agents".to_string(),
    };
    let played_by = match (user.kind, &agent) {
        (_, Some(a)) => PlayedBy::Agent(a.clone()),
        (UserKind::Registered, _) => PlayedBy::Person,
        (UserKind::Guest, _) => PlayedBy::Guest,
        (UserKind::Bot, _) => PlayedBy::Bot {
            owner: user.owner.clone(),
        },
    };
    rsx! {
        div { class: "lb-profile", "data-profile": "{user.name}",
            div { class: "lb-profile-who",
                Face { user: Some(user.clone()), played_by: Some(played_by), size: "5vh" }
                div { class: "lb-profile-lines",
                    span { "{what}" }
                    if let Some(about) = about.as_deref().filter(|a| *a != what) {
                        span { class: "lb-profile-sub", "{about}" }
                    }
                    if !official_names.is_empty() {
                        span { class: "lb-profile-sub",
                            "On dominion.games as "
                            for (i, n) in official_names.iter().enumerate() {
                                span { key: "{n.name}",
                                    if i > 0 { ", " }
                                    Link {
                                        class: "lb-seat-link lb-profile-as",
                                        to: Route::OfficialPlayer { name: n.name.clone() },
                                        title: "{games(n.games)} as {n.name}",
                                        "{n.name}"
                                    }
                                }
                            }
                        }
                    } else if official_games > 0 {
                        span { class: "lb-profile-sub", "{games(official_games)} on dominion.games" }
                    }
                }
                Link { class: "lb-note-link", to: Route::Leaderboard {}, "Leaderboard" }
            }
            if general {
                crate::rating::ArenaRating { rating, history: rating_history, stats: Some(stats) }
            }
            if let Some(rating) = limited {
                crate::rating::ArenaRating {
                    title: "Limited cards rating",
                    rating,
                    history: limited_history,
                    stats: limited_stats,
                }
            }
            if unrated {
                p { class: "lb-note", "No rated games yet: {record}." }
            }
        }
    }
}

#[component]
pub fn UserPage(name: String) -> Element {
    let profile = use_resource(use_reactive!(
        |name| async move { api::profile(&name).await }
    ));
    rsx! {
        LobbyFrame { tab: Tab::Leaderboard,
            match &*profile.read() {
                None => rsx! {},
                Some(Err(e)) => rsx! {
                    div { class: "lb-column",
                        p { class: "lb-error", "{e.message}" }
                        Link { class: "lb-note-link", to: Route::Leaderboard {}, "Leaderboard" }
                    }
                },
                Some(Ok(p)) => {
                    let tab_name = p
                        .agent
                        .as_ref()
                        .map_or_else(|| p.user.name.clone(), |a| a.display_name(&p.user.name));
                    rsx! {
                        GameBrowser {
                            key: "{p.user.name}",
                            title: "Games",
                            user: Some(p.user.name.clone()),
                            profile: Some(tab_name),
                            top: rsx! { ProfileCard { profile: p.clone() } },
                        }
                    }
                }
            }
        }
    }
}

fn games(n: u32) -> String {
    if n == 1 {
        "1 game".into()
    } else {
        format!("{n} games")
    }
}

/// How many of a dominion.games player's opponents the card lists.
const RIVALS_SHOWN: usize = 8;

#[component]
fn OfficialCard(player: OfficialPlayer) -> Element {
    let OfficialPlayer {
        name,
        kept,
        games: count,
        level,
        recorded_levels,
        played_by,
        opponents,
    } = player;
    let more = opponents.len().saturating_sub(RIVALS_SHOWN);
    rsx! {
        div { class: "lb-profile lb-dg", "data-official-player": "{name}",
            div { class: "lb-profile-who",
                SeatIcon { played_by: PlayedBy::Official }
                match &kept {
                    Some(k) => rsx! {
                        span {
                            "dominion.games account kept here by "
                            Link { class: "lb-seat-link", to: Route::User { name: k.owner.clone() }, "{k.owner}" }
                        }
                        Link { class: "lb-note-link", to: Route::OnlineAccount { account: k.id.clone() }, "Its game" }
                    },
                    None => rsx! { span { "dominion.games player" } },
                }
            }
            div { class: "lb-dg-facts", "{games(count)} recorded here" }
            OfficialRatings {
                account: kept.as_ref().map(|k| k.id.clone()),
                levels: recorded_levels,
                latest: level,
            }
            if !played_by.is_empty() {
                div { class: "lb-dg-head lb-list-head", "Played as them here by" }
                div { class: "lb-dg-rows",
                    for s in played_by.iter() {
                        SitterRow { key: "{s.seat.account.clone().unwrap_or_default()}/{s.seat.model_key().unwrap_or_default()}", sitter: s.clone() }
                    }
                }
            }
            if kept.is_none() && !opponents.is_empty() {
                div { class: "lb-dg-head lb-list-head", "Their record against" }
                div { class: "lb-dg-rows",
                    for m in opponents.iter().take(RIVALS_SHOWN) {
                        RecordRow { key: "{m.key}/{m.model.clone().unwrap_or_default()}", matchup: m.clone() }
                    }
                    if more > 0 {
                        span { class: "lb-caption lb-dg-more", "and {more} more" }
                    }
                }
            }
        }
    }
}

#[component]
fn OfficialRatings(
    account: Option<String>,
    levels: Vec<RecordedLevels>,
    latest: Option<f64>,
) -> Element {
    let mut kind = use_signal(OnlineRatingType::default);
    let recorded = if levels.is_empty() {
        rsx! {
            p { class: "lb-note",
                if let Some(level) = latest { "Last recorded level {level:.2}" }
                else { "No level recorded here yet." }
            }
        }
    } else {
        rsx! {
            for series in levels {
                RecordedLevelCard { key: "{series.players}", levels: series }
            }
        }
    };
    rsx! {
        section { "aria-label": "dominion.games rating",
            div { class: "lb-dg-head lb-dg-rating-head lb-list-head",
                h2 { "Rating" }
                if account.is_some() {
                    OnlineRatingSelect { kind: kind(), onchange: move |value| kind.set(value) }
                }
            }
            if let Some(account) = account {
                LiveOfficialRating {
                    key: "{account}-{kind().ordinal()}",
                    account,
                    kind: kind(),
                    fallback: recorded,
                }
            } else {
                {recorded}
            }
        }
    }
}

#[component]
fn LiveOfficialRating(account: String, kind: OnlineRatingType, fallback: Element) -> Element {
    let rating = use_resource(move || {
        let account = account.clone();
        async move { api::online_rating(Some(&account), kind).await }
    });
    match rating.read().as_ref() {
        Some(Ok(r)) if r.games > 0 || r.wins > 0 || r.losses > 0 || r.ties > 0 => rsx! {
            OnlineRatingCard { rating: r.clone() }
        },
        Some(Ok(_)) => rsx! { p { class: "lb-note", "No rated games in this format." } },
        Some(Err(_)) => rsx! {
            p { class: "lb-note", "Current rating unavailable from dominion.games." }
            {fallback}
        },
        None => rsx! { p { class: "lb-note", "Asking dominion.games…" } },
    }
}

/// Someone here who played as an official account: who, and how many games they won.
#[component]
fn SitterRow(sitter: Sitter) -> Element {
    let Sitter {
        seat,
        games: n,
        wins,
    } = sitter;
    let account = seat.account.clone().unwrap_or_default();
    let (title, label) = match &seat.played_by {
        PlayedBy::Agent(a) => (
            a.display_name(&account),
            leaderboard_lines(&account, a).caption,
        ),
        _ => (account.clone(), caption(&seat)),
    };
    rsx! {
        div { class: "lb-dg-row",
            SeatIcon { played_by: seat.played_by.clone() }
            span { class: "lb-dg-who",
                Link { class: "lb-seat-link lb-dg-name", to: Route::User { name: account.clone() }, "{title}" }
                span { class: "lb-caption", "{label}" }
            }
            span { class: "lb-dg-num", "{games(n)} · {wins} won" }
        }
    }
}

/// A dominion.games player's record against one opponent.
#[component]
fn RecordRow(matchup: Matchup) -> Element {
    let Matchup {
        seat,
        wins,
        losses,
        ties,
        ..
    } = matchup;
    let record = if ties > 0 {
        format!("{wins}–{losses}–{ties}")
    } else {
        format!("{wins}–{losses}")
    };
    let lines = seat_lines(&seat);
    let title = match lines.effort {
        Some(e) => format!("{} {e}", lines.title),
        None => lines.title,
    };
    rsx! {
        div { class: "lb-dg-row",
            SeatIcon { played_by: seat.played_by.clone() }
            span { class: "lb-dg-who",
                match rival_route(&seat) {
                    Some(to) => rsx! { Link { class: "lb-seat-link lb-dg-name", to, "{title}" } },
                    None => rsx! { span { class: "lb-dg-name", "{title}" } },
                }
                span { class: "lb-caption", "{lines.caption}" }
            }
            span { class: "lb-dg-num", title: "Won – lost – tied", "{record}" }
        }
    }
}

/// A player on dominion.games: who played as them here, and the games recorded with them.
#[component]
pub fn OfficialPlayerPage(name: String) -> Element {
    let player = use_resource(use_reactive!(|name| async move {
        api::official_player(&name).await
    }));
    rsx! {
        LobbyFrame { tab: Tab::History,
            match &*player.read() {
                None => rsx! {},
                Some(Err(e)) => rsx! {
                    div { class: "lb-column",
                        p { class: "lb-error", "{e.message}" }
                        Link { class: "lb-note-link", to: Route::History {}, "Game history" }
                    }
                },
                Some(Ok(p)) => rsx! {
                    GameBrowser {
                        key: "{p.name}",
                        title: "Games",
                        player: Some(p.name.clone()),
                        profile: Some(p.name.clone()),
                        top: rsx! { OfficialCard { player: p.clone() } },
                    }
                },
            }
        }
    }
}
