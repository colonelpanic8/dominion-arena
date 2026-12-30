//! The MCP tools: one `Session` per MCP session, sharing the `Hub`.

pub(crate) mod browse;
mod inspect;
pub(crate) mod play;
mod report;
use browse::{
    CancelRoundRobinParams, CancelSeriesParams, ChatLogParams, GlobalStatsParams, HeadToHeadParams,
    HistoryParams, LeaderboardParams, ListCardsParams, MatchupStatsParams,
    OfficialLeaderboardParams, OfficialRatingParams, PlayerStatsParams, ProfileParams,
    RoundRobinParams, SendChatParams, SeriesParams, TableInfoParams, match_line,
};
use inspect::{RecordingParams, TranscriptParams, WatchParams};
use play::{Play, PlaySeat, failure, structured};

use crate::arena::{Arena, Ident};
use crate::hub::{Hub, HubError, NewGame, Seat, panic_message};
use axum::extract::ConnectInfo;
use axum::http::request::Parts;
use dominion_agent::{AgentView, Answer, Answered, WayChoice};
use dominion_engine::PlayerId;
use dominion_protocol::api::DealRequest;
use dominion_protocol::lobby::{
    AgentCards, ChatKind, LeaderboardVisibility, MatchRequest, MyGame, Opponents, Pool, QueueState,
    SeatKind,
};
use dominion_protocol::round_robin::NewRoundRobin;
use dominion_protocol::series::NewSeries;
use futures_util::FutureExt;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, tool, tool_handler, tool_router};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// The longest `wait_for_decision` waits, whatever it is asked for.
pub const MAX_WAIT: Duration = Duration::from_secs(600);

/// What `render` makes of a result, or its error.
fn shown<T, E: ToString>(
    got: Result<T, E>,
    render: impl FnOnce(&T) -> (serde_json::Value, String),
) -> CallToolResult {
    match got {
        Ok(got) => {
            let (value, text) = render(&got);
            structured(value, text)
        }
        Err(e) => failure(e.to_string()),
    }
}

/// How a view is returned as text content.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// The compact text rendering.
    #[default]
    Text,
    /// The view's JSON.
    Json,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JoinParams {
    /// Game id for dominion/play@1; returns structured {view, glossary?}.
    pub game: Option<String>,
    /// Legacy spelling; returns the original raw structured view.
    pub game_id: Option<String>,
    /// The seat token create_game returned.
    pub token: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewParams {
    /// Your seat token (optional in an MCP session that has called join_game).
    pub token: Option<String>,
    #[serde(default)]
    pub format: Format,
    /// Include the game's grouped card reference in the response content, as on joining.
    #[serde(default)]
    pub include_cards: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitParams {
    pub token: Option<String>,
    /// How long to wait, in milliseconds (default 30000, at most 600000).
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub format: Format,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnswerParams {
    pub token: Option<String>,
    /// The open decision's id, from the view.
    pub decision_id: String,
    /// Option indices: one for most decisions; for ordered decisions, top first.
    // Signed, so a negative index is refused with the other bad answers.
    #[schemars(with = "Option<Vec<u32>>")]
    pub indices: Option<Vec<i64>>,
    /// A card name, instead of indices, when the decision allows naming any card.
    pub name: Option<String>,
    /// Answers the Way question in advance: "none" plays the card as itself, a Way's name
    /// uses that Way. Applies to the Way questions of the card this answer plays (a Throne
    /// Room's replays too), also when other seats react first, and is ignored when none
    /// comes before you are asked something else. A Way that isn't in the game rejects
    /// the answer.
    pub way: Option<String>,
    #[serde(default)]
    pub format: Format,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayTreasuresParams {
    pub token: Option<String>,
    /// The open decision's id, from the view: a Buy phase move offering Treasures.
    pub decision_id: String,
    #[serde(default)]
    pub format: Format,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenParams {
    /// Your seat token (optional in an MCP session that has joined a seat).
    pub token: Option<String>,
    #[serde(default)]
    pub format: Format,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResignParams {
    /// Your seat token (optional in an MCP session that has joined a seat).
    pub token: Option<String>,
    /// What makes the game lost: the lead, the VP still within reach, how near the end
    /// is. The server's agents must give it.
    pub why: Option<String>,
    #[serde(default)]
    pub format: Format,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UndoParams {
    /// Your seat token (optional in an MCP session that has joined a seat).
    pub token: Option<String>,
    /// Go back to before the answer that led to this log entry (its seq), taking back
    /// every answer after it too, instead of to before your last answer.
    pub log_seq: Option<usize>,
    #[serde(default)]
    pub format: Format,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnswerUndoParams {
    /// Your seat token (optional in an MCP session that has joined a seat).
    pub token: Option<String>,
    /// True lets the undo happen; false refuses it.
    pub allow: bool,
    #[serde(default)]
    pub format: Format,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SignInParams {
    /// A bot's API key (made on the web client's account page). Without one you play as
    /// a guest.
    pub api_key: Option<String>,
    /// A guest's name (default: Guest and a number).
    pub name: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindMatchParams {
    /// House agent or connected bot to play when searching for agents.
    pub agent: Option<String>,
    /// The selected house agent's runner strategy (default classic).
    pub strategy: Option<dominion_protocol::lobby::RunnerStrategy>,
    pub speed: Option<dominion_protocol::lobby::InferenceSpeed>,
    /// The player counts you accept, each 2 to 6 (default [2]).
    pub players: Option<Vec<u8>>,
    /// Who you may be paired with: "any" (default), "humans" or "agents".
    pub opponents: Option<Opponents>,
    /// Active leaderboard ID from lobby_state. Defaults to the widest shared pool.
    pub pool: Option<Pool>,
    /// Accept a rated game (default true; guests' games are never rated).
    pub rated: Option<bool>,
    /// How long to wait for a game, in milliseconds (default 30000, at most 600000).
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JoinTableParams {
    pub table_id: String,
    /// How long to wait for the table's game to start, in milliseconds (default 30000).
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitGameParams {
    /// How long to wait, in milliseconds (default 30000, at most 600000).
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StepsParams {
    pub token: Option<String>,
    /// Steps separated by `;`: `play A, B x2` (`play A as Way of X` for a Way), `treasures`
    /// (play every Treasure in hand), `buy A, B`, `pay` (off all the Debt your $
    /// covers) or `pay N`, `coffers N`,
    /// `villagers N`, `end` (the phase), `next` (end the turn), `pick A, B` or `pick none`
    /// (answer any question by card name, option text or option number), `name CARD`.
    pub steps: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DebriefParams {
    /// Your seat token (optional in an MCP session that has joined a seat).
    pub token: Option<String>,
    /// Your debrief: what you would tell the game's creator about how it went.
    pub text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportParams {
    /// The game's id.
    pub game: String,
    /// Wait up to this many seconds (at most 600) for the game to be over and its server
    /// agents' debriefs to be in; the report says whether they are (`settled`).
    pub wait_s: Option<u64>,
    /// Also give each turn's log entries.
    #[serde(default)]
    pub detail: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CardParams {
    pub name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("properties" = {}))]
pub struct NoParams {}

#[derive(Clone)]
pub struct Session {
    arena: Arc<Arena>,
    hub: Arc<Hub>,
    joined: Arc<Mutex<Option<Seat>>>,
    connection: Arc<Mutex<Option<crate::hub::Connection>>>,
    /// The account the session signed in to.
    ident: Arc<Mutex<Option<Ident>>>,
    /// Where its last request came from.
    peer: Arc<Mutex<Option<IpAddr>>>,
    trust_proxy: bool,
    max_wait: Duration,
    presentation: Arc<Mutex<play::Presentation>>,
    clock_cues: bool,
    note_cues: bool,
    prompts_seen: Option<usize>,
}

const NO_GAME: &str = "call new_game (Arena has token seats, no automatic bots)";
const NOT_SEATED: &str = "NOT_SEATED: pass token to state, or call join_game first";

/// One of Arena's own seats, played through its hub.
pub(crate) struct ArenaSeat<'a> {
    pub hub: &'a Hub,
    pub seat: Seat,
    /// The longest this session may wait.
    pub max_wait: Duration,
}

impl PlaySeat for ArenaSeat<'_> {
    fn observe(&self) -> Result<Option<(Seat, crate::hub::PlayObservation)>, String> {
        match self.hub.play_observation(&self.seat) {
            Ok(observation) => Ok(Some((self.seat.clone(), observation))),
            Err(e) => Err(format!("NO_GAME: {e}; call new_game")),
        }
    }

    async fn answer(
        &self,
        answer: &Answer,
        _: Option<&[String]>,
        way: Option<WayChoice>,
    ) -> Result<Option<String>, String> {
        let answered = self.hub.answer_with(&self.seat, answer, way);
        answered
            .map(|a| a.note())
            .map_err(|e| format!("REJECTED: {e}"))
    }

    async fn answer_and_next(
        &self,
        answer: &Answer,
        _: Option<&[String]>,
        way: Option<WayChoice>,
        _: Duration,
    ) -> Result<(Answered, Option<String>), String> {
        self.hub
            .answer_and_next(&self.seat, answer, way)
            .map_err(|e| format!("REJECTED: {e}"))
    }

    async fn wait(&self, timeout: Duration) -> Result<(), String> {
        let waited = self.hub.wait(&self.seat, timeout.min(self.max_wait)).await;
        waited
            .map(drop)
            .map_err(|e| format!("NO_GAME: {e}; call new_game"))
    }

    fn cards(&self, names: &[String]) -> Result<Vec<dominion_agent::GlossaryEntry>, String> {
        (self.hub.card_entries(Some(&self.seat), names)).map_err(|e| e.to_string())
    }

    /// One recorded step of the table, which an undo takes back whole.
    async fn play_treasures(&self, decision: &str) -> Result<u32, String> {
        (self.hub.play_treasures(&self.seat, decision)).map_err(|e| format!("REJECTED: {e}"))
    }

    fn advise(&self, text: &str, seen_prompts: Option<usize>) -> Result<(), String> {
        (self.hub.advise(&self.seat, text, seen_prompts)).map_err(|e| format!("REFUSED: {e}"))
    }

    fn note(&self, from: &str, text: &str) -> Result<(), String> {
        (self.hub.helper_note(&self.seat, from, text)).map_err(|e| format!("REFUSED: {e}"))
    }

    fn asides(&self) -> Result<crate::model_control::BesideState, String> {
        (self.hub.asides(&self.seat)).map_err(|e| format!("REFUSED: {e}"))
    }

    fn answer_aside(&self, id: u32, text: &str, suggest: Option<&str>) -> Result<(), String> {
        (self.hub.answer_aside(&self.seat, id, text, suggest)).map_err(|e| format!("REFUSED: {e}"))
    }

    fn no_game(&self) -> String {
        NO_GAME.into()
    }
}

const NOT_SIGNED_IN: &str = "sign in first: call sign_in with a bot's `api_key`, or with \
                             nothing to play as a guest";

fn view_result(view: &AgentView, text: String, format: Format) -> CallToolResult {
    let json = serde_json::to_value(view).expect("views serialize");
    let text = match format {
        Format::Text => text,
        Format::Json => serde_json::to_string_pretty(&json).expect("views serialize"),
    };
    structured(json, text)
}

impl Session {
    /// `max_wait` caps `wait_for_decision`; it must be shorter than the time an idle
    /// session is kept, or a waiting call would outlive its session.
    pub fn new(arena: Arc<Arena>, max_wait: Duration, trust_proxy: bool) -> Session {
        Session {
            trust_proxy,
            hub: arena.hub.clone(),
            arena,
            joined: Arc::new(Mutex::new(None)),
            connection: Arc::new(Mutex::new(None)),
            ident: Arc::new(Mutex::new(None)),
            peer: Arc::new(Mutex::new(None)),
            max_wait: max_wait.min(MAX_WAIT),
            clock_cues: false,
            note_cues: false,
            prompts_seen: None,
            presentation: Arc::new(Mutex::new(play::Presentation::default())),
        }
    }

    fn ident(&self) -> Result<Ident, String> {
        let ident = self.ident.lock().unwrap_or_else(PoisonError::into_inner);
        ident.clone().ok_or_else(|| NOT_SIGNED_IN.to_string())
    }

    /// Who this very request is from, by the Arena session it sends as its bearer token.
    fn admin_session(&self, context: &RequestContext<RoleServer>) -> Result<Ident, &'static str> {
        (context.extensions.get::<Parts>())
            .and_then(|parts| crate::http::bearer(&parts.headers))
            .and_then(|token| self.arena.identify(token))
            .ok_or("send an Arena admin session as the bearer token")
    }

    fn peer(&self) -> IpAddr {
        let peer = self.peer.lock().unwrap_or_else(PoisonError::into_inner);
        peer.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
    }

    /// Reads who an HTTP request of the session comes from: its address, and the account
    /// of an API key sent as a bearer token.
    fn greet(&self, parts: &Parts) {
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>();
        let peer = peer.map(|ConnectInfo(addr)| *addr);
        let ip = crate::http::client_ip(&parts.headers, peer, self.trust_proxy);
        *self.peer.lock().unwrap_or_else(PoisonError::into_inner) = Some(ip);
        let mut ident = self.ident.lock().unwrap_or_else(PoisonError::into_inner);
        if ident.is_some() {
            return;
        }
        let header = parts.headers.get(axum::http::header::AUTHORIZATION);
        let token = header
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map(|(_, token)| token.trim());
        *ident = token
            .and_then(|t| self.arena.identify(t))
            .map(|i| Ident { agent: true, ..i });
    }

    fn timeout(&self, ms: Option<u64>) -> Duration {
        Duration::from_millis(ms.unwrap_or(30_000)).min(self.max_wait)
    }

    /// The game a search or a table has started for `ident`, with their seat in it.
    fn started(&self, ident: &Ident) -> Option<MyGame> {
        let lobby = self.arena.lobby(Some(ident));
        let matched = lobby
            .queue
            .filter(|q| q.state == QueueState::Matched)
            .and_then(|q| q.game_id);
        let seated = lobby.table.and_then(|mine| {
            let table = lobby.tables.iter().find(|t| t.id == mine.id)?;
            table.game.clone()
        });
        let game = matched.or(seated)?;
        let mut games = lobby.games.into_iter();
        games.find(|g| g.game_id == game && g.running)
    }

    /// Waits for a game to start for `ident`, then binds the session to their seat.
    async fn await_game(&self, ident: &Ident, timeout: Duration) -> Option<MyGame> {
        let _here = self.arena.attend(ident);
        let (mut version, _) = self.arena.subscribe();
        let deadline = tokio::time::Instant::now() + timeout;
        let game = loop {
            if let Some(game) = self.started(ident) {
                break game;
            }
            match tokio::time::timeout_at(deadline, version.changed()).await {
                Ok(Ok(())) => continue,
                _ => break self.started(ident)?,
            }
        };
        *self.joined() = Some(Seat {
            game: game.game_id.clone(),
            seat: PlayerId(game.seat),
            model: false,
        });
        self.arena.cancel_search(ident);
        Some(game)
    }

    /// What a tool that waited for a game answers.
    fn game_result(&self, game: Option<MyGame>, waiting: &str) -> CallToolResult {
        let Some(game) = game else {
            return CallToolResult::success(vec![ContentBlock::text(waiting.to_string())]);
        };
        let seat = Seat {
            game: game.game_id.clone(),
            seat: PlayerId(game.seat),
            model: false,
        };
        let mut result = self.view_with_cards(&seat, Format::Text, true);
        let note = format!(
            "Game {}: you are {} (seat {}) against {}. Your seat token is {}; this session \
             is joined to the seat.",
            game.game_id,
            game.name,
            game.seat,
            game.opponents.join(", "),
            game.token
        );
        result.content.insert(0, ContentBlock::text(note));
        result
    }

    fn joined(&self) -> std::sync::MutexGuard<'_, Option<Seat>> {
        self.joined.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn seat(&self, token: Option<&str>) -> Result<Seat, HubError> {
        let seat = match token {
            Some(token) => self.hub.find(token),
            None => self.joined().clone().ok_or_else(|| {
                HubError::BadRequest(
                    "this MCP session has not joined a seat (a join lasts until the session \
                     ends: a server restart or a long idle spell ends it): pass your seat \
                     token, or call join_game again"
                        .into(),
                )
            }),
        }?;
        if !seat.model {
            self.hub.mark_remote_agent(&seat);
        }
        Ok(seat)
    }

    fn play_seat(&self, token: Option<&str>) -> Result<Seat, CallToolResult> {
        if token.is_none() && self.joined().is_none() && self.hub.list().is_empty() {
            return Err(failure("NO_GAME: no game is running; call new_game"));
        }
        self.seat(token)
            .map_err(|e| failure(format!("NOT_SEATED: {e}; pass token or call join_game")))
    }

    fn reference_seat(&self) -> Option<Seat> {
        self.presentation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .seat
            .clone()
            .or_else(|| self.joined().clone())
    }

    fn arena_seat(&self, seat: Seat) -> ArenaSeat<'_> {
        ArenaSeat {
            hub: &self.hub,
            seat,
            max_wait: self.max_wait,
        }
    }

    /// The play@1 tools of `seat`, as this session is shown them.
    fn play<'a>(&'a self, seat: &'a ArenaSeat<'a>) -> Play<'a, ArenaSeat<'a>> {
        Play {
            seat,
            shown: &self.presentation,
            clock_cues: self.clock_cues,
            note_cues: self.note_cues,
            prompts_seen: self.prompts_seen,
        }
    }

    fn play_result(&self, seat: &Seat, full: bool) -> CallToolResult {
        self.play(&self.arena_seat(seat.clone())).observation(full)
    }

    /// The session has been shown `seat` through play@1, so its results are deltas.
    fn plays(&self, seat: &Seat) -> bool {
        let shown = self.presentation.lock();
        shown.unwrap_or_else(PoisonError::into_inner).seat.as_ref() == Some(seat)
    }

    fn view_of(&self, seat: &Seat, format: Format) -> CallToolResult {
        self.view_with_cards(seat, format, false)
    }

    fn view_with_cards(&self, seat: &Seat, format: Format, include_cards: bool) -> CallToolResult {
        match self.hub.view(seat) {
            Ok((view, text, note)) => {
                let mut result = view_result(&view, text, format);
                let prompts = self.hub.model_prompts(seat);
                if !prompts.is_empty() {
                    for prompt in &prompts {
                        result.content.push(ContentBlock::text(format!(
                            "{}\n{prompt}",
                            play::GAMEPLAY_INSTRUCTION
                        )));
                    }
                    result
                        .meta
                        .get_or_insert_with(Default::default)
                        .insert("dominion/modelPrompts".into(), serde_json::json!(prompts));
                }
                if include_cards {
                    let cards = dominion_agent::glossary_for(&view);
                    let reference = match format {
                        Format::Text => dominion_agent::text::reference(&view, &cards),
                        Format::Json => {
                            serde_json::to_string_pretty(&serde_json::json!({"cards": cards}))
                                .expect("glossary entries serialize")
                        }
                    };
                    result.content.insert(0, ContentBlock::text(reference));
                }
                if let Some(note) = note {
                    result.content.insert(0, ContentBlock::text(note));
                }
                result
            }
            Err(e) => failure(e.to_string()),
        }
    }
}

#[tool_router]
impl Session {
    #[tool(
        description = "dominion/play@1: full seat view and new card text in structured {view, glossary?}. Pass token or join_game first. With no games, tells you to call new_game."
    )]
    async fn state(
        &self,
        Parameters(p): Parameters<play::StateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        if p.token.is_none() && self.joined().is_none() && self.hub.list().is_empty() {
            return Ok(play::no_game(NO_GAME));
        }
        Ok(match self.play_seat(p.token.as_deref()) {
            Ok(seat) => self.play_result(&seat, true),
            Err(e) => e,
        })
    }

    #[tool(
        description = "dominion/play@1: answer decision with indices or name (only for nameAny), then wait for your next decision or game end. Give expect with each selected option's label or card, in index order, to catch mistakes. In a game with Ways, way (\"none\" or a Way's name) also answers the \"play it as itself, or use a Way\" question for the card your answer plays, saving a call. Ordered indices are top first; [] chooses nothing. Optionally queue up to six fixed answers with then, or Actions already in hand with then_play. A stopped batch keeps completed answers. timeout_s defaults to 45, at most 600. Returns compact changes and full structured {view, glossary?}. Rejected/stale answers change nothing and include the open decision. why, plan, standing and read are optional notes for whoever follows your game, never needed for an answer to be taken: why with an answer that changes your deck, the others when a NOTES line asks."
    )]
    async fn step(
        &self,
        Parameters(p): Parameters<play::StepParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.play_seat(p.token.as_deref()) {
            Ok(seat) => self.arena_seat(seat),
            Err(e) => return Ok(e),
        };
        Ok(self.play(&seat).step(p).await)
    }

    #[tool(
        description = "dominion/play@1: wait without answering until your next decision, an undo another player asks you to allow (an UNDO line: answer_undo), game end, or timeout_s (default 45, at most 600). Returns compact changes and full structured {view, glossary?}. WAITING means call wait again."
    )]
    async fn wait(
        &self,
        Parameters(p): Parameters<play::WaitParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.play_seat(p.token.as_deref()) {
            Ok(seat) => self.arena_seat(seat),
            Err(e) => return Ok(e),
        };
        Ok(self.play(&seat).wait(p.timeout_s).await)
    }

    #[tool(
        description = "dominion/play@1: for a seat a person holds while you advise them (results say ADVISING): write them a short note on what they asked or the decision shown, then wait like wait. Refused when you hold the seat yourself."
    )]
    async fn advise(
        &self,
        Parameters(p): Parameters<play::AdviseParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.play_seat(p.token.as_deref()) {
            Ok(seat) => self.arena_seat(seat),
            Err(e) => return Ok(e),
        };
        Ok(self.play(&seat).advise(&p.text, p.timeout_s).await)
    }

    #[tool(
        description = "dominion/play@1: for a harness, not the seat's model: keeps a note from an analyst working beside the model (`from` names it) with the model's own, for whoever holds the seat. Returns no view."
    )]
    async fn note(
        &self,
        Parameters(p): Parameters<play::NoteParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.play_seat(p.token.as_deref()) {
            Ok(seat) => self.arena_seat(seat),
            Err(e) => return Ok(e),
        };
        Ok(self.play(&seat).note(&p.from, &p.text))
    }

    #[tool(
        description = "dominion/play@1: for a harness, not the seat's model: the questions people asked the seat's model on the side, which the harness answers beside the game without telling the model. With id and text, first keeps the answer to one (suggest: what it offers to tell the model, for a person to send). Then waits up to timeout_s (default 45) for a question with no answer and returns them all, answered or not, in structured {asides}. Calling it says the seat answers such questions. Returns no view."
    )]
    async fn aside(
        &self,
        Parameters(p): Parameters<play::AsideParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.play_seat(p.token.as_deref()) {
            Ok(seat) => self.arena_seat(seat),
            Err(e) => return Ok(e),
        };
        Ok(self.play(&seat).aside(&p).await)
    }

    #[tool(
        description = "dominion/play@1: official glossary entries for names, with current costs/types in the last observed seat's game (printed values before joining). Does not expose another seat's information."
    )]
    async fn cards(
        &self,
        Parameters(p): Parameters<play::CardsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(match self.reference_seat() {
            Some(seat) => self.play(&self.arena_seat(seat)).cards(&p.names),
            None => play::glossary_result(
                (self.hub.card_entries(None, &p.names)).map_err(|e| e.to_string()),
            ),
        })
    }

    #[tool(
        description = "dominion/play@1: reread the last observed seat's visible game log after seq `after`, retaining the newest `limit` entries (default 50, at most 1000), oldest first. Join a seat first; no other seat's private entries are returned."
    )]
    async fn log(
        &self,
        Parameters(p): Parameters<play::LogParams>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(match self.reference_seat() {
            Some(seat) => self.play(&self.arena_seat(seat)).log(&p),
            None => failure(NOT_SEATED),
        })
    }

    #[tool(
        description = "dominion/play@1: the last observed seat's game by turn: one line per turn saying what each player played, bought, gained, trashed, discarded, ... in it, with its log seqs. Turn numbers are each player's own count (`from`, `to`; `player` is a seat index, 0 is P1); with neither from nor to, the newest `last` turns (default 6). `detail` adds each turn's log entries. Join a seat first."
    )]
    async fn turns(
        &self,
        Parameters(p): Parameters<play::TurnsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(match self.reference_seat() {
            Some(seat) => self.play(&self.arena_seat(seat)).turns(&p),
            None => failure(NOT_SEATED),
        })
    }

    #[tool(
        description = "dominion/play@1: create a game, join seat 0, return its full view and all secret seat tokens. players defaults to 2. Arena has no automatic bot opponents: bots must be 0 (default); other seats need agents with their tokens. For explicit registered house-agent profiles use create_game instead. kingdom/landscapes are required inclusions, filled randomly. Extras: sets, names, seed, turn_limit, colonies, shelters, watchable (false makes the game private; anyone may watch otherwise), featured ({preset?, cards?, kingdom?, landscapes?}: deal `kingdom` (default 3) Kingdom piles and `landscapes` (default 1) landscapes from `cards`, card or set names, first; `preset` names a pool with its own cards and counts, e.g. \"Arcana Preview\", `cards` adding to it and counts given overriding it; GET /api/presets lists them). Never replaces or resigns your previous game."
    )]
    async fn new_game(
        &self,
        Parameters(p): Parameters<play::NewGameParams>,
    ) -> Result<CallToolResult, ErrorData> {
        if p.bots.unwrap_or(0) != 0 {
            return Ok(failure(
                "REFUSED: Arena has no automatic bots; use bots: 0 and share the other seats' tokens, or use create_game with explicit registered house-agent profiles.",
            ));
        }
        let dealt = match crate::hub::deal(&dominion_protocol::api::DealRequest {
            players: p.players.unwrap_or(2),
            kingdom: p.kingdom.clone(),
            landscapes: p.landscapes.clone(),
            sets: p.sets.clone(),
            featured: p.featured.clone(),
            seed: p.seed,
            ..Default::default()
        }) {
            Ok(dealt) => dealt,
            Err(e) => return Ok(failure(format!("REFUSED: {e}"))),
        };
        // A featured pool deals as it did above, and is kept with the game.
        let (kingdom, landscapes, sets) = match p.featured {
            Some(_) => (p.kingdom, p.landscapes, p.sets),
            None => (dealt.kingdom, dealt.landscapes, vec![]),
        };
        let request = NewGame {
            players: p.players.unwrap_or(2),
            kingdom,
            landscapes,
            sets,
            featured: p.featured,
            seed: Some(dealt.seed),
            names: p.names,
            turn_limit: p.turn_limit,
            colonies: p.colonies,
            shelters: p.shelters,
            watchable: p.watchable,
            ..Default::default()
        };
        let ident = self.ident().ok();
        let created = match self.arena.create_game(ident.as_ref(), &request) {
            Ok(created) => created,
            Err(e) => return Ok(failure(format!("REFUSED: {e}"))),
        };
        let seat = self
            .hub
            .claim(&created.game_id, &created.seats[0].token)
            .expect("new seat exists");
        let connection = match self.hub.connect(&seat) {
            Ok(connection) => connection,
            Err(e) => return Ok(failure(e.to_string())),
        };
        *self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(connection);
        *self.joined() = Some(seat.clone());
        let mut result = self.play_result(&seat, true);
        if let Some(value) = &mut result.structured_content {
            value["game_id"] = serde_json::json!(created.game_id);
            value["seats"] = serde_json::to_value(&created.seats).unwrap();
        }
        let tokens = created
            .seats
            .iter()
            .map(|s| format!("seat {} ({}): token {}", s.seat, s.name, s.token))
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(ContentBlock::Text(content)) = result.content.first_mut() {
            let at = content.text.find('\n').unwrap_or(content.text.len());
            content.text.insert_str(at, &format!("\nSEATS (secret; session joined to seat 0; share other tokens only with their players)\n{tokens}"));
        }
        Ok(result)
    }

    #[tool(
        description = "Create a game. Give `players` and optionally `kingdom`, `landscapes`, `sets`, `seed`, `turn_limit`, `names`, `featured` ({preset?, cards?, kingdom?, landscapes?}: a random kingdom deals `kingdom` (default 3) Kingdom piles and `landscapes` (default 1) landscapes from `cards`, names of cards or sets, first; `preset` names a pool with its own cards and counts, e.g. \"Arcana Preview\" (3 of Arcana's Kingdom cards and 1 of its Projects), `cards` adding to it and counts given overriding it; with it `kingdom` and `landscapes` are cards the kingdom must have, the rest dealt from `sets`), `opening` (every player's starting deck in the order they draw it, instead of shuffled ones), `clock` (a chess clock: {initial, increment} in seconds; a seat whose time runs out forfeits). `agents` assigns a profile name (Classic) or {agent, strategy?, speed?} to each seat (null for a token seat); two agents play each other. Requires a registered account to seat agents. Anyone may watch a game unless `watchable` is false. `briefs` gives each seat's player text to read before the game (null for none): a plan to play, notes from earlier games; a server agent gets it with its first view, a token seat on joining. `debrief` is a question every server agent answers once the game is over, before it leaves; game_report collects the answers. `rated: true` counts a game with a different server agent in every seat for their ratings in the selected leaderboard (no undo). Set `pool` to its ID for a random deal. Only an admin session sent as the bearer token may specify cards or setup in a rated game. Returns the game id and secret tokens only for seats without agents."
    )]
    async fn create_game(
        &self,
        Parameters(req): Parameters<NewGame>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ident = self
            .admin_session(&context)
            .ok()
            .or_else(|| self.ident().ok());
        Ok(match self.arena.create_game(ident.as_ref(), &req) {
            Ok(created) => {
                let mut text = format!("Created game {}.", created.game_id);
                for s in &created.seats {
                    text.push_str(&format!(
                        "\nseat {} ({}): token {}",
                        s.seat, s.name, s.token
                    ));
                }
                structured(serde_json::to_value(&created).unwrap(), text)
            }
            Err(e) => failure(e.to_string()),
        })
    }

    #[tool(
        description = "Bind this MCP session to the seat a token claims, so later calls in it may omit the token. The binding ends with the session (a server restart, or a long idle spell); then join again or pass the token. Use game for the common structured {view, glossary?} and full text; legacy game_id returns the raw view and grouped card reference, including related non-Supply and split-pile cards."
    )]
    async fn join_game(
        &self,
        Parameters(p): Parameters<JoinParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (game, common) = match (&p.game, &p.game_id) {
            (Some(game), None) => (game, true),
            (None, Some(game)) => (game, false),
            _ => {
                return Ok(failure(
                    "give exactly one of game or legacy game_id, plus token",
                ));
            }
        };
        Ok(match self.hub.claim(game, &p.token) {
            Ok(seat) => {
                let connection = match self.hub.connect(&seat) {
                    Ok(connection) => connection,
                    Err(error) => return Ok(failure(error.to_string())),
                };
                *self
                    .connection
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(connection);
                *self.joined() = Some(seat.clone());
                let mut result = if common {
                    self.play_result(&seat, true)
                } else {
                    self.view_with_cards(&seat, Format::Text, true)
                };
                if let Some(brief) = self.hub.brief(&seat) {
                    if let Some(ContentBlock::Text(content)) = result.content.first_mut() {
                        content.text = format!(
                            "BRIEF (from the game's creator: read it before your first decision)\n{brief}\n\n{}",
                            content.text
                        );
                    }
                    if common && let Some(value) = &mut result.structured_content {
                        value["brief"] = serde_json::json!(brief);
                    }
                }
                result
            }
            Err(e) => failure(format!("NOT_SEATED: {e}; check game and token")),
        })
    }

    #[tool(
        description = "Your seat's current view of the game (agent-view@2). Set include_cards to retrieve the grouped card reference again, including cards introduced during play. The reference is additional response content; the structured view is unchanged."
    )]
    async fn view(
        &self,
        Parameters(p): Parameters<ViewParams>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(match self.seat(p.token.as_deref()) {
            Ok(seat) => self.view_with_cards(&seat, p.format, p.include_cards),
            Err(e) => failure(e.to_string()),
        })
    }

    #[tool(
        description = "Wait until your seat must decide, another player's undo asks you to allow it, or the game ends (or the timeout passes), then return your view. Its `decision` is null if you don't have to decide yet."
    )]
    async fn wait_for_decision(
        &self,
        Parameters(p): Parameters<WaitParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.seat(p.token.as_deref()) {
            Ok(seat) => seat,
            Err(e) => return Ok(failure(e.to_string())),
        };
        if let Err(e) = self.hub.wait(&seat, self.timeout(p.timeout_ms)).await {
            return Ok(failure(e.to_string()));
        }
        Ok(self.view_of(&seat, p.format))
    }

    #[tool(
        description = "Answer your open decision with option indices (or `name` where any card may be named). In a game with Ways, `way` (\"none\" or a Way's name) also answers the \"play it as itself, or use a Way\" question for the card your answer plays, saving a call. Returns your next view, or why the answer was rejected."
    )]
    async fn answer(
        &self,
        Parameters(p): Parameters<AnswerParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.seat(p.token.as_deref()) {
            Ok(seat) => seat,
            Err(e) => return Ok(failure(e.to_string())),
        };
        let way = match p.way.as_deref().map(WayChoice::parse).transpose() {
            Ok(way) => way,
            Err(e) => return Ok(failure(format!("rejected: {e}"))),
        };
        let indices = match p.indices {
            Some(v) => match v.iter().find(|&&i| u32::try_from(i).is_err()) {
                Some(i) => {
                    return Ok(failure(format!(
                        "rejected: there is no option {i}: options are numbered from 0"
                    )));
                }
                None => Some(v.into_iter().map(|i| i as u32).collect()),
            },
            None => None,
        };
        let answer = Answer {
            decision: p.decision_id,
            indices,
            name: p.name,
        };
        Ok(match self.hub.answer_with(&seat, &answer, way) {
            Ok(answered) => {
                let mut result = self.view_of(&seat, p.format);
                if let Some(note) = answered.note() {
                    result.content.insert(0, ContentBlock::text(note));
                }
                result
            }
            Err(e) => failure(format!("rejected: {e}")),
        })
    }

    #[tool(
        description = "Autoplay Treasures: in a Buy phase move, play the Treasures it offers one after another, instead of answering once per Treasure. Plays only the Treasures offered when called (not ones drawn meanwhile, as by Figurine), and stops early when you are asked anything else (a Treasure's own question). Returns your next view: as step does in a session playing through state/step/wait, else as answer does."
    )]
    async fn play_treasures(
        &self,
        Parameters(p): Parameters<PlayTreasuresParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.seat(p.token.as_deref()) {
            Ok(seat) => seat,
            Err(e) => return Ok(failure(e.to_string())),
        };
        if self.plays(&seat) {
            let seat = self.arena_seat(seat);
            return Ok(self.play(&seat).play_treasures(&p.decision_id).await);
        }
        Ok(match self.hub.play_treasures(&seat, &p.decision_id) {
            Ok(played) => {
                let mut result = self.view_of(&seat, p.format);
                let note = format!(
                    "Played {}.",
                    dominion_engine::amount(played, "Treasure", "Treasures")
                );
                result.content.insert(0, ContentBlock::text(note));
                result
            }
            Err(e) => failure(format!("rejected: {e}")),
        })
    }

    #[tool(
        description = "Resign: the game ends at once and you finish last. For a game you can't win or won't finish; why says what makes it lost. The server's agents resign only two-player games, and must give why."
    )]
    async fn resign(
        &self,
        Parameters(p): Parameters<ResignParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.seat(p.token.as_deref()) {
            Ok(seat) => seat,
            Err(e) => return Ok(failure(e.to_string())),
        };
        Ok(match self.hub.resign_seat(&seat, p.why.as_deref()) {
            Ok(()) if self.plays(&seat) => self.play_result(&seat, false),
            Ok(()) => self.view_of(&seat, p.format),
            Err(e) => failure(format!("rejected: {e}")),
        })
    }

    #[tool(
        description = "Take back your last answer (or, with log_seq, the answer that led to that log entry), with every answer after it. In games where undos need permission, the other players must allow it first: you get your view with an UNDO line saying whom it waits for, and answering your decision withdraws it. Returns your view."
    )]
    async fn undo(
        &self,
        Parameters(p): Parameters<UndoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.seat(p.token.as_deref()) {
            Ok(seat) => seat,
            Err(e) => return Ok(failure(e.to_string())),
        };
        Ok(match self.hub.undo(&seat, p.log_seq) {
            Ok(done) => {
                let mut result = self.view_of(&seat, p.format);
                if done {
                    let note = "Undone: the game is back to before that answer.";
                    result.content.insert(0, ContentBlock::text(note));
                }
                result
            }
            Err(e) => failure(format!("rejected: {e}")),
        })
    }

    #[tool(
        description = "Allow (allow: true) or refuse (allow: false) the undo another player asked for, when your view has an UNDO line asking you. Once everyone asked allows it, the game goes back. Returns your view."
    )]
    async fn answer_undo(
        &self,
        Parameters(p): Parameters<AnswerUndoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.seat(p.token.as_deref()) {
            Ok(seat) => seat,
            Err(e) => return Ok(failure(e.to_string())),
        };
        Ok(match self.hub.answer_undo(&seat, p.allow) {
            Ok(done) => {
                let mut result = self.view_of(&seat, p.format);
                if done {
                    let note = "Undone: the game is back to before the answers taken back.";
                    result.content.insert(0, ContentBlock::text(note));
                }
                result
            }
            Err(e) => failure(format!("rejected: {e}")),
        })
    }

    #[tool(description = "Withdraw the undo you asked for. Returns your view.")]
    async fn cancel_undo(
        &self,
        Parameters(p): Parameters<TokenParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.seat(p.token.as_deref()) {
            Ok(seat) => seat,
            Err(e) => return Ok(failure(e.to_string())),
        };
        Ok(match self.hub.cancel_undo(&seat) {
            Ok(()) => self.view_of(&seat, p.format),
            Err(e) => failure(format!("rejected: {e}")),
        })
    }

    #[tool(
        description = "Sign in to the lobby, to find games against other players: with a bot's `api_key`, or with nothing (or a `name`) as a guest. Lasts for this MCP session. Not needed to play a seat you hold a token for."
    )]
    async fn sign_in(
        &self,
        Parameters(p): Parameters<SignInParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let signed_in = match p.api_key.as_deref() {
            Some(key) => self
                .arena
                .identify(key)
                .ok_or_else(|| "that is not a bot's API key".to_string()),
            None => self
                .arena
                .guest(self.peer(), p.name.as_deref())
                .map_err(|e| e.to_string())
                .and_then(|(_, token)| {
                    (self.arena.identify(&token)).ok_or_else(|| "the sign-in failed".to_string())
                }),
        };
        let ident = match signed_in {
            Ok(ident) => Ident {
                agent: true,
                ..ident
            },
            Err(e) => return Ok(failure(e)),
        };
        let me = match self.arena.me(&ident) {
            Ok(me) => me,
            Err(e) => return Ok(failure(e.to_string())),
        };
        *self.ident.lock().unwrap_or_else(PoisonError::into_inner) = Some(ident);
        let text = format!(
            "Signed in as {} ({:?}). find_match pairs you with an opponent; list_tables \
             and join_table sit you at a table.",
            me.user.name, me.user.kind
        );
        Ok(structured(serde_json::to_value(&me).unwrap(), text))
    }

    #[tool(
        description = "Automatch: search for a game against other players (after sign_in) and wait for it. When one is found this session is joined to your seat and you get its view; then loop state / step / wait. If the wait times out you are still searching: call find_match again to keep waiting, or cancel_match. Lobby games are timed: a player who must decide and has gone away for some minutes forfeits."
    )]
    async fn find_match(
        &self,
        Parameters(p): Parameters<FindMatchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let ident = match self.ident() {
            Ok(ident) => ident,
            Err(e) => return Ok(failure(e)),
        };
        let asked = p.players.is_some()
            || p.opponents.is_some()
            || p.rated.is_some()
            || p.pool.is_some()
            || p.agent.is_some()
            || p.strategy.is_some()
            || p.speed.is_some();
        let defaults = MatchRequest::default();
        let request = MatchRequest {
            players: p.players.unwrap_or(defaults.players),
            opponents: p.opponents.unwrap_or_default(),
            options: dominion_protocol::lobby::LaunchOptions {
                strategy: p.strategy.unwrap_or_default(),
                speed: p.speed,
            },
            rated: p.rated.unwrap_or(defaults.rated),
            agent: p.agent,
            pool: p.pool,
        };
        let searching = (self.arena.queue_status(&ident))
            .is_some_and(|q| q.state == QueueState::Searching && (!asked || q.request == request));
        if !searching
            && self.started(&ident).is_none()
            && let Err(e) = self.arena.search(&ident, &request)
        {
            return Ok(failure(e.to_string()));
        }
        let game = self.await_game(&ident, self.timeout(p.timeout_ms)).await;
        Ok(self.game_result(
            game,
            "Still searching: nobody to play yet. Call find_match again to keep waiting \
             (stop calling and the search ends within a minute), or cancel_match.",
        ))
    }

    #[tool(description = "Stop searching for a game.")]
    async fn cancel_match(
        &self,
        Parameters(NoParams {}): Parameters<NoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(match self.ident() {
            Ok(ident) => {
                self.arena.cancel_search(&ident);
                CallToolResult::success(vec![ContentBlock::text("No longer searching.")])
            }
            Err(e) => failure(e),
        })
    }

    #[tool(
        description = "The lobby's tables: who hosts each, its seats, and whether its game is running. join_table sits you at one with an open seat."
    )]
    async fn list_tables(
        &self,
        Parameters(NoParams {}): Parameters<NoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let ident = self.ident().ok();
        let lobby = self.arena.lobby(ident.as_ref());
        let lines: Vec<String> = (lobby.tables.iter())
            .map(|t| {
                let seats: Vec<String> = (t.seats.iter())
                    .map(|s| match (&s.kind, &s.user, &s.name) {
                        (SeatKind::Player, Some(u), _) => u.name.clone(),
                        (SeatKind::Token, _, Some(n)) => format!("{n} (by token)"),
                        (SeatKind::Agent, Some(u), _) => format!("{} (the server's agent)", u.name),
                        _ => "open".to_string(),
                    })
                    .collect();
                let state = match &t.game {
                    Some(game) => format!("playing {game}"),
                    None => "waiting".to_string(),
                };
                let playing = (t.match_played.as_ref())
                    .filter(|m| m.stage.running())
                    .map(|m| format!("; {}", match_line(m)))
                    .or_else(|| {
                        let m = t.spec.match_settings?;
                        Some(format!("; for a match of {} games", m.games))
                    })
                    .unwrap_or_default();
                format!(
                    "{}: host {}; seats {}; {state}{playing}",
                    t.id,
                    t.host,
                    seats.join(", ")
                )
            })
            .collect();
        let text = match lines.is_empty() {
            true => "No tables.".to_string(),
            false => lines.join("\n"),
        };
        Ok(structured(
            serde_json::json!({ "tables": lobby.tables }),
            text,
        ))
    }

    #[tool(
        description = "Sit down at a lobby table (after sign_in), say you are ready, and wait for its game to start: it does once every seat is taken and everyone is ready. Then this session is joined to your seat and you get its view. If the wait times out you are still seated: call wait_for_game to keep waiting, or leave_table."
    )]
    async fn join_table(
        &self,
        Parameters(p): Parameters<JoinTableParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let ident = match self.ident() {
            Ok(ident) => ident,
            Err(e) => return Ok(failure(e)),
        };
        if let Err(e) = self
            .arena
            .join_table(&ident, &p.table_id, None)
            .and_then(|_| self.arena.ready(&ident, &p.table_id, true))
        {
            return Ok(failure(e.to_string()));
        }
        let game = self.await_game(&ident, self.timeout(p.timeout_ms)).await;
        Ok(self.game_result(
            game,
            "Seated and ready; the game hasn't started yet. Call wait_for_game to keep \
             waiting (stop calling and you leave the table within a few minutes), or \
             leave_table.",
        ))
    }

    #[tool(
        description = "Keep waiting for the game of the table you sit at, or of your search, to start."
    )]
    async fn wait_for_game(
        &self,
        Parameters(p): Parameters<WaitGameParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let ident = match self.ident() {
            Ok(ident) => ident,
            Err(e) => return Ok(failure(e)),
        };
        let game = self.await_game(&ident, self.timeout(p.timeout_ms)).await;
        Ok(self.game_result(game, "No game has started for you yet."))
    }

    #[tool(
        description = "Leave the lobby table you sit at. If it is playing a match, you lose the match."
    )]
    async fn leave_table(
        &self,
        Parameters(NoParams {}): Parameters<NoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(match self.ident() {
            Ok(ident) => match self.arena.leave_table(&ident) {
                Ok(()) => CallToolResult::success(vec![ContentBlock::text("You left the table.")]),
                Err(e) => failure(e.to_string()),
            },
            Err(e) => failure(e),
        })
    }

    #[tool(
        description = "Play several decisions at once by naming them: `play Village, Smithy x2; treasures; buy Gold, Silver; next`. Steps after a card that draws or reveals are chosen before you see what came, so end the call there when what comes next depends on it. Stops at the first step that can't be done (the ones before it stand) or when it's no longer your decision. Returns what happened and your view; then call wait_for_decision for your next decision. Use `answer` for anything steps can't express."
    )]
    async fn steps(
        &self,
        Parameters(p): Parameters<StepsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.seat(p.token.as_deref()) {
            Ok(seat) => seat,
            Err(e) => return Ok(failure(e.to_string())),
        };
        let stepped = match self.hub.steps(&seat, &p.steps) {
            Ok(s) => s,
            Err(e) => return Ok(failure(e.to_string())),
        };
        let (mut view, _, _) = match self.hub.view(&seat) {
            Ok(v) => v,
            Err(e) => return Ok(failure(e.to_string())),
        };
        view.since_last_decision.clear();
        let mut out = vec![];
        if !stepped.log.is_empty() {
            out.push("DONE".to_string());
            out.extend(stepped.log.iter().map(|l| format!("  {l}")));
        }
        if let Some((step, why)) = &stepped.stopped {
            out.push(format!("STOPPED at {step:?}: {why}"));
        }
        out.push(dominion_agent::text::render(&view));
        Ok(CallToolResult::success(vec![ContentBlock::text(
            out.join("\n"),
        )]))
    }

    #[tool(description = "A card's official text, types, cost and set, by name.")]
    async fn card(
        &self,
        Parameters(p): Parameters<CardParams>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(match dominion_agent::glossary(&p.name) {
            Some(entry) => {
                let text = crate::card_text(&entry);
                structured(serde_json::to_value(&entry).unwrap(), text)
            }
            None => failure(format!("no card is named {:?}", p.name)),
        })
    }

    #[tool(
        description = "Once your game is over: record your debrief for the game's creator (answering its debrief question, if it set one), in place of any you gave before. game_report shows it."
    )]
    async fn debrief(
        &self,
        Parameters(p): Parameters<DebriefParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let seat = match self.seat(p.token.as_deref()) {
            Ok(seat) => seat,
            Err(e) => return Ok(failure(e.to_string())),
        };
        if let Err(e) = self.hub.submit_debrief(&seat, &p.text) {
            return Ok(failure(e.to_string()));
        }
        // A server agent's job ends with its debrief.
        self.arena.dispatch();
        Ok(structured(
            serde_json::json!({"game": seat.game, "seat": seat.seat.0}),
            format!(
                "Debrief recorded for seat {} of game {}.",
                seat.seat.0, seat.game
            ),
        ))
    }

    #[tool(
        description = "A game as a record, for running and comparing games: its setup (kingdom, landscapes, seed: pass them to create_game to deal the same kingdom and starting cards again; swap the agents and briefs to swap the seats), its seats with their accounts and results, a summary line per turn (detail adds the log entries) and, once it is over, every player's final deck, the briefs, the debrief question and each seat's debrief. wait_s waits for the game to end and the server agents' debriefs to arrive (settled). For a watchable game, one you created, or one you play."
    )]
    async fn game_report(
        &self,
        Parameters(p): Parameters<ReportParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let meta = match self.hub.meta(&p.game) {
            Ok(meta) => meta,
            Err(e) => return Ok(failure(e.to_string())),
        };
        let user = self.ident().ok().map(|i| i.user);
        let mine = user.as_deref().is_some_and(|u| {
            meta.host.as_deref() == Some(u) || meta.owners.iter().any(|o| o.as_deref() == Some(u))
        });
        let seated = self.joined().as_ref().is_some_and(|s| s.game == p.game);
        if !(meta.watchable || mine || seated) {
            return Ok(failure(format!(
                "game {} isn't watchable, and you neither created nor play it",
                p.game
            )));
        }
        let wait = Duration::from_secs(p.wait_s.unwrap_or(0)).min(MAX_WAIT);
        let deadline = tokio::time::Instant::now() + wait;
        let report = loop {
            let version = match self.hub.version(&p.game) {
                Ok(version) => version,
                Err(e) => return Ok(failure(e.to_string())),
            };
            let report = match self.hub.report(&p.game) {
                Ok(report) => report,
                Err(e) => return Ok(failure(e.to_string())),
            };
            let now = tokio::time::Instant::now();
            if report.settled || now >= deadline {
                break report;
            }
            // Debriefs stop being waited for at a deadline no change marks: look again.
            let next = (deadline - now).min(Duration::from_secs(10));
            self.hub.changed_or(&p.game, version, next).await;
        };
        let (value, text) = report::render(&report, p.detail);
        Ok(structured(value, text))
    }

    #[tool(description = "The games on this server (no tokens).")]
    async fn list_games(
        &self,
        Parameters(NoParams {}): Parameters<NoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let games = self.hub.list();
        let text = if games.is_empty() {
            "No games.".to_string()
        } else {
            games
                .iter()
                .map(|g| {
                    let state = match (g.running, g.deciding) {
                        (false, _) => "over".to_string(),
                        (true, Some(p)) => format!("seat {p} to decide"),
                        (true, None) => "running".to_string(),
                    };
                    format!(
                        "{}: {} ({state}); kingdom {}",
                        g.game_id,
                        (0..g.names.len())
                            .map(|i| g.seat_display_name(i))
                            .collect::<Vec<_>>()
                            .join(", "),
                        g.kingdom.join(", ")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        Ok(structured(serde_json::json!({ "games": games }), text))
    }

    #[tool(
        description = "Read an Arena or official dominion.games game's agent transcript (plan, why, standing, read, reasoning, message, actions, evaluations, tool calls, and optional token/cost usage). Streamed chunks are assembled into clean turn-anchored blocks. view defaults to `notes` (strategic notes + reasoning + moves); use `thinking` for notes/reasoning only, `full` for everything, or `kinds` for an explicit list. While a game is running, seated players can only read their own seat."
    )]
    async fn game_transcript(
        &self,
        Parameters(p): Parameters<TranscriptParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut only_seat: Option<u8> = None;
        if !crate::arena::is_official(&p.game) {
            let meta = match self.hub.meta(&p.game) {
                Ok(m) => m,
                Err(e) => return Ok(failure(e.to_string())),
            };
            let token_seat = p
                .token
                .as_deref()
                .and_then(|t| self.hub.find(t).ok())
                .filter(|s| s.game == p.game);
            let joined_seat = self.joined().clone().filter(|s| s.game == p.game);
            let ident = self.ident().ok();
            let owned_seats: Vec<u8> = ident
                .as_ref()
                .map(|i| {
                    self.hub
                        .owned_in(&p.game, &i.user)
                        .into_iter()
                        .map(|s| s.seat.0)
                        .collect()
                })
                .unwrap_or_default();
            let is_host = ident
                .as_ref()
                .is_some_and(|i| meta.host.as_deref() == Some(i.user.as_str()));
            let player_seat = token_seat
                .as_ref()
                .or(joined_seat.as_ref())
                .map(|s| s.seat.0)
                .or_else(|| (owned_seats.len() == 1).then(|| owned_seats[0]));
            let allowed =
                meta.watchable || is_host || player_seat.is_some() || !owned_seats.is_empty();
            if !allowed {
                return Ok(failure(format!("game {} is private", p.game)));
            }
            let running = !self.hub.list_of(Some(&p.game), true).is_empty();
            if running && (player_seat.is_some() || !owned_seats.is_empty()) {
                if let Some(req_seat) = p.seat {
                    let permitted =
                        player_seat == Some(req_seat) || owned_seats.contains(&req_seat);
                    if !permitted {
                        return Ok(failure(
                            "while a game is running, a player can only read their own seat's transcript",
                        ));
                    }
                    only_seat = Some(req_seat);
                } else if let Some(s) = player_seat {
                    only_seat = Some(s);
                } else {
                    return Ok(failure(
                        "while a game is running, specify one of your own seats",
                    ));
                }
            }
        }
        if p.include_usage {
            self.arena.refresh_prices().await;
        }
        let db_notes = inspect::transcript_db_notes_only(&p);
        let prices = p.include_usage.then(|| self.arena.prices.snapshot());
        let mut cursor = p.after;
        let mut all_entries = Vec::new();
        let mut more_pages = false;
        const MAX_PAGES: usize = 50;
        for _ in 0..MAX_PAGES {
            let mut page = match self.arena.transcript(&p.game, cursor, db_notes) {
                Ok(page) => page,
                Err(e) => return Ok(failure(e.to_string())),
            };
            if let Some(prices) = &prices {
                prices.price(&mut page);
            }
            let batch_empty = page.entries.is_empty();
            cursor = page.next;
            more_pages = page.more;
            all_entries.extend(page.entries);
            if !more_pages || batch_empty {
                break;
            }
        }
        let (value, text) =
            inspect::render_transcript(&p.game, &all_entries, &p, cursor, more_pages, only_seat);
        Ok(structured(value, text))
    }

    #[tool(
        description = "Inspect a game's live or final board state, or jump to any `step` in a finished game's replay (returns the board, zones, Supply, spectator table/VP breakdown, and the replay's turn-to-step map). Pass `as_seat` to see only what that seat knows. Players in a running game must use `state`/`view` instead."
    )]
    async fn game_watch(
        &self,
        Parameters(p): Parameters<WatchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let from = p.log_from.unwrap_or(0);
        let ident = self.ident().ok();
        let watched = if let Some(step) = p.step {
            match self.hub.replay_view(&p.game, step, from, p.as_seat) {
                Ok(v) => v,
                Err(e) => return Ok(failure(e.to_string())),
            }
        } else {
            let held = ident
                .as_ref()
                .filter(|_| p.as_seat.is_some())
                .and_then(|i| self.hub.held_seat(&p.game, &i.user, p.as_seat));
            if let Some(seat) = held {
                match self.hub.held_view(&p.game, seat, from) {
                    Ok(v) => v,
                    Err(e) => return Ok(failure(e.to_string())),
                }
            } else {
                let watched = match self.hub.watch_view(&p.game, from, p.as_seat) {
                    Ok(v) => v,
                    Err(e) => return Ok(failure(e.to_string())),
                };
                let joined_here = self.joined().as_ref().is_some_and(|s| s.game == p.game);
                let owns_here = ident
                    .as_ref()
                    .is_some_and(|i| !self.hub.owned_in(&p.game, &i.user).is_empty());
                if watched.view.game.running && (joined_here || owns_here) {
                    return Ok(failure(
                        "players must use their seat view while the game is running",
                    ));
                }
                watched
            }
        };
        let (value, text) = inspect::render_watch(&watched);
        Ok(structured(value, text))
    }

    #[tool(
        description = "Read a finished game's full recorded `dominion/events@1` stream (every draw, shuffle, play, buy, gain, trash, pass, VP/coffers/debt change). `mode` defaults to `turns` (compact per-turn digest); use `summary` for filtered events without ask/answer/phase boilerplate, `full` for raw events, or `types` for explicit event types. Filter by `turn_from`, `turn_to`, `player`, and paginate with `offset`/`limit`."
    )]
    async fn game_recording(
        &self,
        Parameters(p): Parameters<RecordingParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let meta = match self.hub.meta(&p.game) {
            Ok(m) => m,
            Err(e) => return Ok(failure(e.to_string())),
        };
        let token_ok = p
            .token
            .as_deref()
            .and_then(|t| self.hub.find(t).ok())
            .is_some_and(|s| s.game == p.game);
        let joined_ok = self.joined().as_ref().is_some_and(|s| s.game == p.game);
        let ident_ok = self.ident().ok().is_some_and(|i| {
            meta.host.as_deref() == Some(i.user.as_str())
                || meta
                    .owners
                    .iter()
                    .any(|o| o.as_deref() == Some(i.user.as_str()))
        });
        if !(meta.watchable || token_ok || joined_ok || ident_ok) {
            return Ok(failure(format!("game {} is private", p.game)));
        }
        let (encoding, bytes) = match self.hub.recording(&p.game) {
            Ok(r) => r,
            Err(e) => return Ok(failure(e.to_string())),
        };
        match inspect::render_recording(&p.game, encoding, &bytes, &p) {
            Ok((value, text)) => Ok(structured(value, text)),
            Err(e) => Ok(failure(e)),
        }
    }

    #[tool(
        description = "Search and paginate finished games (Arena and dominion.games) with results, ratings, kingdoms, seeds, and model token/cost usage. Filter by `user`, `player`, `q` (player/card substring), `vs`/`vs_model`, `venue`, `rated`, `voided`, and paginate with `before`/`after_id`/`limit`."
    )]
    async fn game_history(
        &self,
        Parameters(p): Parameters<HistoryParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.arena.refresh_prices().await;
        match self.arena.history(&p.into_query()) {
            Ok(h) => {
                let (value, text) = browse::render_history(&h);
                Ok(structured(value, text))
            }
            Err(e) => Ok(failure(e.to_string())),
        }
    }

    #[tool(
        description = "Get an Arena leaderboard of rated players, best first. Each card pool has ratings of its own. Use its leaderboard ID as `pool` (default `wide`). Filter with `only` (`people`, `machines`, `agents`, `bots`), `limit` and `offset`. Provisional players follow ranked players. Set `include_hidden` for hidden accounts and `include_superseded` for superseded models."
    )]
    async fn leaderboard(
        &self,
        Parameters(p): Parameters<LeaderboardParams>,
    ) -> Result<CallToolResult, ErrorData> {
        match self.arena.leaderboard(&p.into_query()) {
            Ok(board) => {
                let (value, text) = browse::render_leaderboard(&board);
                Ok(structured(value, text))
            }
            Err(e) => Ok(failure(e.to_string())),
        }
    }

    #[tool(
        description = "Start a round robin of coached series. Give 3 to 16 distinct contestants as in create_series. Each pair meets once on both coaches' kingdoms, picker second. Settings include gamesPerMeeting (even, default 2), scoutSeconds (extra on the first pick after the opening round, default 300), pickSeconds, respondSeconds, warningSeconds, clock, sets, chooseOpening and downtime (coaches are woken during games and byes to watch and plan, default true). Coaches can scout all earlier event rounds. Requires permission to seat the server's agents. Follow with round_robin."
    )]
    async fn create_round_robin(
        &self,
        Parameters(req): Parameters<NewRoundRobin>,
    ) -> Result<CallToolResult, ErrorData> {
        let made = self.ident().and_then(|who| {
            self.arena
                .create_round_robin(&who, &req)
                .map_err(|e| e.to_string())
        });
        Ok(shown(made, browse::render_round_robin))
    }

    #[tool(
        description = "Show a round robin by id with standings, byes and the schedule of meetings. Pass a meeting's id to series for its games and coaching. Omit id for active and recent round robins."
    )]
    async fn round_robin(
        &self,
        Parameters(p): Parameters<RoundRobinParams>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(match &p.id {
            Some(id) => shown(
                self.arena.round_robin(self.ident().ok().as_ref(), id),
                browse::render_round_robin,
            ),
            None => shown(self.arena.round_robin_list(), browse::render_round_robins),
        })
    }

    #[tool(
        description = "Cancel a running round robin and its unfinished meetings. Completed meetings keep their series ratings. For its host or an admin."
    )]
    async fn cancel_round_robin(
        &self,
        Parameters(p): Parameters<CancelRoundRobinParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let ended = self.ident().and_then(|who| {
            self.arena
                .cancel_round_robin(&who, &p.id)
                .map_err(|e| e.to_string())
        });
        Ok(shown(ended, browse::render_round_robin))
    }

    #[tool(
        description = "Start a coached series between two of the server's agents: `contestants` are two of {player, coach?, uncoached?}, `player` and `coach` being agent names (a player coaches itself unless `coach` names another, or `uncoached`). Each round is two games at once, one on the kingdom each side's coach chose, where the chooser goes second; coaches review the series and brief their players. `settings` has minGames (6), winBy (2), maxGames (12), pickSeconds (600), respondSeconds (300), warningSeconds (60), clock, sets, chooseOpening and downtime (true: coaches are woken while games are played to watch and plan). Requires an account that may seat the server's agents. Follow it with `series`."
    )]
    async fn create_series(
        &self,
        Parameters(req): Parameters<NewSeries>,
    ) -> Result<CallToolResult, ErrorData> {
        let made = (self.ident())
            .and_then(|who| (self.arena.create_series(&who, &req)).map_err(|e| e.to_string()));
        Ok(shown(made, browse::render_series))
    }

    #[tool(
        description = "Read a coached series by `id`: score, stage, and each round's kingdoms, openings, games, coaches' reasons, briefs, debriefs and notebooks (a round's words once it is over). Without `id`, list the series being played and the latest that ended. Its games work with game_report, game_transcript and game_watch."
    )]
    async fn series(
        &self,
        Parameters(p): Parameters<SeriesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(match &p.id {
            Some(id) => {
                let view = self.arena.series(self.ident().ok().as_ref(), id);
                shown(view, browse::render_series)
            }
            None => shown(self.arena.series_list(), browse::render_series_list),
        })
    }

    #[tool(
        description = "Coached series' own ratings, best first: each player with each coach it has had, over whole series."
    )]
    async fn series_leaderboard(&self) -> Result<CallToolResult, ErrorData> {
        Ok(shown(
            self.arena.series_leaderboard(),
            browse::render_series_leaderboard,
        ))
    }

    #[tool(
        description = "End a running coached series, unrated, with the games it is playing. For its host or an admin."
    )]
    async fn cancel_series(
        &self,
        Parameters(p): Parameters<CancelSeriesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let ended = (self.ident())
            .and_then(|who| (self.arena.cancel_series(&who, &p.id)).map_err(|e| e.to_string()));
        Ok(shown(ended, browse::render_series))
    }

    #[tool(
        description = "Show or hide one account on the shared Arena leaderboard without changing games or ratings. Requires an admin's Arena session as the HTTP bearer token on this request."
    )]
    async fn set_leaderboard_visibility(
        &self,
        Parameters(change): Parameters<LeaderboardVisibility>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ident = match self.admin_session(&context) {
            Ok(ident) => ident,
            Err(e) => return Ok(failure(e)),
        };
        match self.arena.set_leaderboard_visibility(&ident, &change) {
            Ok(()) => {
                let state = if change.visible { "visible" } else { "hidden" };
                Ok(structured(
                    serde_json::json!(change),
                    format!("{} is {state} on the leaderboard.", change.name),
                ))
            }
            Err(e) => Ok(failure(e.to_string())),
        }
    }

    #[tool(
        description = "Set the cards one of the server's agents (house agents, e.g. \"TGG Search\") doesn't play: `excluded` lists Kingdom piles, landscapes and whole sets (e.g. [\"Arcana\"], later cards of the set included) and replaces its last list; [] lets it play every card. Games with the agent are never dealt them, and one that asks for them is refused. Running games go on. lobby_state shows each agent's list. Requires an admin's Arena session as the HTTP bearer token on this request."
    )]
    async fn set_agent_cards(
        &self,
        Parameters(change): Parameters<AgentCards>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ident = match self.admin_session(&context) {
            Ok(ident) => ident,
            Err(e) => return Ok(failure(e)),
        };
        match self.arena.set_agent_cards(&ident, &change) {
            Ok(kept) => {
                let text = match kept.excluded.is_empty() {
                    true => format!("{} plays every card.", kept.agent),
                    false => format!("{} doesn't play {}.", kept.agent, kept.excluded.join(", ")),
                };
                Ok(structured(serde_json::json!(kept), text))
            }
            Err(e) => Ok(failure(e.to_string())),
        }
    }

    #[tool(
        description = "Get a player, bot, or house agent's profile (rating, record, model info, recent games). Set `official: true` to look up a `dominion.games` player instead."
    )]
    async fn player_profile(
        &self,
        Parameters(p): Parameters<ProfileParams>,
    ) -> Result<CallToolResult, ErrorData> {
        if p.official {
            match self.arena.official_player(&p.name) {
                Ok(pl) => {
                    let (value, text) = browse::render_official_player(&pl);
                    Ok(structured(value, text))
                }
                Err(e) => Ok(failure(e.to_string())),
            }
        } else {
            match self.arena.profile(&p.name) {
                Ok(profile) => {
                    let (value, text) = browse::render_profile(&profile, &self.arena.card_pools());
                    Ok(structured(value, text))
                }
                Err(e) => Ok(failure(e.to_string())),
            }
        }
    }

    #[tool(
        description = "Get an Arena player's head-to-head win/loss/tie record against every opponent (optionally filtered by `venue` and `rated`). matchup_stats goes deeper into one of them."
    )]
    async fn head_to_head(
        &self,
        Parameters(p): Parameters<HeadToHeadParams>,
    ) -> Result<CallToolResult, ErrorData> {
        match self.arena.head_to_head(&p.name, &p.query()) {
            Ok(h2h) => {
                let (value, text) = browse::render_head_to_head(&p.name, &h2h);
                Ok(structured(value, text))
            }
            Err(e) => Ok(failure(e.to_string())),
        }
    }

    #[tool(
        description = "Server-wide Dominion analytics: game shape (turns, VP, 3-pile/Province/resign rates, seat advantage), playstyle metrics, player comparison table, card buy/win/lift stats, board tags, and model token/cost usage. Filter by `venue`, `rated`, `players`, `tags` (e.g. `[\"trashing\",\"!curser\"]`), and `cards` (e.g. `[\"Chapel\",\"!Witch\"]`)."
    )]
    async fn global_stats(
        &self,
        Parameters(p): Parameters<GlobalStatsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        if let Err(e) = self.arena.may_stats(self.peer()) {
            return Ok(failure(e.to_string()));
        }
        self.arena.refresh_prices().await;
        match self.arena.global_stats(&p.query()) {
            Ok(stats) => {
                let (value, text) = browse::render_global_stats(&stats, p.top_cards);
                Ok(structured(value, text))
            }
            Err(e) => Ok(failure(e.to_string())),
        }
    }

    #[tool(
        description = "Deep statistics for one Arena player/agent (or a `dominion.games` player when `official: true`): win/loss/margin/seat-order breakdown, playstyle vs. field, card-by-card buy and win rates, board tags, and token usage."
    )]
    async fn player_stats(
        &self,
        Parameters(p): Parameters<PlayerStatsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        if let Err(e) = self.arena.may_stats(self.peer()) {
            return Ok(failure(e.to_string()));
        }
        self.arena.refresh_prices().await;
        let query = p.query();
        let res = if p.official {
            self.arena.official_player_stats(&p.name, &query)
        } else {
            self.arena.player_stats(&p.name, &query)
        };
        match res {
            Ok(stats) => {
                let (value, text) = browse::render_player_stats(&stats, p.top_cards);
                Ok(structured(value, text))
            }
            Err(e) => Ok(failure(e.to_string())),
        }
    }

    #[tool(
        description = "Statistics of one player's games against one opponent (`vs`, a `head_to_head` matchup's key; `vs_model` narrows it to one model, as head_to_head lists agents per model): record with a 95% interval and binomial p-value against an even matchup, score vs what pre-game ratings expected, VP margins, seat order, record by game length and ending, every game in order, playstyle side by side, and per kingdom card the player's score with it on the board and how each side bought it. Same filters as player_stats."
    )]
    async fn matchup_stats(
        &self,
        Parameters(p): Parameters<MatchupStatsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        if let Err(e) = self.arena.may_stats(self.peer()) {
            return Ok(failure(e.to_string()));
        }
        self.arena.refresh_prices().await;
        let query = p.query();
        let res = if p.official {
            self.arena.official_player_stats(&p.name, &query)
        } else {
            self.arena.player_stats(&p.name, &query)
        };
        match res {
            Ok(stats) => {
                let (value, text) = browse::render_matchup_stats(&stats, p.top_cards);
                Ok(structured(value, text))
            }
            Err(e) => Ok(failure(e.to_string())),
        }
    }

    #[tool(
        description = "dominion.games' own leaderboard for one rating type (`rating_type`: `2p` default, `3p`, `2p-blitz`, `3p-blitz`), best first, as read through this server's official accounts: rank, level and its change since the last rating period, skill and deviation, games and W-L-T, and which players are this server's accounts. Filter by `name` (substring), page with `offset`/`limit` (default 50); `total` counts the matches. Fails when no official account is connected."
    )]
    pub(crate) async fn official_leaderboard(
        &self,
        Parameters(p): Parameters<OfficialLeaderboardParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let Some(ratings) = self.arena.official_ratings() else {
            return Ok(failure("this server hosts no dominion.games account"));
        };
        match ratings.leaderboard(p.rating_type.into()).await {
            Ok(board) => {
                let (value, text) = browse::render_official_leaderboard(&board, &p);
                Ok(structured(value, text))
            }
            Err(e) => Ok(failure(e)),
        }
    }

    #[tool(
        description = "A hosted official account's rating on dominion.games for one rating type (`rating_type`: `2p` default, `3p`, `2p-blitz`, `3p-blitz`), as its player page shows it: level (provisional while the open rating period has results), skill, deviation, rank, W-L-T, bests and streaks, the open period, the rating history and recent games with their levels and expected scores. `account` is the account's id or dominion.games name (default: the primary account); an unknown one lists them. For any other dominion.games player use player_profile or player_stats with `official: true`."
    )]
    pub(crate) async fn official_rating(
        &self,
        Parameters(p): Parameters<OfficialRatingParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let Some(ratings) = self.arena.official_ratings() else {
            return Ok(failure("this server hosts no dominion.games account"));
        };
        match ratings
            .rating(p.account.as_deref(), p.rating_type.into())
            .await
        {
            Ok(rating) => {
                let (value, text) = browse::render_official_rating(&rating);
                Ok(structured(value, text))
            }
            Err(e) => Ok(failure(e)),
        }
    }

    #[tool(
        description = "Search and filter the full Dominion card and landscape catalog by substring (`query` in name/text), `set`, `card_type`, exact coin `cost`, `kingdom_only`, or `landscapes_only`."
    )]
    async fn list_cards(
        &self,
        Parameters(p): Parameters<ListCardsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (value, text) = browse::render_card_catalog(&p);
        Ok(structured(value, text))
    }

    #[tool(
        description = "Deal a random Dominion kingdom and landscapes matching the given constraints (`players`, `sets`, `kingdom`, `from_sets`, `removed_from`, `landscapes`, `slots`, `banned`, `featured`, `seed`) without creating a game. Cards removed in second editions are dealt only from the sets in `removed_from`. `featured` is {preset?, cards?, kingdom?, landscapes?}: up to `kingdom` (default 3) Kingdom piles and `landscapes` (default 1) landscapes are dealt from `cards` (card or set names) first; `preset` names a pool with its own cards and counts, e.g. \"Arcana Preview\"."
    )]
    async fn deal_kingdom(
        &self,
        Parameters(p): Parameters<DealRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        if let Err(e) = self.arena.may_deal(self.peer()) {
            return Ok(failure(e.to_string()));
        }
        match crate::hub::deal(&p) {
            Ok(dealt) => {
                let (value, text) = browse::render_dealt(&dealt);
                Ok(structured(value, text))
            }
            Err(e) => Ok(failure(e.to_string())),
        }
    }

    #[tool(
        description = "Test a Dominion ruling: stage a position (each player's hand, deck, discard, cards in play, mats and tokens, the trash, how many cards piles have left, whose turn and phase), play steps from it as any seat, and check what should then be so. Returns the log of each step, the whole table afterwards (hidden cards too), the open question with its options, and whether every `expect` held: result is passed, failed, stopped (a step couldn't be done), engine_error or unchecked. Creates no game and keeps nothing: to explore, run it again with more steps; the same scenario always plays out the same. Example: {\"p1\": {\"hand\": [\"Militia\"]}, \"p2\": {\"hand\": [\"Moat\", \"Copper x4\"]}, \"steps\": [{\"do\": \"p1: play Militia\", \"expect\": {\"asked\": \"p2\", \"offers\": [\"Moat\"]}}, {\"do\": \"p2: pick Moat\", \"expect\": {\"coins\": 2, \"p2\": {\"hand_size\": 5}}}]}. Take what you expect from the card's text and official rulings, not from what this returns."
    )]
    async fn run_scenario(
        &self,
        Parameters(p): Parameters<crate::scenario::Scenario>,
    ) -> Result<CallToolResult, ErrorData> {
        if let Err(e) = self.arena.may_run_scenario(self.peer()) {
            return Ok(failure(e.to_string()));
        }
        // The rest of the blocking pool stays free for people's games.
        static RUNNING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
        let _running = RUNNING.acquire().await.expect("never closed");
        Ok(match p.run() {
            Ok(report) => structured(serde_json::to_value(&report).unwrap(), report.text()),
            Err(e) => failure(e),
        })
    }

    #[tool(
        description = "Full server and lobby snapshot: online count, open tables, available house agent profiles and models, players' connected bots, connected official dominion.games accounts, automatch queue status, and banned/allowed card lists."
    )]
    async fn lobby_state(
        &self,
        Parameters(NoParams {}): Parameters<NoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let ident = self.ident().ok();
        let lobby = self.arena.lobby(ident.as_ref());
        let banned = self.arena.banned_cards(ident.as_ref());
        let allowed = self.arena.allowed_cards(ident.as_ref());
        let (value, text) = browse::render_lobby(&lobby, &banned, &allowed);
        Ok(structured(value, text))
    }

    #[tool(
        description = "Get the signed-in account's info (`me`) and its active or recent games (with seat numbers and seat tokens)."
    )]
    async fn my_games(
        &self,
        Parameters(NoParams {}): Parameters<NoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let ident = match self.ident() {
            Ok(i) => i,
            Err(e) => return Ok(failure(e)),
        };
        let me = match self.arena.me(&ident) {
            Ok(m) => m,
            Err(e) => return Ok(failure(e.to_string())),
        };
        let games = self.hub.seats_of(&ident.user, Duration::from_secs(3600));
        let (value, text) = browse::render_my_games(&me, &games);
        Ok(structured(value, text))
    }

    #[tool(description = "Inspect a specific lobby table's rules, seats, spectators, and status.")]
    async fn table_info(
        &self,
        Parameters(p): Parameters<TableInfoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        match self.arena.table(&p.table_id) {
            Ok(table) => {
                let (value, text) = browse::render_table_info(&table);
                Ok(structured(value, text))
            }
            Err(e) => Ok(failure(e.to_string())),
        }
    }

    #[tool(
        description = "Read chat messages from a channel (`lobby`, `table-<id>`, or `game-<id>`) after message `seq`."
    )]
    async fn chat_log(
        &self,
        Parameters(p): Parameters<ChatLogParams>,
    ) -> Result<CallToolResult, ErrorData> {
        if let Some(game) = p.channel.strip_prefix("game-") {
            let meta = match self.hub.meta(game) {
                Ok(m) => m,
                Err(e) => return Ok(failure(e.to_string())),
            };
            if !meta.watchable {
                let token_ok = p
                    .token
                    .as_deref()
                    .and_then(|t| self.hub.find(t).ok())
                    .is_some_and(|s| s.game == game);
                let joined_ok = self.joined().as_ref().is_some_and(|s| s.game == game);
                let ident_ok = self.ident().ok().is_some_and(|i| {
                    meta.host.as_deref() == Some(i.user.as_str())
                        || meta
                            .owners
                            .iter()
                            .any(|o| o.as_deref() == Some(i.user.as_str()))
                });
                if !(token_ok || joined_ok || ident_ok) {
                    return Ok(failure(format!("game {game} is private")));
                }
            }
        }
        let log = self.arena.chat_log(&p.channel, p.after);
        let (value, text) = browse::render_chat(&p.channel, &log);
        Ok(structured(value, text))
    }

    #[tool(
        description = "Send a chat message to `lobby`, `table-<id>`, or `game-<id>`. Requires signing in (or a seat token / joined seat for a game channel)."
    )]
    async fn send_chat(
        &self,
        Parameters(p): Parameters<SendChatParams>,
    ) -> Result<CallToolResult, ErrorData> {
        match p.channel.strip_prefix("game-") {
            None => {
                let ident = match self.ident() {
                    Ok(i) => i,
                    Err(e) => return Ok(failure(e)),
                };
                if let Err(e) = self.arena.say(&ident, &p.channel, &p.text) {
                    return Ok(failure(e.to_string()));
                }
            }
            Some(game) => {
                let seat = p
                    .token
                    .as_deref()
                    .and_then(|t| self.hub.find(t).ok())
                    .filter(|s| s.game == game)
                    .or_else(|| self.joined().clone().filter(|s| s.game == game));
                if let Some(seat) = seat {
                    let who = format!("{game}/{}", seat.seat.0);
                    let name = match self.hub.seat_name(&seat) {
                        Ok(n) => n,
                        Err(e) => return Ok(failure(e.to_string())),
                    };
                    if let Err(e) =
                        self.arena
                            .say_in_game(game, &who, &name, ChatKind::Player, &p.text)
                    {
                        return Ok(failure(e.to_string()));
                    }
                } else {
                    let ident = match self.ident() {
                        Ok(i) => i,
                        Err(e) => return Ok(failure(e)),
                    };
                    let watchable = match self.hub.meta(game) {
                        Ok(m) => m.watchable,
                        Err(e) => return Ok(failure(e.to_string())),
                    };
                    if !watchable {
                        return Ok(failure(format!("game {game} is private")));
                    }
                    let name = match self.arena.name_of(&ident) {
                        Ok(n) => n,
                        Err(e) => return Ok(failure(e.to_string())),
                    };
                    if let Err(e) =
                        self.arena
                            .say_in_game(game, &ident.user, &name, ChatKind::Watcher, &p.text)
                    {
                        return Ok(failure(e.to_string()));
                    }
                }
            }
        }
        Ok(structured(
            serde_json::json!({ "channel": p.channel, "sent": true }),
            format!("Sent message to {}.", p.channel),
        ))
    }
}

#[tool_handler(
    name = "dominion",
    instructions = "Play Dominion through dominion/play@1 (agent-view@2) or inspect Arena games, transcripts, replays, history, profiles, and stats. For play: call state to orient; new_game joins seat 0 and returns seat tokens (bots defaults to 0); join_game or pass token to state/step/wait. Loop: read view, step with decision/indices/expect (or name when nameAny); call wait when decision is null; stop when view.game.running is false. state refreshes the full view; cards looks up card text/costs; log/turns reread visible game history; resign gives up your seat. Legacy view/answer/wait_for_decision/card/create_game/steps remain available. For lobby play: sign_in, then find_match or list_tables/join_table/table_info/lobby_state/my_games; chat_log and send_chat read/write lobby or game chat. For analysis and exploration: game_report gives setup, turns, decks, briefs and debriefs; game_transcript reads agent reasoning/plan/why/standing/read notes and token usage; game_watch inspects live or replay board states at any step; game_recording reads a finished game's events@1 stream by turn or event; game_history, leaderboard, player_profile, head_to_head, matchup_stats, global_stats, and player_stats query Arena and dominion.games records; create_round_robin, round_robin and cancel_round_robin manage round robins of coached series; create_series, series, series_leaderboard and cancel_series run and read coached series, matches in which agents' coaches choose the kingdoms and brief their players; official_leaderboard and official_rating read dominion.games' own leaderboard and this server's official accounts' ratings; list_cards searches the card/landscape catalog; deal_kingdom deals random kingdoms. To test a ruling, run_scenario stages any position, plays steps from it and returns the whole resulting table; it needs no account and creates no game."
)]
impl ServerHandler for Session {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let tool = request.name.to_string();
        let session = Self {
            clock_cues: play::show_clock_cues(&context.meta),
            note_cues: play::show_note_cues(&context.meta),
            prompts_seen: play::prompts_seen(&context.meta),
            ..self.clone()
        };
        answered(
            &tool,
            crate::blocking::drive(async move {
                if let Some(parts) = context.extensions.get::<Parts>() {
                    session.greet(parts);
                }
                Self::tool_router()
                    .call(ToolCallContext::new(&session, request, context))
                    .await
            }),
        )
        .await
    }
}

/// Runs a tool call. rmcp leaves a request whose handler panics unanswered, so a panic
/// becomes an error result.
async fn answered(
    tool: &str,
    call: impl Future<Output = Result<CallToolResponse, ErrorData>>,
) -> Result<CallToolResponse, ErrorData> {
    match AssertUnwindSafe(call).catch_unwind().await {
        Ok(result) => result,
        Err(panic) => Ok(failure(format!(
            "{tool} failed inside the server ({}). This is a bug in the server",
            panic_message(&*panic)
        ))
        .into()),
    }
}

pub(crate) fn tool_definition(name: &str) -> Option<rmcp::model::Tool> {
    Session::tool_router().get(name).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answer_documents_the_way_argument() {
        let router = Session::tool_router();
        let tool = router.get("answer").unwrap();
        assert!(tool.description.as_deref().unwrap().contains("`way`"));
        let way = &tool.input_schema["properties"]["way"];
        assert!(
            way["description"].as_str().unwrap().contains("\"none\""),
            "{way}"
        );
    }

    #[tokio::test]
    async fn a_join_holds_presence_until_the_session_is_dropped() {
        let hub = Arc::new(Hub::default());
        let game = hub
            .create(&crate::hub::NewGame {
                players: 2,
                ..Default::default()
            })
            .unwrap();
        let arena = Arena::open(hub.clone(), Default::default()).unwrap();
        let session = Session::new(arena, Duration::from_secs(60), false);
        let joined = session
            .join_game(Parameters(JoinParams {
                game: None,
                game_id: Some(game.game_id.clone()),
                token: game.seats[0].token.clone(),
            }))
            .await
            .unwrap();
        assert_ne!(joined.is_error, Some(true));
        let seat = Seat {
            game: game.game_id.clone(),
            seat: PlayerId(0),
            model: false,
        };
        hub.forget_last_call(&seat);
        assert!(hub.seat_view(&seat, None).unwrap().meta.connected[0]);
        let connection = Arc::downgrade(&session.connection);
        assert!(session.connection.lock().unwrap().is_some());
        let clone = session.clone();
        drop(session);
        assert!(connection.upgrade().is_some());
        drop(clone);
        assert!(connection.upgrade().is_none());
        hub.forget_last_call(&seat);
        assert!(!hub.seat_view(&seat, None).unwrap().meta.connected[0]);
    }

    #[tokio::test]
    async fn a_tool_call_that_panics_is_answered_with_an_error() {
        let answer = answered("view", async { panic!("boom") }).await;
        let Ok(CallToolResponse::Complete(result)) = answer else {
            panic!("{answer:?}");
        };
        assert_eq!(result.is_error, Some(true));
        let text = result.content[0].as_text().unwrap().text.clone();
        assert_eq!(
            text,
            "view failed inside the server (boom). This is a bug in the server"
        );
    }

    #[tokio::test]
    async fn the_model_attached_to_a_seat_advises_its_player_and_answers_nothing() {
        use crate::hub::{Meta, NewGame};
        use dominion_protocol::api::{ModelAction, ModelRequest};
        let hub = Arc::new(Hub::default());
        let config = crate::hub::config(&NewGame {
            players: 2,
            kingdom: vec!["Village".into()],
            seed: Some(1),
            ..Default::default()
        })
        .unwrap();
        let meta = Meta {
            owners: vec![Some("ann".into()), Some("bo".into())],
            ..Default::default()
        };
        let game = hub.host(config, vec!["Ann".into(), "Bo".into()], meta);
        let game = game.unwrap();
        let id = game.game_id.clone();
        let person = (game.seats.iter())
            .map(|s| hub.find(&s.token).unwrap())
            .find(|s| hub.view(s).unwrap().0.decision.is_some())
            .unwrap();
        let who = ["ann", "bo"][person.seat.index()];
        let model = ("u-astra".to_string(), "Astra".to_string());
        hub.attach_model(&id, person.seat.0, who, model, Default::default())
            .unwrap();
        let token = Some(hub.attached().remove(0).0.token);
        let arena = Arena::open(hub.clone(), Default::default()).unwrap();
        let session = Session::new(arena, Duration::from_secs(60), false);
        let text = |result: &CallToolResult| match result.content.first() {
            Some(ContentBlock::Text(content)) => content.text.clone(),
            _ => String::new(),
        };

        let params = play::StateParams {
            token: token.clone(),
        };
        let state = session.state(Parameters(params)).await.unwrap();
        assert!(
            text(&state).contains("No note is wanted now"),
            "{}",
            text(&state)
        );
        let decision = hub.view(&person).unwrap().0.decision.unwrap();
        let step = play::StepParams {
            token: token.clone(),
            decision: decision.id.clone(),
            indices: Some(vec![i64::from(decision.options[0].index)]),
            name: None,
            expect: None,
            way: None,
            then_play: None,
            then: None,
            timeout_s: Some(0),
            why: None,
            plan: None,
            standing: None,
            read: None,
        };
        let refused = session.step(Parameters(step)).await.unwrap();
        assert_eq!(refused.is_error, Some(true));
        assert!(text(&refused).contains("you are advising them"));
        assert!(hub.meta(&id).unwrap().remote_agents.iter().all(|a| !a));
        assert_eq!(
            hub.view(&person).unwrap().0.decision.unwrap().id,
            decision.id
        );

        let request = ModelRequest {
            game: id.clone(),
            seat: person.seat.0,
            action: ModelAction::Request,
        };
        hub.model_action(&id, who, None, &request).unwrap();
        let wait = play::WaitParams {
            token: token.clone(),
            timeout_s: Some(1),
        };
        let waited = session.wait(Parameters(wait)).await.unwrap();
        assert!(text(&waited).contains("ADVICE WANTED"), "{}", text(&waited));
        // An analyst beside the model writes with it, and settles nothing asked of it.
        let note = play::NoteParams {
            token: token.clone(),
            from: "Opening analyst".into(),
            text: "Open Militia.".into(),
        };
        let noted = session.note(Parameters(note)).await.unwrap();
        assert_ne!(noted.is_error, Some(true), "{}", text(&noted));
        let wait = play::WaitParams {
            token: token.clone(),
            timeout_s: Some(0),
        };
        let waited = session.wait(Parameters(wait)).await.unwrap();
        assert!(text(&waited).contains("ADVICE WANTED"), "{}", text(&waited));
        let advise = play::AdviseParams {
            token,
            text: "Village first.".into(),
            timeout_s: Some(0),
        };
        let advised = session.advise(Parameters(advise)).await.unwrap();
        assert!(text(&advised).contains("No note is wanted now"));
        let seat = hub.model_seats(&id, who, None, true).unwrap().remove(0);
        let notes: Vec<_> = (seat.notes.iter())
            .map(|n| (n.from.as_deref(), n.text.as_str()))
            .collect();
        assert_eq!(
            notes,
            [
                (Some("Opening analyst"), "Open Militia."),
                (None, "Village first.")
            ]
        );
    }

    #[test]
    fn expanded_mcp_tools_are_registered_without_changing_bridge_tools() {
        let router = Session::tool_router();
        for name in [
            "game_transcript",
            "game_watch",
            "game_recording",
            "game_history",
            "leaderboard",
            "set_leaderboard_visibility",
            "set_agent_cards",
            "create_round_robin",
            "round_robin",
            "cancel_round_robin",
            "create_series",
            "series",
            "series_leaderboard",
            "cancel_series",
            "player_profile",
            "head_to_head",
            "global_stats",
            "player_stats",
            "matchup_stats",
            "official_leaderboard",
            "official_rating",
            "list_cards",
            "deal_kingdom",
            "run_scenario",
            "lobby_state",
            "my_games",
            "table_info",
            "chat_log",
            "send_chat",
        ] {
            let tool = router
                .get(name)
                .unwrap_or_else(|| panic!("missing MCP tool {name}"));
            assert!(
                tool.description.as_deref().is_some_and(|d| !d.is_empty()),
                "empty description for {name}"
            );
        }
        assert_eq!(crate::harness::bridge::TOOLS.len(), 9);
    }

    #[tokio::test]
    async fn catalog_and_deal_kingdom_work() {
        let hub = Arc::new(Hub::default());
        let arena = Arena::open(hub, Default::default()).unwrap();
        let session = Session::new(arena, Duration::from_secs(60), false);

        let cards = session
            .list_cards(Parameters(ListCardsParams {
                query: Some("village".into()),
                set: Some("base".into()),
                card_type: Some("action".into()),
                cost: Some(3),
                kingdom_only: true,
                landscapes_only: false,
                include_removed: false,
                limit: Some(10),
            }))
            .await
            .unwrap();
        assert_ne!(cards.is_error, Some(true));
        let json = cards.structured_content.unwrap();
        let names: Vec<&str> = json["cards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"Village"), "{names:?}");

        let landscapes = session
            .list_cards(Parameters(ListCardsParams {
                query: Some("demand".into()),
                set: None,
                card_type: Some("event".into()),
                cost: Some(5),
                kingdom_only: false,
                landscapes_only: true,
                include_removed: false,
                limit: Some(10),
            }))
            .await
            .unwrap();
        assert_ne!(landscapes.is_error, Some(true));
        assert!(
            landscapes.structured_content.unwrap()["cards"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["name"] == "Demand")
        );

        let dealt = session
            .deal_kingdom(Parameters(DealRequest {
                players: 2,
                kingdom: vec!["Village".into(), "Smithy".into()],
                seed: Some(42),
                ..Default::default()
            }))
            .await
            .unwrap();
        assert_ne!(dealt.is_error, Some(true));
        let dealt_json = dealt.structured_content.unwrap();
        let kingdom: Vec<&str> = dealt_json["kingdom"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        assert_eq!(kingdom.len(), 10);
        assert!(kingdom.contains(&"Village"));
        assert!(kingdom.contains(&"Smithy"));
    }

    #[tokio::test]
    async fn watch_recording_and_private_guards_enforce_fairness() {
        let dir = tempfile::tempdir().unwrap();
        let (hub, _) = Hub::open(dir.path(), Duration::from_secs(60)).unwrap();
        let hub = Arc::new(hub);
        let arena = Arena::open(hub.clone(), Default::default()).unwrap();
        let watcher = Session::new(arena.clone(), Duration::from_secs(60), false);
        let player = Session::new(arena.clone(), Duration::from_secs(60), false);

        // Public game with undo off so recording is immediately available on game end.
        let config = crate::hub::config(&crate::hub::NewGame {
            players: 2,
            kingdom: vec!["Village".into()],
            seed: Some(7),
            ..Default::default()
        })
        .unwrap();
        let created = hub
            .host(
                config,
                vec!["Ann".into(), "Bo".into()],
                crate::hub::Meta {
                    watchable: true,
                    undo: dominion_protocol::lobby::UndoRule::Off,
                    ..Default::default()
                },
            )
            .unwrap();
        let game = created.game_id.clone();

        // Spectator can watch live game; joined player cannot peek via game_watch.
        let live_watch = watcher
            .game_watch(Parameters(WatchParams {
                game: game.clone(),
                step: None,
                as_seat: None,
                log_from: None,
            }))
            .await
            .unwrap();
        assert_ne!(live_watch.is_error, Some(true));

        let joined = player
            .join_game(Parameters(JoinParams {
                game: Some(game.clone()),
                game_id: None,
                token: created.seats[0].token.clone(),
            }))
            .await
            .unwrap();
        assert_ne!(joined.is_error, Some(true));

        let player_peek = player
            .game_watch(Parameters(WatchParams {
                game: game.clone(),
                step: None,
                as_seat: None,
                log_from: None,
            }))
            .await
            .unwrap();
        assert_eq!(player_peek.is_error, Some(true));

        // Recording is refused while running.
        let live_rec = watcher
            .game_recording(Parameters(RecordingParams {
                game: game.clone(),
                mode: inspect::RecordingMode::Turns,
                turn_from: None,
                turn_to: None,
                player: None,
                types: None,
                offset: 0,
                limit: None,
                token: None,
            }))
            .await
            .unwrap();
        assert_eq!(live_rec.is_error, Some(true));

        // Resign so the game ends.
        let resigned = player
            .resign(Parameters(ResignParams {
                token: None,
                why: Some("testing".into()),
                format: Format::Text,
            }))
            .await
            .unwrap();
        assert_ne!(resigned.is_error, Some(true));

        // Replay watch at step 0 and recording both succeed once finished.
        let replay = watcher
            .game_watch(Parameters(WatchParams {
                game: game.clone(),
                step: Some(0),
                as_seat: None,
                log_from: None,
            }))
            .await
            .unwrap();
        assert_ne!(replay.is_error, Some(true));
        assert!(replay.structured_content.unwrap()["replay"].is_object());

        let rec_turns = watcher
            .game_recording(Parameters(RecordingParams {
                game: game.clone(),
                mode: inspect::RecordingMode::Turns,
                turn_from: Some(1),
                turn_to: Some(2),
                player: None,
                types: None,
                offset: 0,
                limit: None,
                token: None,
            }))
            .await
            .unwrap();
        assert_ne!(rec_turns.is_error, Some(true));
        let rec_json = rec_turns.structured_content.unwrap();
        assert_eq!(rec_json["game"], game);
        assert!(rec_json["game_end"].is_object());

        let rec_full = watcher
            .game_recording(Parameters(RecordingParams {
                game: game.clone(),
                mode: inspect::RecordingMode::Full,
                turn_from: None,
                turn_to: None,
                player: None,
                types: Some(vec!["setup".into(), "game-end".into()]),
                offset: 0,
                limit: Some(10),
                token: None,
            }))
            .await
            .unwrap();
        assert_ne!(rec_full.is_error, Some(true));
        assert_eq!(
            rec_full.structured_content.unwrap()["events"]
                .as_array()
                .unwrap()
                .len(),
            2
        );

        // Private game refuses outsider watch and recording.
        let pconfig = crate::hub::config(&crate::hub::NewGame {
            players: 2,
            kingdom: vec!["Village".into()],
            seed: Some(8),
            ..Default::default()
        })
        .unwrap();
        let private = hub
            .host(
                pconfig,
                vec!["Ann".into(), "Bo".into()],
                crate::hub::Meta {
                    watchable: false,
                    undo: dominion_protocol::lobby::UndoRule::Off,
                    ..Default::default()
                },
            )
            .unwrap();
        let seat0 = hub.find(&private.seats[0].token).unwrap();
        hub.resign(&seat0, "done").unwrap();
        let denied_watch = watcher
            .game_watch(Parameters(WatchParams {
                game: private.game_id.clone(),
                step: None,
                as_seat: None,
                log_from: None,
            }))
            .await
            .unwrap();
        assert_eq!(denied_watch.is_error, Some(true));
        let denied_rec = watcher
            .game_recording(Parameters(RecordingParams {
                game: private.game_id.clone(),
                mode: inspect::RecordingMode::Turns,
                turn_from: None,
                turn_to: None,
                player: None,
                types: None,
                offset: 0,
                limit: None,
                token: None,
            }))
            .await
            .unwrap();
        assert_eq!(denied_rec.is_error, Some(true));
        let allowed_rec = watcher
            .game_recording(Parameters(RecordingParams {
                game: private.game_id.clone(),
                mode: inspect::RecordingMode::Turns,
                turn_from: None,
                turn_to: None,
                player: None,
                types: None,
                offset: 0,
                limit: None,
                token: Some(private.seats[0].token.clone()),
            }))
            .await
            .unwrap();
        assert_ne!(allowed_rec.is_error, Some(true));
    }

    #[tokio::test]
    async fn transcript_coalesces_blocks_and_guards_live_players() {
        use dominion_protocol::transcript::{TranscriptInput, TranscriptKind};

        let hub = Arc::new(Hub::default());
        let arena = Arena::open(hub.clone(), Default::default()).unwrap();
        let created = hub
            .create(&crate::hub::NewGame {
                players: 2,
                kingdom: vec!["Village".into()],
                seed: Some(9),
                watchable: Some(true),
                ..Default::default()
            })
            .unwrap();
        let game = created.game_id.clone();

        // Populate transcript directly in the DB for both seats (including streamed append).
        arena
            .append_transcript_raw(
                &game,
                0,
                "Astra",
                &[
                    TranscriptInput {
                        attempt: "a1".into(),
                        offset: 1,
                        time: 1000,
                        kind: TranscriptKind::Game,
                        block: "game/0".into(),
                        append: false,
                        text: "Astra starts turn 1".into(),
                        evaluation: None,
                        batch: None,
                        usage: Default::default(),
                    },
                    TranscriptInput {
                        attempt: "a1".into(),
                        offset: 2,
                        time: 1001,
                        kind: TranscriptKind::Plan,
                        block: "plan-1".into(),
                        append: false,
                        text: "Open ".into(),
                        evaluation: None,
                        batch: None,
                        usage: Default::default(),
                    },
                    TranscriptInput {
                        attempt: "a1".into(),
                        offset: 3,
                        time: 1002,
                        kind: TranscriptKind::Plan,
                        block: "plan-1".into(),
                        append: true,
                        text: "Village.".into(),
                        evaluation: None,
                        batch: None,
                        usage: Default::default(),
                    },
                    TranscriptInput {
                        attempt: "a1".into(),
                        offset: 4,
                        time: 1003,
                        kind: TranscriptKind::Call,
                        block: "call-1".into(),
                        append: false,
                        text: "state {}".into(),
                        evaluation: None,
                        batch: None,
                        usage: Default::default(),
                    },
                ],
            )
            .unwrap();
        arena
            .append_transcript_raw(
                &game,
                1,
                "Neon",
                &[TranscriptInput {
                    attempt: "b1".into(),
                    offset: 1,
                    time: 1004,
                    kind: TranscriptKind::Why,
                    block: "why-1".into(),
                    append: false,
                    text: "Secret plan for Neon.".into(),
                    evaluation: None,
                    batch: None,
                    usage: Default::default(),
                }],
            )
            .unwrap();

        let watcher = Session::new(arena.clone(), Duration::from_secs(60), false);
        let player0 = Session::new(arena.clone(), Duration::from_secs(60), false);
        player0
            .join_game(Parameters(JoinParams {
                game: Some(game.clone()),
                game_id: None,
                token: created.seats[0].token.clone(),
            }))
            .await
            .unwrap();

        // While running, seat 0 cannot peek at seat 1's transcript.
        let peek = player0
            .game_transcript(Parameters(TranscriptParams {
                game: game.clone(),
                seat: Some(1),
                view: inspect::TranscriptView::Notes,
                kinds: None,
                include_usage: false,
                after: 0,
                limit: None,
                token: None,
            }))
            .await
            .unwrap();
        assert_eq!(peek.is_error, Some(true));

        // Seat 0 without seat filter only gets seat 0's blocks while running.
        let own = player0
            .game_transcript(Parameters(TranscriptParams {
                game: game.clone(),
                seat: None,
                view: inspect::TranscriptView::Notes,
                kinds: None,
                include_usage: false,
                after: 0,
                limit: None,
                token: None,
            }))
            .await
            .unwrap();
        assert_ne!(own.is_error, Some(true));
        let own_blocks = own.structured_content.unwrap()["blocks"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(own_blocks.len(), 1);
        assert_eq!(own_blocks[0]["text"], "Open Village.");
        assert_eq!(own_blocks[0]["turn"], "Astra starts turn 1");

        // Spectator sees both seats (and Notes excludes raw Call).
        let both = watcher
            .game_transcript(Parameters(TranscriptParams {
                game: game.clone(),
                seat: None,
                view: inspect::TranscriptView::Notes,
                kinds: None,
                include_usage: false,
                after: 0,
                limit: None,
                token: None,
            }))
            .await
            .unwrap();
        assert_ne!(both.is_error, Some(true));
        let blocks = both.structured_content.unwrap()["blocks"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(blocks.len(), 2);

        // Full view includes the raw Call and Game blocks too.
        let full = watcher
            .game_transcript(Parameters(TranscriptParams {
                game: game.clone(),
                seat: Some(0),
                view: inspect::TranscriptView::Full,
                kinds: None,
                include_usage: false,
                after: 0,
                limit: None,
                token: None,
            }))
            .await
            .unwrap();
        assert_ne!(full.is_error, Some(true));
        assert_eq!(
            full.structured_content.unwrap()["blocks"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }

    #[tokio::test]
    async fn lobby_chat_history_profile_and_stats_tools_work() {
        let hub = Arc::new(Hub::default());
        let arena = Arena::open(hub.clone(), Default::default()).unwrap();
        let session = Session::new(arena.clone(), Duration::from_secs(60), false);

        // Sign in as guest.
        let signed = session
            .sign_in(Parameters(SignInParams {
                api_key: None,
                name: Some("Explorer".into()),
            }))
            .await
            .unwrap();
        assert_ne!(signed.is_error, Some(true));

        let lobby = session.lobby_state(Parameters(NoParams {})).await.unwrap();
        assert_ne!(lobby.is_error, Some(true));
        assert!(lobby.structured_content.unwrap()["lobby"]["you"].is_object());

        let my = session.my_games(Parameters(NoParams {})).await.unwrap();
        assert_ne!(my.is_error, Some(true));
        assert_eq!(
            my.structured_content.unwrap()["me"]["user"]["name"],
            "Explorer"
        );

        // Lobby chat send & read.
        let sent = session
            .send_chat(Parameters(SendChatParams {
                channel: "lobby".into(),
                text: "hello from mcp".into(),
                token: None,
            }))
            .await
            .unwrap();
        assert_ne!(sent.is_error, Some(true));
        let log = session
            .chat_log(Parameters(ChatLogParams {
                channel: "lobby".into(),
                after: 0,
                token: None,
            }))
            .await
            .unwrap();
        assert_ne!(log.is_error, Some(true));
        assert!(
            log.structured_content.unwrap()["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["text"] == "hello from mcp")
        );

        // History, leaderboard, profile, head-to-head, global_stats, player_stats.
        let history = session
            .game_history(Parameters(HistoryParams {
                user: None,
                player: None,
                q: None,
                vs: None,
                vs_model: None,
                venue: None,
                rated: false,
                voided: false,
                before: None,
                after_id: None,
                limit: Some(10),
            }))
            .await
            .unwrap();
        assert_ne!(history.is_error, Some(true));

        let board = session
            .leaderboard(Parameters(LeaderboardParams {
                pool: Default::default(),
                include_hidden: false,
                include_superseded: false,
                offset: 0,
                only: None,
                limit: Some(10),
            }))
            .await
            .unwrap();
        assert_ne!(board.is_error, Some(true));

        let profile = session
            .player_profile(Parameters(ProfileParams {
                name: "Explorer".into(),
                official: false,
            }))
            .await
            .unwrap();
        assert_ne!(profile.is_error, Some(true));
        assert_eq!(
            profile.structured_content.unwrap()["user"]["name"],
            "Explorer"
        );

        let h2h = session
            .head_to_head(Parameters(HeadToHeadParams {
                name: "Explorer".into(),
                venue: None,
                rated: false,
            }))
            .await
            .unwrap();
        assert_ne!(h2h.is_error, Some(true));

        let gstats = session
            .global_stats(Parameters(GlobalStatsParams {
                venue: None,
                rated: false,
                series: false,
                players: None,
                tags: vec![],
                cards: vec![],
                top_cards: Some(10),
            }))
            .await
            .unwrap();
        assert_ne!(gstats.is_error, Some(true));

        let pstats = session
            .player_stats(Parameters(PlayerStatsParams {
                name: "Explorer".into(),
                official: false,
                venue: None,
                rated: false,
                series: false,
                players: None,
                tags: vec![],
                cards: vec![],
                top_cards: Some(10),
            }))
            .await
            .unwrap();
        assert_ne!(pstats.is_error, Some(true));

        let matchup = session
            .matchup_stats(Parameters(MatchupStatsParams {
                name: "Explorer".into(),
                vs: "Nobody".into(),
                vs_model: None,
                official: false,
                venue: None,
                rated: false,
                series: false,
                players: None,
                tags: vec![],
                cards: vec![],
                top_cards: Some(10),
            }))
            .await
            .unwrap();
        assert_ne!(matchup.is_error, Some(true));
    }
}
