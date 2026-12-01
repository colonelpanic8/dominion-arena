//! Ordered, resumable agent activity, separate from a game's public log.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptEntry {
    pub sequence: u64,
    pub seat: u8,
    pub agent: String,
    pub activity: TranscriptInput,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptPage {
    pub entries: Vec<TranscriptEntry>,
    pub next: u64,
    pub more: bool,
}
