//! The models a benchmark asks: the runner's own native harnesses (Antigravity, Codex,
//! Claude Code under bubblewrap, `crate::harness`) and direct agents (`crate::openai`,
//! `crate::anthropic`), each asked once, its exchange kept in an archive.

use crate::archive::Archive;
use crate::harness::Sandbox;
use crate::harness::process::Harness;
use crate::runner::{AgentSpec, Program};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Backend {
    /// Ask nothing: show what would be sent.
    DryRun,
    /// Antigravity's `agy`.
    Agy,
    /// `codex exec`.
    Codex,
    /// Claude Code's `claude -p`.
    Claude,
    /// The Responses API (an API key, or Codex's ChatGPT login).
    Openai,
    /// The Messages API.
    Anthropic,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Self::DryRun => "dry-run",
            Self::Agy => "agy",
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
        }
    }

    fn program(self) -> Option<Program> {
        match self {
            Self::DryRun => None,
            Self::Agy => Some(Program::Antigravity),
            Self::Codex => Some(Program::Codex),
            Self::Claude => Some(Program::Claude),
            Self::Openai => Some(Program::OpenAi),
            Self::Anthropic => Some(Program::Anthropic),
        }
    }

    /// A CLI run in the runner's sandbox, rather than an API called directly.
    pub fn native(self) -> bool {
        matches!(self, Self::Agy | Self::Codex | Self::Claude)
    }
}

/// Where Antigravity's credentials for the server's agents are kept, when present.
fn default_agy_auth() -> Option<PathBuf> {
    let dir = std::env::var_os("DOMINION_AGY_AUTH_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let home = PathBuf::from(std::env::var_os("HOME")?);
            Some(home.join(".local/state/dominion/antigravity-auth"))
        })?;
    dir.exists().then_some(dir)
}

/// A model and how to reach it.
#[derive(Clone, Debug)]
pub struct Model {
    pub backend: Backend,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The provider's credentials directory (default: the CLI's own; for agy the server
    /// agents' `~/.local/state/dominion/antigravity-auth` when it exists).
    pub auth_dir: Option<PathBuf>,
    /// The environment variable holding an API key (openai: without it, Codex's ChatGPT
    /// login).
    pub api_key_env: Option<String>,
    /// The longest a single ask may take.
    pub timeout: Duration,
    /// PATH and hosts for the native sandbox.
    pub sandbox: Sandbox,
}

impl Model {
    pub fn spec(&self) -> Result<AgentSpec, String> {
        let program = self.backend.program().ok_or("dry-run asks no model")?;
        if matches!(program, Program::OpenAi | Program::Anthropic) && self.model.is_none() {
            return Err(format!(
                "--model is required with --backend {}",
                self.backend.name()
            ));
        }
        let auth_dir = (self.auth_dir.clone()).or_else(|| {
            (program == Program::Antigravity)
                .then(default_agy_auth)
                .flatten()
        });
        let seconds = u32::try_from(self.timeout.as_secs().max(1)).unwrap_or(u32::MAX);
        serde_json::from_value(json!({
            "name": "dominion-bench",
            "program": program,
            "model": self.model,
            "effort": self.effort,
            "auth_dir": auth_dir,
            "api_key_env": self.api_key_env,
            "response_seconds": seconds,
        }))
        .map_err(|e| format!("agent profile: {e}"))
    }
}

/// One question for a model: a system prompt, the message, and for a native agent the
/// files it may read and the JSON Schema its answer must take.
pub struct Ask<'a> {
    pub system: &'a str,
    pub prompt: String,
    /// A directory the agent starts in, read-only, and may read and run the playbook's
    /// lookups in. Only native agents have one.
    pub playbook: Option<&'a Path>,
    pub schema: Option<&'a Value>,
}

/// What a model answered, with what its archive shows of how.
#[derive(Debug, Default)]
pub struct Answer {
    pub text: String,
    pub thinking: Option<String>,
    pub tool_calls: Vec<String>,
    pub usage: Value,
    pub duration: Duration,
}

/// Asks a native agent once, in its sandbox, keeping the exchange in `dir`.
pub async fn ask_native(model: &Model, ask: Ask<'_>, dir: &Path) -> Result<Answer, String> {
    let spec = model.spec()?;
    let start = Instant::now();
    let mut archive = Archive::open(dir)?;
    let mut sandbox = model.sandbox.clone();
    sandbox.playbook = ask.playbook.map(Path::to_path_buf);
    let mut session = Harness::new(&spec, &sandbox, dir)?;
    session.set_brief(&spec, ask.system.to_string())?;
    session.allow_playbook_tools(&spec);
    if let Some(schema) = ask.schema {
        session.output_schema(&spec, schema)?;
    }
    let reply = within(model.timeout, session.ask(&spec, ask.prompt, &mut archive)).await;
    let mut answer = transcript(dir);
    answer.duration = start.elapsed();
    answer.text = reply?;
    Ok(answer)
}

/// Asks a direct agent for text, keeping the exchange in `dir`.
pub async fn ask_direct(
    model: &Model,
    system: &str,
    prompt: &str,
    dir: &Path,
) -> Result<Answer, String> {
    let spec = model.spec()?;
    let start = Instant::now();
    let mut archive = Archive::open(dir)?;
    let reply = async {
        match model.backend {
            Backend::Openai => crate::openai::analyze(&spec, system, prompt, &mut archive).await,
            Backend::Anthropic => {
                crate::anthropic::analyze(&spec, system, prompt, &mut archive).await
            }
            other => Err(format!("{} is no direct agent", other.name())),
        }
    };
    let text = within(model.timeout, reply).await?;
    let mut answer = transcript(dir);
    answer.text = text;
    answer.duration = start.elapsed();
    Ok(answer)
}

/// `work`'s result, or an error once `limit` has passed.
pub async fn within<T>(
    limit: Duration,
    work: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout(limit, work)
        .await
        .map_err(|_| format!("timed out after {}s", limit.as_secs()))?
}

/// The thinking, tool calls and usage an archive's native and direct records show.
pub fn transcript(dir: &Path) -> Answer {
    let mut answer = Answer::default();
    let mut thinking: Vec<String> = vec![];
    let mut agy_thought = String::new();
    let mut seen_blocks = std::collections::BTreeSet::new();
    let text = std::fs::read_to_string(dir.join("interactions.jsonl")).unwrap_or_default();
    for record in text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let data = &record["data"];
        match record["kind"].as_str() {
            Some("direct_usage") => answer.usage = data.clone(),
            Some("native_event") => {}
            _ => continue,
        }
        let step = &data["step_update"];
        if data["event"] == "step_update" {
            if step["step_type"] == "agent_thought"
                && let Some(delta) = step["text_delta"].as_str()
            {
                agy_thought.push_str(delta);
            }
            if step["step_type"] == "tool" && step["state"] == "DONE" {
                let name = (step["tool_name"].as_str())
                    .or_else(|| step["tool_info"]["name"].as_str())
                    .unwrap_or("tool");
                answer.tool_calls.push(name.into());
            }
            if step["usage"].is_object() {
                answer.usage = step["usage"].clone();
            }
        }
        if data["type"] == "assistant" {
            let message = &data["message"];
            let id = message["id"].as_str().unwrap_or("");
            // Claude Code streams a message's blocks as events of their own.
            for block in message["content"].as_array().into_iter().flatten() {
                if !seen_blocks.insert(format!("{id}:{block}")) {
                    continue;
                }
                match block["type"].as_str() {
                    Some("thinking") => {
                        thinking.extend(block["thinking"].as_str().map(String::from))
                    }
                    Some("tool_use") => answer
                        .tool_calls
                        .extend(block["name"].as_str().map(String::from)),
                    _ => {}
                }
            }
        }
        if data["type"] == "result" && data["usage"].is_object() {
            answer.usage = data["usage"].clone();
        }
        if data["type"] == "turn.completed" && data["usage"].is_object() {
            answer.usage = data["usage"].clone();
        }
        if data["type"] == "item.completed" {
            let item = &data["item"];
            match item["type"].as_str() {
                Some("reasoning") => thinking.extend(item["text"].as_str().map(String::from)),
                Some("command_execution") => answer.tool_calls.push("shell".into()),
                Some("mcp_tool_call") => answer
                    .tool_calls
                    .extend(item["tool"].as_str().map(String::from)),
                _ => {}
            }
        }
    }
    if !agy_thought.is_empty() {
        thinking.push(agy_thought);
    }
    let thinking = thinking.join("\n");
    answer.thinking = (!thinking.trim().is_empty()).then_some(thinking);
    if answer.usage.is_null() {
        answer.usage = json!({});
    }
    answer
}

/// A temporary directory for one ask's archive and workspace.
pub fn scratch(prefix: &str) -> Result<tempfile::TempDir, String> {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .map_err(|e| format!("making a temporary directory: {e}"))
}

/// Where an ask in `temp` keeps its archive: a folder named as uniquely as `temp`, since
/// Antigravity's conversations are kept by the archive's name.
pub fn archive_in(temp: &tempfile::TempDir) -> PathBuf {
    temp.path()
        .join(temp.path().file_name().unwrap_or("archive".as_ref()))
}

/// The JSON object a model answered with: the whole reply, the last fenced block that
/// is one, or the last object in the text.
pub fn extract_json_object(text: &str) -> Option<serde_json::Map<String, Value>> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(Value::Object(map)) = serde_json::from_str(text) {
        return Some(map);
    }
    let fenced = regex::Regex::new(r"(?is)```(?:json)?\s*(\{.*?\})\s*```").expect("fence pattern");
    let blocks: Vec<&str> = fenced
        .captures_iter(text)
        .filter_map(|c| c.get(1).map(|m| m.as_str()))
        .collect();
    for block in blocks.iter().rev() {
        if let Ok(Value::Object(map)) = serde_json::from_str(block) {
            return Some(map);
        }
    }
    for (start, _) in text
        .match_indices('{')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let mut stream = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
        if let Some(Ok(Value::Object(map))) = stream.next() {
            return Some(map);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_answers_are_found_in_prose_and_fences() {
        let get = |t: &str| extract_json_object(t).map(Value::Object);
        assert_eq!(get(r#"{"indices": [0]}"#), Some(json!({"indices": [0]})));
        assert_eq!(
            get("Sure!\n```json\n{\"indices\": [8], \"why\": \"draw\"}\n```"),
            Some(json!({"indices": [8], "why": "draw"}))
        );
        assert_eq!(
            get(r#"Thinking... {"decision": "d1", "indices": [0]} done."#),
            Some(json!({"decision": "d1", "indices": [0]}))
        );
        assert_eq!(get("no json here"), None);
    }

    #[test]
    fn archives_show_thinking_tools_and_usage_in_each_clis_form() {
        let dir = tempfile::tempdir().unwrap();
        let lines = [
            json!({"kind":"native_event","data":{"event":"step_update","step_update":{"step_type":"agent_thought","text_delta":"Torturer "}}}),
            json!({"kind":"native_event","data":{"event":"step_update","step_update":{"step_type":"agent_thought","text_delta":"is key."}}}),
            json!({"kind":"native_event","data":{"event":"step_update","step_update":{"step_type":"tool","state":"DONE","tool_name":"read_file","usage":{"in":3}}}}),
            json!({"kind":"native_event","data":{"type":"assistant","message":{"id":"m1","content":[{"type":"thinking","thinking":"hm"},{"type":"tool_use","name":"Read"}]}}}),
            json!({"kind":"native_event","data":{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","name":"Read"}]}}}),
            json!({"kind":"native_event","data":{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","name":"Grep"}]}}}),
            json!({"kind":"native_event","data":{"type":"item.completed","item":{"type":"command_execution"}}}),
        ];
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        std::fs::write(dir.path().join("interactions.jsonl"), text.join("\n")).unwrap();
        let answer = transcript(dir.path());
        assert_eq!(answer.tool_calls, ["read_file", "Read", "Grep", "shell"]);
        assert_eq!(answer.thinking.as_deref(), Some("hm\nTorturer is key."));
        assert_eq!(answer.usage, json!({"in":3}));
    }
}
