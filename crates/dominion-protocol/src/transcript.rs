//! Ordered, resumable agent activity, separate from a game's public log.

use serde::{Deserialize, Serialize};

mod usage;
pub use usage::{
    BatchTotals, ListCost, SeatUsage, UsageLedger, UsageRole, UsageTotals, usage_totals,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum TranscriptKind {
    /// The model's system prompt.
    System,
    /// Text given to the model as a user turn.
    Observation,
    Reasoning,
    Message,
    /// A tool call the model made: its name and arguments.
    Call,
    /// A friendly label for a game move the model made.
    Action,
    Game,
    /// What a tool call returned to the model.
    Result,
    Status,
    /// Why the model made the move that follows, as it said with the move.
    Why,
    /// The model's plan for the game, as it stood when the move that follows was made.
    Plan,
    /// How the model judged its game to stand: `far behind`, `behind`, `slightly behind`,
    /// `even`, `slightly ahead`, `ahead`, `far ahead` or `unclear`.
    Standing,
    /// What the model said holds its deck back and what it would do about it.
    Read,
    /// What someone asked the model on the side while it played. Published once the
    /// game is over.
    Asked,
    /// What was answered for the model on the side, beside its game.
    Answered,
    /// A public-board analyst’s completed evaluation, with subsequent delivery updates.
    Evaluation,
}

impl TranscriptKind {
    /// What a game's notes are worked out from: what a model said of its moves, and
    /// the moves and log lines that place it in the game.
    pub const FOR_NOTES: [TranscriptKind; 8] = [
        TranscriptKind::Evaluation,
        TranscriptKind::Why,
        TranscriptKind::Plan,
        TranscriptKind::Standing,
        TranscriptKind::Read,
        TranscriptKind::Message,
        TranscriptKind::Action,
        TranscriptKind::Game,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvaluationStatus {
    Writing,
    NoReply,
    Delivered,
    Stale,
    NotSent,
    NoChange,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evaluation {
    pub analyst: String,
    /// The public position studied. None for the opening kingdom.
    pub turn: Option<u64>,
    pub delivery: EvaluationStatus,
    /// End of the public log when this entry reached the table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_end: Option<usize>,
}

/// Completed model work since the previous update. The transcript's seat, attempt and
/// offset identify the delta even when a delivery is retried or its text is replaced.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<TokenUsage>,
    /// A CLI's reported total for the attempt, in millionths of a US dollar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_micros: Option<u64>,
}

impl Usage {
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty() && self.reported_micros.is_none()
    }
}

/// Token categories are disjoint except for reasoning, which is part of output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub model: String,
    pub speed: crate::lobby::InferenceSpeed,
    /// The last game position the model saw. Absent for a whole-session report.
    pub turn: Option<u32>,
    pub player: Option<u8>,
    pub uncached: u64,
    pub cached: u64,
    pub written: u64,
    pub output: u64,
    pub reasoning: u64,
    /// Calculated when serving the transcript. Missing when the model has no price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_micros: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TranscriptInput {
    pub attempt: String,
    pub offset: u64,
    pub time: u64,
    pub kind: TranscriptKind,
    /// Identifies a streamed block. A replacement supersedes its accumulated deltas.
    pub block: String,
    pub append: bool,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluation: Option<Evaluation>,
    #[serde(default, skip_serializing_if = "Usage::is_empty")]
    pub usage: Usage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<BatchOutcome>,
}

/// The most answers a `step` queues after its first.
pub const BATCH_QUEUE: u32 = 6;
/// The longest reason a [`BatchOutcome`] keeps.
pub const BATCH_REASON: usize = 200;

/// How far a `step` that queued answers after its first went.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchOutcome {
    /// Answers queued after the first.
    pub queued: u32,
    /// Queued answers made.
    pub completed: u32,
    /// Queued as `then_play` card names rather than `then` answers.
    #[serde(default)]
    pub shorthand: bool,
    /// The server refused the whole step, so not even the first answer was made.
    #[serde(default)]
    pub refused: bool,
    /// Why it was refused, or stopped before its last queued answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl BatchOutcome {
    pub fn is_valid(&self) -> bool {
        self.queued > 0
            && self.queued <= BATCH_QUEUE
            && self.completed <= self.queued
            && !(self.refused && self.completed > 0)
            && self.reason.as_ref().is_none_or(|r| r.len() <= BATCH_REASON)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptEntry {
    pub sequence: u64,
    pub seat: u8,
    pub agent: String,
    pub activity: TranscriptInput,
}

/// `GET /api/assessments`: how the models in the running games anyone may watch judge
/// their games, by game id (an official game's is [`crate::lobby::official_game_id`]).
pub type Assessments = std::collections::BTreeMap<String, Vec<SeatAssessments>>;

/// What one seat's model has said of how its game stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeatAssessments {
    pub seat: u8,
    /// Its judgements, oldest first, the last of each turn that had one.
    pub history: Vec<Assessment>,
    /// What it said with the last of them ([`TranscriptKind::Read`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub read: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Assessment {
    /// The turn it was made in, as the log numbers it.
    pub turn: u32,
    /// As [`TranscriptKind::Standing`] says it: `slightly ahead`.
    pub standing: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptPage {
    pub entries: Vec<TranscriptEntry>,
    pub next: u64,
    pub more: bool,
}
