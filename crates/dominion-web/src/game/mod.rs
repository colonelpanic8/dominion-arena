//! The game page: which seat this browser shows (one it holds, one its account plays, or
//! none: watching), keeping its [`GameState`] current over the change feed, and answering,
//! resigning and speaking for it.

pub mod board;
mod chat;
pub mod counts;
pub mod entry;
pub mod interaction;
pub mod logfmt;
pub mod menu;
pub mod meta;
mod model;
pub mod moves;
pub mod plain;
mod replay;
pub mod score;
pub mod state;
pub mod table;
mod undo;
pub mod wording;

use crate::account::use_account;
use crate::api::{self, ApiError};
use crate::lobby::seat_link::SeatLink;
use crate::platform;
use crate::session::{self, HeldSeat};
use dioxus::prelude::*;
use dominion_protocol::Answer;
use dominion_protocol::api::{AnswerRequest, Change, GameSummary, SeatView};
use futures_util::StreamExt;
pub use model::Standby;
pub use state::{Applied, GameState, Selection};

/// A game as its page is given it: what every source of games provides (this server's
/// games in `GamePage`, a finished one's replay, an official account's game in
/// `online.rs`) and all that [`GameShell`], the table and the plain page read.
#[derive(Clone, Copy)]
pub struct GameCtx {
    pub game: Signal<String>,
    /// The seat shown, if the browser holds one.
    pub seat: Signal<Option<HeldSeat>>,
    /// The game is shown as to someone watching: no seat here.
    pub watching: Memo<bool>,
    pub state: Signal<GameState>,
    /// The seat deciding now, when the game is running and someone is.
    pub deciding: Memo<Option<u8>>,
    /// Sends an answer for the shown seat.
    pub submit: Callback<Answer>,
    /// Sends an answer with the Way question of the card it plays answered: `none` or a
    /// Way's name.
    pub submit_way: Callback<(Answer, String)>,
    /// Sends the discard selection with the Torturer answer when the source supports it.
    pub submit_torturer_discard: Option<Callback<(Answer, Vec<String>)>>,
    /// Asks to take back the shown seat's last answer.
    pub undo: Callback<()>,
    /// Asks to take back the answer that led to a log entry (and every answer after it),
    /// when the source supports rewinding to a log line.
    pub undo_to: Option<Callback<usize>>,
    /// Allows (true) or refuses the undo waiting for the shown seat.
    pub answer_undo: Callback<bool>,
    /// Withdraws the shown seat's undo request.
    pub cancel_undo: Callback<()>,
    /// Resigns the shown seat.
    pub resign: Callback<()>,
    /// The question before resigning is open.
    pub resigning: Signal<bool>,
    /// The viewer may resign the game.
    pub may_resign: Memo<bool>,
    /// What the source lets the viewer do with the agent at the seat shown.
    pub standby: Memo<Option<Standby>>,
    pub offers: Memo<Offers>,
    /// The seats with a model at them, as the viewer may see them.
    pub models: model::Models,
    /// What the game's agents said of their moves, plans and positions.
    pub notes: Signal<crate::notes::Notes>,
}

/// What a game's source has besides its views. The page draws only what is offered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offers {
    pub model_controls: Option<String>,
    /// The game has a chat to show.
    pub chat: bool,
    /// Where what the page says in it goes; none: it is only read.
    pub say: Option<Say>,
    /// The id its agents' transcript is kept under.
    pub transcript: Option<String>,
    /// The id its agents' notes are read under, where the transcript isn't shown too:
    /// a game looked back at.
    pub notes: Option<String>,
}

impl Offers {
    fn notes(&self) -> Option<String> {
        self.transcript.clone().or_else(|| self.notes.clone())
    }

    /// The game is shown at a point of its past, and its agents' notes as far as its
    /// log goes there.
    pub fn looking_back(&self) -> bool {
        self.transcript.is_none() && self.notes.is_some()
    }
}

/// Where a game's chat is said in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Say {
    /// Arena's `game-<id>`, as the seat shown or the account watching.
    Arena,
    /// The table of official account `account` (its route id; none: the primary) on
    /// dominion.games, as that account, `name` there.
    Official {
        account: Option<String>,
        name: String,
    },
}

pub fn use_game() -> GameCtx {
    use_context::<GameCtx>()
}

/// Provides the game's live card types to the cards drawn under it.
pub fn use_card_types(game: GameCtx) {
    let types = use_memo(move || {
        game.state
            .read()
            .view
            .as_ref()
            .map(crate::card::LiveTypes::from_view)
            .unwrap_or_default()
    });
    use_context_provider(|| crate::card::CardTypeContext(types));
}

/// What the source of a game shown without a seat lets its viewer do besides look.
#[derive(Clone, Copy)]
pub struct Powers {
    pub resign: Callback<()>,
    /// Takes back the held seat's last answer, withdraws that request, or answers an
    /// opponent's undo request.
    pub undo: Callback<()>,
    pub answer_undo: Callback<bool>,
    pub cancel_undo: Callback<()>,
    pub may_resign: Memo<bool>,
    pub standby: Memo<Option<Standby>>,
}

/// Those of a game only looked at: none.
pub fn use_no_powers() -> Powers {
    Powers {
        resign: use_callback(|()| {}),
        undo: use_callback(|()| {}),
        answer_undo: use_callback(|_| {}),
        cancel_undo: use_callback(|()| {}),
        may_resign: use_memo(|| false),
        standby: use_memo(|| None),
    }
}

/// Provides a game shown without a seat here: only a seat held here is answered, and it
/// is undone and resigned only as `powers` allow.
pub fn use_watched_game(
    game: Signal<String>,
    state: Signal<GameState>,
    offers: Memo<Offers>,
    powers: Powers,
) -> GameCtx {
    let seat = use_signal(|| None);
    let watching = use_memo(|| true);
    let deciding = use_memo(move || state.read().deciding);
    let resigning = use_signal(|| false);
    let models = model::use_models(game, state, offers);
    let notes = crate::notes::use_notes(use_memo(move || offers.read().notes()));
    // Whoever holds the seat watched answers for it where it is drawn.
    let answer = Callback::new(move |answer: Answer| {
        models.answer(state, answer);
    });
    use_context_provider(|| GameCtx {
        game,
        seat,
        watching,
        state,
        deciding,
        submit: answer,
        submit_way: Callback::new(move |(a, _): (Answer, String)| answer.call(a)),
        submit_torturer_discard: None,
        undo: powers.undo,
        undo_to: None,
        answer_undo: powers.answer_undo,
        cancel_undo: powers.cancel_undo,
        resign: powers.resign,
        resigning,
        may_resign: powers.may_resign,
        standby: powers.standby,
        offers,
        models,
        notes,
    })
}

impl GameCtx {
    fn via(&self) -> Option<Via> {
        match self.seat.peek().as_ref() {
            Some(s) => Some(Via::Seat(s.token.clone())),
            None => self.watching.peek().then_some(Via::Watch(None)),
        }
    }

    /// Says `text` in the game's chat: as the seat shown, else as the account watching;
    /// in an official account's, as that account (its chat comes back with its view).
    pub async fn say(self, text: &str) -> Result<(), ApiError> {
        let say = self.offers.peek().say.clone();
        if let Some(Say::Official { account, .. }) = say {
            return api::online_say(account.as_deref(), text).await;
        }
        let Some(via) = self.via() else {
            return Ok(());
        };
        let game = self.game.peek().clone();
        api::say(&chat_channel(&game), text, via.token()).await?;
        let counter = self.state.peek().chat_seen.unwrap_or(0);
        if let Ok(log) = fetch_chat(self.state, &game, &via).await
            && self.via() == Some(via)
        {
            let mut state = self.state;
            state.write().merge_chat(counter, log);
        }
        Ok(())
    }
}

/// Milliseconds since the epoch, or 0 where there is no clock (natively).
#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn now_ms() -> u64 {
    js_sys::Date::now() as u64
}

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
fn now_ms() -> u64 {
    0
}

/// How far the server's clock is ahead of this one, from the server's time in a response
/// just received; `was` when either clock can't be read.
pub(crate) fn server_ahead(server_now: u64, was: i64) -> i64 {
    match (server_now, now_ms()) {
        (0, _) | (_, 0) => was,
        (server, here) => server as i64 - here as i64,
    }
}

/// The deciding seat's time running out, when there is something to say about it; the
/// calling component is drawn again only when the notice actually changes.
pub fn use_forfeit() -> Option<(meta::Forfeit, String)> {
    let game = use_game();
    let mut now = use_signal(now_ms);
    let counting = use_memo(move || {
        let st = game.state.read();
        st.deciding.is_some() && st.meta.forfeit_at.is_some()
    });
    use_resource(move || {
        let active = counting();
        async move {
            if !active {
                return;
            }
            if now_ms() != 0 {
                now.set(now_ms());
            }
            while now_ms() != 0 {
                platform::sleep(1000).await;
                now.set(now_ms());
            }
        }
    });
    let value = use_memo(move || {
        let st = game.state.read();
        let view = st.view.as_ref()?;
        let server_now = match now() {
            0 => 0,
            here => (here as i64 + st.server_ahead).max(1) as u64,
        };
        let f = meta::forfeit(&st.meta, st.deciding, view.seat, server_now)?;
        let names = logfmt::shown_names(view, &st.meta);
        let name = names.get(usize::from(f.seat)).cloned().unwrap_or_default();
        let text = f.text(&name);
        Some((f, text))
    });
    value()
}

/// One seat's chess clock as it stands now, if the game has one; ticks only while
/// `seat`'s clock is running, and only re-renders the caller when the displayed clock
/// changes.
pub fn use_seat_clock(seat: u8) -> Option<meta::SeatClock> {
    let game = use_game();
    let mut seat_sig = use_signal(|| seat);
    if *seat_sig.peek() != seat {
        seat_sig.set(seat);
    }
    let mut now = use_signal(now_ms);
    let running = use_memo(move || {
        let s = seat_sig();
        game.state
            .read()
            .meta
            .clock
            .as_ref()
            .is_some_and(|c| c.running == Some(s))
    });
    use_resource(move || {
        let active = running();
        async move {
            if !active {
                return;
            }
            if now_ms() != 0 {
                now.set(now_ms());
            }
            while now_ms() != 0 {
                platform::sleep(250).await;
                now.set(now_ms());
            }
        }
    });
    let value = use_memo(move || {
        let s = seat_sig();
        let st = game.state.read();
        let clock = st.meta.clock.as_ref()?;
        let server_now = match now() {
            0 => 0,
            here => (here as i64 + st.server_ahead).max(1) as u64,
        };
        let clock = meta::clock_at(clock, st.meta.now, server_now);
        meta::seat_clock(&clock, s)
    });
    value()
}

/// How a page reaches its game: as a seat, by its token, or as someone watching, by the
/// session's cookie (seeing everything, or what one seat knows).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Via {
    Seat(String),
    Watch(Option<u8>),
}

impl Via {
    fn token(&self) -> Option<&str> {
        match self {
            Via::Seat(t) => Some(t),
            Via::Watch(_) => None,
        }
    }

    async fn view(&self, game: &str, log_from: usize) -> api::Result<SeatView> {
        match self {
            Via::Seat(t) => api::view(game, t, Some(log_from)).await,
            Via::Watch(seat) => api::watch_view(game, Some(log_from), *seat).await,
        }
    }
}

fn chat_channel(game: &str) -> String {
    format!("game-{game}")
}

/// The chat's messages after the last one held.
async fn fetch_chat(
    state: Signal<GameState>,
    game: &str,
    via: &Via,
) -> api::Result<Vec<dominion_protocol::lobby::ChatMessage>> {
    let after = state.peek().chat_from();
    let log = api::chat(&chat_channel(game), after, via.token()).await?;
    Ok(log.messages)
}

/// The page's signals, for the tasks that keep them current.
#[derive(Clone, Copy)]
struct Live {
    game: Signal<String>,
    seats: Signal<Vec<HeldSeat>>,
    seat: Signal<Option<HeldSeat>>,
    /// With no seat, the game is watched.
    watch: Signal<bool>,
    watch_as: Signal<Option<u8>>,
    /// The account is being asked for its seats.
    finding: Signal<bool>,
    /// How often that was done: a seat the server then refuses isn't looked for again.
    finds: Signal<u8>,
    /// Why the game is neither played nor watched here.
    refused: Signal<Option<String>>,
    state: Signal<GameState>,
}

impl Live {
    fn still_shown(&self, via: &Via) -> bool {
        match via {
            Via::Seat(t) => self.seat.peek().as_ref().is_some_and(|s| &s.token == t),
            Via::Watch(seat) => {
                self.seat.peek().is_none() && *self.watch.peek() && *self.watch_as.peek() == *seat
            }
        }
    }
}

/// With no seat held here: holds the seats this game has for the account signed in, and
/// failing that watches the game without requiring an account.
async fn find_role(mut ctx: Live) {
    if *ctx.finds.peek() >= 2 {
        return;
    }
    *ctx.finds.write() += 1;
    ctx.finding.set(true);
    let game = ctx.game.peek().clone();
    if let Ok(mine) = api::my_games().await {
        for g in mine.into_iter().filter(|g| g.game_id == game) {
            let held = HeldSeat {
                seat: g.seat,
                name: g.name,
                token: g.token,
            };
            session::hold(&game, held);
        }
    }
    let held = session::seats(&game);
    if ctx.seat.peek().is_none() {
        if let Some(first) = held.first().cloned() {
            ctx.seats.set(held);
            ctx.seat.set(Some(first));
        } else {
            ctx.watch.set(true);
        }
    }
    ctx.finding.set(false);
}

/// The server refused the shown seat's token: forgets it and shows another seat held, or
/// looks for the account's.
fn lose_seat(mut ctx: Live, token: &str) {
    let game = ctx.game.peek().clone();
    session::forget(&game, token);
    let held = session::seats(&game);
    let next = held.first().cloned();
    ctx.seats.set(held);
    let found = next.is_some();
    ctx.seat.set(next);
    if !found {
        spawn(find_role(ctx));
    }
}

/// What a failed fetch means for the page.
fn fetch_failed(mut ctx: Live, via: &Via, e: ApiError) {
    let first = ctx.state.peek().view.is_none();
    match via {
        Via::Seat(token) if e.status == 401 && *ctx.finds.peek() < 2 => lose_seat(ctx, token),
        Via::Watch(_) if first && matches!(e.status, 401 | 403) => {
            ctx.watch.set(false);
            ctx.refused.set(Some(e.message));
        }
        _ => {
            let mut st = ctx.state.write();
            st.gone = matches!(e.status, 401 | 404);
            st.error = Some(e.message);
        }
    }
}

/// Fetches the view from the end of the log held. False when the fetch failed.
async fn refresh(ctx: Live, via: &Via) -> bool {
    let game = ctx.game.peek().clone();
    let mut state = ctx.state;
    let mut from = state.peek().log_from();
    for _ in 0..3 {
        let result = via.view(&game, from).await;
        if !ctx.still_shown(via) {
            return false;
        }
        match result {
            Ok(sv) => {
                if state.peek().is_current(&sv) {
                    break;
                }
                table::before_change();
                let applied = {
                    let mut st = state.write();
                    st.server_ahead = server_ahead(sv.meta.now, st.server_ahead);
                    st.apply(sv)
                };
                match applied {
                    Applied::Done => break,
                    Applied::Refetch => from = state.peek().log_from(),
                    Applied::Restart => from = 0,
                }
            }
            Err(e) => {
                fetch_failed(ctx, via, e);
                return false;
            }
        }
    }
    true
}

/// Keeps the shown game's state current until cancelled.
async fn drive(ctx: Live, via: Via) {
    if !refresh(ctx, &via).await {
        return;
    }
    let (tx, mut rx) = futures_channel::mpsc::unbounded::<Change>();
    let game = ctx.game.peek().clone();
    let on_change = move |c| {
        let _ = tx.unbounded_send(c);
    };
    let feed = async {
        match &via {
            Via::Seat(token) => api::watch(&game, token, on_change).await,
            Via::Watch(_) => api::watch_unseated(&game, on_change).await,
        }
    };
    let worker = async {
        let mut state = ctx.state;
        while let Some(c) = rx.next().await {
            if state.peek().is_news(c) {
                refresh(ctx, &via).await;
            }
            if state.peek().chat_is_news(c)
                && let Ok(log) = fetch_chat(state, &game, &via).await
                && ctx.still_shown(&via)
            {
                state.write().merge_chat(c.chat, log);
            }
        }
    };
    futures_util::future::join(feed, worker).await;
}

/// Takes in the answer to an answer or a resignation.
async fn sent(ctx: Live, via: Via, result: api::Result<SeatView>) {
    let mut state = ctx.state;
    if !ctx.still_shown(&via) {
        return;
    }
    let stale = match result {
        Ok(sv) => {
            table::before_change();
            let mut st = state.write();
            st.answering = false;
            st.server_ahead = server_ahead(sv.meta.now, st.server_ahead);
            st.apply(sv) != Applied::Done
        }
        Err(e) => {
            let stale = state.write().answer_failed(&e);
            if stale {
                let msg = e.message;
                refresh(ctx, &via).await;
                state.write().error = Some(msg);
                return;
            }
            false
        }
    };
    if stale {
        refresh(ctx, &via).await;
    }
}

async fn send_answer(ctx: Live, answer: AnswerRequest) {
    let Some(seat) = ctx.seat.peek().clone() else {
        return;
    };
    let mut state = ctx.state;
    let game = ctx.game.peek().clone();
    state.write().answering = true;
    let result = api::answer(&game, &seat.token, &answer).await;
    sent(ctx, Via::Seat(seat.token), result).await;
}

async fn send_resign(ctx: Live) {
    let Some(seat) = ctx.seat.peek().clone() else {
        return;
    };
    let mut state = ctx.state;
    let game = ctx.game.peek().clone();
    state.write().answering = true;
    let result = api::resign(&game, &seat.token).await;
    sent(ctx, Via::Seat(seat.token), result).await;
}

async fn send_undo(ctx: Live, log_seq: Option<usize>) {
    let Some(seat) = ctx.seat.peek().clone() else {
        return;
    };
    let mut state = ctx.state;
    if state.peek().answering {
        return;
    }
    let game = ctx.game.peek().clone();
    state.write().answering = true;
    let result = api::undo(&game, &seat.token, log_seq).await;
    sent(ctx, Via::Seat(seat.token), result).await;
}

async fn send_answer_undo(ctx: Live, allow: Option<bool>) {
    let Some(seat) = ctx.seat.peek().clone() else {
        return;
    };
    let mut state = ctx.state;
    if state.peek().answering {
        return;
    }
    let game = ctx.game.peek().clone();
    state.write().answering = true;
    let result = match allow {
        Some(allow) => api::answer_undo(&game, &seat.token, allow).await,
        None => api::cancel_undo(&game, &seat.token).await,
    };
    sent(ctx, Via::Seat(seat.token), result).await;
}

/// The game as `/api/games` lists it, kept current while some seat hasn't joined.
fn use_summary(game: Signal<String>) -> Signal<Option<GameSummary>> {
    let mut summary = use_signal(|| None::<GameSummary>);
    use_future(move || async move {
        loop {
            let id = game.peek().clone();
            if let Ok(g) = api::game_summary(&id).await {
                let done = g
                    .as_ref()
                    .is_none_or(|g| !g.running || g.joined.iter().all(|&j| j));
                if *summary.peek() != g {
                    summary.set(g);
                }
                if done {
                    break;
                }
            }
            platform::sleep(2000).await;
        }
    });
    summary
}

/// The seat the game waits on when nobody has joined it: its number and name.
pub fn waiting_for(g: &GameSummary, held: &[HeldSeat]) -> Option<(u8, String)> {
    let d = g.deciding.filter(|_| g.running)?;
    let joined = g.joined.get(usize::from(d)).copied().unwrap_or(true);
    if joined || held.iter().any(|h| h.seat == d) {
        return None;
    }
    Some((d, g.seat_display_name(usize::from(d))))
}

pub use replay::ReplayPage;
pub use undo::{UndoNotice, UndoRow, can_undo_to_log, undo_title, undo_to_title};

/// Says the game is waiting for a seat nobody has joined, with what to give its agent
/// when this browser handed the seat out.
#[component]
pub fn WaitingNotice(#[props(default)] style: String) -> Element {
    let ctx = use_game();
    let summary = use_context::<Signal<Option<GameSummary>>>();
    let mut hidden = use_signal(|| false);
    let game = ctx.game.read().clone();
    let held = session::seats(&game);
    let Some(g) = summary() else {
        return rsx! {};
    };
    let Some((seat, name)) = waiting_for(&g, &held) else {
        return rsx! {};
    };
    if hidden() {
        return rsx! {};
    }
    let link = session::links(&game).into_iter().find(|l| l.seat == seat);
    rsx! {
        div { class: "waiting-notice", role: "status", style, "data-waiting-seat": "{seat}",
            button { class: "waiting-hide", title: "Hide", onclick: move |_| hidden.set(true), "✕" }
            if let Some(l) = link {
                p { class: "waiting-title", "Waiting for {name} to join. Give its agent this line:" }
                SeatLink { game, seat: l, joined: Some(false) }
            } else {
                p { class: "waiting-title", "Waiting for {name}, who hasn't joined this game yet." }
            }
        }
    }
}

/// Table or Plain, remembered for the session.
#[component]
pub fn ViewToggle(table_on: Signal<bool>) -> Element {
    rsx! {
        span { class: "seg view-toggle",
            button {
                class: if table_on() { "toggle on" } else { "toggle" },
                "data-view": "table",
                onclick: move |_| { table::set_table_mode(true); table_on.set(true); },
                "Table"
            }
            button {
                class: if table_on() { "toggle" } else { "toggle on" },
                "data-view": "plain",
                onclick: move |_| { table::set_table_mode(false); table_on.set(false); },
                "Plain"
            }
        }
    }
}

/// The plain page's bar: the game's title, whose view is shown (the children), how many
/// watch, the view toggle and the ways out.
#[component]
pub fn GameBar(title: String, table_on: Signal<bool>, children: Element) -> Element {
    rsx! {
        div { class: "seat-bar",
            span { class: "game-title", "{title}" }
            {children}
            Watchers {}
            ViewToggle { table_on }
            span { class: "right game-leave", menu::Leave {} }
        }
    }
}

#[component]
fn Watchers() -> Element {
    let watchers = use_game().state.read().meta.watchers;
    rsx! {
        if watchers > 0 {
            span { class: "muted", "data-watchers": "{watchers}", title: "People watching this game", "{watchers} watching" }
        }
    }
}

#[component]
fn GameHeading(title: String) -> Element {
    rsx! {
        p { class: "game-name",
            img { src: asset!("/assets/castle-on-dark.svg"), alt: "" }
            "{title}"
        }
    }
}

/// The game of the [`GameCtx`] provided, on the table or as plain text under its bar:
/// the one page every source of games is shown through. `who` says whose view it is and
/// switches it; `extra` is what only this source has (an official account's connection).
/// On the table both go in its Game tab.
#[component]
pub fn GameShell(title: String, who: Element, extra: Element) -> Element {
    let table_on = use_signal(table::table_mode);
    if table_on() {
        return rsx! {
            table::TableGame {
                about: rsx! {
                    GameHeading { title }
                    div { class: "game-who", {who} Watchers {} }
                    div { class: "game-opt",
                        span { class: "game-opt-name", "View" }
                        ViewToggle { table_on }
                    }
                    {extra}
                },
                tools: rsx! {},
            }
        };
    }
    rsx! {
        div { class: "game-page",
            GameBar { title, table_on, {who} }
            crate::matches::Strip {}
            {extra}
            WaitingNotice {}
            model::HeldNotice {}
            plain::PlainGame {}
            menu::ResignDialog {}
        }
    }
}

#[component]
pub fn GamePage(id: String) -> Element {
    let game = use_signal(|| id.clone());
    let mut seats = use_signal(|| session::seats(&id));
    let mut seat = use_signal(|| seats.peek().first().cloned());
    let watch = use_signal(|| false);
    let mut watch_as = use_signal(|| None::<u8>);
    let finding = use_signal(|| false);
    let refused = use_signal(|| None::<String>);
    let mut state = use_signal(GameState::default);
    let deciding = use_memo(move || state.read().deciding);
    let watching = use_memo(move || seat.read().is_none() && watch());
    let mut follow = use_signal(|| true);
    let mut join_error = use_signal(|| None::<String>);
    let mut driver = use_signal(|| None::<dioxus::core::Task>);

    let live = Live {
        game,
        seats,
        seat,
        watch,
        watch_as,
        finding,
        finds: use_signal(|| 0),
        refused,
        state,
    };
    let account = use_account();
    let summary = use_summary(game);
    use_context_provider(|| summary);
    let offers = use_memo(move || {
        let meta = &state.read().meta;
        let agents = (meta.users.iter().flatten())
            .any(|u| u.kind == dominion_protocol::lobby::UserKind::Bot);
        // Which seats the account shares with a model, or may, only the server can tell.
        let signed_in = account.me.read().is_some();
        Offers {
            model_controls: (summary.read().as_ref())
                .filter(|g| g.running && signed_in)
                .map(|_| format!("/api/games/{}/model", platform::encode(&game.read()))),
            chat: true,
            say: Some(Say::Arena),
            transcript: agents.then(|| game.read().clone()),
            notes: None,
        }
    });
    let models = model::use_models(game, state, offers);
    let may_resign = use_memo(move || {
        seat.read().is_some() && (state.read().view.as_ref()).is_some_and(|v| v.game.running)
    });
    let standby = use_memo(|| None);
    let notes = crate::notes::use_notes(use_memo(move || offers.read().notes()));
    use_context_provider(|| GameCtx {
        game,
        seat,
        watching,
        state,
        deciding,
        submit: Callback::new(move |answer: Answer| {
            if !models.answer(state, answer.clone()) {
                spawn(send_answer(
                    live,
                    AnswerRequest {
                        answer,
                        way: None,
                        torturer_discard: None,
                    },
                ));
            }
        }),
        submit_way: Callback::new(move |(answer, way): (Answer, String)| {
            if !models.answer(state, answer.clone()) {
                spawn(send_answer(
                    live,
                    AnswerRequest {
                        answer,
                        way: Some(way),
                        torturer_discard: None,
                    },
                ));
            }
        }),
        submit_torturer_discard: Some(Callback::new(move |(answer, cards)| {
            spawn(send_answer(
                live,
                AnswerRequest {
                    answer,
                    way: None,
                    torturer_discard: Some(cards),
                },
            ));
        })),
        undo: Callback::new(move |()| {
            spawn(send_undo(live, None));
        }),
        undo_to: Some(Callback::new(move |seq: usize| {
            spawn(send_undo(live, Some(seq)));
        })),
        answer_undo: Callback::new(move |allow: bool| {
            spawn(send_answer_undo(live, Some(allow)));
        }),
        cancel_undo: Callback::new(move |()| {
            spawn(send_answer_undo(live, None));
        }),
        resign: Callback::new(move |()| {
            spawn(send_resign(live));
        }),
        resigning: Signal::new(false),
        may_resign,
        standby,
        offers,
        models,
        notes,
    });

    let take_token = move |token: String| {
        let game_id = game.peek().clone();
        spawn(async move {
            match api::seat(&token).await {
                Ok(info) if info.game_id == game_id => {
                    let held = HeldSeat {
                        seat: info.seat,
                        name: info.name,
                        token,
                    };
                    session::hold(&game_id, held.clone());
                    seats.set(session::seats(&game_id));
                    seat.set(Some(held));
                    join_error.set(None);
                }
                Ok(info) => join_error.set(Some(format!(
                    "that token is for game {}, not this one",
                    info.game_id
                ))),
                Err(e) => join_error.set(Some(e.message)),
            }
        });
    };

    use_hook(move || {
        if let Some(token) = platform::take_fragment_token() {
            take_token(token);
        } else if seat.peek().is_none() {
            spawn(find_role(live));
        }
    });

    let gone = use_memo(move || {
        let st = state.read();
        st.gone.then(|| st.error.clone().unwrap_or_default())
    });
    let series = use_memo(move || state.read().meta.series.clone());
    use_effect(move || {
        if gone().is_none() {
            return;
        }
        if let Some(s) = seat.peek().as_ref() {
            session::forget(&game.peek(), &s.token);
        }
    });

    use_effect(move || {
        let via = match seat() {
            Some(s) => Some(Via::Seat(s.token)),
            None => watch().then(|| Via::Watch(watch_as())),
        };
        if let Some(t) = driver.take() {
            t.cancel();
        }
        state.write().reset();
        if let Some(via) = via {
            driver.set(Some(spawn(drive(live, via))));
        }
    });

    // A model's seat the account holds is played here from that seat's view, which is
    // watched: the decision comes with the seat (`Models`), not with the view.
    let held_models = use_memo(move || models.held());
    let playing_model = use_memo(move || {
        let shown = watch_as().filter(|_| seat.read().is_none() && watch());
        shown.filter(|n| held_models.read().iter().any(|s| s.seat == *n))
    });
    let mut show_model = move |n: u8| {
        let mut live = live;
        live.refused.set(None);
        seat.set(None);
        live.watch.set(true);
        watch_as.set(Some(n));
    };
    let mut known_models = use_signal(Vec::<u8>::new);
    use_effect(move || {
        let now: Vec<u8> = held_models.read().iter().map(|s| s.seat).collect();
        let before = known_models.peek().clone();
        if now == before {
            return;
        }
        known_models.set(now.clone());
        let shown = watch_as.peek().filter(|_| seat.peek().is_none());
        if let Some(taken) = now.iter().copied().find(|n| !before.contains(n)) {
            show_model(taken);
        } else if shown.is_some_and(|n| before.contains(&n) && !now.contains(&n)) {
            // The seat shown went back to its model.
            match seats.peek().first().cloned() {
                Some(own) => seat.set(Some(own)),
                None => watch_as.set(None),
            }
        }
    });

    use_effect(move || {
        let Some(d) = deciding() else { return };
        if !follow() || seat.peek().as_ref().is_some_and(|s| s.seat == d) {
            return;
        }
        if let Some(s) = seats.peek().iter().find(|s| s.seat == d) {
            seat.set(Some(s.clone()));
        } else if *playing_model.peek() != Some(d) && held_models.peek().iter().any(|s| s.seat == d)
        {
            show_model(d);
        }
    });

    let held = seats();
    let shown = !held.is_empty() || watching();
    // Every seat played here: the account's own, then the models' it holds.
    let models_held = held_models();
    let played = held.len() + models_held.len();
    let current = (seat().map(|s| s.seat)).or(playing_model());
    let player_names = match summary.read().as_ref() {
        Some(g) => (0..g.names.len()).map(|i| g.seat_display_name(i)).collect(),
        None => {
            let st = state.read();
            (st.view.as_ref())
                .map(|v| logfmt::shown_names(v, &st.meta))
                .unwrap_or_default()
        }
    };
    let mut paste = use_signal(String::new);
    let table_on = use_signal(table::table_mode);
    let title = format!("Game {game}");
    let who = rsx! {
            if played > 1 {
                span { class: "muted", "Seat:" }
                for s in held.iter().cloned() {
                    button {
                        key: "{s.seat}",
                        class: if current == Some(s.seat) { "toggle on" } else { "toggle" },
                        "data-seat-button": "{s.seat}",
                        onclick: move |_| seat.set(Some(s.clone())),
                        "{s.name}"
                    }
                }
                for s in models_held.iter().cloned() {
                    button {
                        key: "model-{s.seat}",
                        class: if current == Some(s.seat) { "toggle on" } else { "toggle" },
                        "data-seat-button": "{s.seat}",
                        title: "{s.name}'s seat, which you hold",
                        onclick: move |_| show_model(s.seat),
                        "{s.name}"
                    }
                }
                label { class: "check",
                    input {
                        r#type: "checkbox",
                        checked: follow(),
                        onchange: move |e| follow.set(e.checked()),
                    }
                    "follow the deciding seat"
                }
            } else if let Some(s) = held.first() {
                span { "playing as {s.name}" }
            } else if let Some(s) = models_held.first() {
                span { "data-holding": "1", "playing as {s.name}" }
            } else if watching() {
                span { class: "watching-mark", "data-watching": "1", "watching" }
                span { class: "watch-as", "data-watch-as": "{watch_as().map(i32::from).unwrap_or(-1)}",
                    span { class: "muted", "as:" }
                    button {
                        class: if watch_as().is_none() { "toggle on" } else { "toggle" },
                        title: "Every player's cards",
                        onclick: move |_| watch_as.set(None),
                        "Everyone"
                    }
                    for (i, name) in player_names.iter().cloned().enumerate() {
                        {
                            let i = i as u8;
                            rsx! {
                                button {
                                    key: "{i}",
                                    class: if watch_as() == Some(i) { "toggle on" } else { "toggle" },
                                    title: "What {name} knows",
                                    onclick: move |_| watch_as.set(Some(i)),
                                    "{name}"
                                }
                            }
                        }
                    }
                }
            }
    };
    let seat_bar = rsx! {
        GameBar { title: title.clone(), table_on, {who.clone()} }
    };
    if let Some(e) = gone() {
        let id = game.read().clone();
        return rsx! {
            div { class: "game-page",
                {seat_bar}
                section { class: "panel", "data-gone": "1",
                    h2 { "This game can't be opened" }
                    p { "The server said: {e}." }
                    if watching() {
                        p { "It may have been started on a server that didn't keep its games." }
                    } else {
                        p { "It may have been started on a server that didn't keep its games, or this browser's seat token for game {id} is no longer valid. This browser has forgotten that seat." }
                    }
                    Link { class: "button primary", to: crate::app::Route::Lobby {}, "Back to the lobby" }
                }
            }
        };
    }
    if shown {
        return rsx! {
            GameShell {
                title,
                who,
                extra: rsx! {
                    if watching() {
                        crate::follow::FollowRow { game: summary.read().clone(), series: series() }
                    }
                    if let Some(e) = join_error() {
                        p { class: "error", "{e}" }
                    }
                },
            }
        };
    }
    rsx! {
        div { class: "game-page",
            {seat_bar}
            if finding() {
                p { class: "muted", "data-finding": "1", "Looking for your seat…" }
            } else {
                section { class: "panel", "data-no-seat": "1",
                    h2 { "Take a seat" }
                    if let Some(why) = refused() {
                        p { "You have no seat in this game, and the server said: {why}." }
                    } else {
                        p { "This browser holds no seat in this game." }
                    }
                    if account.name().is_none() {
                        div { class: "row",
                            Link { class: "button primary", to: crate::app::Route::Lobby {}, "Log in" }
                        }
                    }
                    p { "Or paste a seat token:" }
                    div { class: "row",
                        input {
                            class: "grow",
                            placeholder: "seat token",
                            value: "{paste}",
                            oninput: move |e| paste.set(e.value()),
                        }
                        button { class: "copper", onclick: move |_| take_token(paste().trim().to_string()), "Join" }
                    }
                    if let Some(e) = join_error() {
                        p { class: "error", "{e}" }
                    }
                }
            }
        }
    }
}
