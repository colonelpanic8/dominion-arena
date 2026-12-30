//! A typed client for `dominion serve`'s HTTP API, on the page's own origin.

use crate::platform::{self, encode};
use dominion_protocol::api::{
    AnswerRequest, CardInfo, Change, Created, DealRequest, Dealt, GameSummary, NewGame, SeatInfo,
    SeatView, ServerVersion, UndoAsk, WebSettings,
};
use dominion_protocol::lobby::{
    BotKey, CardCoverage, ChatLog, Credentials, GuestRequest, HeadToHead, HeadToHeadQuery, History,
    HistoryQuery, Invite, JoinTable, Leaderboard, LeaderboardVisibility, Lobby, LobbyChange,
    MatchRequest, Me, MyGame, NewBot, NewInvite, NewPassword, NewTable, OFFICIAL_GAME_PREFIX,
    OfficialPlayer, Pool, Profile, QueueStatus, Ranked, Ready, Say, SeatEdit, TableInfo, TableSpec,
    Venue,
};
use dominion_protocol::matches::{MatchList, MatchQuery, MatchSummary, MatchView};
use dominion_protocol::round_robin::{NewRoundRobin, RoundRobinList, RoundRobinView};
use dominion_protocol::series::{
    COACHES_PREFIX, NewSeries, SeriesLeaderboard, SeriesList, SeriesView,
};
use dominion_protocol::stats::{CardStat, GlobalStats, PlayerStats, StatsQuery, terms};
use std::fmt;

/// A failed call: the HTTP status (0 when the server couldn't be reached or answered
/// with something unreadable) and the server's message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    /// The answer named a decision that is no longer open, or it isn't this seat's.
    pub fn is_stale(&self) -> bool {
        self.status == 409
    }

    /// Nobody is signed in (or the seat token is wrong).
    pub fn is_unauthorized(&self) -> bool {
        self.status == 401
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.status == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{} (HTTP {})", self.message, self.status)
        }
    }
}

pub type Result<T> = std::result::Result<T, ApiError>;

pub async fn cards() -> Result<Vec<CardInfo>> {
    imp::get("/api/cards", None).await
}

pub async fn presets() -> Result<Vec<dominion_protocol::lobby::FeaturedPreset>> {
    imp::get("/api/presets", None).await
}

pub async fn settings() -> Result<WebSettings> {
    imp::get("/api/settings", None).await
}

/// The build the server runs.
pub async fn version() -> Result<ServerVersion> {
    imp::get("/api/version", None).await
}

/// The games still running.
pub async fn running_games() -> Result<Vec<GameSummary>> {
    let games: Vec<GameSummary> = imp::get("/api/games?running=true", None).await?;
    Ok(games.into_iter().filter(|g| g.running).collect())
}

/// How the models in the running games judge their games, by game id.
pub async fn assessments() -> Result<dominion_protocol::transcript::Assessments> {
    imp::get("/api/assessments", None).await
}

/// Game `id`'s summary, if the server has the game.
pub async fn game_summary(id: &str) -> Result<Option<GameSummary>> {
    let games: Vec<GameSummary> = imp::get(&format!("/api/games?id={id}"), None).await?;
    Ok(games.into_iter().find(|g| g.game_id == id))
}

pub async fn create_game(req: &NewGame) -> Result<Created> {
    imp::post("/api/games", None, req).await
}

/// The kingdom a table's rules deal, without creating a game.
pub async fn deal(req: &DealRequest) -> Result<Dealt> {
    imp::post("/api/deal", None, req).await
}

/// Replaces your Banned cards list (signed in).
pub async fn set_banned_cards(cards: &[String]) -> Result<WebSettings> {
    imp::send("PUT", "/api/settings/banned-cards", None, Some(&cards)).await
}

/// Replaces your Allowed cards list (signed in); an empty one allows every card.
pub async fn set_allowed_cards(cards: &[String]) -> Result<WebSettings> {
    imp::send("PUT", "/api/settings/allowed-cards", None, Some(&cards)).await
}

pub async fn seat(token: &str) -> Result<SeatInfo> {
    imp::get("/api/seat", Some(token)).await
}

/// A seat's view; with `log_from` its log starts at that sequence number.
pub async fn view(game: &str, token: &str, log_from: Option<usize>) -> Result<SeatView> {
    let mut url = format!("/api/games/{}/view", encode(game));
    if let Some(n) = log_from {
        url.push_str(&format!("?logFrom={n}"));
    }
    imp::get(&url, Some(token)).await
}

/// Sends an answer to a hosted game.
pub async fn answer(game: &str, token: &str, request: &AnswerRequest) -> Result<SeatView> {
    let url = format!("/api/games/{}/answer", encode(game));
    imp::post(&url, Some(token), request).await
}

/// Asks to take back the seat's last answer, or with `log_seq` the answer that led to
/// that log entry (and every answer after it); the view returned has the whole log.
pub async fn undo(game: &str, token: &str, log_seq: Option<usize>) -> Result<SeatView> {
    let url = format!("/api/games/{}/undo", encode(game));
    match log_seq {
        Some(seq) => imp::post(&url, Some(token), &UndoAsk { log_seq: Some(seq) }).await,
        None => imp::send("POST", &url, Some(token), None::<&()>).await,
    }
}

/// Allows or refuses the undo waiting for the seat.
pub async fn answer_undo(game: &str, token: &str, allow: bool) -> Result<SeatView> {
    let verb = if allow { "allow" } else { "refuse" };
    let url = format!("/api/games/{}/undo/{verb}", encode(game));
    imp::send("POST", &url, Some(token), None::<&()>).await
}

/// Withdraws the seat's undo request.
pub async fn cancel_undo(game: &str, token: &str) -> Result<SeatView> {
    let url = format!("/api/games/{}/undo/cancel", encode(game));
    imp::send("POST", &url, Some(token), None::<&()>).await
}

/// Follows a change feed until the future is dropped, calling `on_change` for every
/// `change` event (one on each connect). Reconnects with backoff.
async fn follow<T: serde::de::DeserializeOwned>(url: &str, mut on_change: impl FnMut(T)) {
    let mut delay = 500;
    loop {
        if imp::follow(url, &mut |data| {
            if let Ok(change) = serde_json::from_str(data) {
                delay = 500;
                on_change(change)
            }
            true
        })
        .await
        .is_err()
        {
            platform::sleep(delay).await;
            delay = (delay * 2).min(30_000);
        }
    }
}

/// Follows a game's change feed for a seat.
pub async fn watch(game: &str, token: &str, on_change: impl FnMut(Change)) {
    let url = format!("/api/games/{}/events?token={}", encode(game), encode(token));
    follow(&url, on_change).await
}

/// Follows a game's change feed as someone watching.
pub async fn watch_unseated(game: &str, on_change: impl FnMut(Change)) {
    follow(&format!("/api/games/{}/events", encode(game)), on_change).await
}

/// The game as someone watching sees it (the game must be watchable): every player's
/// cards, or with `as_seat` what that seat knows.
pub async fn watch_view(
    game: &str,
    log_from: Option<usize>,
    as_seat: Option<u8>,
) -> Result<SeatView> {
    let mut query = vec![];
    if let Some(n) = log_from {
        query.push(format!("logFrom={n}"));
    }
    if let Some(seat) = as_seat {
        query.push(format!("as={seat}"));
    }
    let mut url = format!("/api/games/{}/watch", encode(game));
    if !query.is_empty() {
        url.push_str(&format!("?{}", query.join("&")));
    }
    imp::get(&url, None).await
}

/// Finished game `game` as someone watching saw it after `step` answers, with the log
/// from `log_from` on. A dominion.games game is seen as the account that recorded it saw
/// it, at each step of its recording, and always with its whole log, which that server
/// rewrites as the game goes.
pub async fn replay_view(
    game: &str,
    step: usize,
    log_from: usize,
    as_seat: Option<u8>,
) -> Result<SeatView> {
    if game.starts_with(OFFICIAL_GAME_PREFIX) {
        let url = format!("/api/online/replays/{}?step={step}", encode(game));
        return imp::get(&url, None).await;
    }
    let mut url = format!(
        "/api/games/{}/watch?step={step}&logFrom={log_from}",
        encode(game)
    );
    if let Some(seat) = as_seat {
        url.push_str(&format!("&as={seat}"));
    }
    imp::get(&url, None).await
}

pub async fn resign(game: &str, token: &str) -> Result<SeatView> {
    let url = format!("/api/games/{}/resign", encode(game));
    imp::send("POST", &url, Some(token), None::<&()>).await
}

// Accounts. A session is a cookie the browser keeps and sends by itself.

pub async fn me() -> Result<Me> {
    imp::get("/api/me", None).await
}

/// With `invite`, an admin's invite code, used up by the new account.
pub async fn register(name: &str, password: &str, invite: Option<&str>) -> Result<Me> {
    let credentials = Credentials {
        name: name.into(),
        password: password.into(),
        invite: invite.map(String::from),
    };
    imp::post("/api/auth/register", None, &credentials).await
}

pub async fn login(name: &str, password: &str) -> Result<Me> {
    let credentials = Credentials {
        name: name.into(),
        password: password.into(),
        invite: None,
    };
    imp::post("/api/auth/login", None, &credentials).await
}

/// A guest account under `name`, or under a name the server makes up.
pub async fn guest(name: Option<&str>) -> Result<Me> {
    let request = GuestRequest {
        name: name.map(String::from),
    };
    imp::post("/api/auth/guest", None, &request).await
}

pub async fn logout() -> Result<()> {
    imp::send_empty("POST", "/api/auth/logout", None, None::<&()>).await
}

pub async fn set_password(current: &str, new: &str) -> Result<()> {
    let passwords = NewPassword {
        current: current.into(),
        new: new.into(),
    };
    imp::send_empty("PUT", "/api/me/password", None, Some(&passwords)).await
}

/// Makes the picture in `file` the account's: the middle square of it, made small.
pub async fn set_avatar(file: &dioxus::html::FileData) -> Result<Me> {
    imp::upload_avatar(file).await
}

pub async fn clear_avatar() -> Result<Me> {
    imp::send("DELETE", "/api/me/avatar", None, None::<&()>).await
}

/// The seats this account plays, with their tokens.
pub async fn my_games() -> Result<Vec<MyGame>> {
    imp::get("/api/me/games", None).await
}

pub async fn new_bot(name: &str) -> Result<BotKey> {
    imp::post("/api/me/bots", None, &NewBot { name: name.into() }).await
}

pub async fn new_bot_key(name: &str) -> Result<BotKey> {
    let url = format!("/api/me/bots/{}/key", encode(name));
    imp::send("POST", &url, None, None::<&()>).await
}

pub async fn delete_bot(name: &str) -> Result<()> {
    let url = format!("/api/me/bots/{}", encode(name));
    imp::send_empty("DELETE", &url, None, None::<&()>).await
}

// Invite codes, for admins.

pub async fn invites() -> Result<Vec<Invite>> {
    imp::get("/api/invites", None).await
}

pub async fn new_invite(new: &NewInvite) -> Result<Invite> {
    imp::post("/api/invites", None, new).await
}

pub async fn revoke_invite(code: &str) -> Result<()> {
    let url = format!("/api/invites/{}", encode(code));
    imp::send_empty("DELETE", &url, None, None::<&()>).await
}

// The lobby.

pub async fn lobby() -> Result<Lobby> {
    imp::get("/api/lobby", None).await
}

/// Follows the lobby's change feed; while it is open this account counts as connected.
pub async fn watch_lobby(on_change: impl FnMut(LobbyChange)) {
    follow("/api/lobby/events", on_change).await
}

pub async fn new_table(table: &NewTable) -> Result<TableInfo> {
    imp::post("/api/tables", None, table).await
}

pub async fn table(id: &str) -> Result<TableInfo> {
    imp::get(&format!("/api/tables/{}", encode(id)), None).await
}

pub async fn set_table_spec(id: &str, spec: &TableSpec) -> Result<TableInfo> {
    let url = format!("/api/tables/{}/spec", encode(id));
    imp::send("PUT", &url, None, Some(spec)).await
}

pub async fn set_table_seats(id: &str, seats: &[SeatEdit]) -> Result<TableInfo> {
    let url = format!("/api/tables/{}/seats", encode(id));
    imp::send("PUT", &url, None, Some(&seats)).await
}

/// Sets one seat: one of the server's agents in an open seat, or an agent seat open.
pub async fn set_table_seat(id: &str, seat: u8, edit: &SeatEdit) -> Result<TableInfo> {
    let url = format!("/api/tables/{}/seats/{seat}", encode(id));
    imp::send("PUT", &url, None, Some(edit)).await
}

/// Watches table `id`: from the lobby, or giving up your seat at it.
pub async fn spectate_table(id: &str) -> Result<TableInfo> {
    let url = format!("/api/tables/{}/spectate", encode(id));
    imp::send("POST", &url, None, None::<&()>).await
}

pub async fn join_table(id: &str, seat: Option<u8>) -> Result<TableInfo> {
    let url = format!("/api/tables/{}/join", encode(id));
    imp::post(&url, None, &JoinTable { seat }).await
}

pub async fn leave_table(id: &str) -> Result<()> {
    let url = format!("/api/tables/{}/leave", encode(id));
    imp::send_empty("POST", &url, None, None::<&()>).await
}

/// Says whether you are ready; the table's `game` is set once that has started.
pub async fn ready(id: &str, ready: bool) -> Result<TableInfo> {
    let url = format!("/api/tables/{}/ready", encode(id));
    imp::post(&url, None, &Ready { ready }).await
}

pub async fn search(request: &MatchRequest) -> Result<QueueStatus> {
    imp::post("/api/automatch", None, request).await
}

pub async fn cancel_search() -> Result<()> {
    imp::send_empty("DELETE", "/api/automatch", None, None::<&()>).await
}

/// A chat channel's messages numbered after `after`: `lobby`, `table-<id>` or
/// `game-<id>` (with `token`, as that seat; else as the signed-in account).
pub async fn chat(channel: &str, after: u64, token: Option<&str>) -> Result<ChatLog> {
    let url = format!("/api/chat/{}?after={after}", encode(channel));
    imp::get(&url, token).await
}

pub async fn say(channel: &str, text: &str, token: Option<&str>) -> Result<()> {
    let url = format!("/api/chat/{}", encode(channel));
    imp::send_empty("POST", &url, token, Some(&Say { text: text.into() })).await
}

pub async fn profile(name: &str) -> Result<Profile> {
    imp::get(&format!("/api/users/{}", encode(name)), None).await
}

pub async fn official_player(name: &str) -> Result<OfficialPlayer> {
    imp::get(&format!("/api/dominion.games/{}", encode(name)), None).await
}

/// The rated players in `pool`, best first: only those `only` names, ranked among themselves.
pub async fn leaderboard(
    pool: Pool,
    only: Option<Ranked>,
    include_hidden: bool,
    include_superseded: bool,
    offset: u32,
    limit: usize,
) -> Result<Leaderboard> {
    let only = match only {
        None => "",
        Some(Ranked::People) => "&only=people",
        Some(Ranked::Machines) => "&only=machines",
        Some(Ranked::Agents) => "&only=agents",
        Some(Ranked::Bots) => "&only=bots",
    };
    let url = format!(
        "/api/leaderboard?pool={pool}&includeHidden={include_hidden}&includeSuperseded={include_superseded}&offset={offset}\
         &limit={limit}{only}"
    );
    imp::get(&url, None).await
}

/// How much of each expansion the bots and agents on the leaderboard play.
pub async fn card_coverage() -> Result<CardCoverage> {
    imp::get("/api/leaderboard/coverage", None).await
}

pub async fn edit_pool(
    change: &dominion_protocol::lobby::PoolEdit,
) -> Result<dominion_protocol::lobby::PoolCatalog> {
    imp::send("PUT", "/api/leaderboard/pools", None, Some(change)).await
}

pub async fn set_leaderboard_visibility(change: &LeaderboardVisibility) -> Result<()> {
    imp::send_empty("PUT", "/api/leaderboard/visibility", None, Some(change)).await
}

/// Finished games, newest first, as `q` asks.
pub async fn history(q: &HistoryQuery) -> Result<History> {
    let mut url = format!("/api/history?limit={}", q.limit.unwrap_or(20));
    for (key, value) in [
        ("style", &q.style),
        ("model", &q.model),
        ("boards", &q.boards),
    ] {
        if let Some(value) = value {
            url.push_str(&format!("&{key}={}", encode(value)));
        }
    }
    if let Some(user) = &q.user {
        url.push_str(&format!("&user={}", encode(user)));
    }
    if let Some(before) = q.before {
        url.push_str(&format!("&before={before}"));
        if let Some(id) = &q.after_id {
            url.push_str(&format!("&afterId={}", encode(id)));
        }
    }
    match q.venue {
        Some(Venue::Arena) => url.push_str("&venue=arena"),
        Some(Venue::Official) => url.push_str("&venue=official"),
        None => {}
    }
    if q.rated {
        url.push_str("&rated=true");
    }
    if q.voided {
        url.push_str("&voided=true");
    }
    if let Some(text) = q.q.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        url.push_str(&format!("&q={}", encode(text)));
    }
    if let Some(vs) = &q.vs {
        url.push_str(&format!("&vs={}", encode(vs)));
    }
    if let Some(model) = &q.vs_model {
        url.push_str(&format!("&vsModel={}", encode(model)));
    }
    if let Some(player) = &q.player {
        url.push_str(&format!("&player={}", encode(player)));
    }
    imp::get(&url, None).await
}

/// Player `name`'s record against everyone they played, over the games `q` picks.
pub async fn head_to_head(name: &str, q: &HeadToHeadQuery) -> Result<HeadToHead> {
    let mut url = format!("/api/users/{}/opponents?", encode(name));
    match q.venue {
        Some(Venue::Arena) => url.push_str("venue=arena&"),
        Some(Venue::Official) => url.push_str("venue=official&"),
        None => {}
    }
    if q.rated {
        url.push_str("rated=true");
    }
    imp::get(url.trim_end_matches(['?', '&']), None).await
}

fn stats_query_string(q: &StatsQuery) -> String {
    let mut parts = vec![];
    match q.venue {
        Some(Venue::Arena) => parts.push("venue=arena".to_string()),
        Some(Venue::Official) => parts.push("venue=official".to_string()),
        None => {}
    }
    if q.rated {
        parts.push("rated=true".to_string());
    }
    if q.series {
        parts.push("series=true".to_string());
    }
    if let Some(p) = q.players {
        parts.push(format!("players={p}"));
    }
    if !q.tags.is_empty() {
        parts.push(format!("tags={}", encode(&terms::to_param(&q.tags))));
    }
    if !q.cards.is_empty() {
        parts.push(format!("cards={}", encode(&terms::to_param(&q.cards))));
    }
    if let Some(vs) = &q.vs {
        parts.push(format!("vs={}", encode(vs)));
    }
    if let Some(model) = &q.vs_model {
        parts.push(format!("vsModel={}", encode(model)));
    }
    parts.join("&")
}

/// Global advanced statistics and player/agent comparisons, without the card meta.
pub async fn stats_summary(q: &StatsQuery) -> Result<GlobalStats> {
    let url = format!("/api/stats/summary?{}", stats_query_string(q));
    imp::get(url.trim_end_matches('?'), None).await
}

/// The card meta that goes with [`stats_summary`].
pub async fn card_stats(q: &StatsQuery) -> Result<Vec<CardStat>> {
    let url = format!("/api/stats/cards?{}", stats_query_string(q));
    imp::get(url.trim_end_matches('?'), None).await
}

/// Advanced statistics for an Arena account.
pub async fn player_stats(name: &str, q: &StatsQuery) -> Result<PlayerStats> {
    let qs = stats_query_string(q);
    let base = format!("/api/users/{}/stats", encode(name));
    let url = if qs.is_empty() {
        base
    } else {
        format!("{base}?{qs}")
    };
    imp::get(&url, None).await
}

/// Advanced statistics for a dominion.games player.
pub async fn official_player_stats(name: &str, q: &StatsQuery) -> Result<PlayerStats> {
    let qs = stats_query_string(q);
    let base = format!("/api/dominion.games/{}/stats", encode(name));
    let url = if qs.is_empty() {
        base
    } else {
        format!("{base}?{qs}")
    };
    imp::get(&url, None).await
}

#[cfg_attr(not(all(feature = "web", target_arch = "wasm32")), allow(dead_code))]
fn error_message(status: u16, body: &str) -> ApiError {
    let message = serde_json::from_str::<dominion_protocol::api::ApiError>(body)
        .map(|e| e.error)
        .unwrap_or_else(|_| {
            if body.trim().is_empty() {
                format!("the server answered HTTP {status}")
            } else {
                body.trim().to_string()
            }
        });
    ApiError { status, message }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod imp {
    use super::{ApiError, Result, error_message};
    use futures_util::StreamExt;
    use gloo_net::eventsource::futures::EventSource;
    use gloo_net::http::{Request, RequestBuilder};
    use serde::Serialize;
    use serde::de::DeserializeOwned;

    fn unreachable(e: impl std::fmt::Display) -> ApiError {
        ApiError {
            status: 0,
            message: format!("could not reach the server: {e}"),
        }
    }

    fn auth(req: RequestBuilder, token: Option<&str>) -> RequestBuilder {
        match token {
            Some(t) => req.header("Authorization", &format!("Bearer {t}")),
            None => req,
        }
    }

    async fn perform(
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<&impl Serialize>,
    ) -> Result<String> {
        let req = match method {
            "POST" => Request::post(url),
            "PUT" => Request::put(url),
            "DELETE" => Request::delete(url),
            _ => Request::get(url),
        };
        let req = auth(req, token);
        let req = match body {
            Some(body) => req.json(body),
            None => req.build(),
        }
        .map_err(unreachable)?;
        let resp = req.send().await.map_err(unreachable)?;
        let status = resp.status();
        let text = resp.text().await.map_err(unreachable)?;
        if !resp.ok() {
            return Err(error_message(status, &text));
        }
        Ok(text)
    }

    /// A request, with or without a body, whose answer is JSON.
    pub async fn send<T: DeserializeOwned>(
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<&impl Serialize>,
    ) -> Result<T> {
        let text = perform(method, url, token, body).await?;
        serde_json::from_str(&text).map_err(|e| ApiError {
            status: 0,
            message: format!("unreadable response: {e}"),
        })
    }

    /// A request whose answer has no body.
    pub async fn send_empty(
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<&impl Serialize>,
    ) -> Result<()> {
        perform(method, url, token, body).await.map(|_| ())
    }

    pub async fn get<T: DeserializeOwned>(url: &str, token: Option<&str>) -> Result<T> {
        send("GET", url, token, None::<&()>).await
    }

    pub async fn post<T: DeserializeOwned>(
        url: &str,
        token: Option<&str>,
        body: &impl Serialize,
    ) -> Result<T> {
        send("POST", url, token, Some(body)).await
    }

    /// The side of the square a picture is made, in pixels.
    const AVATAR_SIDE: u32 = 256;

    /// `file`'s middle square at `AVATAR_SIDE`, as a JPEG.
    async fn shrink(file: &dioxus::html::FileData) -> std::result::Result<web_sys::Blob, String> {
        use wasm_bindgen::{JsCast, JsValue};
        use wasm_bindgen_futures::JsFuture;
        let unreadable = |_| "this browser can't read that file as a picture".to_string();
        let file =
            (file.inner().downcast_ref::<web_sys::File>().cloned()).ok_or("no file was picked")?;
        let window = web_sys::window().ok_or("no window")?;
        let decoding = window
            .create_image_bitmap_with_blob(&file)
            .map_err(unreadable)?;
        let bitmap: web_sys::ImageBitmap = JsFuture::from(decoding)
            .await
            .map_err(unreadable)?
            .unchecked_into();
        let (w, h) = (bitmap.width() as f64, bitmap.height() as f64);
        let crop = w.min(h);
        let canvas: web_sys::HtmlCanvasElement = (window.document())
            .and_then(|d| d.create_element("canvas").ok())
            .and_then(|e| e.dyn_into().ok())
            .ok_or("no canvas")?;
        canvas.set_width(AVATAR_SIDE);
        canvas.set_height(AVATAR_SIDE);
        let ctx: web_sys::CanvasRenderingContext2d = (canvas.get_context("2d").ok().flatten())
            .and_then(|c| c.dyn_into().ok())
            .ok_or("no canvas")?;
        let side = AVATAR_SIDE as f64;
        ctx.set_fill_style_str("#fff");
        ctx.fill_rect(0.0, 0.0, side, side);
        ctx.draw_image_with_image_bitmap_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(
            &bitmap,
            (w - crop) / 2.0,
            (h - crop) / 2.0,
            crop,
            crop,
            0.0,
            0.0,
            side,
            side,
        )
        .map_err(unreadable)?;
        bitmap.close();
        let encoding = js_sys::Promise::new(&mut |resolve, reject| {
            let quality = JsValue::from_f64(0.85);
            if canvas
                .to_blob_with_type_and_encoder_options(&resolve, "image/jpeg", &quality)
                .is_err()
            {
                let _ = reject.call0(&JsValue::NULL);
            }
        });
        let blob = JsFuture::from(encoding).await.map_err(unreadable)?;
        blob.dyn_into().map_err(unreadable)
    }

    pub async fn upload_avatar(
        file: &dioxus::html::FileData,
    ) -> Result<dominion_protocol::lobby::Me> {
        let picture = shrink(file)
            .await
            .map_err(|message| ApiError { status: 0, message })?;
        let req = Request::put("/api/me/avatar")
            .header("Content-Type", "image/jpeg")
            .body(picture)
            .map_err(unreachable)?;
        let resp = req.send().await.map_err(unreachable)?;
        let status = resp.status();
        let text = resp.text().await.map_err(unreachable)?;
        if !resp.ok() {
            return Err(error_message(status, &text));
        }
        serde_json::from_str(&text).map_err(|e| ApiError {
            status: 0,
            message: format!("unreadable response: {e}"),
        })
    }

    /// Reads one connection's events, giving each `change` event's data to `on_change`;
    /// returns when it drops, or once `on_change` says to stop.
    pub async fn follow(
        url: &str,
        on_change: &mut dyn FnMut(&str) -> bool,
    ) -> std::result::Result<(), ()> {
        let mut source = EventSource::new(url).map_err(|_| ())?;
        let mut changes = source.subscribe("change").map_err(|_| ())?;
        while let Some(Ok((_, event))) = changes.next().await {
            if let Some(data) = event.data().as_string()
                && !on_change(&data)
            {
                break;
            }
        }
        source.close();
        Err(())
    }
}

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
mod imp {
    use super::{ApiError, Result};
    use serde::Serialize;
    use serde::de::DeserializeOwned;

    fn unavailable<T>() -> Result<T> {
        Err(ApiError {
            status: 0,
            message: "the API client only runs in a browser".into(),
        })
    }

    pub async fn send<T: DeserializeOwned>(
        _method: &str,
        _url: &str,
        _token: Option<&str>,
        _body: Option<&impl Serialize>,
    ) -> Result<T> {
        unavailable()
    }

    pub async fn send_empty(
        _method: &str,
        _url: &str,
        _token: Option<&str>,
        _body: Option<&impl Serialize>,
    ) -> Result<()> {
        unavailable()
    }

    pub async fn get<T: DeserializeOwned>(_url: &str, _token: Option<&str>) -> Result<T> {
        unavailable()
    }

    pub async fn post<T: DeserializeOwned>(
        _url: &str,
        _token: Option<&str>,
        _body: &impl Serialize,
    ) -> Result<T> {
        unavailable()
    }

    pub async fn upload_avatar(
        _file: &dioxus::html::FileData,
    ) -> Result<dominion_protocol::lobby::Me> {
        unavailable()
    }

    pub async fn follow(
        _url: &str,
        _on_change: &mut dyn FnMut(&str) -> bool,
    ) -> std::result::Result<(), ()> {
        std::future::pending().await
    }
}

// Table matches.

/// The server's clock differs from this browser's: times to come are read by this one.
fn here(mut m: MatchSummary) -> MatchSummary {
    let now = crate::lobby::now_ms();
    m.next_at = m.next_at.map(|at| now + at.saturating_sub(m.now));
    m.now = now;
    m
}

/// `table` with its match's next game timed by this browser's clock.
pub fn timed_here(table: &mut TableInfo) {
    table.match_played = table.match_played.take().map(here);
}

pub async fn matches(ask: &MatchQuery) -> Result<MatchList> {
    let mut parts = vec![];
    for (key, value) in [("user", &ask.user), ("vs", &ask.vs)] {
        if let Some(value) = value {
            parts.push(format!("{key}={}", encode(value)));
        }
    }
    if ask.running {
        parts.push("running=true".into());
    }
    imp::get(&format!("/api/matches?{}", parts.join("&")), None).await
}

pub async fn match_view(id: &str) -> Result<MatchView> {
    let view: MatchView = imp::get(&format!("/api/matches/{}", encode(id)), None).await?;
    Ok(MatchView {
        summary: here(view.summary),
        ..view
    })
}

/// Does `what` to match `id`: `pause`, `concede` or `cancel`.
pub async fn change_match(id: &str, what: &str) -> Result<MatchView> {
    let url = format!("/api/matches/{}/{what}", encode(id));
    imp::send("POST", &url, None, None::<&()>).await
}

// Coached series.

pub async fn round_robins() -> Result<RoundRobinList> {
    imp::get("/api/round-robins", None).await
}

pub async fn round_robin(id: &str) -> Result<RoundRobinView> {
    imp::get(&format!("/api/round-robins/{}", encode(id)), None).await
}

pub async fn new_round_robin(new: &NewRoundRobin) -> Result<RoundRobinView> {
    imp::post("/api/round-robins", None, new).await
}

pub async fn cancel_round_robin(id: &str) -> Result<RoundRobinView> {
    let url = format!("/api/round-robins/{}/cancel", encode(id));
    imp::send("POST", &url, None, None::<&()>).await
}

pub async fn standalone_series() -> Result<SeriesList> {
    imp::get("/api/series?standalone=true", None).await
}

pub async fn series(id: &str) -> Result<SeriesView> {
    imp::get(&format!("/api/series/{}", encode(id)), None).await
}

pub async fn series_leaderboard() -> Result<SeriesLeaderboard> {
    imp::get("/api/series/leaderboard", None).await
}

pub async fn new_series(new: &NewSeries) -> Result<SeriesView> {
    imp::post("/api/series", None, new).await
}

/// Cancels a `running` series, or takes a finished one off the ratings.
pub async fn end_series(id: &str, running: bool) -> Result<SeriesView> {
    let how = if running { "cancel" } else { "void" };
    let url = format!("/api/series/{}/{how}", encode(id));
    imp::send("POST", &url, None, None::<&()>).await
}

/// Follows the changes of every series.
pub async fn watch_series(on_change: impl FnMut(Change)) {
    follow("/api/series/events", on_change).await
}

/// A game's transcript, or with a series' `COACHES_PREFIX` its coaches'.
pub async fn transcript(
    game: &str,
    token: Option<&str>,
    after: u64,
) -> Result<dominion_protocol::transcript::TranscriptPage> {
    if let Some(series) = game.strip_prefix(COACHES_PREFIX) {
        let id = encode(series);
        let url = format!("/api/series/{id}/transcript?after={after}&usage=true");
        return imp::get(&url, None).await;
    }
    imp::get(
        &format!(
            "/api/games/{}/transcript?after={after}&usage=true",
            encode(game)
        ),
        token,
    )
    .await
}

/// A page of what a game's notes are worked out from (`notes::Notes`).
pub async fn transcript_notes(
    game: &str,
    token: Option<&str>,
    after: u64,
) -> Result<dominion_protocol::transcript::TranscriptPage> {
    imp::get(
        &format!(
            "/api/games/{}/transcript?after={after}&notes=true",
            encode(game)
        ),
        token,
    )
    .await
}

pub async fn watch_transcript(game: &str, token: Option<&str>, on_change: impl FnMut(Change)) {
    if game.starts_with(COACHES_PREFIX) {
        return watch_series(on_change).await;
    }
    let mut url = format!("/api/games/{}/transcript/events", encode(game));
    if let Some(token) = token {
        url.push_str(&format!("?token={}", encode(token)));
    }
    follow(&url, on_change).await
}

pub(crate) async fn model_seats(url: &str) -> Result<Vec<dominion_protocol::api::ModelSeat>> {
    imp::get(url, None).await
}

pub(crate) async fn model_action(
    url: &str,
    req: &dominion_protocol::api::ModelRequest,
) -> Result<Vec<dominion_protocol::api::ModelSeat>> {
    imp::post(url, None, req).await
}

/// An official account's API path: the primary one's unprefixed when `account` is none.
pub(crate) fn online_path(account: Option<&str>, rest: &str) -> String {
    match account {
        Some(id) => format!("/api/online/{}/{rest}", encode(id)),
        None => format!("/api/online/{rest}"),
    }
}
pub async fn online_accounts() -> Result<Vec<dominion_protocol::api::OnlineAccountInfo>> {
    imp::get("/api/online/accounts", None).await
}
pub async fn online_view(
    account: Option<&str>,
) -> Result<dominion_protocol::api::OnlineObservation> {
    imp::get(&online_path(account, "view"), None).await
}
/// Follows an official account's game over one connection, until it drops or
/// `on_change` can't go on from what it holds (false). After the first, each change gives
/// the log only where it has changed (`OnlineObservation::log_tail`).
pub async fn follow_online(
    account: Option<&str>,
    on_change: &mut dyn FnMut(dominion_protocol::api::OnlineObservation) -> bool,
) {
    let url = format!("{}?log=tail", online_path(account, "events"));
    let _ = imp::follow(&url, &mut |data| {
        serde_json::from_str(data).is_ok_and(&mut *on_change)
    })
    .await;
}

pub async fn online_rating(
    account: Option<&str>,
    kind: dominion_protocol::api::OnlineRatingType,
) -> Result<dominion_protocol::api::OnlineRating> {
    let kind = serde_json::to_value(kind).ok();
    let kind = kind.as_ref().and_then(|v| v.as_str()).unwrap_or("2p");
    imp::get(&online_path(account, &format!("rating?type={kind}")), None).await
}
/// dominion.games' leaderboard of one rating type.
pub async fn online_leaderboard(
    kind: dominion_protocol::api::OnlineRatingType,
) -> Result<dominion_protocol::api::OnlineLeaderboard> {
    let kind = serde_json::to_value(kind).ok();
    let kind = kind.as_ref().and_then(|v| v.as_str()).unwrap_or("2p");
    imp::get(&format!("/api/online/leaderboard?type={kind}"), None).await
}
pub async fn online_management(
    account: Option<&str>,
) -> Result<dominion_protocol::api::OnlineManagement> {
    imp::get(&online_path(account, "manage"), None).await
}
pub async fn online_start(
    account: Option<&str>,
    request: &dominion_protocol::api::OnlineStart,
) -> Result<dominion_protocol::api::OnlineManagement> {
    imp::post(&online_path(account, "start"), None, request).await
}
pub async fn online_attach(
    account: Option<&str>,
    agent: String,
    options: Option<dominion_protocol::lobby::LaunchOptions>,
) -> Result<dominion_protocol::api::OnlineManagement> {
    imp::post(
        &online_path(account, "agent"),
        None,
        &dominion_protocol::api::OnlineAttach {
            agent,
            strategy: options.map(|o| o.strategy),
            speed: options.and_then(|o| o.speed),
        },
    )
    .await
}
/// Says `text` at official account `account`'s table on dominion.games, as the account.
pub async fn online_say(account: Option<&str>, text: &str) -> Result<()> {
    let say = Say { text: text.into() };
    imp::send_empty("POST", &online_path(account, "chat"), None, Some(&say)).await
}
/// Resigns official account `account`'s running game `game`, saying why.
pub async fn online_resign(
    account: Option<&str>,
    game: String,
    reason: &str,
) -> Result<dominion_protocol::api::OnlineManagement> {
    let resign = dominion_protocol::api::OnlineResign {
        game,
        reason: reason.into(),
    };
    imp::post(&online_path(account, "resign"), None, &resign).await
}
/// Asks dominion.games to take back the last answer of the account's seat, held here.
pub async fn online_undo(account: Option<&str>) -> Result<()> {
    imp::send_empty("POST", &online_path(account, "undo"), None, None::<&()>).await
}
/// Withdraws the undo request of the account's seat.
pub async fn online_cancel_undo(account: Option<&str>) -> Result<()> {
    imp::send_empty("DELETE", &online_path(account, "undo"), None, None::<&()>).await
}
/// Allows or refuses an opponent's undo request on dominion.games for the held seat.
pub async fn online_answer_undo(account: Option<&str>, allow: bool) -> Result<()> {
    let path = if allow { "undo/allow" } else { "undo/refuse" };
    imp::send_empty("POST", &online_path(account, path), None, None::<&()>).await
}
pub async fn online_manage_action(
    account: Option<&str>,
    action: &str,
) -> Result<dominion_protocol::api::OnlineManagement> {
    let path = |rest| online_path(account, rest);
    match action {
        "cancel" => imp::send("DELETE", &path("matchmaking"), None, None::<&()>).await,
        "pause" => imp::send("DELETE", &path("agent"), None, None::<&()>).await,
        "reconnect" => imp::post(&path("reconnect"), None, &()).await,
        _ => Err(ApiError {
            status: 400,
            message: "unknown official game action".into(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_keep_the_server_message() {
        let e = error_message(
            409,
            r#"{"error":"decision d3 is not open; the open decision is d4"}"#,
        );
        assert_eq!(e.status, 409);
        assert!(e.is_stale());
        assert_eq!(
            e.message,
            "decision d3 is not open; the open decision is d4"
        );
        assert_eq!(error_message(502, "Bad Gateway").message, "Bad Gateway");
    }
}
