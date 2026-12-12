//! The direct Anthropic agent: plays a seat by calling the Messages API itself, with no CLI
//! between the model and the game. It has the direct OpenAI agent's brief and tools
//! (`crate::openai`), and signs in with an API key.
//!
//! Claude's thinking blocks are bound to the conversation before them, so the history is
//! only ever appended to: once it has outgrown its limit the API clears old game updates
//! itself (`clear_tool_uses`) where the OpenAI agent replaces them in its input.

use crate::archive::{Archive, call};
use crate::house::Job;
use crate::openai::{
    CANCELLED, DEFAULT_KEEP_RESULTS, MAX_NUDGES, card_ratings, direct_instructions, list_files,
    playbook_call, read_body_cancellable, read_file, token, user_message,
};
use crate::runner::AgentSpec;
use crate::runner::aside::Fork;
use crate::runner::provider::{PlayerOpening, Seat};
use crate::usage::Tally;
use dominion_protocol::lobby::InferenceSpeed;
use serde_json::{Value, json};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const VERSION: &str = "2026-10-21";
const BETAS: &str = "context-management-2025-06-27";
const DEFAULT_KEY_ENV: &str = "ANTHROPIC_API_KEY";
/// The workspace a key that isn't scoped to one bills to (a user key, `sk-ant-usr-`).
const WORKSPACE_ENV: &str = "ANTHROPIC_WORKSPACE_ID";
const MAX_TOKENS: u64 = 64_000;
/// The input tokens a conversation may reach before old game updates are cleared: well
/// over any game played, and inside every current model's window but Haiku 4.5's.
const DEFAULT_CONTEXT_TOKENS: u64 = 500_000;
/// The playbook's tools: reference the model read once, never cleared.
const PLAYBOOK_TOOLS: [&str; 3] = ["read_file", "list_files", "card_ratings"];

struct Session {
    key: String,
    workspace: Option<String>,
    agent: ureq::Agent,
}

impl Session {
    fn new(spec: &AgentSpec) -> Result<Self, String> {
        let var = spec.api_key_env.as_deref().unwrap_or(DEFAULT_KEY_ENV);
        let key =
            std::env::var(var).map_err(|_| format!("{var} is unset: it names the API key"))?;
        let seconds = u64::from(spec.response_seconds.unwrap_or(900));
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(seconds)))
            .http_status_as_error(false)
            .build()
            .into();
        let workspace = std::env::var(WORKSPACE_ENV).ok().filter(|w| !w.is_empty());
        Ok(Self {
            key,
            workspace,
            agent,
        })
    }

    async fn respond(&self, body: &Value) -> Result<Reply, String> {
        self.respond_cancellable(body, &CancellationToken::new())
            .await
    }

    async fn respond_cancellable(
        &self,
        body: &Value,
        cancel: &CancellationToken,
    ) -> Result<Reply, String> {
        let mut delay = Duration::from_secs(2);
        let mut attempt = 0;
        loop {
            if cancel.is_cancelled() {
                return Err(CANCELLED.into());
            }
            attempt += 1;
            let agent = self.agent.clone();
            let key = self.key.clone();
            let workspace = self.workspace.clone();
            let payload = serde_json::to_vec(body).map_err(|e| e.to_string())?;
            let blocking_cancel = cancel.clone();
            let handle = tokio::task::spawn_blocking(move || {
                if blocking_cancel.is_cancelled() {
                    return Err(CANCELLED.to_string());
                }
                let mut request = agent
                    .post(API_URL)
                    .header("Content-Type", "application/json")
                    .header("Accept", "text/event-stream")
                    .header("x-api-key", &key)
                    .header("anthropic-version", VERSION)
                    .header("anthropic-beta", BETAS);
                if let Some(workspace) = &workspace {
                    request = request.header("anthropic-workspace-id", workspace);
                }
                let mut reply = request
                    .send(payload.as_slice())
                    .map_err(|e| e.to_string())?;
                let status = reply.status().as_u16();
                let text =
                    read_body_cancellable(reply.body_mut(), 256 * 1024 * 1024, &blocking_cancel)?;
                Ok::<_, String>((status, text))
            });
            let reply = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(CANCELLED.into()),
                res = handle => res.map_err(|e| e.to_string())?,
            };
            let (status, text) = match reply {
                Ok(reply) => reply,
                Err(_) if cancel.is_cancelled() => return Err(CANCELLED.into()),
                Err(e) if attempt < 5 => {
                    eprintln!("dominion agents: Anthropic request failed ({e}); retrying");
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => return Err(CANCELLED.into()),
                        () = tokio::time::sleep(delay) => {}
                    }
                    delay *= 2;
                    continue;
                }
                Err(e) => return Err(format!("Anthropic: {e}")),
            };
            match status {
                200 => match parse_stream(&text) {
                    Err(e) if e.overloaded && attempt < 6 => {}
                    result => return result.map_err(|e| e.message),
                },
                429 | 500..=599 if attempt < 6 => {}
                _ => return Err(format!("Anthropic: HTTP {status}: {}", snippet(&text))),
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(CANCELLED.into()),
                () = tokio::time::sleep(delay) => {}
            }
            delay *= 2;
        }
    }
}

fn snippet(text: &str) -> String {
    text.chars().take(500).collect()
}

/// A streamed message, put back together.
#[derive(Debug)]
struct Reply {
    content: Vec<Value>,
    stop_reason: String,
    stop_details: Value,
    usage: Value,
    context_management: Value,
}

#[derive(Debug)]
struct StreamError {
    message: String,
    /// A transient failure reported in the stream, worth retrying.
    overloaded: bool,
}

fn parse_stream(text: &str) -> Result<Reply, StreamError> {
    let fail = |message: String| StreamError {
        message,
        overloaded: false,
    };
    let mut content: Vec<Value> = vec![];
    let mut partial: Vec<Option<String>> = vec![];
    let mut reply = Reply {
        content: vec![],
        stop_reason: String::new(),
        stop_details: Value::Null,
        usage: json!({}),
        context_management: Value::Null,
    };
    let mut stopped = false;
    for line in text.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let Ok(event) = serde_json::from_str::<Value>(data.trim()) else {
            continue;
        };
        let index = event["index"].as_u64().unwrap_or(0) as usize;
        match event["type"].as_str() {
            Some("message_start") => {
                if let Some(usage) = event["message"]["usage"].as_object() {
                    reply.usage = Value::Object(usage.clone());
                }
            }
            Some("content_block_start") => {
                if content.len() <= index {
                    content.resize(index + 1, Value::Null);
                    partial.resize(index + 1, None);
                }
                content[index] = event["content_block"].clone();
                if content[index]["type"] == "tool_use" {
                    partial[index] = Some(String::new());
                }
            }
            Some("content_block_delta") => {
                let Some(block) = content.get_mut(index) else {
                    return Err(fail(format!(
                        "Anthropic: a delta for block {index} before it"
                    )));
                };
                let delta = &event["delta"];
                let append = |block: &mut Value, field: &str, more: &Value| {
                    let text = format!(
                        "{}{}",
                        block[field].as_str().unwrap_or(""),
                        more.as_str().unwrap_or("")
                    );
                    block[field] = json!(text);
                };
                match delta["type"].as_str() {
                    Some("text_delta") => append(block, "text", &delta["text"]),
                    Some("thinking_delta") => append(block, "thinking", &delta["thinking"]),
                    Some("signature_delta") => append(block, "signature", &delta["signature"]),
                    Some("input_json_delta") => {
                        if let Some(Some(json)) = partial.get_mut(index) {
                            json.push_str(delta["partial_json"].as_str().unwrap_or(""));
                        }
                    }
                    _ => {}
                }
            }
            Some("content_block_stop") => {
                if let Some(Some(json)) = partial.get_mut(index).map(Option::take) {
                    let input = if json.trim().is_empty() {
                        json!({})
                    } else {
                        serde_json::from_str(&json).map_err(|e| {
                            fail(format!(
                                "Anthropic: tool input isn't JSON ({e}): {}",
                                snippet(&json)
                            ))
                        })?
                    };
                    content[index]["input"] = input;
                }
            }
            Some("message_delta") => {
                if let Some(reason) = event["delta"]["stop_reason"].as_str() {
                    reply.stop_reason = reason.into();
                }
                reply.stop_details = event["delta"]["stop_details"].clone();
                if let (Some(usage), Some(more)) =
                    (reply.usage.as_object_mut(), event["usage"].as_object())
                {
                    for (key, value) in more {
                        if !value.is_null() {
                            usage.insert(key.clone(), value.clone());
                        }
                    }
                }
                if !event["context_management"].is_null() {
                    reply.context_management = event["context_management"].clone();
                }
            }
            Some("message_stop") => stopped = true,
            Some("error") => {
                return Err(StreamError {
                    overloaded: event["error"]["type"] == "overloaded_error",
                    message: format!("Anthropic: {}", snippet(&event.to_string())),
                });
            }
            _ => {}
        }
    }
    if !stopped {
        return Err(fail(format!(
            "Anthropic: the response didn't complete: {}",
            snippet(text)
        )));
    }
    reply.content = content.into_iter().filter(|b| !b.is_null()).collect();
    Ok(reply)
}

/// The direct OpenAI agent's tools, as Messages API tools.
fn tools(job: &Job, playbook: bool) -> Vec<Value> {
    crate::openai::tools(&crate::harness::game_tools(job), playbook)
        .iter()
        .map(messages_tool)
        .collect()
}

/// A Responses API function tool as a Messages API tool.
pub(crate) fn messages_tool(t: &Value) -> Value {
    json!({"name": t["name"], "description": t["description"], "input_schema": t["parameters"]})
}

/// Once the conversation passes `limit` input tokens, clears all but the newest `keep`
/// game updates. Each clearing rewrites the cached conversation, so one that would free
/// little is skipped.
fn context_management(keep: usize, limit: u64) -> Value {
    json!({"edits": [{
        "type": "clear_tool_uses_20250919",
        "trigger": {"type": "input_tokens", "value": limit},
        "keep": {"type": "tool_uses", "value": keep},
        "clear_at_least": {"type": "input_tokens", "value": limit / 20},
        "exclude_tools": PLAYBOOK_TOOLS,
    }]})
}

pub(crate) async fn analyze(
    spec: &AgentSpec,
    brief: &str,
    position: &str,
    archive: &mut Archive,
) -> Result<String, String> {
    let session = Session::new(spec)?;
    let mut body = json!({
        "model":spec.model, "system":brief, "messages":[{"role":"user","content":position}],
        "thinking":{"type":"adaptive","display":"summarized"}, "stream":true, "max_tokens":MAX_TOKENS,
    });
    if let Some(effort) = &spec.effort {
        body["output_config"] = json!({"effort":effort});
    }
    if spec.speed() == InferenceSpeed::Fast {
        body["speed"] = json!("fast");
    }
    let reply = session.respond(&body).await?;
    archive.record("direct_usage", reply.usage)?;
    let text = reply
        .content
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        return Err("analysis returned no text".into());
    }
    Ok(text)
}

/// Puts `prompt` to a copy of the conversation `body` asks the model to go on with: the
/// player's last request, with one thing more said. Everything before it is as the
/// player sent it, tools included, so the prompt cache serves it; a call to a tool is
/// refused.
pub(crate) async fn aside(
    spec: &AgentSpec,
    body: &Value,
    prompt: &str,
    archive: &mut Archive,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let session = Session::new(spec)?;
    let mut body = body.clone();
    let said = json!({"type": "text", "text": prompt});
    let messages = body["messages"]
        .as_array_mut()
        .ok_or("the player has no conversation yet")?;
    let last = (messages.last_mut())
        .filter(|m| m["role"] == "user")
        .and_then(|m| m["content"].as_array_mut());
    match last {
        Some(content) => content.push(said),
        None => messages.push(json!({"role": "user", "content": [said]})),
    }
    for _ in 0..3 {
        let reply = session.respond_cancellable(&body, cancel).await?;
        archive.record("direct_usage", reply.usage.clone())?;
        let refused: Vec<Value> = (reply.content.iter())
            .filter(|b| b["type"] == "tool_use")
            .map(|b| {
                json!({"type": "tool_result", "tool_use_id": b["id"],
                "content": crate::runner::aside::NO_TOOLS, "is_error": true})
            })
            .collect();
        if refused.is_empty() {
            let text: Vec<&str> = (reply.content.iter())
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect();
            return Ok(text.join("\n"));
        }
        let messages = body["messages"].as_array_mut().expect("checked");
        messages.push(json!({"role": "assistant", "content": reply.content}));
        messages.push(json!({"role": "user", "content": refused}));
    }
    Err("it kept calling tools instead of answering".into())
}

/// One response to `body`, a Messages API request without its stream setting: its
/// content blocks and usage. The usage is also recorded in `archive`.
pub(crate) async fn respond(
    spec: &AgentSpec,
    mut body: Value,
    archive: &mut Archive,
) -> Result<(Vec<Value>, Value), String> {
    let session = Session::new(spec)?;
    body["stream"] = json!(true);
    if body.get("max_tokens").is_none() {
        body["max_tokens"] = json!(MAX_TOKENS);
    }
    let reply = session.respond(&body).await?;
    archive.record("direct_usage", reply.usage.clone())?;
    Ok((reply.content, reply.usage))
}
pub use crate::runner::provider::play;

pub(crate) async fn play_player(
    seat: &Seat<'_>,
    archive: &mut Archive,
    opening: PlayerOpening,
) -> Result<Result<String, String>, String> {
    let mut tally = Tally::default();
    let played = converse(seat, archive, opening, &mut tally).await;
    tally.finish(archive, played)
}

async fn converse(
    seat: &Seat<'_>,
    archive: &mut Archive,
    opening: PlayerOpening,
    tally: &mut Tally,
) -> Result<Result<String, String>, String> {
    let (client, spec, sandbox, job) = (seat.client.as_ref(), seat.spec, seat.sandbox, seat.job);
    let PlayerOpening {
        message: first,
        guidance,
        clocked,
        advice,
        mut seen_prompts,
    } = opening;
    let playbook = sandbox.playbook.as_deref();
    let mut instructions = direct_instructions(playbook, clocked)?;
    instructions.push_str(&guidance);
    let session = Session::new(spec)?;
    let model = spec
        .model
        .as_deref()
        .ok_or("an anthropic agent needs a model")?;
    archive.record("direct_instructions", json!({"instructions": instructions}))?;
    let mut messages = vec![];
    say(archive, &mut messages, &first)?;
    let system =
        json!([{"type": "text", "text": instructions, "cache_control": {"type": "ephemeral"}}]);
    let tools = tools(job, playbook.is_some());
    let context = context_management(
        spec.context_results.unwrap_or(DEFAULT_KEEP_RESULTS),
        spec.context_tokens.unwrap_or(DEFAULT_CONTEXT_TOKENS),
    );
    let mut cleared = 0;
    let mut nudges = 0;
    let mut over = false;
    let mut debrief = crate::harness::debrief_request(job).filter(|_| !job.official);
    let mut asked = false;
    let mut steer_rx = seat.asides.prompts();
    loop {
        let mut body = json!({
            "model": model,
            "max_tokens": MAX_TOKENS,
            "stream": true,
            "system": system,
            "tools": tools,
            "tool_choice": {"type": "auto", "disable_parallel_tool_use": true},
            "thinking": {"type": "adaptive", "display": "summarized"},
            "cache_control": {"type": "ephemeral"},
            "context_management": context,
            "messages": messages,
        });
        if let Some(effort) = &spec.effort {
            body["output_config"] = json!({"effort": effort});
        }
        if spec.speed() == InferenceSpeed::Fast {
            body["speed"] = json!("fast");
        }
        archive.record(
            "direct_request",
            json!({"model": model, "items": messages.len(), "speed": body.get("speed")}),
        )?;
        let body = std::sync::Arc::new(body);
        seat.asides.keep(Fork::Anthropic(body.clone()));
        let cancel = CancellationToken::new();
        let reply = tokio::select! {
            biased;
            state = crate::runner::aside::wait_for_prompt(&mut steer_rx, seen_prompts), if !over => {
                cancel.cancel();
                let fresh = &state.prompts[seen_prompts..];
                let steer = crate::runner::aside::steer_message(fresh, state.advising);
                archive.record("direct_steer", json!({"prompts": fresh, "advising": state.advising}))?;
                say(archive, &mut messages, &steer)?;
                seen_prompts = state.prompts.len();
                client.note_prompts_seen(seen_prompts);
                continue;
            }
            reply = session.respond_cancellable(&body, &cancel) => reply?,
        };
        let count = |field: &str| reply.usage[field].as_u64().unwrap_or(0);
        tally.request(
            count("cache_read_input_tokens"),
            count("cache_creation_input_tokens"),
            count("input_tokens"),
            count("output_tokens"),
        );
        archive.record("direct_usage", reply.usage.clone())?;
        // The API reports its clearing with every reply after it.
        let now_cleared = (reply.context_management["applied_edits"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|e| e["cleared_tool_uses"].as_u64())
            .sum::<u64>();
        if now_cleared != cleared {
            cleared = now_cleared;
            tally.cleared();
            archive.record("direct_context", reply.context_management.clone())?;
        }
        let mut calls = vec![];
        let mut said = String::new();
        for (n, block) in reply.content.iter().enumerate() {
            let id = format!("{}-{n}", messages.len());
            match block["type"].as_str() {
                Some("thinking") => {
                    if let Some(text) = block["thinking"].as_str().filter(|t| !t.is_empty()) {
                        archive.record(
                            "native_event",
                            json!({"type": "item.completed",
                            "item": {"id": id, "type": "reasoning", "text": text}}),
                        )?;
                    }
                }
                Some("text") => {
                    let text = block["text"].as_str().unwrap_or("");
                    said = if said.is_empty() {
                        text.into()
                    } else {
                        format!("{said}\n{text}")
                    };
                    archive.record(
                        "native_event",
                        json!({"type": "item.completed",
                        "item": {"id": id, "type": "agent_message", "text": text}}),
                    )?;
                }
                Some("tool_use") => {
                    archive.record(
                        "native_event",
                        json!({"type": "item.completed",
                        "item": {"id": id, "type": "function_call", "call_id": block["id"],
                        "name": block["name"], "arguments": block["input"].to_string()}}),
                    )?;
                    calls.push(block.clone());
                }
                _ => {}
            }
        }
        messages.push(json!({"role": "assistant", "content": reply.content}));
        match reply.stop_reason.as_str() {
            "refusal" => {
                return Err(format!("Anthropic declined: {}", reply.stop_details));
            }
            "max_tokens" if calls.is_empty() => {
                return Err("Anthropic: the reply reached max_tokens".into());
            }
            _ => {}
        }
        if calls.is_empty() {
            let ended = over
                || archive.has_result()
                || call(client, archive, "dominion", "state", token(job, json!({})))
                    .await?
                    .game_over();
            if ended {
                archive.record("native_response", json!({"response": said}))?;
                if let Some(request) = debrief.take() {
                    over = true;
                    asked = true;
                    say(archive, &mut messages, &request)?;
                    continue;
                }
                return Ok(if asked { Ok(said) } else { Ok(String::new()) });
            }
            nudges += 1;
            if nudges > MAX_NUDGES {
                return Err("the model stopped playing before the game finished".into());
            }
            say(
                archive,
                &mut messages,
                "The game isn't over: keep playing (step to answer your decision, wait when there is none).",
            )?;
            continue;
        }
        let mut results = vec![];
        for block in calls {
            let name = block["name"].as_str().unwrap_or("");
            let args = block["input"].clone();
            let output = match (name, playbook) {
                ("read_file", Some(dir)) => {
                    playbook_call(archive, name, &args, read_file(dir, &args))?
                }
                ("list_files", Some(dir)) => {
                    playbook_call(archive, name, &args, list_files(dir, &args))?
                }
                ("card_ratings", Some(dir)) => {
                    let result = card_ratings(sandbox, dir, &args).await;
                    playbook_call(archive, name, &args, result)?
                }
                _ => match crate::harness::game_tools(job)
                    .into_iter()
                    .find(|t| *t == name)
                {
                    Some(tool) => {
                        let mut args = if matches!(tool, "cards" | "log" | "turns") {
                            args
                        } else {
                            token(job, args)
                        };
                        // The archive's call gives up after 90 seconds.
                        if args["timeout_s"].as_u64().is_some_and(|t| t > 60) {
                            args["timeout_s"] = json!(60);
                        }
                        let mut reply = match call(client, archive, "dominion", tool, args).await {
                            Ok(reply) => reply,
                            // An official seat's access ends with its game.
                            Err(_) if archive.has_result() => return Ok(Ok(String::new())),
                            Err(error) => return Err(error),
                        };
                        advice.deliver(&mut reply);
                        if !reply.model_prompts.is_empty() {
                            seen_prompts = seen_prompts.max(reply.model_prompts.len());
                            client.note_prompts_seen(seen_prompts);
                        }
                        if reply.game_over() {
                            over = true;
                        }
                        if reply.ok {
                            reply.text
                        } else {
                            format!("ERROR: {}", reply.text)
                        }
                    }
                    None => format!("ERROR: no tool named {name:?}"),
                },
            };
            archive.record(
                "direct_input",
                json!({"type": "function_call_output", "call_id": block["id"], "output": output}),
            )?;
            results.push(
                json!({"type": "tool_result", "tool_use_id": block["id"], "content": output}),
            );
        }
        messages.push(json!({"role": "user", "content": results}));
        if !over {
            let state = steer_rx.borrow().clone();
            if state.prompts.len() > seen_prompts {
                let fresh = &state.prompts[seen_prompts..];
                let steer = crate::runner::aside::steer_message(fresh, state.advising);
                archive.record(
                    "direct_steer",
                    json!({"prompts": fresh, "advising": state.advising}),
                )?;
                say(archive, &mut messages, &steer)?;
                seen_prompts = state.prompts.len();
                client.note_prompts_seen(seen_prompts);
            }
        }
    }
}

/// Adds a user message to the conversation, merging into the last user turn if one is
/// already open (the Messages API requires alternating roles), recorded as the direct
/// OpenAI agent records its input.
fn say(archive: &mut Archive, messages: &mut Vec<Value>, text: &str) -> Result<(), String> {
    archive.record("direct_input", user_message(text))?;
    let block = json!({"type": "text", "text": text});
    let last = (messages.last_mut())
        .filter(|m| m["role"] == "user")
        .and_then(|m| m["content"].as_array_mut());
    match last {
        Some(content) => content.push(block),
        None => messages.push(json!({"role": "user", "content": [block]})),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(events: &[Value]) -> String {
        events
            .iter()
            .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
            .collect()
    }

    #[test]
    fn streamed_messages_are_put_back_together() {
        let text = stream(&[
            json!({"type":"message_start","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":90,"output_tokens":1}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Buy "}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Lab."}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Laboratory."}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t1","name":"step","input":{}}}),
            json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"indices\":"}}),
            json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"[3]}"}}),
            json!({"type":"content_block_stop","index":2}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":40},
                "context_management":{"applied_edits":[]}}),
            json!({"type":"message_stop"}),
        ]);
        let reply = parse_stream(&text).unwrap();
        assert_eq!(
            reply.content,
            [
                json!({"type":"thinking","thinking":"Buy Lab.","signature":"sig"}),
                json!({"type":"text","text":"Laboratory."}),
                json!({"type":"tool_use","id":"t1","name":"step","input":{"indices":[3]}}),
            ]
        );
        assert_eq!(reply.stop_reason, "tool_use");
        assert_eq!(reply.usage["cache_read_input_tokens"], 90);
        assert_eq!(reply.usage["output_tokens"], 40);
        assert_eq!(reply.context_management["applied_edits"], json!([]));
    }

    #[test]
    fn incomplete_or_failed_streams_are_errors() {
        let start = json!({"type":"message_start","message":{"usage":{}}});
        assert!(
            !parse_stream(&stream(std::slice::from_ref(&start)))
                .unwrap_err()
                .overloaded
        );
        let overloaded = json!({"type":"error","error":{"type":"overloaded_error"}});
        assert!(
            parse_stream(&stream(&[start, overloaded]))
                .unwrap_err()
                .overloaded
        );
    }

    #[test]
    fn tools_take_the_messages_api_shape_and_clearing_spares_the_playbook() {
        let tools = tools(&crate::harness::bridge::test_job(false, false), true);
        let step = tools.iter().find(|t| t["name"] == "step").unwrap();
        assert!(step["input_schema"]["properties"]["token"].is_null());
        assert!(step.get("parameters").is_none());
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        let edit = &context_management(60, 500_000)["edits"][0];
        for tool in edit["exclude_tools"].as_array().unwrap() {
            assert!(names.contains(&tool.as_str().unwrap()));
        }
        assert_eq!(edit["keep"]["value"], 60);
        assert_eq!(
            edit["trigger"],
            json!({"type": "input_tokens", "value": 500_000})
        );
    }

    #[test]
    fn consecutive_user_steers_merge_into_the_open_user_turn() {
        let dir = tempfile::tempdir().unwrap();
        let mut archive = Archive::open(&dir.path().join("attempt")).unwrap();
        let mut messages = vec![json!({
            "role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}]
        })];
        say(&mut archive, &mut messages, "STEER: buy Lab").unwrap();
        say(&mut archive, &mut messages, "STEER: actually Village").unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["content"].as_array().unwrap().len(), 3);
        assert_eq!(messages[0]["content"][1]["text"], "STEER: buy Lab");
        assert_eq!(messages[0]["content"][2]["text"], "STEER: actually Village");
    }
}
