//! Following two players: `/watch/<one>/<two>` shows the game they are playing and moves
//! on to each new one they start, however it was arranged, with the running score of the
//! games they have played in a row. It follows games rather than a table, since an
//! automatched game has none. A match's games show its own score. A coached series' games are left to its own page: two are
//! played at once, and the series keeps its own score.

use crate::api;
use crate::app::Route;
use crate::game::GamePage;
use crate::lobby::now_ms;
use crate::platform;
use dioxus::prelude::*;
use dominion_protocol::api::GameSummary;
use dominion_protocol::lobby::{HistoryQuery, PastGame, Source, Venue};
use dominion_protocol::series::SeriesGame;

/// How often the running games are asked for, in seconds.
const POLL: u32 = 3;
/// How long a finished game stays up once the next has started, in seconds.
const LINGER: u32 = 10;
/// The same between two games of a match.
const SOON: u32 = 3;
/// Two games are of the same run when one started this soon after the other ended.
const BREAK_MS: u64 = 30 * 60 * 1000;
/// How many finished games are asked for at once: the most the server gives.
const PAGE: usize = 100;
/// How many times, for one run: a longer one is counted from its latest games.
const PAGES: usize = 10;
/// How often a game that has just ended is looked for in the history.
const TRIES: u32 = 10;

/// The two accounts followed, in the address's order.
pub type Pair = [String; 2];

/// The accounts of a two-player game with one in each seat.
pub fn pair_of(g: &GameSummary) -> Option<Pair> {
    match g.users.as_slice() {
        [Some(a), Some(b)] if a.name != b.name => Some([a.name.clone(), b.name.clone()]),
        _ => None,
    }
}

fn is_pair(pair: &Pair, a: &str, b: &str) -> bool {
    let is = |x: &str, y: &str| x.eq_ignore_ascii_case(y);
    (is(&pair[0], a) && is(&pair[1], b)) || (is(&pair[0], b) && is(&pair[1], a))
}

/// The newest game `pair` is playing that anyone may watch, other than `shown` and a
/// series' games.
pub fn next_game<'a>(
    running: &'a [GameSummary],
    pair: &Pair,
    shown: Option<&str>,
) -> Option<&'a GameSummary> {
    running
        .iter()
        .filter(|g| g.running && g.watchable && g.source != Source::Series)
        .filter(|g| Some(g.game_id.as_str()) != shown)
        .filter(|g| pair_of(g).is_some_and(|[a, b]| is_pair(pair, &a, &b)))
        .max_by_key(|g| g.started)
}

/// A finished game of the pair's, its scores in the pair's order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Played {
    pub id: String,
    pub vp: [i32; 2],
    /// Which of the two won; neither when they tied.
    pub winner: Option<usize>,
    /// Its recording can be opened.
    pub replayable: bool,
    started: u64,
}

/// `g` as a game between `pair` outside any series, if that is what it was.
fn played(g: &PastGame, pair: &Pair) -> Option<Played> {
    if g.series.is_some() {
        return None;
    }
    let [a, b] = g.players.as_slice() else {
        return None;
    };
    let (x, y) = (a.account.as_deref()?, b.account.as_deref()?);
    if !is_pair(pair, x, y) {
        return None;
    }
    let (first, second) = match x.eq_ignore_ascii_case(&pair[0]) {
        true => (a, b),
        false => (b, a),
    };
    Some(Played {
        id: g.id.clone(),
        vp: [first.vp, second.vp],
        winner: match first.rank.cmp(&second.rank) {
            std::cmp::Ordering::Less => Some(0),
            std::cmp::Ordering::Greater => Some(1),
            std::cmp::Ordering::Equal => None,
        },
        replayable: g.open || g.replayable,
        started: g.started,
    })
}

/// The games the pair has played in a row, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub games: Vec<Played>,
}

impl Run {
    /// Adds the games of `page` (newest first) that carry the run on backwards from
    /// `at`, when the game after them started (or now). Whether all of them did.
    pub fn extend(&mut self, page: &[PastGame], pair: &Pair, at: u64) -> bool {
        for g in page {
            // Checked for their games with others too, or those would be read to the first.
            if self.is_cut_by(g.ended, at) {
                return false;
            }
            self.games.extend(played(g, pair));
        }
        true
    }

    /// Whether games that ended by `ended` are too old to carry the run on from `at`.
    pub fn is_cut_by(&self, ended: u64, at: u64) -> bool {
        let next = self.games.last().map_or(at, |g| g.started);
        next.saturating_sub(ended) > BREAK_MS
    }

    pub fn wins(&self, who: usize) -> usize {
        self.games.iter().filter(|g| g.winner == Some(who)).count()
    }

    pub fn ties(&self) -> usize {
        self.games.iter().filter(|g| g.winner.is_none()).count()
    }
}

/// The pair's run up to the game that started `at`, or up to now.
async fn load_run(pair: &Pair, at: u64) -> api::Result<Run> {
    let mut run = Run::default();
    let mut ask = HistoryQuery {
        user: Some(pair[0].clone()),
        vs: Some(pair[1].clone()),
        limit: Some(PAGE),
        venue: Some(Venue::Arena),
        ..HistoryQuery::default()
    };
    for _ in 0..PAGES {
        let page = api::history(&ask).await?;
        if !run.extend(&page.games, pair, at) {
            break;
        }
        // A page may be empty though there are more: none of the games read were theirs.
        let Some(next) = page.next.filter(|&next| !run.is_cut_by(next, at)) else {
            break;
        };
        (ask.before, ask.after_id) = (Some(next), page.next_id);
    }
    Ok(run)
}

/// What the page following a pair tells the game shown in it.
#[derive(Clone, Copy)]
pub struct Follow {
    pair: Signal<Pair>,
    shown: Signal<Option<String>>,
    /// The game shown is over.
    over: Signal<bool>,
    run: Signal<Run>,
    next: Signal<Option<String>>,
    /// Seconds until the next game is opened.
    left: Signal<Option<u32>>,
    /// The viewer stays at the game shown until they say otherwise.
    stay: Signal<bool>,
}

impl Follow {
    /// Their next game has started.
    pub fn has_next(self) -> bool {
        self.next.read().is_some()
    }

    fn go(mut self) {
        let next = self.next.take();
        if next.is_some() {
            self.left.set(None);
            self.stay.set(false);
            self.over.set(false);
            self.shown.set(next);
        }
    }
}

#[component]
pub fn FollowPage(one: String, two: String) -> Element {
    let pair = use_signal(|| [one.clone(), two.clone()]);
    let mut follow = use_context_provider(|| Follow {
        pair,
        shown: Signal::new(None),
        over: Signal::new(false),
        run: Signal::new(Run::default()),
        next: Signal::new(None),
        left: Signal::new(None),
        stay: Signal::new(false),
    });
    let mut looked = use_signal(|| false);
    // Why the running games, and the finished ones, can't be read.
    let mut lost = use_signal(|| None::<String>);
    let mut trouble = use_signal(|| None::<String>);

    use_future(move || async move {
        // When the game shown started, which is where its run is counted back from.
        let mut began = None::<u64>;
        // What the run was last read for, and how often since it changed.
        let mut read = None;
        let mut tries = 0;
        loop {
            let running = api::running_games().await;
            let why = running.as_ref().err().map(|e| e.message.clone());
            if *lost.peek() != why {
                lost.set(why);
            }
            if let Ok(running) = running {
                let shown = follow.shown.peek().clone();
                let on = running.iter().find(|g| Some(&g.game_id) == shown.as_ref());
                if let Some(g) = on {
                    began = g.started;
                }
                let over = shown.is_some() && on.is_none();
                if *follow.over.peek() != over {
                    follow.over.set(over);
                }
                let found = next_game(&running, &pair.peek(), shown.as_deref());
                match (found, &shown) {
                    (Some(g), None) => {
                        began = g.started;
                        follow.shown.set(Some(g.game_id.clone()));
                    }
                    (Some(g), Some(_)) if over => {
                        if follow.next.peek().as_ref() != Some(&g.game_id) {
                            if !*follow.stay.peek() && follow.left.peek().is_none() {
                                // A match gave its own time to look the result over.
                                let linger = match g.match_game {
                                    Some(_) => SOON,
                                    None => LINGER,
                                };
                                follow.left.set(Some(linger));
                            }
                            follow.next.set(Some(g.game_id.clone()));
                        }
                    }
                    _ => {
                        if follow.next.peek().is_some() {
                            follow.next.set(None);
                            follow.left.set(None);
                        }
                    }
                }
                let over = *follow.over.peek();
                let stage = (
                    follow.shown.peek().clone(),
                    over,
                    follow.next.peek().clone(),
                );
                if read.as_ref() != Some(&stage) {
                    read = Some(stage);
                    tries = TRIES;
                }
                if tries > 0 {
                    tries -= 1;
                    let at = match began {
                        Some(at) if !over => at,
                        _ => now_ms(),
                    };
                    let two = pair.peek().clone();
                    match load_run(&two, at).await {
                        Ok(run) => {
                            let ended = follow.shown.peek().clone().filter(|_| over);
                            // Until the game just over is in the history, the score stays:
                            // without it, a long one would look like a break.
                            if ended.is_none_or(|id| run.games.iter().any(|g| g.id == id)) {
                                tries = 0;
                                if *follow.run.peek() != run {
                                    follow.run.set(run);
                                }
                            }
                            trouble.set(None);
                        }
                        Err(e) => {
                            if e.status == 404 {
                                tries = 0; // no such player
                            }
                            trouble.set(Some(e.message));
                        }
                    }
                }
                looked.set(true);
            }
            for _ in 0..POLL {
                platform::sleep(1000).await;
                let left = *follow.left.peek();
                match left {
                    Some(0 | 1) => {
                        follow.go();
                        break;
                    }
                    Some(n) => follow.left.set(Some(n - 1)),
                    None => {}
                }
            }
        }
    });

    let shown = (follow.shown)();
    if let Some(id) = shown {
        // A keyed list, so that the next game's page is a new page.
        return rsx! {
            for id in [id] {
                GamePage { key: "{id}", id }
            }
        };
    }
    let run = follow.run.read().clone();
    let [a, b] = pair.read().clone();
    rsx! {
        section { class: "panel follow-wait", "data-follow-wait": "1",
            h2 { "Watching {a} and {b}" }
            if let Some(e) = lost().or(trouble()) {
                p { class: "error", "{e}" }
            } else if !looked() {
                p { class: "muted", "Looking for their game…" }
            } else {
                p { role: "status", "They have no game to show here now. Their next one opens when it starts." }
            }
            if !run.games.is_empty() {
                Score {}
                Results {}
            }
        }
    }
}

/// The run's score, a name on each side.
#[component]
pub fn Score() -> Element {
    let follow = use_context::<Follow>();
    let run = follow.run.read();
    let [a, b] = follow.pair.read().clone();
    let (x, y, ties) = (run.wins(0), run.wins(1), run.ties());
    rsx! {
        div { class: "follow-score", "data-follow-score": "{x}-{y}-{ties}",
            span { class: "follow-name", title: "{a}", "{a}" }
            span { class: "follow-tally", title: "Games won in a row of games without a break",
                "{x} – {y}"
            }
            span { class: "follow-name", title: "{b}", "{b}" }
        }
        if ties > 0 {
            p { class: "follow-ties", if ties == 1 { "1 tie" } else { "{ties} ties" } }
        }
    }
}

/// The run's finished games, newest first.
#[component]
fn Results() -> Element {
    let follow = use_context::<Follow>();
    let run = follow.run.read().clone();
    let count = run.games.len();
    let [a, b] = follow.pair.read().clone();
    rsx! {
        ol { class: "follow-games",
            for (i, g) in run.games.into_iter().enumerate() {
                li { key: "{g.id}",
                    span { class: "muted", "Game {count - i}" }
                    span { "{g.vp[0]} – {g.vp[1]}" }
                    span {
                        match g.winner {
                            Some(0) => rsx! { "{a} won" },
                            Some(_) => rsx! { "{b} won" },
                            None => rsx! { "Tied" },
                        }
                    }
                    if g.replayable {
                        Link { to: Route::GameReplay { id: g.id.clone() }, "Replay" }
                    }
                }
            }
        }
    }
}

/// The way on from a finished game: when the next opens, or that none has started. The
/// score page is dressed as the lobby is, and so are its buttons (`lobby`).
#[component]
pub fn Next(#[props(default)] lobby: bool) -> Element {
    let Some(mut follow) = try_use_context::<Follow>() else {
        return rsx! {};
    };
    if !(follow.over)() {
        return rsx! {};
    }
    let left = (follow.left)();
    let (main, other) = match lobby {
        true => ("lb-button lb-gold", "lb-button lb-stone"),
        false => ("copper", ""),
    };
    rsx! {
        div { class: "follow-next",
            if follow.next.read().is_none() {
                span { role: "status", "Waiting for their next game" }
            } else {
                span { role: "status",
                    match left {
                        Some(n) => rsx! { "Next game in {n}s" },
                        None => rsx! { "Their next game has started" },
                    }
                }
                button {
                    class: main,
                    "data-action": "follow-now",
                    onclick: move |e| { e.stop_propagation(); follow.go(); },
                    "Watch now"
                }
                if left.is_some() {
                    button {
                        class: other,
                        "data-action": "follow-stay",
                        onclick: move |e| { e.stop_propagation(); follow.left.set(None); follow.stay.set(true); },
                        "Stay"
                    }
                }
            }
        }
    }
}

/// The Game tab's way into following a watched game's two players, and out of it. From a
/// series' game it leads to the series.
#[component]
pub fn FollowRow(game: Option<GameSummary>, series: Option<SeriesGame>) -> Element {
    let following = try_use_context::<Follow>();
    if let Some(series) = series {
        return rsx! {
            div { class: "game-opt",
                span { class: "game-opt-name", "Series" }
                Link {
                    class: "button copper",
                    to: Route::Series { id: series.id },
                    "data-action": "series",
                    title: "Its score and its other games",
                    "Round {series.round}"
                }
            }
        };
    }
    let to = match (&following, &game) {
        (Some(f), _) => {
            let title = "Stay at this game when these two start another";
            (f.shown.read().clone()).map(|id| (Route::Game { id }, "Stop at this game", title))
        }
        // Only games anyone may watch are followed.
        (None, Some(g)) if g.watchable && g.source != Source::Series => {
            let title = "Open each new game these two start, with their running score";
            pair_of(g).map(|[one, two]| (Route::Follow { one, two }, "Follow both players", title))
        }
        _ => None,
    };
    let Some((to, label, title)) = to else {
        return rsx! {};
    };
    rsx! {
        div { class: "game-opt",
            span { class: "game-opt-name", "Next games" }
            Link {
                class: "button copper",
                to,
                "data-action": "follow",
                title,
                "{label}"
            }
        }
    }
}
