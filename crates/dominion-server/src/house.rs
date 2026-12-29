//! The server's own agents, as seen from both ends of the `agent_socket`: a runner
//! (`dominion agents`, see [`crate::runner`]) connects, says which agents it offers, and
//! is told the seats they hold in running games; it keeps one agent playing each. One
//! JSON message a line. Whoever may open the socket is trusted to run agents: its file
//! mode is the only access control.

use crate::arena::Arena;
use dominion_protocol::lobby::AgentSetup;
use dominion_protocol::lobby::LaunchOptions;
use dominion_protocol::series::SeriesStage;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    /// The agent's account name.
    pub name: String,
    /// What plays it, for the lobby.
    pub about: String,
    /// Its model and effort, which the lobby picks agents by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<OfferedModel>,
    /// Its account is made when it is first seated, not when it is offered.
    #[serde(default)]
    pub on_demand: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferedModel {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_clock_aware: bool,
    /// The speeds the model offers beyond standard, as its provider lists them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speeds: Vec<dominion_protocol::lobby::InferenceSpeed>,

    /// What runs it ("Claude Code").
    pub program: String,
    /// The provider's id for the model.
    pub id: String,
    /// The model's name ("Opus 5.5").
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast_mode: bool,
    /// The playbook supplements it plays with, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supplements: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum FromRunner {
    /// The first line: the agents it offers.
    Hello { agents: Vec<Offer> },
    /// The agents it offers now, in place of those it offered before.
    Offers { agents: Vec<Offer> },
    /// It started playing a job's seat afresh: a new conversation, kept in `archive`.
    Attempt {
        game_id: String,
        seat: u8,
        archive: String,
        setup: Box<AgentSetup>,
    },
    /// The attempt kept in `archive` stopped before its job was done.
    Failed {
        game_id: String,
        seat: u8,
        archive: String,
        error: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ToRunner {
    /// Every seat its agents hold in a running game, and every series they have to coach
    /// now, in place of the last lists.
    Jobs {
        jobs: Vec<Job>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        coaching: Vec<CoachJob>,
    },
    /// An agent it offered that the server won't seat.
    Refused { agent: String, reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    #[serde(flatten)]
    pub options: LaunchOptions,
    #[serde(default)]
    pub official: bool,
    /// The official account an official job plays as; its MCP endpoint is
    /// `/mcp/online/<id>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub official_account: Option<String>,
    #[serde(default)]
    pub transcript: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<dominion_engine::GameConfig>,
    pub agent: String,
    /// What the game's creator tells this seat's player before the game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    /// The question the agent answers once the game is over; its job lasts until it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debrief: Option<String>,
    pub game_id: String,
    pub seat: u8,
    /// The seat's name in the game.
    pub name: String,
    pub token: String,
    /// The seat is a person's, who holds it: the agent is attached to it, writes for
    /// them, and plays only while they hand it the seat. `token` is the agent's own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attached: bool,
}

/// One stage of a coached series for one side's coach: it is done once this is no longer
/// among the jobs. With [`SeriesStage::Play`], one waking between its picks to watch and plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoachJob {
    /// The series' id, or the round robin's between its meetings.
    pub series: String,
    /// The coach can scout completed event rounds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub round_robin: bool,
    /// From 1.
    pub round: u32,
    pub stage: SeriesStage,
    /// The side it coaches, 0 or 1, or its contestant in the round robin.
    pub side: u8,
    pub agent: String,
    /// What the coach's tools are called with (`POST /api/series/coach/{tool}`), its own
    /// to this stage.
    pub token: String,
    /// Its time has run out: it was warned, and has the little that is left.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warned: bool,
    /// How long it has once it is warned.
    #[serde(default)]
    pub warning_seconds: u32,
}

/// Accepts runners on `path` until `stop`: owner and group may connect.
pub async fn listen(
    arena: Arc<Arena>,
    path: &Path,
    stop: CancellationToken,
) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path).is_ok() {
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))?;
    }
    loop {
        let stream = tokio::select! {
            _ = stop.cancelled() => return Ok(()),
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(e) => {
                    eprintln!("dominion: agent socket: {e}");
                    continue;
                }
            },
        };
        tokio::spawn(serve_runner(arena.clone(), stream, stop.clone()));
    }
}

async fn serve_runner(arena: Arc<Arena>, stream: UnixStream, stop: CancellationToken) {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    let hello = match lines.next_line().await {
        Ok(Some(line)) => serde_json::from_str::<FromRunner>(&line),
        _ => return,
    };
    let Ok(FromRunner::Hello { agents }) = hello else {
        let _ = write
            .write_all(b"{\"error\":\"the first line is a hello\"}\n")
            .await;
        return;
    };
    let names: Vec<&str> = agents.iter().map(|a| a.name.as_str()).collect();
    eprintln!("dominion: an agent runner connected: {}", names.join(", "));
    let (send, mut told) = mpsc::unbounded_channel();
    let arena2 = arena.clone();
    let id = tokio::task::spawn_blocking(move || arena2.runner_connected(agents, send))
        .await
        .expect("registering a runner");
    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            message = told.recv() => {
                // None: a newer runner took its place.
                let Some(message) = message else { break };
                let mut line = serde_json::to_string(&message).expect("serializable");
                line.push('\n');
                if write.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    let Ok(message) = serde_json::from_str::<FromRunner>(&line) else {
                        continue;
                    };
                    let arena = arena.clone();
                    let _ = tokio::task::spawn_blocking(move || match message {
                        FromRunner::Offers { agents } => arena.offers_changed(id, agents),
                        FromRunner::Attempt { game_id, seat, archive, setup } => {
                            if let Err(e) = arena.hub.agent_attempt(&game_id, seat, archive, *setup) {
                                eprintln!("dominion: an agent attempt at {game_id}: {e}");
                            }
                        }
                        FromRunner::Failed { game_id, seat, archive, error } => {
                            if let Err(e) = arena.hub.agent_failed(&game_id, seat, &archive, &error) {
                                eprintln!("dominion: an agent failure at {game_id}: {e}");
                            }
                        }
                        FromRunner::Hello { .. } => {}
                    })
                    .await;
                }
                _ => break,
            },
        }
    }
    eprintln!("dominion: the agent runner went away");
    let _ = tokio::task::spawn_blocking(move || arena.runner_gone(id)).await;
}
