mod feed;
mod model;
mod program;
use super::recordings::{Refused, Replays};
use super::{
    Client, mcp,
    runtime::{Leaderboards, Update},
};
use crate::{arena::Arena, config::Config};
use axum::{
    Router,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use dominion_online::{
    catalog::Catalog,
    transport::ancillary::{PlayerProfile, ProfileResult},
};
use dominion_protocol::api::{
    OnlineAccountInfo, OnlineAttach, OnlineLeader, OnlineLeaderboard, OnlineManagement,
    OnlineMatching, OnlineMode, OnlineObservation, OnlineOpponent, OnlineOutcome, OnlineRating,
    OnlineRatingPeriod, OnlineRatingPoint, OnlineRatingType, OnlineResign, OnlineResult,
    OnlineResultOpponent, OnlineStart, SeatView, UndoRequest, UndoState,
};
use dominion_protocol::lobby::{GameMeta, OfficialAccount, OfficialGame, SeatLevel, UserKind};
pub(crate) use model::Shared;
use model::{OfficialModel, allow_undo, cancel_undo, model_action, model_seats, refuse_undo, undo};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use std::{collections::HashMap, convert::Infallible, path::PathBuf, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

/// How long a rating read from dominion.games is served before it is asked again.
const RATING_FRESH_MS: u64 = 60_000;
/// How long after a game finishes dominion.games may still be counting it: a rating read
/// before then is served for `RATING_RECHECK_MS` only.
const RATING_SETTLE_MS: u64 = 20_000;
const RATING_RECHECK_MS: u64 = 5_000;

/// One official account kept connected by `dominion serve`.
#[derive(Clone)]
pub struct Hosted {
    pub client: Client,
    /// The account's id in routes ([`super::Account::id`]).
    pub id: String,
    /// Its official-server name, as configured.
    pub account: String,
    /// The registered Arena account that controls it.
    pub owner: String,
    pub(super) control: Arc<tokio::sync::Mutex<()>>,
    model: Arc<std::sync::Mutex<OfficialModel>>,
    closing_transcripts: Arc<std::sync::Mutex<Vec<ClosingTranscript>>>,
    ratings: Arc<std::sync::Mutex<HashMap<OnlineRatingType, OnlineRating>>>,
    levels: Arc<tokio::sync::watch::Sender<Levels>>,
    /// Where its games are recorded.
    recordings: Option<PathBuf>,
    /// Where official clients' code is cached (`online_cache_dir`).
    cache: Option<PathBuf>,
    /// The lowest dominion.games level its public searches match.
    min_opponent_level: Option<f64>,
    /// Where the job of the game it plays is kept, so the same seat resumes it after a
    /// restart.
    job_file: Option<PathBuf>,
    /// Where its seat's control is kept: who holds it, and what its model wrote.
    model_file: Option<PathBuf>,
}

/// A finished seat may still be uploading the tail of its own transcript or reading its
/// final game-over view.
struct ClosingTranscript {
    job: crate::house::Job,
    log_end: Option<usize>,
    final_view: Option<SeatView>,
    expires: std::time::Instant,
}

/// The dominion.games levels of a game's players by seat, asked of the official server as
/// the game began.
#[derive(Clone, Debug, Default, PartialEq)]
struct Levels {
    game: Option<i64>,
    by_seat: Vec<Option<SeatLevel>>,
}

impl Levels {
    /// Game `game`'s levels, as far as they are known.
    fn of(&self, game: Option<i64>) -> Vec<Option<SeatLevel>> {
        if game.is_some() && self.game == game {
            self.by_seat.clone()
        } else {
            vec![]
        }
    }
}

/// The routes of every hosted account. Each has `/api/online/<id>/...` and
/// `/mcp/online/<id>`; the `online_*` account (else the first) also has the unprefixed
/// `/api/online/...` and `/mcp/online`. `GET /api/online/accounts` lists them.
pub fn router(
    hosted: &[Hosted],
    recordings: &[PathBuf],
    arena: Arc<Arena>,
    hosts: Vec<String>,
    idle: Option<Duration>,
    stop: CancellationToken,
) -> Router {
    let primary = hosted
        .iter()
        .position(|h| h.id == super::LEGACY_ID)
        .unwrap_or(0);
    let list: Vec<Hosted> = hosted.to_vec();
    let board = Board::new(hosted, primary);
    arena.set_official_ratings(Ratings {
        board: board.clone(),
    });
    let peers: Arc<[Hosted]> = hosted.into();
    let mut dirs: Vec<PathBuf> = hosted.iter().filter_map(|h| h.recordings.clone()).collect();
    for dir in recordings {
        if !dirs.contains(dir) {
            dirs.push(dir.clone());
        }
    }
    let replays = match hosted.first() {
        Some(first) if !dirs.is_empty() => {
            let catalog = first.client.current().reducer.catalog.clone();
            let replays = Arc::new(Replays::new(dirs, first.cache.clone(), catalog));
            let has = replays.clone();
            arena.set_official_replays(Arc::new(move |id| has.has(id)));
            let (read, records) = (replays.clone(), arena.clone());
            std::thread::spawn(move || {
                let ending = |id: &str| match read.ending(id) {
                    Ok((Some(reason), emptied)) => Some((reason, emptied)),
                    _ => None,
                };
                match records.explain_official_endings(ending) {
                    Ok(0) => {}
                    Ok(n) => {
                        eprintln!("dominion: read how {n} recorded dominion.games games ended")
                    }
                    Err(e) => eprintln!("dominion: reading how dominion.games games ended: {e}"),
                }
            });
            Router::new()
                .route("/api/online/replays/{id}", get(replay))
                .with_state(replays)
        }
        _ => Router::new(),
    };
    let mut router = replays
        .route(
            "/api/online/accounts",
            get(move || {
                let list = list.clone();
                async move {
                    axum::Json(
                        list.iter()
                            .enumerate()
                            .map(|(i, h)| h.info(i == primary))
                            .collect::<Vec<_>>(),
                    )
                }
            }),
        )
        .route(
            "/api/online/leaderboard",
            get(leaderboard).with_state(board),
        )
        .layer(middleware::from_fn(no_cache))
        .layer(middleware::from_fn_with_state(
            Arc::new(hosts.clone()),
            crate::http::check_host,
        ));
    for (i, h) in hosted.iter().enumerate() {
        router = router.merge(h.router(
            arena.clone(),
            peers.clone(),
            hosts.clone(),
            idle,
            stop.clone(),
            i == primary,
        ));
    }
    router
}

impl Hosted {
    pub(crate) fn new(client: Client, id: String, account: String, owner: String) -> Self {
        Self {
            client,
            id,
            account,
            owner,
            control: Arc::new(tokio::sync::Mutex::new(())),
            closing_transcripts: Default::default(),
            model: Arc::default(),
            ratings: Arc::default(),
            levels: Arc::new(tokio::sync::watch::Sender::new(Levels::default())),
            recordings: None,
            cache: None,
            min_opponent_level: None,
            job_file: None,
            model_file: None,
        }
    }

    /// The account keeps its game's job in `file` and its seat's control beside it, to
    /// resume both after a restart.
    pub(crate) fn keep_job(mut self, file: PathBuf) -> Self {
        self.model_file = Some(file.with_file_name("shared-seat.json"));
        self.job_file = Some(file);
        self.load_model();
        self
    }

    /// The job kept for a game in progress when the server last stopped.
    fn kept_job(&self) -> Option<crate::house::Job> {
        let text = std::fs::read(self.job_file.as_ref()?).ok()?;
        serde_json::from_slice(&text)
            .inspect_err(|e| eprintln!("dominion: official account {}: kept job: {e}", self.id))
            .ok()
    }

    fn save_job(&self, job: Option<&crate::house::Job>) {
        let Some(file) = &self.job_file else { return };
        let saved = match job.filter(|j| !j.game_id.is_empty()) {
            Some(job) => {
                crate::harness::write_private(file, &serde_json::to_vec(job).expect("serializable"))
            }
            None => match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(format!("{}: {e}", file.display()))
                }
                _ => Ok(()),
            },
        };
        if let Err(e) = saved {
            eprintln!(
                "dominion: official account {}: keeping its job: {e}",
                self.id
            );
        }
    }

    /// The account records its games in `recordings`; official clients' code is cached
    /// in `cache`.
    pub(crate) fn recording(mut self, recordings: PathBuf, cache: Option<PathBuf>) -> Self {
        self.recordings = Some(recordings);
        self.cache = cache;
        self
    }

    pub(crate) fn min_opponent_level(mut self, level: Option<f64>) -> Self {
        self.min_opponent_level = level;
        self
    }

    /// The levels of `update`'s game's players.
    fn levels(&self, update: &Update) -> Vec<Option<SeatLevel>> {
        self.levels.borrow().of(update.reducer.game_id)
    }

    /// The account's rating and recent results on dominion.games. They are asked of the
    /// official server at most once a minute per rating type, and again soon after a game
    /// of the account's finishes.
    pub async fn rating(&self, kind: OnlineRatingType) -> Result<OnlineRating, String> {
        let finished = self.client.updates.borrow().finished_at;
        let cached = crate::hub::lock(&self.ratings).get(&kind).cloned();
        if let Some(rating) = cached.filter(|r| fresh(r.fetched, finished, crate::hub::now_ms())) {
            return Ok(rating);
        }
        let (profile, results) = tokio::join!(
            self.client.profile(kind.ordinal()),
            self.client.results(kind.ordinal())
        );
        let catalog = self.client.updates.borrow().reducer.catalog.clone();
        let rating = rating_of(&profile?, &results?, &catalog, kind, crate::hub::now_ms());
        crate::hub::lock(&self.ratings).insert(kind, rating.clone());
        Ok(rating)
    }

    /// Logs in every account `dominion serve` keeps. An account that fails to log in is
    /// reported and left out, even if none succeeds: dominion.games refusing this client
    /// must not take Arena down. A settings error stops them all.
    pub async fn start_all(config: &Config) -> Result<Vec<Self>, String> {
        let accounts: Vec<_> = config
            .online_accounts()?
            .into_iter()
            .filter(|a| a.serve)
            .collect();
        let mut owners = Vec::new();
        for account in &accounts {
            let owner = account
                .owner
                .clone()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    format!(
                        "official account {} needs its owner (a registered Arena account name: online_owner, or owner in online_accounts)",
                        account.id
                    )
                })?;
            if !account.exclusive {
                return Err(format!(
                    "REFUSED: official account {}: set exclusive only while the account is idle and exclusive to this client",
                    account.id
                ));
            }
            owners.push(owner);
        }
        let mut hosted = Vec::new();
        for (account, owner) in accounts.into_iter().zip(owners) {
            match super::start(config, &account).await {
                Ok(client) => hosted.push(
                    Self::new(client, account.id, account.account, owner)
                        .recording(
                            super::recordings::dir(&account.state_dir),
                            config.online_cache_dir(),
                        )
                        .min_opponent_level(account.min_opponent_level)
                        .keep_job(account.state_dir.join("agent-job.json")),
                ),
                Err(e) => eprintln!("dominion: official account {}: not served: {e}", account.id),
            }
        }
        Ok(hosted)
    }

    fn info(&self, primary: bool) -> OnlineAccountInfo {
        let update = self.client.current();
        OnlineAccountInfo {
            id: self.id.clone(),
            account: self.account.clone(),
            primary,
            connected: update.connected,
            running: update.reducer.running,
        }
    }

    fn router(
        &self,
        arena: Arc<Arena>,
        peers: Arc<[Hosted]>,
        hosts: Vec<String>,
        idle: Option<Duration>,
        stop: CancellationToken,
        primary: bool,
    ) -> Router {
        let hosted = self.clone();
        let mut sessions = LocalSessionManager::default();
        sessions.session_config.keep_alive = idle;
        let service = StreamableHttpService::new(
            move || Ok(mcp::Session::managed(hosted.clone())),
            Arc::new(sessions),
            StreamableHttpServerConfig::default()
                .with_allowed_hosts(hosts.clone())
                .with_cancellation_token(stop.child_token()),
        );
        let auth = Access {
            arena,
            owner: self.owner.clone(),
            id: self.id.clone(),
        };
        let lifecycle_web = Web {
            hosted: self.clone(),
            access: auth.clone(),
            peers: peers.clone(),
            stop: stop.clone(),
        };
        let mut updates = self.client.updates.clone();
        let lifecycle_stop = stop.clone();
        tokio::spawn(async move {
            let web = lifecycle_web;
            let update = updates.borrow_and_update().clone();
            web.ask_levels(&update);
            web.publish(&update);
            // The seat that played the game in progress when the server stopped.
            let mut resume = web.hosted.kept_job();
            loop {
                let grant_undo = {
                    let _guard = web.hosted.control.lock().await;
                    let update = updates.borrow_and_update().clone();
                    web.ask_levels(&update);
                    web.publish(&update);
                    follow(&web, &update, &mut resume);
                    should_auto_grant_undo(&web, &update)
                };
                if grant_undo && let Err(e) = web.hosted.client.answer_undo(true).await {
                    eprintln!(
                        "dominion: official account {}: allowing opponent undo: {e}",
                        web.hosted.id
                    );
                }
                tokio::select! {_=lifecycle_stop.cancelled()=>break,changed=updates.changed()=>if changed.is_err(){break;}}
            }
            // A game still running keeps its job on disk for the next start.
            web.access.arena.set_official_job(&web.hosted.id, None);
        });
        let program = program::routes(Web {
            hosted: self.clone(),
            access: auth.clone(),
            peers: peers.clone(),
            stop: stop.clone(),
        });
        let api = Router::new()
            .route("/view", get(snapshot))
            .route("/events", get(events))
            .route("/manage", get(manage))
            .route("/rating", get(rating))
            .route("/start", post(start_game))
            .route("/model", get(model_seats).post(model_action))
            .route("/agent", post(attach_agent).delete(pause_agent))
            .route("/matchmaking", axum::routing::delete(cancel_matchmaking))
            .route("/reconnect", post(reconnect))
            .route("/resign", post(resign))
            .route("/undo", post(undo).delete(cancel_undo))
            .route("/undo/allow", post(allow_undo))
            .route("/undo/refuse", post(refuse_undo))
            .route("/chat", post(say))
            .route("/transcript", post(publish_transcript))
            .with_state(Web {
                hosted: self.clone(),
                access: auth.clone(),
                peers,
                stop,
            });
        let mut router = Router::new()
            .nest(&format!("/online/{}", self.id), program)
            .nest(&format!("/api/online/{}", self.id), api.clone())
            .route_service(&format!("/mcp/online/{}", self.id), service.clone());
        if primary {
            router = router
                .nest("/api/online", api)
                .route_service("/mcp/online", service);
        }
        router
            .layer(middleware::from_fn_with_state(auth, authorize))
            .layer(middleware::from_fn(no_cache))
            .layer(middleware::from_fn_with_state(
                Arc::new(hosts),
                crate::http::check_host,
            ))
    }
}
#[derive(Clone)]
struct Access {
    arena: Arc<Arena>,
    owner: String,
    /// The official account these routes serve.
    id: String,
}
impl Access {
    fn allowed(&self, headers: &HeaderMap) -> Result<(), StatusCode> {
        self.caller(headers).map(drop)
    }

    /// Who is managing the account: its owner, or one of the owner's bots.
    fn caller(&self, headers: &HeaderMap) -> Result<dominion_protocol::lobby::UserRef, StatusCode> {
        let token = crate::http::bearer(headers)
            .or_else(|| crate::http::cookie(headers))
            .ok_or(StatusCode::UNAUTHORIZED)?;
        let ident = self.arena.identify(token).ok_or(StatusCode::UNAUTHORIZED)?;
        let me = self
            .arena
            .me(&ident)
            .map_err(|_| StatusCode::UNAUTHORIZED)?;
        if (me.user.kind == UserKind::Registered && me.user.name == self.owner)
            || (me.user.kind == UserKind::Bot && me.user.owner.as_deref() == Some(&self.owner))
        {
            Ok(me.user)
        } else {
            Err(StatusCode::FORBIDDEN)
        }
    }
}
async fn authorize(State(access): State<Access>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let watching = request.method() == axum::http::Method::GET
        && path.starts_with("/api/online/")
        && (path.ends_with("/view") || path.ends_with("/events") || path.ends_with("/rating"));
    // Transcript uploads authenticate at the handler, including a finished seat’s final flush.
    let transcript = request.method() == axum::http::Method::POST
        && path.starts_with("/api/online/")
        && path.ends_with("/transcript");
    let runner = path.starts_with("/mcp/online")
        && crate::http::bearer(request.headers()).is_some_and(|token| {
            access
                .arena
                .official_job(&access.id)
                .is_some_and(|job| !job.token.is_empty() && job.token == token)
        });
    let model = path.starts_with("/api/online/")
        && (path.ends_with("/model")
            || path.ends_with("/undo")
            || path.ends_with("/undo/allow")
            || path.ends_with("/undo/refuse"));
    let program = program::is_program_path(path, &access.id);
    if !model
        && !program
        && !transcript
        && !watching
        && !runner
        && let Err(status) = access.allowed(request.headers())
    {
        return (
            status,
            axum::Json(dominion_protocol::api::ApiError {
                error: "sign in as the configured official-game owner".into(),
            }),
        )
            .into_response();
    }
    if request.uri().path().starts_with("/api/online/")
        && request.method() != axum::http::Method::GET
        && let Some(origin) = request
            .headers()
            .get(header::ORIGIN)
            .and_then(|h| h.to_str().ok())
    {
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let origin_host = origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://"))
            .unwrap_or("")
            .trim_end_matches('/');
        if origin_host != host {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    next.run(request).await
}
#[derive(serde::Deserialize)]
struct ReplayQuery {
    step: usize,
}

/// A recorded game at a step, as its account saw it.
async fn replay(
    State(replays): State<Arc<Replays>>,
    Path(id): Path<String>,
    Query(q): Query<ReplayQuery>,
) -> Response {
    let shown = tokio::task::spawn_blocking(move || replays.view(&id, q.step)).await;
    let (status, error) = match shown {
        Ok(Ok(view)) => return axum::Json(view).into_response(),
        Ok(Err(Refused::Missing(e))) => (StatusCode::NOT_FOUND, e),
        Ok(Err(Refused::BadRequest(e))) => (StatusCode::BAD_REQUEST, e),
        Ok(Err(Refused::Failed(e))) => (StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    (
        status,
        axum::Json(dominion_protocol::api::ApiError { error }),
    )
        .into_response()
}
async fn no_cache(request: Request, next: Next) -> Response {
    let mut r = next.run(request).await;
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    r
}
/// Maps an official `Metagame.player` value to a 0-based seat index.
fn incoming_seat(reducer: &dominion_online::reducer::Reducer, player: i32) -> u8 {
    if let Ok(state) = reducer.state() {
        if let Ok(index) = usize::try_from(player)
            && index < state.players.len()
        {
            return index as u8;
        }
        if let Some(index) = state.players.iter().position(|p| p.player_id == player) {
            return index as u8;
        }
    }
    u8::try_from(player).unwrap_or(0)
}

/// The table's undo setting, any request waiting (an opponent's or the account's own)
/// and whether the account's last was refused, for `view`.
fn undo_state(update: &Update, view: &dominion_protocol::AgentView) -> UndoState {
    use dominion_protocol::lobby::UndoRule;
    let rule = match update.undo.setting {
        Some(0) => UndoRule::Off,
        Some(1) => UndoRule::Ask,
        _ => UndoRule::Free,
    };
    let others = || view.opponents.iter().map(|p| p.index).collect::<Vec<_>>();
    let request = if let Some(inc) = update.undo.incoming {
        Some(UndoRequest {
            by: incoming_seat(&update.reducer, inc.player),
            answers: update.reducer.decisions_from(inc.decision).max(1),
            waiting: view.seat.into_iter().collect(),
        })
    } else {
        (update.undo.asked)
            .filter(|_| rule == UndoRule::Ask)
            .zip(view.seat)
            .map(|(decision, by)| UndoRequest {
                by,
                answers: update.reducer.decisions_from(decision),
                waiting: others(),
            })
    };
    // dominion.games doesn't say who refused: in a game of two, the other player.
    let refused_by = match others().as_slice() {
        [other] if update.undo.refused => Some(*other),
        _ => None,
    };
    UndoState {
        rule,
        request,
        refused_by,
    }
}

/// Whether an incoming opponent undo request should be allowed automatically: an agent
/// holds the account's seat (no person has taken it over), matching Arena's server agents.
fn should_auto_grant_undo(web: &Web, update: &Update) -> bool {
    if update.undo.incoming.is_none() || !update.reducer.running {
        return false;
    }
    let Some(game) = update.view().ok().flatten().and_then(|v| v.game.id) else {
        return false;
    };
    let agent_present = web.job().is_some_and(|j| j.game_id == game);
    agent_present && !web.hosted.held_by_person(&game)
}
/// What anyone may watch: the account's view without its decision.
fn observation(update: Update, ratings: Vec<Option<SeatLevel>>) -> OnlineObservation {
    let game = seat_view(&update, ratings).map(|mut seat| {
        seat.view.decision = None;
        seat.view.spectating = true;
        seat
    });
    OnlineObservation {
        connected: update.connected,
        error: update.error,
        game,
        chat: update.chat.lines,
        log_tail: None,
    }
}
/// The account's game as its seat sees it, its decision included.
fn seat_view(update: &Update, ratings: Vec<Option<SeatLevel>>) -> Option<SeatView> {
    let now = crate::hub::now_ms();
    let (clock, _) = update.clock_observation_at(now, Some(std::time::Instant::now()));
    update.reducer.view().ok().map(|view| {
        let deciding = view.decision.as_ref().and(view.seat);
        let undo = undo_state(update, &view);
        SeatView {
            view,
            version: update.reducer.revision,
            deciding,
            table: update.reducer.table().unwrap_or_default(),
            undos: update.reducer.epoch,
            can_undo: update.undo_target().is_some(),
            undo,
            meta: GameMeta {
                rated: update.mode == OnlineMode::Rated,
                watchable: true,
                timed: clock.is_some(),
                clock,
                now,
                levels: ratings.iter().map(|r| r.map(|r| r.level)).collect(),
                online_ratings: ratings,
                ..Default::default()
            },
            replay: None,
        }
    })
}
#[derive(Clone)]
struct Web {
    hosted: Hosted,
    access: Access,
    /// Every account this server hosts, this one included.
    peers: Arc<[Hosted]>,
    stop: CancellationToken,
}
async fn snapshot(State(web): State<Web>) -> axum::Json<OnlineObservation> {
    let update = web.hosted.client.current();
    let levels = web.hosted.levels(&update);
    axum::Json(observation(update, levels))
}
#[derive(serde::Deserialize)]
struct FeedQuery {
    /// `tail`: after the first change, each gives the log only where it has changed.
    log: Option<String>,
}
async fn events(
    State(web): State<Web>,
    Query(q): Query<FeedQuery>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let updates = web.hosted.client.updates.clone();
    let levels = web.hosted.levels.subscribe();
    let sent = (q.log.as_deref() == Some("tail")).then(feed::Sent::default);
    let stream = futures_util::stream::unfold(
        (updates, levels, true, web, sent),
        |(mut updates, mut levels, first, web, mut sent)| async move {
            if web.stop.is_cancelled() {
                return None;
            }
            if !first {
                tokio::select! {
                    _=web.stop.cancelled()=>return None,
                    changed=updates.changed()=>if changed.is_err(){return None;},
                    changed=levels.changed()=>if changed.is_err(){return None;},
                }
            }
            let update = updates.borrow_and_update().clone();
            let shown = levels.borrow_and_update().of(update.reducer.game_id);
            let mut change = observation(update, shown);
            if let Some(sent) = &mut sent {
                sent.cut(&mut change);
            }
            let event = Event::default()
                .event("change")
                .json_data(change)
                .expect("serializable observation");
            Some((Ok(event), (updates, levels, false, web, sent)))
        },
    );
    Sse::new(stream).keep_alive(KeepAlive::new())
}
impl Web {
    /// Asks the official server once for the levels of the players of `update`'s game, if
    /// it is running, and publishes them when they come.
    fn ask_levels(&self, update: &Update) {
        let Some(game) = update.reducer.game_id.filter(|_| update.reducer.running) else {
            return;
        };
        let Ok(state) = update.reducer.state() else {
            return;
        };
        let players: Vec<i32> = state.players.iter().map(|p| p.player_id).collect();
        let fresh = self.hosted.levels.send_if_modified(|levels| {
            if levels.game == Some(game) {
                return false;
            }
            *levels = Levels {
                game: Some(game),
                by_seat: vec![None; players.len()],
            };
            true
        });
        if !fresh {
            return;
        }
        let kind = level_type(players.len());
        let bots = update.bots.clone();
        let catalog = update.reducer.catalog.clone();
        let web = self.clone();
        tokio::spawn(async move {
            let asked = players.iter().map(|&player| {
                let client = web.hosted.client.clone();
                let catalog = catalog.clone();
                let bot = bots.contains(&player);
                async move {
                    if bot {
                        return None;
                    }
                    let profile = client.player_profile(player, kind.ordinal()).await.ok()?;
                    let rating = rating_of(&profile, &[], &catalog, kind, 0);
                    (rating.games > 0).then_some(SeatLevel {
                        level: rating.level,
                        skill: rating.skill,
                        deviation: rating.deviation,
                        games: rating.games,
                        rank: rating.rank,
                        wins: rating.wins,
                        losses: rating.losses,
                        ties: rating.ties,
                    })
                }
            });
            let by_seat = futures_util::future::join_all(asked).await;
            let changed = web.hosted.levels.send_if_modified(|levels| {
                let current = levels.game == Some(game) && levels.by_seat != by_seat;
                if current {
                    levels.by_seat = by_seat;
                }
                current
            });
            if changed {
                let _guard = web.hosted.control.lock().await;
                web.publish(&web.hosted.client.current());
            }
        });
    }

    fn job(&self) -> Option<crate::house::Job> {
        self.access.arena.official_job(&self.hosted.id)
    }
    fn closing_job(&self, token: &str) -> Option<(crate::house::Job, Option<SeatView>)> {
        if token.is_empty() {
            return None;
        }
        let now = std::time::Instant::now();
        let closing = crate::hub::lock(&self.hosted.closing_transcripts);
        closing
            .iter()
            .rev()
            .find(|c| c.job.token == token && c.expires > now)
            .map(|c| (c.job.clone(), c.final_view.clone()))
    }
    fn set_job(&self, job: Option<crate::house::Job>) {
        self.hosted.save_job(job.as_ref());
        self.access.arena.set_official_job(&self.hosted.id, job);
    }
    /// Tells the lobby how the account stands.
    fn publish(&self, update: &Update) {
        let view = update.view().ok().flatten();
        let game = view.as_ref().and_then(|v| {
            let mut players: Vec<_> = v.you.iter().chain(&v.opponents).collect();
            players.sort_by_key(|p| p.index);
            Some(OfficialGame {
                id: v.game.id.clone()?,
                running: v.game.running,
                rated: update.mode == OnlineMode::Rated,
                players: players.iter().map(|p| p.name.clone()).collect(),
                seat: v.seat,
                kingdom: v.game.kingdom.clone(),
                landscapes: v.game.landscapes.clone(),
                levels: (self.hosted.levels(update).iter())
                    .map(|r| r.map(|r| r.level))
                    .collect(),
                others: crate::setup_cards::setup_cards(v),
                emptied: crate::setup_cards::emptied(v),
                started: None,
            })
        });
        let info = OfficialAccount {
            id: self.hosted.id.clone(),
            account: self.hosted.account.clone(),
            owner: self.hosted.owner.clone(),
            connected: update.connected,
            searching: update.searching,
            agent: None,
            game,
        };
        let result = view.as_ref().and_then(|v| v.game.result.as_ref());
        let shared = (view.as_ref().and_then(|v| v.game.id.as_deref()))
            .map(|game| self.hosted.shared(game))
            .unwrap_or_default();
        self.access.arena.set_official(info, result, shared);
    }
}
impl std::fmt::Debug for Hosted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hosted")
            .field("id", &self.id)
            .field("account", &self.account)
            .field("owner", &self.owner)
            .finish_non_exhaustive()
    }
}

fn management(web: &Web) -> OnlineManagement {
    let update = web.hosted.client.current();
    let view = update.reducer.view().ok();
    let (agents, models) = web.access.arena.official_agents();
    OnlineManagement {
        options: web
            .job()
            .map(|j| j.options)
            .or_else(|| {
                let game = &view.as_ref()?.game;
                if !game.running {
                    return None;
                }
                web.access
                    .arena
                    .official_game_options(&web.hosted.id, game.id.as_deref()?)
            })
            .unwrap_or_default(),
        connected: update.connected,
        error: update.error,
        id: web.hosted.id.clone(),
        account: update.reducer.names.get(&update.reducer.player_id).cloned(),
        agents,
        models,
        agent: web.job().map(|j| j.agent),
        game_agent: (view.as_ref())
            .filter(|v| v.game.running)
            .and_then(|v| v.game.id.as_deref())
            .and_then(|game| web.access.arena.official_game_agent(&web.hosted.id, game)),
        game: (view.as_ref())
            .filter(|v| v.game.running)
            .and_then(|v| v.game.id.clone()),
        running: view.is_some_and(|v| v.game.running),
        searching: update.connected
            && (update.searching || web.job().is_some_and(|j| j.game_id.is_empty())),
        queue_feedback: update.queue_feedback,
        mode: update.mode,
        min_opponent_level: web.hosted.min_opponent_level,
        paired: update.paired,
    }
}
async fn manage(State(web): State<Web>) -> axum::Json<OnlineManagement> {
    axum::Json(management(&web))
}
/// Raises `matching`'s relative range so it matches no one below level `floor`, the
/// account being at level `own`.
pub(super) fn raise_to_floor(matching: &mut OnlineMatching, floor: f64, own: f64) {
    let lowest = ((floor - own).ceil() as i32).clamp(-100, 100);
    matching.min_rating = matching.min_rating.max(lowest);
    matching.max_rating = matching.max_rating.max(matching.min_rating);
}
/// The rating dominion.games rates a game of `players` players under.
fn level_type(players: usize) -> OnlineRatingType {
    if players <= 2 {
        OnlineRatingType::TwoPlayer
    } else {
        OnlineRatingType::ThreePlayer
    }
}
/// Whether a rating read at `fetched` can still be served at `now`, the account's last game
/// having finished at `finished`.
pub(super) fn fresh(fetched: u64, finished: Option<u64>, now: u64) -> bool {
    let age = now.saturating_sub(fetched);
    let settled = finished.is_none_or(|f| fetched >= f + RATING_SETTLE_MS);
    age < if settled {
        RATING_FRESH_MS
    } else {
        RATING_RECHECK_MS
    }
}
pub(super) fn rating_of(
    profile: &PlayerProfile,
    results: &[ProfileResult],
    catalog: &Catalog,
    kind: OnlineRatingType,
    fetched: u64,
) -> OnlineRating {
    let count = |n: i32| u32::try_from(n).unwrap_or(0);
    let rank = |n: i32| u32::try_from(n).ok().filter(|&n| n > 0);
    let date = |ms: i64| (ms > 0).then_some(ms);
    let summary = &profile.summary;
    let mut history: Vec<_> = (profile.rating_history.iter())
        .map(|p| OnlineRatingPoint {
            date: p.date_millis,
            level: p.level,
            skill: p.skill,
            deviation: p.deviation,
            games: count(p.games),
        })
        .collect();
    history.sort_by_key(|p| p.date);
    let mut level = summary.current_level;
    let mut skill = summary.current_skill;
    let mut deviation = summary.current_deviation;
    let mut games = history.last().map_or(0, |p| p.games);
    // The official player page's rule: the open period has a rating of its own once it has
    // results the history doesn't hold yet.
    let p = &profile.period;
    let open = p.available
        && p.results > 0
        && p.period_date_millis > 0
        && history.last().is_none_or(|h| h.date < p.period_date_millis);
    if open {
        (level, skill, deviation, games) = (
            p.new_level,
            p.new_skill,
            p.new_deviation,
            count(p.new_games),
        );
        history.push(OnlineRatingPoint {
            date: p.period_date_millis,
            level,
            skill,
            deviation,
            games,
        });
    }
    OnlineRating {
        account: profile.player.name.clone(),
        rating_type: kind,
        level,
        skill,
        deviation,
        games,
        provisional: open,
        period: open.then(|| OnlineRatingPeriod {
            start: p.period_start_millis,
            results: count(p.results),
            distinct_opponents: count(p.distinct_opponents),
            score: p.score,
            expected_score: p.expected_score,
            start_level: p.start_level,
            start_skill: p.start_skill,
            start_deviation: p.start_deviation,
        }),
        rank: rank(summary.current_rank),
        wins: count(summary.wins),
        losses: count(summary.losses),
        ties: count(summary.ties),
        best_level: summary.best_level,
        best_level_date: date(summary.best_level_date_millis),
        best_rank: rank(summary.best_rank),
        best_rank_date: date(summary.best_rank_date_millis),
        best_win_streak: count(summary.best_win_streak),
        best_loss_streak: count(summary.best_loss_streak),
        country: profile.country.clone(),
        title: profile.title.clone(),
        history,
        results: results.iter().map(|r| result_of(r, catalog)).collect(),
        fetched,
    }
}
pub(super) fn result_of(result: &ProfileResult, catalog: &Catalog) -> OnlineResult {
    let rank = |n: i32| u32::try_from(n).unwrap_or(0);
    let opponents = &result.opponents;
    let outcome = if opponents.iter().all(|o| result.my_rank < o.rank) {
        OnlineOutcome::Win
    } else if opponents.iter().all(|o| result.my_rank <= o.rank) {
        OnlineOutcome::Tie
    } else {
        OnlineOutcome::Loss
    };
    let mut kingdom: Vec<_> = (result.kingdom.iter())
        .filter_map(|&id| catalog.card(id).ok().map(|c| c.name.clone()))
        .collect();
    kingdom.sort();
    OnlineResult {
        game: result.game_id,
        time: result.time_millis,
        rated: result.rated,
        outcome,
        rank: rank(result.my_rank),
        score: result.my_score,
        resigned: result.my_resigned,
        level: result.my_level,
        opponent_level: result.opponent_level,
        expected_score: result.expected_score,
        opponents: (opponents.iter())
            .map(|o| OnlineResultOpponent {
                name: o.player.name.clone(),
                rank: rank(o.rank),
                score: o.score,
                resigned: o.resigned,
            })
            .collect(),
        kingdom,
    }
}
#[derive(serde::Deserialize)]
struct RatingQuery {
    #[serde(rename = "type", default)]
    kind: OnlineRatingType,
}
async fn rating(State(web): State<Web>, Query(query): Query<RatingQuery>) -> Response {
    match web.hosted.rating(query.kind).await {
        Ok(rating) => axum::Json(rating).into_response(),
        Err(error) => (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(dominion_protocol::api::ApiError { error }),
        )
            .into_response(),
    }
}
fn transcript_log_end(update: &Update, game: &str) -> Option<usize> {
    let id = update.reducer.game_id?;
    (format!("dominion.games:{id}") == game)
        .then(|| update.reducer.logs.last().map_or(0, |entry| entry.seq + 1))
}

/// How long dominion.games' leaderboard is served before it is asked again. It changes
/// only when a rating period closes.
const LEADERBOARD_FRESH_MS: u64 = 10 * 60_000;

/// dominion.games' leaderboards, asked of the first connected account (the primary
/// first) and kept for `LEADERBOARD_FRESH_MS`.
#[derive(Clone)]
struct Board {
    accounts: Arc<[Hosted]>,
    kept: Arc<tokio::sync::Mutex<Option<(u64, Leaderboards)>>>,
}

impl Board {
    fn new(hosted: &[Hosted], primary: usize) -> Self {
        let mut accounts = hosted.to_vec();
        if primary < accounts.len() {
            accounts[..=primary].rotate_right(1);
        }
        Board {
            accounts: accounts.into(),
            kept: Default::default(),
        }
    }

    /// The boards and when they were read. A failed read serves the last boards read.
    async fn read(&self) -> Result<(u64, Leaderboards), String> {
        let mut kept = self.kept.lock().await;
        let now = crate::hub::now_ms();
        if let Some(k) = kept
            .as_ref()
            .filter(|(at, _)| now.saturating_sub(*at) < LEADERBOARD_FRESH_MS)
        {
            return Ok(k.clone());
        }
        let mut error = "no official account is connected to dominion.games".to_string();
        for account in self.accounts.iter() {
            if !account.client.current().connected {
                continue;
            }
            match account.client.leaderboard().await {
                Ok(boards) => {
                    *kept = Some((crate::hub::now_ms(), boards));
                    return Ok(kept.clone().expect("just kept"));
                }
                Err(e) => error = e,
            }
        }
        kept.clone().ok_or(error)
    }

    fn of(
        &self,
        kind: OnlineRatingType,
        (fetched, boards): (u64, Leaderboards),
    ) -> OnlineLeaderboard {
        let count = |n: i32| u32::try_from(n).unwrap_or(0);
        let entries = boards.into_iter().find(|(k, _)| *k == kind.ordinal());
        let players = (entries.map(|(_, e)| e).unwrap_or_default().into_iter())
            .map(|e| OnlineLeader {
                rank: u32::try_from(e.rank).ok().filter(|&n| n > 0),
                hosted: (self.accounts.iter())
                    .any(|a| a.account.eq_ignore_ascii_case(&e.player.name)),
                name: e.player.name,
                level: e.level,
                level_change: e.level_change,
                skill: e.skill,
                deviation: e.deviation,
                games: count(e.game_count),
                wins: count(e.record.wins),
                losses: count(e.record.losses),
                ties: count(e.record.ties),
            })
            .collect();
        OnlineLeaderboard {
            rating_type: kind,
            players,
            fetched,
        }
    }
}

/// dominion.games' leaderboards and the hosted accounts' ratings, as `/api/online/leaderboard`
/// and `/api/online/<id>/rating` serve them, for the MCP tools: they share those routes'
/// caches.
#[derive(Clone)]
pub struct Ratings {
    board: Board,
}

impl Ratings {
    pub async fn leaderboard(&self, kind: OnlineRatingType) -> Result<OnlineLeaderboard, String> {
        Ok(self.board.of(kind, self.board.read().await?))
    }

    /// The hosted accounts as (id, official name), the primary first.
    pub fn accounts(&self) -> Vec<(String, String)> {
        (self.board.accounts.iter())
            .map(|a| (a.id.clone(), a.account.clone()))
            .collect()
    }

    /// The rating of the hosted account `account` names (its id or its official name), or
    /// of the primary account.
    pub async fn rating(
        &self,
        account: Option<&str>,
        kind: OnlineRatingType,
    ) -> Result<OnlineRating, String> {
        let hosted = match account.map(str::trim).filter(|a| !a.is_empty()) {
            None => self.board.accounts.first(),
            Some(a) => (self.board.accounts.iter())
                .find(|h| h.id.eq_ignore_ascii_case(a) || h.account.eq_ignore_ascii_case(a)),
        };
        let Some(hosted) = hosted else {
            let known: Vec<_> = self.accounts().into_iter().map(|(id, _)| id).collect();
            return Err(format!(
                "no hosted official account {}; this server has: {}",
                account.unwrap_or_default(),
                known.join(", ")
            ));
        };
        hosted.rating(kind).await
    }
}

async fn leaderboard(State(board): State<Board>, Query(query): Query<RatingQuery>) -> Response {
    match board.read().await {
        Ok(read) => axum::Json(board.of(query.kind, read)).into_response(),
        Err(error) => (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(dominion_protocol::api::ApiError { error }),
        )
            .into_response(),
    }
}

/// Keeps the account's job in step with its connection: a searching job becomes the
/// matched game's, a finished game's ends, and a game's job outlives a dropped connection
/// or a restart (`resume`), so the seat that plays it goes on with its clock.
fn follow(web: &Web, update: &Update, resume: &mut Option<crate::house::Job>) {
    if update.error.is_some() || !update.connected {
        // Matchmaking ends with the connection; a game resumes on reconnecting.
        if web.job().is_some_and(|j| j.game_id.is_empty()) {
            web.set_job(None);
        }
        return;
    }
    if !update.reducer.running {
        if !update.searching
            && let Some(job) = web.job().filter(|j| !j.game_id.is_empty())
        {
            let now = std::time::Instant::now();
            let final_view = seat_view(update, web.hosted.levels(update))
                .filter(|s| s.view.game.id.as_deref() == Some(job.game_id.as_str()))
                .map(|mut s| {
                    s.view.game.running = false;
                    s.view.decision = None;
                    s.deciding = None;
                    s
                });
            let mut closing = crate::hub::lock(&web.hosted.closing_transcripts);
            closing.retain(|c| c.expires > now);
            closing.push(ClosingTranscript {
                log_end: transcript_log_end(update, &job.game_id),
                final_view,
                job,
                expires: now + Duration::from_secs(300),
            });
            drop(closing);
            web.set_job(None);
        }
        return;
    }
    let Some(game) = update.view().ok().flatten().and_then(|v| v.game.id) else {
        return;
    };
    match web.job() {
        Some(job) if job.game_id.is_empty() => {
            if let Err(e) = assign(web, job.agent, job.options, job.attached) {
                eprintln!(
                    "dominion: official account {}: assigning matched game: {e}",
                    web.hosted.id
                );
            }
        }
        Some(job) if job.game_id != game => web.set_job(None),
        Some(_) => {}
        None => {
            if let Some(job) = resume.take_if(|j| j.game_id == game) {
                eprintln!(
                    "dominion: official account {}: {} resumes game {game} after a restart",
                    web.hosted.id, job.agent
                );
                web.set_job(Some(job));
            }
        }
    }
}
fn refused(error: impl ToString) -> Response {
    (
        StatusCode::CONFLICT,
        axum::Json(dominion_protocol::api::ApiError {
            error: error.to_string(),
        }),
    )
        .into_response()
}
/// Gives the account's running game to `agent`: to play, or with `hold` attached to the
/// seat its owner plays.
fn assign(
    web: &Web,
    agent: String,
    options: dominion_protocol::lobby::LaunchOptions,
    hold: bool,
) -> Result<(), String> {
    let view = web
        .hosted
        .client
        .current()
        .view()?
        .ok_or("no official game")?;
    if !view.game.running {
        return Err("no running official game".into());
    }
    let game_id = view.game.id.clone().ok_or("game has no id")?;
    if let Some(playing) = (web.access.arena).official_game_agent(&web.hosted.id, &game_id)
        && playing != agent
    {
        return Err(format!(
            "{playing} plays this game: its agent can't be changed mid-game"
        ));
    }
    if web
        .access
        .arena
        .official_game_options(&web.hosted.id, &game_id)
        .is_some_and(|s| s != options)
    {
        return Err("the running game must resume with the same launch options".into());
    }
    // The seat playing the game goes on: a new job would stop it and start another
    // with the clock where it is.
    if web
        .job()
        .is_some_and(|j| j.game_id == game_id && j.agent == agent && j.options == options)
    {
        return Ok(());
    }
    if hold {
        (web.access.arena.can_advise(&agent)).map_err(|e| e.to_string())?;
    }
    let owner = match hold {
        true => Some(
            (web.access.arena.user_id(&web.hosted.owner))
                .ok_or("the official account's owner has no account here")?,
        ),
        false => None,
    };
    web.set_job(Some(crate::house::Job {
        options,
        official: true,
        official_account: Some(web.hosted.id.clone()),
        transcript: true,
        configuration: None,
        agent: agent.clone(),
        brief: None,
        debrief: None,
        game_id,
        seat: view.seat.ok_or("no playing seat")?,
        name: view.you.clone().ok_or("no playing account")?.name,
        token: format!(
            "{:032x}{:032x}",
            rand::random::<u128>(),
            rand::random::<u128>()
        ),
        attached: hold,
    }));
    if let Some(owner) = owner {
        let model = crate::model_control::Attached {
            user: String::new(),
            name: agent,
            token: String::new(),
            options,
        };
        web.hosted.attach(&view, &owner, model);
    }
    Ok(())
}
async fn start_game(
    State(web): State<Web>,
    headers: HeaderMap,
    axum::Json(start): axum::Json<OnlineStart>,
) -> Response {
    let _guard = web.hosted.control.lock().await;
    if web.access.arena.draining() {
        return refused("the server is draining for a restart: no new official games start");
    }
    if let Some(against) = start.against.clone() {
        // Run to the end even if the request goes away, so no table is left half made.
        let web = web.clone();
        let paired =
            tokio::spawn(async move { start_paired(&web, &headers, start, against).await });
        return paired.await.unwrap_or_else(refused);
    }
    if start.mode == OnlineMode::Bots && !(1..=5).contains(&start.bots) {
        return refused("choose 1–5 server bots");
    }
    if let Err(e) = web
        .access
        .arena
        .reserve_official(&web.hosted.id, &start.agent, start.options)
    {
        return refused(e);
    }
    if start.mode != OnlineMode::Bots {
        if !start.kingdom.is_empty() || !start.landscapes.is_empty() {
            return refused("public matchmaking does not accept required cards");
        }
        let current = management(&web);
        if let Some(playing) = current.game_agent
            && (playing != start.agent || current.options != start.options)
        {
            return refused(format!(
                "{playing} plays the running game: its agent and launch options are fixed"
            ));
        }
        let mut matching = start.matching;
        if let Some(floor) = web.hosted.min_opponent_level {
            let kind = level_type(usize::from(matching.players));
            let own = match web.hosted.rating(kind).await {
                Ok(rating) => rating.level,
                Err(e) => return refused(format!("reading the account's level: {e}")),
            };
            raise_to_floor(&mut matching, floor, own);
        }
        if let Err(e) = web.hosted.client.matchmaking(start.mode, matching).await {
            return refused(e);
        }
        let update = web.hosted.client.current();
        if update.reducer.running {
            if let Err(e) = assign(&web, start.agent, start.options, start.hold) {
                return refused(e);
            }
        } else if update.searching {
            web.set_job(Some(crate::house::Job {
                options: start.options,
                official: true,
                official_account: Some(web.hosted.id.clone()),
                transcript: true,
                configuration: None,
                agent: start.agent,
                brief: None,
                debrief: None,
                game_id: String::new(),
                seat: 0,
                name: web.hosted.owner.clone(),
                token: String::new(),
                attached: start.hold,
            }));
        }
        return axum::Json(management(&web)).into_response();
    }
    let options = super::NewGame {
        players: Some(start.bots + 1),
        bots: Some(start.bots),
        kingdom: start.kingdom,
        landscapes: start.landscapes,
    };
    if let Err(e) = web.hosted.client.new_game(options).await {
        return refused(e);
    }
    if let Err(e) = assign(&web, start.agent, start.options, start.hold) {
        return refused(e);
    }
    axum::Json(management(&web)).into_response()
}
/// How long a game against another hosted account waits for that account's control.
const PEER_BUSY: Duration = Duration::from_secs(5);

/// Starts a private unrated game between this account and `against`, another account this
/// server hosts that the caller also owns, each played by its agent.
async fn start_paired(
    web: &Web,
    headers: &HeaderMap,
    start: OnlineStart,
    against: OnlineOpponent,
) -> Response {
    if start.mode != OnlineMode::Unrated || start.matching.players != 2 {
        return refused("a game against another hosted account is unrated with two players");
    }
    let Some(peer) = web.peers.iter().find(|h| h.id == against.account).cloned() else {
        return refused(format!("no hosted official account {}", against.account));
    };
    if peer.id == web.hosted.id {
        return refused("choose another account to play against");
    }
    let peer = Web {
        access: Access {
            arena: web.access.arena.clone(),
            owner: peer.owner.clone(),
            id: peer.id.clone(),
        },
        hosted: peer,
        peers: web.peers.clone(),
        stop: web.stop.clone(),
    };
    if peer.access.allowed(headers).is_err() {
        return refused(format!("you don't own {}", peer.hosted.account));
    }
    let Ok(_peer_guard) = tokio::time::timeout(PEER_BUSY, peer.hosted.control.lock()).await else {
        return refused(format!("{} is busy", peer.hosted.account));
    };
    let arena = &web.access.arena;
    if let Err(e) = arena.reserve_official(&web.hosted.id, &start.agent, start.options) {
        return refused(e);
    }
    if let Err(e) = arena.reserve_official(&peer.hosted.id, &against.agent, against.options) {
        return refused(e);
    }
    let (host, guest) = (web.hosted.client.current(), peer.hosted.client.current());
    // `pair` checks these too; here they name the account.
    for (update, account) in [(&host, &web.hosted.account), (&guest, &peer.hosted.account)] {
        if !update.connected || update.error.is_some() {
            return refused(format!("{account} is not connected"));
        }
        if update.reducer.running || update.searching {
            return refused(format!("{account} is already playing or searching"));
        }
    }
    let options = super::PairTable {
        kingdom: start.kingdom,
        landscapes: start.landscapes,
        timer: start.matching.timer,
    };
    let paired = super::pair(&web.hosted.client, &peer.hosted.client, options).await;
    if let Err(e) = paired {
        return refused(e);
    }
    if let Err(e) = assign(web, start.agent, start.options, start.hold) {
        return refused(e);
    }
    if let Err(e) = assign(&peer, against.agent, against.options, false) {
        return refused(e);
    }
    axum::Json(management(web)).into_response()
}
async fn attach_agent(
    State(web): State<Web>,
    axum::Json(body): axum::Json<OnlineAttach>,
) -> Response {
    let _guard = web.hosted.control.lock().await;
    let previous = management(&web).options;
    let options = dominion_protocol::lobby::LaunchOptions {
        strategy: body.strategy.unwrap_or(previous.strategy),
        speed: body.speed.or(previous.speed),
    };
    if let Err(e) = web
        .access
        .arena
        .reserve_official(&web.hosted.id, &body.agent, options)
    {
        return refused(e);
    }
    if let Err(e) = assign(&web, body.agent, options, false) {
        return refused(e);
    }
    axum::Json(management(&web)).into_response()
}
async fn pause_agent(State(web): State<Web>) -> Response {
    let _guard = web.hosted.control.lock().await;
    if management(&web).searching {
        return refused("cancel matchmaking before pausing the assigned agent");
    }
    web.set_job(None);
    axum::Json(management(&web)).into_response()
}
async fn reconnect(State(web): State<Web>) -> Response {
    let _guard = web.hosted.control.lock().await;
    if management(&web).searching {
        return refused("cancel matchmaking before reconnecting");
    }
    // The game's seat keeps its job: it plays on from the fresh snapshot.
    match web.hosted.client.reconnect().await {
        Ok(()) => axum::Json(management(&web)).into_response(),
        Err(e) => refused(e),
    }
}
/// Resigns the running game, for the owner signed in as themself, naming the game and
/// why. A bot's key (automation that watches or recovers the account) can't resign it.
async fn resign(
    State(web): State<Web>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<OnlineResign>,
) -> Response {
    let caller = match web.access.caller(&headers) {
        Ok(caller) => caller,
        Err(status) => return status.into_response(),
    };
    let agent = crate::http::user_agent(&headers).unwrap_or("unknown client");
    let account = &web.hosted.id;
    if caller.kind != UserKind::Registered {
        eprintln!(
            "dominion: official account {account}: refused resigning for bot {} ({agent})",
            caller.name
        );
        return (
            StatusCode::FORBIDDEN,
            axum::Json(dominion_protocol::api::ApiError {
                error: "only the owner, signed in as themself, resigns an official game".into(),
            }),
        )
            .into_response();
    }
    let reason = body.reason.trim();
    if reason.is_empty() || reason.chars().count() > 200 {
        return refused("give the reason for resigning (at most 200 characters)");
    }
    let _guard = web.hosted.control.lock().await;
    let running = (web.hosted.client.current().view().ok().flatten())
        .filter(|v| v.game.running)
        .and_then(|v| v.game.id);
    if running.as_deref() != Some(body.game.as_str()) {
        return refused(format!(
            "game {} is not the running game{}",
            body.game,
            running.map_or(String::new(), |g| format!(" ({g})"))
        ));
    }
    eprintln!(
        "dominion: official account {account}: {} resigns game {} ({agent}): {reason}",
        caller.name, body.game
    );
    match web.hosted.client.resign().await {
        Ok(()) => {
            web.set_job(None);
            axum::Json(management(&web)).into_response()
        }
        Err(e) => refused(e),
    }
}
/// Its owner says a line at the account's table on dominion.games.
async fn say(
    State(web): State<Web>,
    axum::Json(say): axum::Json<dominion_protocol::lobby::Say>,
) -> Response {
    let text = match crate::arena::chat_line(&say.text) {
        Ok(text) => text,
        Err(e) => return crate::http::Error::from(e).into_response(),
    };
    match web.hosted.client.say(text).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => refused(e),
    }
}

/// The agent playing as the account adds to its transcript, with its job's token.
async fn publish_transcript(
    State(web): State<Web>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Some(token) = crate::http::bearer(&headers).filter(|t| !t.is_empty()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let current = web
        .job()
        .filter(|j| j.token == token && !j.game_id.is_empty());
    let (job, closed_log) = if let Some(job) = current {
        (job, None)
    } else {
        let closing = crate::hub::lock(&web.hosted.closing_transcripts);
        let Some(c) = closing
            .iter()
            .find(|c| c.job.token == token && c.expires > std::time::Instant::now())
        else {
            return web
                .access
                .allowed(&headers)
                .err()
                .unwrap_or(StatusCode::FORBIDDEN)
                .into_response();
        };
        (c.job.clone(), c.log_end)
    };
    let mut inputs = match crate::arena::uploaded(&body) {
        Ok(inputs) => inputs,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    for e in inputs.iter_mut().filter_map(|i| i.evaluation.as_mut()) {
        e.log_end =
            closed_log.or_else(|| transcript_log_end(&web.hosted.client.current(), &job.game_id));
    }
    let arena = web.access.arena.clone();
    match tokio::task::spawn_blocking(move || arena.append_official_transcript(&job, &inputs)).await
    {
        Ok(Ok(())) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(e)) => crate::http::Error::from(e).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
async fn cancel_matchmaking(State(web): State<Web>) -> Response {
    let _guard = web.hosted.control.lock().await;
    match web.hosted.client.cancel_matchmaking().await {
        Ok(()) => {
            let update = web.hosted.client.current();
            if update.reducer.running {
                if let Some(job) = web.job()
                    && job.game_id.is_empty()
                    && let Err(e) = assign(&web, job.agent, job.options, job.attached)
                {
                    return refused(e);
                }
            } else if !update.searching {
                web.set_job(None);
            }
            axum::Json(management(&web)).into_response()
        }
        Err(e) => refused(e),
    }
}
