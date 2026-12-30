//! Table matches: the score over each of a match's games, the way on from one game to the
//! next, and a match's own page (`/match/<id>`).

use crate::api;
use crate::app::Route;
use crate::follow::Follow;
use crate::lobby::history::{KingdomCards, reason};
use crate::lobby::series::points;
use crate::lobby::who::SeatIcon;
use crate::lobby::{LobbyFrame, Tab, clock, day, flash, now_ms, use_lobby, use_toast};
use crate::platform;
use dioxus::prelude::*;
use dominion_protocol::lobby::{
    HouseModel, PlayedBy, SeatAgent, UserKind, UserRef, house_choice, house_display_name,
};
use dominion_protocol::matches::{
    MatchGame, MatchGameInfo, MatchGameResult, MatchQuery, MatchStage, MatchSummary, MatchView,
};

/// How often a match no table here shows is asked for, in milliseconds.
const POLL: u32 = 2_000;

/// The match a game is of as it stands: its table's, or asked for again and again while
/// it runs.
fn use_match(tag: Memo<Option<MatchGame>>) -> Memo<Option<MatchSummary>> {
    let ctx = use_lobby();
    let id = use_memo(move || tag().map(|t| t.id));
    let mut asked = use_signal(|| None::<MatchSummary>);
    let at_table = move |id: &str, lobby: Option<&dominion_protocol::lobby::Lobby>| {
        let played = |t: &dominion_protocol::lobby::TableInfo| t.match_played.clone();
        (lobby?.tables.iter())
            .filter_map(played)
            .find(|m| m.id == id)
    };
    use_resource(move || {
        let id = id();
        async move {
            let Some(id) = id else { return };
            loop {
                if at_table(&id, ctx.lobby.peek().as_ref()).is_none() {
                    match api::match_view(&id).await {
                        Ok(v) => {
                            let running = v.summary.stage.running();
                            asked.set(Some(v.summary));
                            if !running {
                                return;
                            }
                        }
                        Err(e) if e.status == 404 => return,
                        Err(_) => {}
                    }
                }
                platform::sleep(POLL).await;
            }
        }
    });
    use_memo(move || {
        let id = id()?;
        at_table(&id, ctx.lobby.read().as_ref())
            .or_else(|| asked.read().clone().filter(|m| m.id == id))
    })
}

/// The players' names as everything about the match writes them.
fn names(m: &MatchSummary, models: &[HouseModel]) -> [String; 2] {
    [0, 1].map(|i| {
        (m.players.get(i))
            .map(|u| shown_name(u, models))
            .unwrap_or_default()
    })
}

fn is_house(u: &UserRef) -> bool {
    u.kind == UserKind::Bot && u.owner.is_none()
}

fn shown_name(u: &UserRef, models: &[HouseModel]) -> String {
    match is_house(u) {
        true => house_display_name(models, &u.name),
        false => u.name.clone(),
    }
}

fn played_by(u: &UserRef, models: &[HouseModel]) -> PlayedBy {
    match house_choice(models, &u.name).filter(|_| is_house(u)) {
        Some((m, c)) => PlayedBy::Agent(SeatAgent::from_house(m, c)),
        None if u.kind == UserKind::Bot => PlayedBy::Bot {
            owner: u.owner.clone(),
        },
        None => PlayedBy::Person,
    }
}

/// Where a match stands, in a few words.
pub fn standing(m: &MatchSummary, names: &[String; 2]) -> String {
    let of = m.settings.games;
    let name = |p: u8| names.get(usize::from(p)).map_or("", String::as_str);
    match (m.stage, m.conceded, m.winner) {
        (MatchStage::Playing, ..) => format!("Game {} of {of}", m.number),
        (MatchStage::Paused, ..) => format!("Paused before game {} of {of}", m.number),
        (MatchStage::Cancelled, ..) => "Cancelled".into(),
        (MatchStage::Finished, Some(p), _) => {
            format!("{} conceded, {} won", name(p), name(1 - p.min(1)))
        }
        (MatchStage::Finished, None, Some(p)) => format!("{} won the match", name(p)),
        (MatchStage::Finished, None, None) => "The match is a draw".into(),
    }
}

/// A match's score in one line, for a list of tables: "Match 2–1, game 4 of 6".
pub fn line(m: &MatchSummary) -> String {
    let [a, b] = m.score.map(points);
    format!("Match {a}–{b}, game {} of {}", m.number, m.settings.games)
}

fn use_models() -> Memo<Vec<HouseModel>> {
    let ctx = use_lobby();
    use_memo(move || {
        (ctx.lobby.read().as_ref())
            .map(|l| l.house.models.clone())
            .unwrap_or_default()
    })
}

/// The match's score, a name on each side.
#[component]
fn Score(played: MatchSummary) -> Element {
    let models = use_models();
    let [a, b] = names(&played, &models.read());
    let [x, y] = played.score.map(points);
    let standing = standing(&played, &[a.clone(), b.clone()]);
    rsx! {
        div { class: "follow-score", "data-match-score": "{x}-{y}",
            span { class: "follow-name", title: "{a}", "{a}" }
            span { class: "follow-tally", title: "The match's score", "{x} – {y}" }
            span { class: "follow-name", title: "{b}", "{b}" }
        }
        p { class: "follow-ties",
            Link { to: Route::Match { id: played.id.clone() }, title: "The match and all its games", "{standing}" }
        }
    }
}

/// Whether the game shown is over.
fn use_over() -> Memo<bool> {
    let game = crate::game::use_game();
    use_memo(move || {
        let state = game.state.read();
        state.view.as_ref().is_some_and(|v| !v.game.running)
    })
}

fn use_shown_match() -> Memo<Option<MatchSummary>> {
    let game = crate::game::use_game();
    let tag = use_memo(move || game.state.read().meta.match_game.clone());
    use_match(tag)
}

/// Over a game: the score of the match it is of, or else of the run of games it was
/// followed to, and once it has ended, the way on.
#[component]
pub fn Strip() -> Element {
    let follow = try_use_context::<Follow>();
    let played = use_shown_match();
    let over = use_over();
    if played.read().is_none() && follow.is_none() {
        return rsx! {};
    }
    rsx! {
        div { class: "follow-strip", "data-follow": if follow.is_some() { "1" },
            match played() {
                Some(played) => rsx! { Score { played } },
                None => rsx! { crate::follow::Score {} },
            }
            if over() {
                Onward {}
            }
        }
    }
}

/// On the score page: the score of the match the game was of.
#[component]
pub fn ScoreLine() -> Element {
    let played = use_shown_match();
    match played() {
        Some(played) => rsx! { div { class: "lb-score-match", Score { played } } },
        None => rsx! {},
    }
}

/// The way on from a finished game: to the next of its match, or of the two players
/// followed. `lobby`: dressed as the lobby is.
#[component]
pub fn Onward(#[props(default)] lobby: bool) -> Element {
    let follow = try_use_context::<Follow>();
    let played = use_shown_match();
    let shown = crate::game::use_game().game;
    // Whoever is following two players has their own way to a game that has started.
    let found = follow.is_some_and(|f| f.has_next());
    match played() {
        Some(played) if !found => {
            let started = (played.game.clone()).filter(|id| *id != *shown.read());
            rsx! {
                Between { played, lobby }
                if let Some(id) = started.filter(|_| follow.is_none()) {
                    Link { class: if lobby { "lb-button lb-gold" } else { "button copper" }, "data-action": "next-game", to: Route::Game { id }, "Next Game" }
                }
            }
        }
        _ => rsx! { crate::follow::Next { lobby } },
    }
}

/// When a match's next game starts or what holds it up, with what its players and its
/// host can do about it; nothing about a game that is running.
#[component]
pub fn Between(played: MatchSummary, #[props(default)] lobby: bool) -> Element {
    let ctx = use_lobby();
    let toast = use_toast();
    let mut busy = use_signal(|| false);
    // What was asked for and waits to be confirmed.
    let mut sure = use_signal(|| None::<&'static str>);
    let me = (ctx.lobby.read().as_ref())
        .and_then(|l| l.you.as_ref())
        .map(|y| y.user.name.clone());
    let plays = me.as_ref().is_some_and(|me| played.player(me).is_some());
    let hosts = me.as_ref() == Some(&played.host);
    let running = played.stage.running();
    let act = {
        let id = played.id.clone();
        move |what: &'static str| {
            if busy() {
                return;
            }
            if what != "pause" && sure() != Some(what) {
                return sure.set(Some(what));
            }
            busy.set(true);
            let id = id.clone();
            spawn(async move {
                if let Err(e) = api::change_match(&id, what).await {
                    flash(toast, e.message);
                }
                ctx.refresh().await;
                sure.set(None);
                busy.set(false);
            });
        }
    };
    let (main, other) = match lobby {
        true => ("lb-button lb-gold", "lb-button lb-stone"),
        false => ("copper", ""),
    };
    let countdown = played
        .next_at
        .filter(|_| played.stage == MatchStage::Playing);
    let button = |what: &'static str, label: &'static str, confirm: &'static str| {
        let mut act = act.clone();
        rsx! {
            button {
                class: if what == "pause" { main } else { other },
                "data-action": "{what}-match",
                disabled: busy(),
                onclick: move |e| { e.stop_propagation(); act(what); },
                onblur: move |_| if sure.peek().as_ref() == Some(&what) && !*busy.peek() { sure.set(None) },
                if sure() == Some(what) { "{confirm}" } else { "{label}" }
            }
        }
    };
    rsx! {
        div { class: "follow-next", "data-match": "{played.id}",
            span { role: "status",
                match (countdown, &played.waiting) {
                    (Some(at), _) => rsx! {
                        for at in [at] {
                            Countdown { key: "{at}", number: played.number, at }
                        }
                    },
                    (None, Some(why)) if played.stage == MatchStage::Paused => rsx! { "The match is paused: {why}." },
                    (None, Some(why)) => rsx! { "Game {played.number} is waiting: {why}." },
                    (None, None) => rsx! {},
                }
            }
            if countdown.is_some() && (plays || hosts) {
                {button("pause", "Pause", "Pause")}
            }
            if running && plays {
                {button("concede", "Concede Match", "Lose the match?")}
            }
            if running && hosts {
                {button("cancel", "Cancel Match", "Really cancel?")}
            }
        }
    }
}

#[component]
fn Countdown(number: u32, at: u64) -> Element {
    let left = move || at.saturating_sub(now_ms()).div_ceil(1000);
    let mut shown = use_signal(left);
    use_future(move || async move {
        while *shown.peek() > 0 {
            platform::sleep(250).await;
            if *shown.peek() != left() {
                shown.set(left());
            }
        }
    });
    rsx! {
        if shown() > 0 { "Game {number} starts in {shown}s" } else { "Game {number} is starting" }
    }
}

/// `/match/<id>`: the score, and every game by the kingdom it was played on.
#[component]
pub fn MatchPage(id: String) -> Element {
    rsx! {
        LobbyFrame { tab: Tab::Tables,
            for id in [id] {
                Page { key: "{id}", id }
            }
        }
    }
}

#[component]
fn Page(id: String) -> Element {
    let models = use_models();
    let mut view = use_signal(|| None::<api::Result<MatchView>>);
    use_future({
        let id = id.clone();
        move || {
            let id = id.clone();
            async move {
                loop {
                    let now = api::match_view(&id).await;
                    let done = match &now {
                        Ok(v) => {
                            v.games.iter().all(|g| g.result.is_some()) && !v.summary.stage.running()
                        }
                        Err(e) => e.status == 404,
                    };
                    // What is shown stays while the server is away.
                    if now.is_ok() || !matches!(&*view.peek(), Some(Ok(_))) {
                        view.set(Some(now));
                    }
                    if done {
                        return;
                    }
                    platform::sleep(POLL).await;
                }
            }
        }
    });
    let v = match view.read().clone() {
        None => return rsx! { div { class: "lb-match" } },
        Some(Err(e)) => {
            return rsx! {
                div { class: "lb-match",
                    Link { class: "lb-match-back", to: Route::Tables {}, "Tables" }
                    p { class: "lb-error", "{e.message}" }
                }
            };
        }
        Some(Ok(v)) => v,
    };
    let m = &v.summary;
    let names = names(m, &models.read());
    let state = standing(m, &names);
    let [a, b] = m.score.map(points);
    let kingdoms = by_kingdom(&v.games, m.settings.mirrored);
    let rules = match (m.settings.mirrored, m.settings.stop_when_decided) {
        (true, true) => "Each kingdom is played twice. It stops once decided.",
        (true, false) => "Each kingdom is played twice.",
        (false, true) => "It stops once decided.",
        (false, false) => "",
    };
    let side = |i: usize| {
        let Some(user) = m.players.get(i) else {
            return rsx! {};
        };
        rsx! {
            div { class: "lb-match-side", "data-side": "{i}",
                h1 {
                    SeatIcon { played_by: played_by(user, &models.read()) }
                    Link { to: Route::User { name: user.name.clone() }, "{names[i]}" }
                }
            }
        }
    };
    rsx! {
        div { class: "lb-match", "data-match": "{m.id}",
            Link { class: "lb-match-back", to: Route::Tables {}, "Tables" }
            header { class: "lb-match-score",
                {side(0)}
                div { class: "lb-match-total",
                    strong { "aria-label": "{a} to {b}",
                        span { "data-side": "0", "{a}" }
                        span { "data-side": "1", "{b}" }
                    }
                    p { role: "status",
                        if m.stage.running() {
                            span { class: "lb-series-dot", "aria-hidden": "true" }
                        }
                        "{state}"
                    }
                }
                {side(1)}
            }
            if m.stage.running() {
                Between { played: m.clone(), lobby: true }
            }
            for (i, games) in kingdoms.into_iter().enumerate().rev() {
                section { key: "{i}", class: "lb-mt-kingdom",
                    div { class: "lb-match-board",
                        KingdomCards {
                            kingdom: games[0].kingdom.clone(),
                            landscapes: games[0].landscapes.clone(),
                            others: vec![],
                        }
                    }
                    ol { class: "lb-mt-games",
                        for g in games {
                            GameRow { key: "{g.number}", game: g, names: names.clone() }
                        }
                    }
                }
            }
            footer { class: "lb-match-foot",
                p { "{day(m.started)} at {clock(m.started)}, started by {m.host}. {m.settings.games} games. {rules}" }
            }
        }
    }
}

/// The games on each kingdom: the two of a pair, or each by itself.
pub fn by_kingdom(games: &[MatchGameInfo], mirrored: bool) -> Vec<Vec<MatchGameInfo>> {
    let size = if mirrored { 2 } else { 1 };
    let kingdom = |g: &MatchGameInfo| g.number.saturating_sub(1) / size;
    (games.chunk_by(|a, b| kingdom(a) == kingdom(b)))
        .map(<[_]>::to_vec)
        .collect()
}

/// Who won a game: a player, or neither.
fn winner(r: &MatchGameResult) -> Option<usize> {
    let [a, b] = r.points;
    (a != b).then_some(usize::from(b > a))
}

#[component]
fn GameRow(game: MatchGameInfo, names: [String; 2]) -> Element {
    let first = &names[usize::from(game.first.min(1))];
    let won = game.result.as_ref().and_then(winner);
    rsx! {
        li { "data-game": "{game.game}",
            span { class: "lb-mt-number", "Game {game.number}" }
            span { class: "lb-mt-first", "{first} went first" }
            match &game.result {
                Some(r) => rsx! {
                    span { class: "lb-mt-vp", title: "Victory points", "{r.vp[0]} – {r.vp[1]}" }
                    span { class: "lb-mt-won", "data-side": won.map(|p| p.to_string()),
                        match won {
                            Some(p) => rsx! { "{names[p]} won" },
                            None => rsx! { "Tied" },
                        }
                        small {
                            "{reason(&r.reason)}"
                            if r.voided { ". Voided: it doesn't count" }
                        }
                    }
                    Link { class: "lb-button lb-copper", to: Route::GameReplay { id: game.game.clone() }, "Replay" }
                },
                None => rsx! {
                    span { class: "lb-mt-vp" }
                    span { class: "lb-mt-won", "Being played" }
                    Link { class: "lb-button lb-gold", to: Route::Game { id: game.game.clone() }, "Watch" }
                },
            }
        }
    }
}

/// The matches two players have played against each other, newest first.
#[component]
pub fn Meetings(one: String, two: String) -> Element {
    let models = use_models();
    let found = use_resource(use_reactive!(|one, two| async move {
        let ask = MatchQuery {
            user: Some(one),
            vs: Some(two),
            running: false,
        };
        api::matches(&ask)
            .await
            .map(|l| l.matches)
            .unwrap_or_default()
    }));
    let found = found.read().clone().unwrap_or_default();
    if found.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "lb-mt-meetings",
            h4 { "Matches" }
            for m in found {
                {
                    let names = names(&m, &models.read());
                    let [a, b] = m.score.map(points);
                    rsx! {
                        Link { key: "{m.id}", class: "lb-mt-meeting", to: Route::Match { id: m.id.clone() },
                            span { "{day(m.started)}" }
                            span { "{names[0]} {a} – {b} {names[1]}" }
                            span { "{standing(&m, &names)}" }
                        }
                    }
                }
            }
        }
    }
}
