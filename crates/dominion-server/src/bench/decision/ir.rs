//! `decision-bench@1`: a decision point as `decisions/<id>/case.json` (metadata, the
//! decision and its rubric) and `context.json` (the exact prefix the agent saw, and the
//! game state for a history-free replay).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::Path;

pub const SCHEMA: &str = "decision-bench@1";
const ROLES: [&str; 3] = ["user", "assistant", "tool"];
const DEFAULT_SCORE: f64 = 0.25;

/// Where a system-prompt section or tool result came from, so another revision of that
/// file can stand in for it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FileRef {
    pub repo: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The Markdown heading whose section the file fills, when it fills only a section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// Text that ends the section before its next heading.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_markers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub arguments: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub call_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub content: String,
    #[serde(default = "yes")]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_ref: Option<FileRef>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_empty"
    )]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_results: Vec<ToolResult>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub metadata: Map<String, Value>,
}

fn non_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|s| !s.is_empty()))
}

impl Message {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
            ..Self::default()
        }
    }

    pub fn tool(result: ToolResult) -> Self {
        Self {
            role: "tool".into(),
            tool_results: vec![result],
            ..Self::default()
        }
    }

    pub fn assistant(content: String, thinking: String, calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.trim().into(),
            thinking: Some(thinking.trim().to_string()).filter(|t| !t.is_empty()),
            tool_calls: calls,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "RawEntry")]
pub struct RubricEntry {
    #[serde(rename = "match")]
    pub patterns: Vec<String>,
    pub tier: String,
    pub score: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(default, rename = "match")]
    patterns: Vec<String>,
    tier: String,
    score: Option<f64>,
    #[serde(default)]
    note: String,
}

impl From<RawEntry> for RubricEntry {
    fn from(raw: RawEntry) -> Self {
        let score = raw.score.unwrap_or(match raw.tier.as_str() {
            "best" => 1.0,
            "acceptable" => 0.5,
            "blunder" => 0.0,
            _ => DEFAULT_SCORE,
        });
        Self {
            patterns: raw.patterns,
            tier: raw.tier,
            score,
            note: raw.note,
        }
    }
}

impl RubricEntry {
    pub fn new(tier: &str, score: f64, patterns: Vec<String>) -> Self {
        Self {
            patterns,
            tier: tier.into(),
            score,
            note: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rubric {
    #[serde(default)]
    pub entries: Vec<RubricEntry>,
    #[serde(default = "default_score")]
    pub default_score: f64,
    #[serde(default)]
    pub illegal_score: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}

fn default_score() -> f64 {
    DEFAULT_SCORE
}

impl Default for Rubric {
    fn default() -> Self {
        Self {
            entries: vec![],
            default_score: DEFAULT_SCORE,
            illegal_score: 0.0,
            notes: String::new(),
        }
    }
}

/// What the agent did at the decision in the source game.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ObservedAction {
    pub tool: String,
    #[serde(default)]
    pub arguments: Map<String, Value>,
    #[serde(default)]
    pub canonical: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rationale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_archive: Option<String>,
}

/// `case.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaseMeta {
    #[serde(default = "schema")]
    pub schema: String,
    pub id: String,
    pub title: String,
    pub domain: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// The open decision: `decision_id`, `prompt`, `kind`, `min`, `max`, `ordered`,
    /// `nameAny` and agent-view@2's `options`.
    #[serde(default)]
    pub target: Value,
    #[serde(default)]
    pub rubric: Rubric,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<ObservedAction>,
}

fn schema() -> String {
    SCHEMA.into()
}

/// `context.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Context {
    #[serde(default = "schema")]
    pub schema: String,
    #[serde(default)]
    pub system: String,
    #[serde(default)]
    pub system_refs: Vec<FileRef>,
    #[serde(default)]
    pub messages: Vec<Message>,
    /// `view`, `clock`, `glossary`, `log`, `card_ratings` and `analyst_notes`.
    #[serde(default)]
    pub state: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecisionCase {
    pub meta: CaseMeta,
    pub context: Context,
}

impl DecisionCase {
    pub fn id(&self) -> &str {
        &self.meta.id
    }

    pub fn load(dir: &Path) -> Result<Self, String> {
        let read = |name: &str| {
            let path = dir.join(name);
            let text =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok::<_, String>((path, text))
        };
        let (path, meta) = read("case.json")?;
        let meta = serde_json::from_str(&meta).map_err(|e| format!("{}: {e}", path.display()))?;
        let (path, context) = read("context.json")?;
        let context =
            serde_json::from_str(&context).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self { meta, context })
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        crate::bench::write_json(&dir.join("case.json"), &self.meta)?;
        crate::bench::write_json(&dir.join("context.json"), &self.context)
    }

    pub fn options(&self) -> &[Value] {
        options(&self.meta.target)
    }

    /// What is wrong with the case, if anything. `expected_id` is its directory's name.
    pub fn validate(&self, expected_id: Option<&str>) -> Vec<String> {
        let (meta, context) = (&self.meta, &self.context);
        let mut errors = vec![];
        if meta.schema != SCHEMA {
            errors.push(format!(
                "unexpected schema {:?} (expected {SCHEMA:?})",
                meta.schema
            ));
        }
        if meta.id.is_empty() {
            errors.push("case id is empty".into());
        }
        if let Some(expected) = expected_id
            && meta.id != expected
        {
            errors.push(format!(
                "case id {:?} != directory name {expected:?}",
                meta.id
            ));
        }
        if meta.title.is_empty() {
            errors.push("case title is empty".into());
        }
        if meta.domain.is_empty() {
            errors.push("case domain is empty".into());
        }
        if context.messages.is_empty() {
            errors.push("context has no messages".into());
        }
        for (i, message) in context.messages.iter().enumerate() {
            if !ROLES.contains(&message.role.as_str()) {
                errors.push(format!("message[{i}] has invalid role {:?}", message.role));
            }
        }
        if context
            .messages
            .last()
            .is_some_and(|m| m.role == "assistant")
        {
            errors.push("last prefix message must be user or tool, not assistant".into());
        }
        if meta.rubric.entries.is_empty() {
            errors.push("rubric has no entries".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        for (i, entry) in meta.rubric.entries.iter().enumerate() {
            if entry.patterns.is_empty() {
                errors.push(format!("rubric.entries[{i}] has empty match list"));
            }
            if !(0.0..=1.0).contains(&entry.score) {
                errors.push(format!(
                    "rubric.entries[{i}] score {} outside [0, 1]",
                    entry.score
                ));
            }
            for pattern in &entry.patterns {
                if !seen.insert(pattern.trim().to_lowercase()) {
                    errors.push(format!("duplicate rubric match pattern {pattern:?}"));
                }
            }
        }
        errors
    }
}

/// A decision's options (agent-view@2's).
pub fn options(target: &Value) -> &[Value] {
    target["options"].as_array().map_or(&[], Vec::as_slice)
}

/// An option as it is named: its label, else its card, else its index.
pub fn option_label(option: &Value) -> String {
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(String::from);
    text(&option["label"])
        .or_else(|| text(&option["card"]))
        .unwrap_or_else(|| match &option["index"] {
            Value::Null => String::new(),
            index => index.to_string(),
        })
        .trim()
        .to_string()
}
