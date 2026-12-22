//! Decision points taken out of a runner archive (`interactions.jsonl`, `crate::archive`)
//! in any runner's form (Antigravity, Claude Code, Codex, and the direct OpenAI and
//! Anthropic agents): the exact prefix before the decision, the game state then, and
//! what the agent chose.

use super::ir::{
    CaseMeta, Context, DecisionCase, FileRef, Message, ObservedAction, Rubric, RubricEntry,
    ToolCall, ToolResult, option_label,
};
use crate::bench::playbook::playbook_path;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const PLAYBOOK_REPO: &str = "playbook";
pub const LIVE_DECISIONS_PATH: &str = "skills/play-game/references/live-decisions.md";
pub const LIVE_DECISIONS_HEADING: &str = "# Decisions at the table";
pub const LIVE_DECISIONS_STOP_MARKERS: [&str; 2] =
    ["Your game tools are named", "The game's MCP tools"];
pub const ANALYST_PATTERN: &str = r"(?i)^(Opening analyst|Strategy note|ANALYST)";

pub const STEP_TOOL_NAME: &str = "step";
pub const STEP_TOOL_DESCRIPTION: &str = "Answer the open Dominion decision with chosen option indices (or name when nameAny is true), matching expect labels, and brief reasoning in why.";

/// The answer a replayed decision must take.
pub fn step_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "decision": {"type": "string", "description": "The open decision id."},
            "indices": {"type": "array", "items": {"type": "integer"},
                "description": "Chosen option index(es), ordered top-first when ordered."},
            "expect": {"type": "array", "items": {"type": "string"},
                "description": "Label or card name for each chosen index, in order."},
            "name": {"type": ["string", "null"],
                "description": "Card name when nameAny is true; otherwise omit or null."},
            "why": {"type": "string", "description": "Concise explanation of why you chose this move."},
        },
        "required": ["decision", "indices", "expect", "name", "why"],
        "additionalProperties": false,
    })
}

/// One decision answered in an archive.
#[derive(Clone, Debug)]
pub struct DecisionSummary {
    /// 1-based, in the archive's order.
    pub seq_index: usize,
    /// The line of its request.
    pub record_index: usize,
    pub decision_id: String,
    pub turn: Option<i64>,
    pub phase: Option<String>,
    pub prompt: String,
    pub tool: String,
    pub chosen: String,
    pub why: String,
    pub options_count: usize,
}

pub fn archive_path(path: &Path) -> Result<PathBuf, String> {
    if path.is_dir() {
        let candidate = path.join("interactions.jsonl");
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    Err(format!("no interactions.jsonl found at {}", path.display()))
}

pub fn load_records(path: &Path) -> Result<Vec<Value>, String> {
    let path = archive_path(path)?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    (text.lines().enumerate())
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| {
            serde_json::from_str(l).map_err(|e| format!("{}:{}: {e}", path.display(), i + 1))
        })
        .collect()
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A message's text: a string, or the texts of its parts.
fn content_text(v: &Value) -> String {
    match v {
        Value::Array(parts) => (parts.iter())
            .filter_map(|p| p["text"].as_str().or_else(|| p.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        other => text(other),
    }
}

fn view_of(reply: &Value) -> Option<&Value> {
    if reply["view"].is_object() {
        return Some(&reply["view"]);
    }
    (reply.is_object() && (reply.get("game").is_some() || reply.get("decision").is_some()))
        .then_some(reply)
}

pub fn tool_name(name: &str) -> String {
    for prefix in ["mcp_dominion_", "mcp__dominion__", "dominion:"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return rest.into();
        }
    }
    name.into()
}

/// Call arguments without secrets; a string is parsed as JSON.
pub fn clean_arguments(args: &Value) -> Map<String, Value> {
    let parsed;
    let args = match args {
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v) => {
                parsed = v;
                &parsed
            }
            Err(_) => return Map::from_iter([("raw".to_string(), json!(s))]),
        },
        other => other,
    };
    let mut map = args.as_object().cloned().unwrap_or_default();
    for secret in ["token", "authorization", "access_token"] {
        map.remove(secret);
    }
    map
}

/// An answer as the rubric names it: its options' labels joined by ` + `.
pub fn canonical_from_request(tool: &str, args: &Map<String, Value>, decision: &Value) -> String {
    let tool = tool_name(tool);
    if tool == "play_treasures" {
        return "Play Treasures".into();
    }
    if let Some(name) = args
        .get("name")
        .filter(|n| !n.is_null() && n.as_str() != Some(""))
    {
        return format!("Name {}", text(name));
    }
    let by_index: BTreeMap<i64, &Value> = (decision["options"].as_array().into_iter().flatten())
        .filter_map(|o| Some((o["index"].as_i64()?, o)))
        .collect();
    if let Some(indices) = args.get("indices").and_then(Value::as_array) {
        if indices.is_empty() {
            return "Pass / None".into();
        }
        let labels: Vec<String> = (indices.iter())
            .map(|i| match i.as_i64() {
                Some(i) => by_index
                    .get(&i)
                    .map_or_else(|| format!("#{i}"), |o| option_label(o)),
                None => text(i),
            })
            .collect();
        return labels.join(" + ");
    }
    if let Some(expect) = args.get("expect").and_then(Value::as_array)
        && !expect.is_empty()
    {
        return expect.iter().map(text).collect::<Vec<_>>().join(" + ");
    }
    tool
}

fn runner_kind(records: &[Value]) -> &'static str {
    for rec in records.iter().take(25) {
        let data = &rec["data"];
        match rec["kind"].as_str() {
            Some("direct_instructions") => return "direct",
            Some("native_request") => {
                match data["program"]
                    .as_str()
                    .unwrap_or("")
                    .to_lowercase()
                    .as_str()
                {
                    "antigravity" => return "antigravity",
                    "claude" => return "claude",
                    "codex" => return "codex",
                    _ => {}
                }
            }
            Some("seat") => {
                let agent = &data["agent"];
                let program = (agent["program"].as_str())
                    .or_else(|| agent["provider"].as_str())
                    .unwrap_or("")
                    .to_lowercase();
                match program.as_str() {
                    "openai" | "anthropic" => return "direct",
                    "antigravity" => return "antigravity",
                    "claude" => return "claude",
                    "codex" => return "codex",
                    _ => {}
                }
            }
            _ => {}
        }
    }
    "unknown"
}

fn is_decision_request(rec: &Value) -> bool {
    let data = &rec["data"];
    rec["kind"] == "request"
        && data["source"] == "dominion"
        && ["step", "play_treasures"]
            .contains(&tool_name(data["tool"].as_str().unwrap_or("")).as_str())
}

/// Every decision answered in an archive.
pub fn list_decisions(records: &[Value]) -> Vec<DecisionSummary> {
    let mut latest: Option<Value> = None;
    let mut out = vec![];
    for (index, rec) in records.iter().enumerate() {
        let data = &rec["data"];
        if rec["kind"] == "response" && data["source"] == "dominion" {
            if let Some(view) = view_of(&data["reply"]["json"]) {
                latest = Some(view.clone());
            }
        } else if is_decision_request(rec) {
            let tool = tool_name(data["tool"].as_str().unwrap_or(""));
            let args = clean_arguments(&data["arguments"]);
            let view = latest.clone().unwrap_or(Value::Null);
            let decision = &view["decision"];
            let seq_index = out.len() + 1;
            let decision_id = [
                args.get("decision"),
                args.get("decision_id"),
                Some(&decision["id"]),
            ]
            .into_iter()
            .flatten()
            .map(text)
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| format!("step-{seq_index}"));
            out.push(DecisionSummary {
                seq_index,
                record_index: index,
                decision_id,
                turn: view["turn"]["number"].as_i64(),
                phase: view["turn"]["phase"].as_str().map(String::from),
                prompt: decision["prompt"].as_str().unwrap_or("").into(),
                chosen: canonical_from_request(&tool, &args, decision),
                why: args.get("why").map(text).unwrap_or_default(),
                options_count: decision["options"].as_array().map_or(0, Vec::len),
                tool,
            });
        }
    }
    out
}

/// A decision by `#N` or `N` (1-based), its id, or a unique part of its id.
pub fn select<'a>(
    decisions: &'a [DecisionSummary],
    selector: &str,
) -> Result<&'a DecisionSummary, String> {
    let sel = selector.trim();
    let number = sel.strip_prefix('#').unwrap_or(sel);
    if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
        let n: usize = number
            .parse()
            .map_err(|_| format!("bad decision number {sel}"))?;
        if let Some(d) = decisions.iter().find(|d| d.seq_index == n) {
            return Ok(d);
        }
        if sel.starts_with('#') {
            return Err(format!(
                "decision {sel} out of range (1..{})",
                decisions.len()
            ));
        }
    }
    if let Some(d) = decisions.iter().find(|d| d.decision_id == sel) {
        return Ok(d);
    }
    let lower = sel.to_lowercase();
    let matches: Vec<&DecisionSummary> = (decisions.iter())
        .filter(|d| d.decision_id.to_lowercase().contains(&lower))
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("no decision matching {selector:?} in archive")),
        many => Err(format!(
            "ambiguous decision selector {selector:?}; matches: {}",
            many.iter()
                .take(5)
                .map(|d| d.decision_id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn card_ratings_table(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| l.contains("| Card | Rating |"))?;
    let end = (start..lines.len())
        .find(|&i| !lines[i].trim().starts_with('|'))
        .unwrap_or(lines.len());
    Some(lines[start..end].join("\n"))
}

/// The playbook file a read call read, if it read one, at whatever lines it read. A
/// byte-range read (Antigravity's `ByteOffset`) can't be read again, so it has none.
pub fn playbook_file_ref(
    tool: &str,
    args: &Map<String, Value>,
    digest: Option<&str>,
) -> Option<FileRef> {
    if !["read_file", "read"].contains(&tool_name(tool).to_lowercase().as_str())
        || args.contains_key("ByteOffset")
    {
        return None;
    }
    let path = ["path", "file_path", "Path", "AbsolutePath"]
        .iter()
        .find_map(|k| args.get(*k)?.as_str())?;
    Some(FileRef {
        repo: PLAYBOOK_REPO.into(),
        path: playbook_path(path)?,
        digest: digest.map(String::from),
        ..FileRef::default()
    })
}

/// The exact system prompt and messages before the decision whose request is record
/// `target`.
fn prefix(
    records: &[Value],
    runner: &str,
    start: usize,
    target: usize,
    digest: Option<&str>,
) -> (String, Vec<Message>) {
    let mut system = String::new();
    let mut initial_user = String::new();
    for rec in records.iter().take(start + 5) {
        let data = &rec["data"];
        match rec["kind"].as_str() {
            Some("direct_instructions") if system.is_empty() => {
                system = text(&data["instructions"])
            }
            Some("native_request") => {
                if system.is_empty() {
                    system = text(&data["system"]);
                }
                if initial_user.is_empty() {
                    initial_user = text(&data["prompt"]);
                }
            }
            Some("seat") if system.is_empty() => system = text(&data["agent"]["instructions"]),
            Some("direct_input") if data["role"] == "user" && initial_user.is_empty() => {
                initial_user = content_text(&data["content"])
            }
            _ => {}
        }
    }
    let mut messages = vec![];
    if !initial_user.is_empty() {
        messages.push(Message::user(initial_user));
    }
    let slice = &records[start.min(target)..target];
    match runner {
        "direct" => replay_direct(slice, &mut messages, digest),
        "antigravity" => replay_antigravity(slice, &mut messages, digest),
        "claude" => replay_claude(slice, &mut messages, digest),
        "codex" => replay_codex(slice, &mut messages, digest),
        _ => replay_requests(slice, &mut messages, digest),
    }
    // The prefix ends where the agent is to answer, never on its own turn.
    while messages.len() > 1 && messages.last().is_some_and(|m| m.role == "assistant") {
        messages.pop();
    }
    (system, messages)
}

fn result(
    call_id: &str,
    name: &str,
    content: String,
    ok: bool,
    file_ref: Option<FileRef>,
) -> ToolResult {
    ToolResult {
        call_id: call_id.into(),
        name: name.into(),
        content,
        ok,
        file_ref,
    }
}

fn replay_direct(slice: &[Value], messages: &mut Vec<Message>, digest: Option<&str>) {
    let mut thinking: Vec<String> = vec![];
    let mut said: Vec<String> = vec![];
    let mut calls: Vec<ToolCall> = vec![];
    let mut meta: BTreeMap<String, (String, Map<String, Value>)> = BTreeMap::new();
    let flush = |messages: &mut Vec<Message>,
                 thinking: &mut Vec<String>,
                 said: &mut Vec<String>,
                 calls: &mut Vec<ToolCall>| {
        if !thinking.is_empty() || !said.is_empty() || !calls.is_empty() {
            messages.push(Message::assistant(
                said.join("\n"),
                thinking.join("\n"),
                std::mem::take(calls),
            ));
            thinking.clear();
            said.clear();
        }
    };
    let mut first_user_seen = !messages.is_empty();
    for rec in slice {
        let data = &rec["data"];
        match rec["kind"].as_str() {
            Some("direct_input") if data["role"] == "user" => {
                let content = content_text(&data["content"]);
                if !first_user_seen {
                    messages.push(Message::user(content));
                    first_user_seen = true;
                } else if messages.first().is_some_and(|m| m.content != content) {
                    flush(messages, &mut thinking, &mut said, &mut calls);
                    messages.push(Message::user(content));
                }
            }
            Some("direct_input")
                if data.get("call_id").is_some() && data.get("output").is_some() =>
            {
                flush(messages, &mut thinking, &mut said, &mut calls);
                let id = text(&data["call_id"]);
                let (name, args) = meta
                    .get(&id)
                    .cloned()
                    .unwrap_or(("tool".into(), Map::new()));
                let file = playbook_file_ref(&name, &args, digest);
                messages.push(Message::tool(result(
                    &id,
                    &name,
                    text(&data["output"]),
                    true,
                    file,
                )));
            }
            Some("native_event") if data["type"] == "item.completed" => {
                let item = &data["item"];
                match item["type"].as_str() {
                    Some("reasoning") => {
                        let mut t = text(&item["text"]);
                        if t.is_empty() {
                            t = (item["summary"].as_array().into_iter().flatten())
                                .filter_map(|s| s["text"].as_str())
                                .collect::<Vec<_>>()
                                .join("\n");
                        }
                        if !t.is_empty() {
                            thinking.push(t);
                        }
                    }
                    Some("agent_message") if !text(&item["text"]).is_empty() => {
                        said.push(text(&item["text"]))
                    }
                    Some("function_call") => {
                        let id = [&item["call_id"], &item["id"]]
                            .into_iter()
                            .map(text)
                            .find(|s| !s.is_empty())
                            .unwrap_or_else(|| format!("call_{}", meta.len() + 1));
                        let name = tool_name(item["name"].as_str().unwrap_or("tool"));
                        let args = clean_arguments(&item["arguments"]);
                        meta.insert(id.clone(), (name.clone(), args.clone()));
                        calls.push(ToolCall {
                            id,
                            name,
                            arguments: args,
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    // The calls still pending are the decision's own: they stay out of the prefix.
}

fn replay_antigravity(slice: &[Value], messages: &mut Vec<Message>, digest: Option<&str>) {
    let mut thought = String::new();
    let mut pending: Option<(String, Map<String, Value>)> = None;
    let mut seq = 0;
    for rec in slice {
        let data = &rec["data"];
        match rec["kind"].as_str() {
            Some("request") if data["source"] == "dominion" => {
                pending = Some((
                    tool_name(data["tool"].as_str().unwrap_or("step")),
                    clean_arguments(&data["arguments"]),
                ));
            }
            Some("response") if data["source"] == "dominion" => {
                let (name, args) = pending.take().unwrap_or_else(|| {
                    (
                        tool_name(data["tool"].as_str().unwrap_or("step")),
                        Map::new(),
                    )
                });
                seq += 1;
                let id = format!("agy_{seq}");
                let reply = &data["reply"];
                messages.push(Message::assistant(
                    String::new(),
                    std::mem::take(&mut thought),
                    vec![ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        arguments: args,
                    }],
                ));
                messages.push(Message::tool(result(
                    &id,
                    &name,
                    text(&reply["text"]),
                    reply["ok"].as_bool().unwrap_or(true),
                    None,
                )));
            }
            Some("native_event") if data["event"] == "step_update" => {
                let step = &data["step_update"];
                match step["step_type"].as_str() {
                    Some("agent_thought") => {
                        thought.push_str(step["text_delta"].as_str().unwrap_or(""))
                    }
                    Some("tool") if step["state"] == "DONE" => {
                        let info = &step["tool_info"];
                        let raw = (info["name"].as_str())
                            .or_else(|| step["tool_name"].as_str())
                            .unwrap_or("");
                        // Game tools come from their cleaner request and response records.
                        if raw.starts_with("mcp_dominion_") {
                            continue;
                        }
                        let name = tool_name(raw);
                        let args = clean_arguments(&info["parameters"]);
                        seq += 1;
                        let id = format!("agy_{seq}");
                        let file = playbook_file_ref(&name, &args, digest);
                        messages.push(Message::assistant(
                            String::new(),
                            std::mem::take(&mut thought),
                            vec![ToolCall {
                                id: id.clone(),
                                name: name.clone(),
                                arguments: args,
                            }],
                        ));
                        messages.push(Message::tool(result(
                            &id,
                            &name,
                            text(&info["output"]),
                            true,
                            file,
                        )));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Claude Code streams each content block of a message as an `assistant` event of its
/// own under the message's id: they make one message, each block once.
fn replay_claude(slice: &[Value], messages: &mut Vec<Message>, digest: Option<&str>) {
    let mut meta: BTreeMap<String, (String, Map<String, Value>)> = BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut current: Option<String> = None;
    for rec in slice.iter().filter(|r| r["kind"] == "native_event") {
        let data = &rec["data"];
        let message = &data["message"];
        let blocks = message["content"].as_array().into_iter().flatten();
        match data["type"].as_str() {
            Some("assistant") => {
                let id = message["id"].as_str().map(String::from);
                let continues = id.is_some()
                    && id == current
                    && messages.last().is_some_and(|m| m.role == "assistant");
                if !continues {
                    messages.push(Message {
                        role: "assistant".into(),
                        ..Message::default()
                    });
                }
                current = id.clone();
                let last = messages.last_mut().expect("an assistant message");
                let join = |into: &mut String, more: String| {
                    if !into.is_empty() {
                        into.push('\n');
                    }
                    into.push_str(more.trim());
                };
                for block in blocks {
                    if !seen.insert(format!("{}:{block}", id.as_deref().unwrap_or(""))) {
                        continue;
                    }
                    match block["type"].as_str() {
                        Some("thinking") if !text(&block["thinking"]).is_empty() => {
                            let mut thinking = last.thinking.take().unwrap_or_default();
                            join(&mut thinking, text(&block["thinking"]));
                            last.thinking = Some(thinking);
                        }
                        Some("text") if !text(&block["text"]).is_empty() => {
                            join(&mut last.content, text(&block["text"]))
                        }
                        Some("tool_use") => {
                            let id = Some(text(&block["id"]))
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| format!("claude_{}", meta.len() + 1));
                            let name = tool_name(block["name"].as_str().unwrap_or("tool"));
                            let args = clean_arguments(&block["input"]);
                            meta.insert(id.clone(), (name.clone(), args.clone()));
                            last.tool_calls.push(ToolCall {
                                id,
                                name,
                                arguments: args,
                            });
                        }
                        _ => {}
                    }
                }
                if last.content.is_empty() && last.thinking.is_none() && last.tool_calls.is_empty()
                {
                    messages.pop();
                    current = None;
                }
            }
            Some("user") => {
                let (mut results, mut said) = (vec![], vec![]);
                for block in blocks {
                    match block["type"].as_str() {
                        Some("tool_result") => {
                            let id = text(&block["tool_use_id"]);
                            let (name, args) = meta
                                .get(&id)
                                .cloned()
                                .unwrap_or(("tool".into(), Map::new()));
                            let file = playbook_file_ref(&name, &args, digest);
                            let ok = !block["is_error"].as_bool().unwrap_or(false);
                            results.push(result(
                                &id,
                                &name,
                                content_text(&block["content"]),
                                ok,
                                file,
                            ));
                        }
                        Some("text") if !text(&block["text"]).is_empty() => {
                            said.push(text(&block["text"]))
                        }
                        _ => {}
                    }
                }
                if !results.is_empty() || !said.is_empty() {
                    messages.push(Message {
                        role: if said.is_empty() { "tool" } else { "user" }.into(),
                        content: said.join("\n").trim().into(),
                        tool_results: results,
                        ..Message::default()
                    });
                }
            }
            _ => {}
        }
    }
}

fn replay_codex(slice: &[Value], messages: &mut Vec<Message>, _digest: Option<&str>) {
    let (mut thinking, mut said): (Vec<String>, Vec<String>) = (vec![], vec![]);
    for rec in slice.iter().filter(|r| r["kind"] == "native_event") {
        let data = &rec["data"];
        if data["type"] != "item.completed" {
            continue;
        }
        let item = &data["item"];
        let n = messages.len();
        let mut exchange =
            |id: String, name: String, args: Map<String, Value>, content: String, ok: bool| {
                messages.push(Message::assistant(
                    said.join("\n"),
                    thinking.join("\n"),
                    vec![ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        arguments: args,
                    }],
                ));
                thinking.clear();
                said.clear();
                messages.push(Message::tool(result(&id, &name, content, ok, None)));
            };
        match item["type"].as_str() {
            Some("reasoning") if !text(&item["text"]).is_empty() => {
                thinking.push(text(&item["text"]))
            }
            Some("agent_message") if !text(&item["text"]).is_empty() => {
                said.push(text(&item["text"]))
            }
            Some("mcp_tool_call") => {
                let id = Some(text(&item["id"]))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("codex_{n}"));
                let name = tool_name(item["tool"].as_str().unwrap_or("tool"));
                let res = &item["result"];
                let content = match res["content"].as_array() {
                    Some(parts) => parts
                        .iter()
                        .filter_map(|c| c["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    None if !res.is_null() => text(res),
                    None => text(&item["error"]),
                };
                exchange(
                    id,
                    name,
                    clean_arguments(&item["arguments"]),
                    content,
                    item["error"].is_null(),
                );
            }
            Some("command_execution") => {
                let id = Some(text(&item["id"]))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("codex_cmd_{n}"));
                let args = Map::from_iter([("command".to_string(), json!(text(&item["command"])))]);
                let ok = item["exit_code"].as_i64().unwrap_or(0) == 0;
                exchange(
                    id,
                    "shell".into(),
                    args,
                    text(&item["aggregated_output"]),
                    ok,
                );
            }
            _ => {}
        }
    }
}

fn replay_requests(slice: &[Value], messages: &mut Vec<Message>, digest: Option<&str>) {
    let mut pending: Option<(String, Map<String, Value>)> = None;
    let mut seq = 0;
    for rec in slice {
        let data = &rec["data"];
        match rec["kind"].as_str() {
            Some("request") => {
                pending = Some((
                    tool_name(data["tool"].as_str().unwrap_or("tool")),
                    clean_arguments(&data["arguments"]),
                ))
            }
            Some("response") => {
                let (name, args) = pending.take().unwrap_or_else(|| {
                    (
                        tool_name(data["tool"].as_str().unwrap_or("tool")),
                        Map::new(),
                    )
                });
                seq += 1;
                let id = format!("req_{seq}");
                let reply = &data["reply"];
                let file = playbook_file_ref(&name, &args, digest);
                messages.push(Message::assistant(
                    String::new(),
                    String::new(),
                    vec![ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        arguments: args,
                    }],
                ));
                messages.push(Message::tool(result(
                    &id,
                    &name,
                    text(&reply["text"]),
                    reply["ok"].as_bool().unwrap_or(true),
                    file,
                )));
            }
            _ => {}
        }
    }
}

/// What a capture records about the position besides the archive.
#[derive(Default)]
pub struct CaptureOptions {
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub best: Vec<String>,
    pub acceptable: Vec<String>,
    pub blunder: Vec<String>,
    pub notes: String,
    /// `created_at`.
    pub now: String,
}

/// Slices an archive into a self-contained case for the decision `selector` names.
pub fn extract_case(
    archive: &Path,
    selector: &str,
    case_id: &str,
    options: CaptureOptions,
) -> Result<DecisionCase, String> {
    let path = archive_path(archive)?;
    let records = load_records(&path)?;
    let decisions = list_decisions(&records);
    let chosen = select(&decisions, selector)?;
    let target = chosen.record_index;
    let runner = runner_kind(&records);
    let start = (records.iter())
        .position(|r| {
            matches!(
                r["kind"].as_str(),
                Some("native_request" | "direct_instructions")
            )
        })
        .unwrap_or(0);

    let (mut setup, mut agent, mut job) = (Value::Null, Value::Null, Value::Null);
    for rec in records.iter().take(20) {
        match rec["kind"].as_str() {
            Some("setup") => setup = rec["data"].clone(),
            Some("seat") => {
                agent = rec["data"]["agent"].clone();
                job = rec["data"]["job"].clone();
            }
            _ => {}
        }
    }
    let playbook_meta = if setup["playbook"].is_object() {
        setup["playbook"].clone()
    } else {
        json!({})
    };
    let digest = playbook_meta["digest"].as_str();

    let mut latest = Value::Null;
    let mut clock = Value::Null;
    let mut glossary: BTreeMap<String, Value> = BTreeMap::new();
    let mut log: BTreeMap<i64, Value> = BTreeMap::new();
    let mut ratings: Option<String> = None;
    let mut analyst: Vec<String> = vec![];
    let analyst_line = Regex::new(ANALYST_PATTERN).expect("analyst pattern");
    for rec in &records[..target] {
        let data = &rec["data"];
        match rec["kind"].as_str() {
            Some("native_request") => {
                ratings = card_ratings_table(&text(&data["prompt"])).or(ratings)
            }
            Some("direct_input") if data["role"] == "user" => {
                ratings = card_ratings_table(&content_text(&data["content"])).or(ratings)
            }
            Some("response") => {
                let reply = &data["reply"];
                let said = text(&reply["text"]);
                if data["source"] == "playbook" && data["tool"] == "card_ratings" {
                    ratings = card_ratings_table(&said).or(ratings);
                }
                if data["source"] == "dominion" {
                    for line in said.lines() {
                        if analyst_line.is_match(line) && !analyst.iter().any(|l| l == line) {
                            analyst.push(line.into());
                        }
                    }
                    let json = &reply["json"];
                    if json["clock"].is_object() {
                        clock = json["clock"].clone();
                    }
                    for card in json["glossary"].as_array().into_iter().flatten() {
                        if let Some(name) = card["name"].as_str() {
                            glossary.insert(name.into(), card.clone());
                        }
                    }
                    if let Some(view) = view_of(json) {
                        latest = view.clone();
                        for entry in json["batch"]["log"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .chain(view["sinceLastDecision"].as_array().into_iter().flatten())
                            .chain(view["log"].as_array().into_iter().flatten())
                        {
                            if let Some(seq) = entry["seq"].as_i64() {
                                log.insert(seq, entry.clone());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let (system, messages) = prefix(&records, runner, start, target, digest);
    let mut system_refs = vec![];
    if system.contains(LIVE_DECISIONS_HEADING) {
        system_refs.push(FileRef {
            repo: PLAYBOOK_REPO.into(),
            path: LIVE_DECISIONS_PATH.into(),
            digest: digest.map(String::from),
            section: Some(LIVE_DECISIONS_HEADING.into()),
            stop_markers: LIVE_DECISIONS_STOP_MARKERS.map(String::from).to_vec(),
            ..FileRef::default()
        });
    }

    let request = &records[target]["data"];
    let tool = tool_name(request["tool"].as_str().unwrap_or("step"));
    let args = clean_arguments(&request["arguments"]);
    let decision = if latest["decision"].is_object() {
        latest["decision"].clone()
    } else {
        json!({})
    };
    let canonical = canonical_from_request(&tool, &args, &decision);
    let some = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(String::from);
    let observed = ObservedAction {
        rationale: args.get("why").map(text).unwrap_or_default(),
        model: some(&setup["model"]).or_else(|| some(&agent["model"])),
        harness: some(&setup["program"])
            .or_else(|| some(&agent["program"]))
            .or(Some(runner.into())),
        agent_name: some(&setup["agent"]),
        source_archive: path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned()),
        tool,
        arguments: args,
        canonical: canonical.clone(),
    };

    let mut entries = vec![];
    for (tier, score, patterns) in [
        ("best", 1.0, &options.best),
        ("acceptable", 0.5, &options.acceptable),
        ("blunder", 0.0, &options.blunder),
    ] {
        if !patterns.is_empty() {
            entries.push(RubricEntry::new(tier, score, patterns.clone()));
        }
    }
    if entries.is_empty() {
        // A placeholder marking the observed move, so the case validates until its
        // rubric is written.
        let mut entry = RubricEntry::new("blunder", 0.0, vec![canonical.clone()]);
        entry.note = "Observed action from source archive (edit rubric in case.json).".into();
        entries.push(entry);
    }

    let target_info = json!({
        "decision_id": some(&decision["id"]).unwrap_or_else(|| chosen.decision_id.clone()),
        "prompt": some(&decision["prompt"]).unwrap_or_else(|| chosen.prompt.clone()),
        "kind": decision["kind"],
        "min": decision.get("min").cloned().unwrap_or(json!(1)),
        "max": decision.get("max").cloned().unwrap_or(json!(1)),
        "ordered": decision["ordered"].as_bool().unwrap_or(false),
        "nameAny": decision["nameAny"].as_bool().unwrap_or(false),
        "options": decision.get("options").filter(|o| o.is_array()).cloned().unwrap_or(json!([])),
    });
    let turn = &latest["turn"];
    let game = &latest["game"];
    let title = options.title.unwrap_or_else(|| {
        let number = match &turn["number"] {
            Value::Null => "?".into(),
            n => text(n),
        };
        let what = some(&target_info["prompt"]).unwrap_or_else(|| canonical.clone());
        format!("Turn {number}: {what}")
    });
    let state = json!({
        "view": latest,
        "clock": clock,
        "glossary": glossary.into_values().collect::<Vec<_>>(),
        "log": log.into_values().collect::<Vec<_>>(),
        "card_ratings": ratings,
        "analyst_notes": analyst,
    });
    let or_empty = |v: &Value| if v.is_null() { json!([]) } else { v.clone() };
    Ok(DecisionCase {
        meta: CaseMeta {
            schema: super::ir::SCHEMA.into(),
            id: case_id.into(),
            title,
            domain: "dominion".into(),
            created_at: options.now,
            tags: options.tags,
            target: target_info,
            rubric: Rubric {
                entries,
                notes: options.notes,
                ..Rubric::default()
            },
            metadata: json!({
                "game_id": some(&game["id"]).map(Value::from).unwrap_or_else(|| job["game_id"].clone()),
                "kingdom": or_empty(&game["kingdom"]),
                "landscapes": or_empty(&game["landscapes"]),
                "turn": turn["number"],
                "decision_seq": chosen.seq_index,
                "source_playbook": playbook_meta,
                "source_runner": runner,
            }),
            observed: Some(observed),
        },
        context: Context {
            schema: super::ir::SCHEMA.into(),
            system,
            system_refs,
            messages,
            state,
        },
    })
}

fn zone_counts(zone: &Value) -> String {
    if !zone.is_object() {
        return "0".into();
    }
    let mut parts: Vec<String> = (zone["known"].as_object().into_iter().flatten())
        .map(|(name, n)| match n.as_i64() {
            Some(1) => name.clone(),
            _ => format!("{} {name}", text(n)),
        })
        .collect();
    let unknown = zone["unknown"].as_i64().unwrap_or(0);
    if unknown != 0 {
        parts.push(format!("{unknown} unknown"));
    }
    let inside = parts.join(", ");
    match &zone["count"] {
        Value::Null if inside.is_empty() => "empty".into(),
        Value::Null => inside,
        count if inside.is_empty() => text(count),
        count => format!("{} ({inside})", text(count)),
    }
}

fn cost_text(cost: &Value) -> String {
    if !cost.is_object() {
        return "-".into();
    }
    let mut parts = vec![];
    if !cost["coins"].is_null() {
        parts.push(format!("${}", text(&cost["coins"])));
    }
    let nonzero = |v: &Value| !v.is_null() && v.as_i64() != Some(0);
    if nonzero(&cost["potions"]) {
        parts.push(format!("{}P", text(&cost["potions"])));
    }
    if nonzero(&cost["debt"]) {
        parts.push(format!("{}D", text(&cost["debt"])));
    }
    if parts.is_empty() {
        "$0".into()
    } else {
        parts.join("+")
    }
}

/// What a replay asks for: the decision's answer as one JSON object.
pub fn replay_instruction(case: &DecisionCase) -> String {
    let target = &case.meta.target;
    format!(
        "Answer the open decision `{}` (choose {}-{}) right now. Output ONLY a single JSON object with keys `decision`, `indices`, `expect`, and `why` (plus `name` only if `nameAny` is true). Pick legal option index(es) from the DECISION list above.",
        text(&target["decision_id"]),
        text(target.get("min").unwrap_or(&json!(1))),
        text(target.get("max").unwrap_or(&json!(1))),
    )
}

/// A history-free prompt for the decision, from the case's game state.
pub fn clean_state_prompt(case: &DecisionCase, include_analyst: bool) -> String {
    let state = &case.context.state;
    let view = &state["view"];
    let (game, turn, you) = (&view["game"], &view["turn"], &view["you"]);
    let target = &case.meta.target;
    let or = |v: &Value, d: &str| if v.is_null() { d.to_string() } else { text(v) };
    let num = |v: &Value| or(v, "0");
    let mut lines = vec![format!(
        "GAME {}: turn {}, {}, actions {}, buys {}, coins {}{}",
        or(&game["id"], "?"),
        or(&turn["number"], "?"),
        if turn["yourTurn"].as_bool().unwrap_or(false) {
            "your turn".to_string()
        } else {
            or(&turn["activePlayer"], "?")
        },
        num(&turn["actions"]),
        num(&turn["buys"]),
        num(&turn["coins"]),
        if turn["debt"].as_i64().unwrap_or(0) != 0 {
            format!(", debt {}", text(&turn["debt"]))
        } else {
            String::new()
        },
    )];
    let player = |lines: &mut Vec<String>, label: &str, p: &Value, name: &str| {
        lines.push(format!(
            "{label}: {} ({} VP)",
            or(&p["name"], name),
            num(&p["vp"])
        ));
        for (zone, key) in [
            ("hand", "hand"),
            ("in play", "inPlay"),
            ("deck", "deck"),
            ("discard", "discard"),
            ("owned", "owned"),
        ] {
            lines.push(format!("  {zone}: {}", zone_counts(&p[key])));
        }
    };
    lines.push(String::new());
    player(&mut lines, "YOU", you, "You");
    if you["counters"].as_object().is_some_and(|c| !c.is_empty()) {
        lines.push(format!("  counters: {}", you["counters"]));
    }
    for opponent in view["opponents"].as_array().into_iter().flatten() {
        player(&mut lines, "OPPONENT", opponent, "?");
    }
    lines.extend([String::new(), "SUPPLY".into()]);
    for pile in view["supply"].as_array().into_iter().flatten() {
        let tokens = pile["tokens"]
            .as_object()
            .filter(|t| !t.is_empty())
            .map(|t| format!(" tokens={}", Value::Object(t.clone())))
            .unwrap_or_default();
        lines.push(format!(
            "  {}: {} ({} left){tokens}",
            text(&pile["card"]),
            cost_text(&pile["cost"]),
            text(&pile["count"])
        ));
    }
    if let Some(landscapes) = view["landscapes"].as_array().filter(|l| !l.is_empty()) {
        lines.extend([String::new(), "LANDSCAPES".into()]);
        for l in landscapes {
            let cost = if l["cost"].is_object() {
                format!(" ({})", cost_text(&l["cost"]))
            } else {
                String::new()
            };
            lines.push(format!(
                "  {} [{}]{cost}",
                text(&l["card"]),
                text(&l["kind"])
            ));
        }
    }
    if let Some(lasting) = view["lasting"].as_array().filter(|l| !l.is_empty()) {
        lines.extend([String::new(), "LASTING EFFECTS".into()]);
        for l in lasting {
            lines.push(format!(
                "  {} (owner seat {})",
                text(&l["card"]),
                text(&l["owner"])
            ));
        }
    }
    if view["trash"]["count"].as_i64().unwrap_or(0) != 0 {
        lines.extend([
            String::new(),
            format!("TRASH: {}", zone_counts(&view["trash"])),
        ]);
    }
    if let Some(log) = state["log"].as_array().filter(|l| !l.is_empty()) {
        lines.extend([String::new(), "GAME LOG".into()]);
        for entry in log {
            let said = text(&entry["text"]);
            if !said.is_empty() && entry["type"] != "decision" {
                lines.push(format!("  {}: {said}", text(&entry["seq"])));
            }
        }
    }
    if let Some(glossary) = state["glossary"].as_array().filter(|g| !g.is_empty()) {
        lines.extend([String::new(), "CARD REFERENCE".into()]);
        for card in glossary {
            let types: Vec<String> = card["types"]
                .as_array()
                .into_iter()
                .flatten()
                .map(text)
                .collect();
            lines.push(format!(
                "  {} ({}) [{}]: {}",
                text(&card["name"]),
                cost_text(&card["cost"]),
                types.join(" - "),
                text(&card["text"])
            ));
        }
    }
    if let Some(ratings) = state["card_ratings"].as_str().filter(|r| !r.is_empty()) {
        lines.extend([String::new(), "CARD RATINGS".into(), ratings.into()]);
    }
    if include_analyst
        && let Some(notes) = state["analyst_notes"].as_array().filter(|n| !n.is_empty())
    {
        lines.extend([String::new(), "ANALYST NOTES".into()]);
        lines.extend(notes.iter().map(text));
    }
    lines.push(String::new());
    lines.push(format!(
        "DECISION {}: {}",
        text(&target["decision_id"]),
        text(&target["prompt"])
    ));
    lines.push(format!(
        "  choose {}-{}",
        text(target.get("min").unwrap_or(&json!(1))),
        text(target.get("max").unwrap_or(&json!(1)))
    ));
    for option in case.options() {
        lines.push(format!(
            "    {}: {}",
            text(&option["index"]),
            option_label(option)
        ));
    }
    lines.push(String::new());
    lines.push(replay_instruction(case));
    lines.join("\n")
}

/// A model's answer as the rubric names it, whether it is legal, and why not.
pub fn normalize_action(
    parsed: Option<&Map<String, Value>>,
    target: &Value,
) -> (String, bool, Option<String>) {
    let Some(parsed) = parsed else {
        return (
            String::new(),
            false,
            Some("no parsed decision object".into()),
        );
    };
    let options = super::ir::options(target);
    let by_index: BTreeMap<i64, &Value> = options
        .iter()
        .filter_map(|o| Some((o["index"].as_i64()?, o)))
        .collect();
    let by_label: BTreeMap<String, &Value> = options
        .iter()
        .map(|o| (option_label(o).to_lowercase(), o))
        .collect();
    if target["nameAny"].as_bool().unwrap_or(false)
        && let Some(name) = parsed
            .get("name")
            .filter(|n| !n.is_null() && n.as_str() != Some(""))
    {
        return (format!("Name {}", text(name)), true, None);
    }
    let expect = parsed.get("expect").and_then(Value::as_array);
    let mut indices: Vec<i64> = vec![];
    if let Some(raw) = parsed.get("indices").and_then(Value::as_array) {
        for item in raw {
            let index = item
                .as_i64()
                .or_else(|| item.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
                .or_else(|| item.as_str()?.trim().parse().ok());
            match index {
                Some(i) => indices.push(i),
                None => {
                    return (
                        Value::Array(raw.clone()).to_string(),
                        false,
                        Some(format!("non-integer index {item}")),
                    );
                }
            }
        }
    } else if let Some(expect) = expect.filter(|e| !e.is_empty()) {
        for label in expect {
            match by_label.get(&text(label).trim().to_lowercase()) {
                Some(option) => indices.push(option["index"].as_i64().unwrap_or(-1)),
                None => {
                    let joined = expect.iter().map(text).collect::<Vec<_>>().join(" + ");
                    return (
                        joined,
                        false,
                        Some(format!("unknown expect label {:?}", text(label))),
                    );
                }
            }
        }
    } else {
        return (String::new(), false, Some("missing indices".into()));
    }
    let (min, max) = (
        target["min"].as_i64().unwrap_or(0),
        target["max"].as_i64().unwrap_or(1),
    );
    let count = indices.len() as i64;
    let shown = format!("{indices:?}");
    if !(min..=max).contains(&count) {
        return (
            shown,
            false,
            Some(format!("chosen count {count} outside [{min}, {max}]")),
        );
    }
    if indices.is_empty() {
        return ("Pass / None".into(), true, None);
    }
    let mut labels = vec![];
    for index in &indices {
        match by_index.get(index) {
            Some(option) => labels.push(option_label(option)),
            None => {
                return (
                    format!("#{index}"),
                    false,
                    Some(format!("index {index} not in legal options")),
                );
            }
        }
    }
    // An expect that disagrees with its index is a misread, as dominion/play@1 refuses it.
    if let Some(expect) = expect.filter(|e| e.len() == labels.len()) {
        for (wanted, actual) in expect.iter().zip(&labels) {
            let (w, a) = (
                text(wanted).trim().to_lowercase(),
                actual.trim().to_lowercase(),
            );
            if !w.is_empty() && !a.contains(&w) && !w.contains(&a) {
                return (
                    format!("{actual} (expect mismatch: {})", text(wanted)),
                    false,
                    Some(format!(
                        "expect {:?} does not match option {actual:?}",
                        text(wanted)
                    )),
                );
            }
        }
    }
    (labels.join(" + "), true, None)
}
