//! The direct OpenAI agent: plays a seat by calling the Responses API itself, with no CLI
//! between the model and the game. Its only tools are the game's and, with a playbook,
//! reading it and its ratings lookup, so it needs no sandbox: it runs nothing the model
//! chooses. It signs in with Codex's ChatGPT login (`auth.json`) or an API key.

use crate::archive::Archive;
use crate::codex_usage::UsageLog;
use crate::runner::AgentSpec;
use crate::runner::direct::{
    CANCELLED, DEFAULT_KEEP_RESULTS, Direct, Next, Output, direct_instructions,
    read_body_cancellable,
};
use crate::runner::provider::{PlayerOpening, Seat};
use crate::usage::Tally;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const DEFAULT_BODY_LIMIT: usize = 64 * 1024 * 1024;
const CHATGPT_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
const API_URL: &str = "https://api.openai.com/v1/responses";
const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
/// Codex's OAuth client: refreshing its login keeps `auth.json` usable by Codex too.
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const PRUNE_BATCH: usize = 20;
/// The share of a model's context window a conversation may fill before then.
const WINDOW_PERCENT: u64 = 60;
/// The limit for a model whose window isn't known (an API key, or a model Codex's
/// catalog doesn't list).
const DEFAULT_CONTEXT_TOKENS: u64 = 160_000;
enum Auth {
    ChatGpt { file: PathBuf },
    ApiKey(String),
}

struct Session {
    auth: Auth,
    agent: ureq::Agent,
    id: String,
    /// The subscription's usage, for what counts Codex's.
    usage: Option<UsageLog>,
}

impl Session {
    fn new(spec: &AgentSpec) -> Result<Self, String> {
        let auth = match &spec.api_key_env {
            Some(var) => Auth::ApiKey(
                std::env::var(var).map_err(|_| format!("{var} is unset: it names the API key"))?,
            ),
            None => {
                let dir = spec.auth_dir.clone().map(Ok).unwrap_or_else(|| {
                    std::env::var_os("CODEX_HOME")
                        .map(PathBuf::from)
                        .or_else(|| {
                            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex"))
                        })
                        .ok_or_else(|| "HOME is unset".to_string())
                })?;
                Auth::ChatGpt {
                    file: dir.join("auth.json"),
                }
            }
        };
        let usage = match (&auth, &spec.model) {
            (Auth::ChatGpt { file }, Some(model)) => {
                file.parent().map(|home| UsageLog::open(home, model))
            }
            _ => None,
        };
        let seconds = u64::from(spec.response_seconds.unwrap_or(600));
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(seconds)))
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Self {
            auth,
            agent,
            id: format!("{:032x}", rand::random::<u128>()),
            usage,
        })
    }

    /// One model turn: its output items, and the usage it reports.
    async fn respond(&mut self, body: &Value) -> Result<(Vec<Value>, Value), String> {
        self.respond_cancellable(body, &CancellationToken::new())
            .await
    }

    /// One model turn, aborting promptly when `cancel` is triggered.
    async fn respond_cancellable(
        &mut self,
        body: &Value,
        cancel: &CancellationToken,
    ) -> Result<(Vec<Value>, Value), String> {
        let mut refreshed = false;
        let mut delay = Duration::from_secs(2);
        let mut attempt = 0;
        let mut waited = Duration::ZERO;
        loop {
            if cancel.is_cancelled() {
                return Err(CANCELLED.into());
            }
            attempt += 1;
            let (url, headers) = match &self.auth {
                Auth::ApiKey(key) => (API_URL, vec![("Authorization", format!("Bearer {key}"))]),
                Auth::ChatGpt { file } => {
                    let tokens = read_tokens(file)?;
                    (
                        CHATGPT_URL,
                        vec![
                            ("Authorization", format!("Bearer {}", tokens.0)),
                            ("chatgpt-account-id", tokens.1),
                            ("OpenAI-Beta", "responses=experimental".into()),
                            ("originator", "dominion_arena".into()),
                            ("session_id", self.id.clone()),
                        ],
                    )
                }
            };
            let agent = self.agent.clone();
            let payload = serde_json::to_vec(body).map_err(|e| e.to_string())?;
            let blocking_cancel = cancel.clone();
            let handle = tokio::task::spawn_blocking(move || {
                if blocking_cancel.is_cancelled() {
                    return Err(CANCELLED.to_string());
                }
                let mut request = agent
                    .post(url)
                    .header("Content-Type", "application/json")
                    .header("Accept", "text/event-stream");
                for (name, value) in &headers {
                    request = request.header(*name, value);
                }
                let mut reply = request
                    .send(payload.as_slice())
                    .map_err(|e| e.to_string())?;
                let status = reply.status().as_u16();
                let text =
                    read_body_cancellable(reply.body_mut(), DEFAULT_BODY_LIMIT, &blocking_cancel)?;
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
                    eprintln!("dominion agents: OpenAI request failed ({e}); retrying");
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => return Err(CANCELLED.into()),
                        () = tokio::time::sleep(delay) => {}
                    }
                    delay *= 2;
                    continue;
                }
                Err(e) => return Err(format!("OpenAI: {e}")),
            };
            let streamed = (status == 200).then(|| {
                parse_stream(&text, |usage| {
                    if let Some(log) = &mut self.usage {
                        log.record(usage, "default");
                    }
                })
            });
            if let Some(wait) = retry_after(status, &text)
                && waited + wait <= MAX_OVERLOAD_WAIT
            {
                eprintln!(
                    "dominion agents: OpenAI is overloaded; retrying in {} seconds",
                    wait.as_secs()
                );
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(CANCELLED.into()),
                    () = tokio::time::sleep(wait) => {}
                }
                waited += wait;
                continue;
            }
            if let Some(response) = streamed {
                return response;
            }
            match status {
                401 if !refreshed => {
                    if let Auth::ChatGpt { file } = &self.auth {
                        refresh(file).await?;
                        refreshed = true;
                        continue;
                    }
                    return Err(format!("OpenAI: HTTP 401: {}", snippet(&text)));
                }
                429 | 500..=599 if attempt < 6 => {
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => return Err(CANCELLED.into()),
                        () = tokio::time::sleep(delay) => {}
                    }
                    delay *= 2;
                }
                _ => return Err(format!("OpenAI: HTTP {status}: {}", snippet(&text))),
            }
        }
    }
}

/// The input tokens a seat's conversation may reach before old game results are replaced:
/// `context_tokens`, else most of the model's context window as Codex's catalog gives it.
fn context_limit(spec: &AgentSpec, auth: &Auth) -> u64 {
    let window = || {
        let Auth::ChatGpt { file } = auth else {
            return None;
        };
        let catalog = std::fs::read_to_string(file.with_file_name("models_cache.json")).ok()?;
        let catalog: Value = serde_json::from_str(&catalog).ok()?;
        (catalog["models"].as_array()?.iter())
            .find(|m| m["slug"].as_str() == spec.model.as_deref())?["context_window"]
            .as_u64()
    };
    spec.context_tokens.unwrap_or_else(|| {
        window().map_or(DEFAULT_CONTEXT_TOKENS, |tokens| {
            tokens * WINDOW_PERCENT / 100
        })
    })
}

/// Replaces all but the newest `keep` game results (`results`: their places in `input`)
/// with a note, once the last request's input passed `limit` and a batch of them has
/// gathered. Returns the call ids of those replaced.
fn prune(
    input: &mut [Value],
    results: &mut Vec<usize>,
    keep: usize,
    size: u64,
    limit: u64,
) -> Vec<Value> {
    if size <= limit || results.len() < keep + PRUNE_BATCH {
        return vec![];
    }
    let old = results.len() - keep;
    (results.drain(..old))
        .map(|index| {
            input[index]["output"] = json!(PRUNED);
            input[index]["call_id"].clone()
        })
        .collect()
}

/// The most one request waits out OpenAI's overload in all, under the server's 30 minutes
/// for a decision.
const MAX_OVERLOAD_WAIT: Duration = Duration::from_secs(20 * 60);

/// How long OpenAI asks to wait before trying again, when its reply (an HTTP error, or an
/// error event in a stream) says it is overloaded or rate-limited.
fn retry_after(status: u16, text: &str) -> Option<Duration> {
    let errors = (text.lines())
        .filter_map(|l| l.strip_prefix("data:").map(str::trim).or(Some(l.trim())))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| match v.get("response") {
            Some(r) => r["error"].clone(),
            None => v["error"].clone(),
        });
    for error in errors {
        let code = error["code"].as_str().unwrap_or("");
        if !matches!(
            code,
            "server_is_overloaded" | "rate_limit_exceeded" | "slow_down"
        ) {
            continue;
        }
        let headers = &error["headers"];
        let seconds = (headers["retry-after"].as_str())
            .and_then(|s| s.parse::<f64>().ok())
            .or_else(|| {
                (headers["retry-after-ms"].as_str())
                    .and_then(|s| s.parse::<f64>().ok())
                    .map(|ms| ms / 1000.0)
            })
            .unwrap_or(30.0);
        return Some(Duration::from_secs_f64(seconds.clamp(1.0, 600.0)));
    }
    (status == 503 && text.contains("overloaded")).then_some(Duration::from_secs(30))
}

fn snippet(text: &str) -> String {
    text.chars().take(500).collect()
}

/// The access token and account id in Codex's `auth.json`.
fn read_tokens(file: &Path) -> Result<(String, String), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let auth: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let tokens = &auth["tokens"];
    match (
        tokens["access_token"].as_str(),
        tokens["account_id"].as_str(),
    ) {
        (Some(access), Some(account)) => Ok((access.into(), account.into())),
        _ => Err(format!(
            "{}: no ChatGPT login; sign in with `codex login`",
            file.display()
        )),
    }
}

static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Exchanges the refresh token for new tokens and writes them back for Codex to use too.
/// One refresh at a time: the refresh token is used up by it.
async fn refresh(file: &Path) -> Result<(), String> {
    let _held = REFRESH.lock().await;
    let file = file.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let text = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
        let mut auth: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let refresh = auth["tokens"]["refresh_token"]
            .as_str()
            .ok_or("auth.json has no refresh token")?
            .to_string();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .build()
            .into();
        let body = json!({"client_id": CLIENT_ID, "grant_type": "refresh_token",
            "refresh_token": refresh, "scope": "openid profile email"});
        let mut reply = agent
            .post(TOKEN_URL)
            .header("Content-Type", "application/json")
            .send(
                serde_json::to_vec(&body)
                    .map_err(|e| e.to_string())?
                    .as_slice(),
            )
            .map_err(|e| e.to_string())?;
        let status = reply.status().as_u16();
        let text = reply
            .body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(format!("refreshing the ChatGPT login: HTTP {status}"));
        }
        let fresh: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        for key in ["access_token", "id_token", "refresh_token"] {
            if let Some(value) = fresh[key].as_str() {
                auth["tokens"][key] = json!(value);
            }
        }
        auth["last_refresh"] = json!(rfc3339(std::time::SystemTime::now()));
        let tmp = file.with_extension("json.dominion");
        crate::harness::write_private(
            &tmp,
            &serde_json::to_vec_pretty(&auth).map_err(|e| e.to_string())?,
        )?;
        std::fs::rename(&tmp, &file).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `2026-11-16T09:44:00Z`.
pub(crate) fn rfc3339(time: std::time::SystemTime) -> String {
    let secs = time
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// The output items of a completed response. Report usage even if the response failed
/// or stopped early, since OpenAI can report tokens spent in those cases too.
fn parse_stream(
    text: &str,
    mut record_usage: impl FnMut(&Value),
) -> Result<(Vec<Value>, Value), String> {
    let mut items = vec![];
    for line in text.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let Ok(event) = serde_json::from_str::<Value>(data.trim()) else {
            continue;
        };
        match event["type"].as_str() {
            Some("response.output_item.done") => items.push(event["item"].clone()),
            Some(kind @ ("response.completed" | "response.failed" | "response.incomplete")) => {
                let response = &event["response"];
                let mut counts = response["usage"].clone();
                if let Some(counts) = counts.as_object_mut() {
                    if let Some(tier) = response["service_tier"].as_str() {
                        counts.insert("service_tier".into(), json!(tier));
                    }
                    if let Some(model) = response["model"].as_str() {
                        counts.insert("response_model".into(), json!(model));
                    }
                }
                if !counts.is_null() {
                    record_usage(&counts);
                }
                match kind {
                    "response.completed" if !counts.is_null() => return Ok((items, counts)),
                    "response.failed" => {
                        return Err(format!("OpenAI: {}", snippet(&event.to_string())));
                    }
                    _ => break,
                }
            }
            Some("error") => {
                return Err(format!("OpenAI: {}", snippet(&event.to_string())));
            }
            _ => {}
        }
    }
    Err(format!(
        "OpenAI: the response didn't complete: {}",
        snippet(text)
    ))
}

/// One response to `body`, a Responses API request without its sign-in, stream and
/// storage settings: its output items. Its usage is recorded in `archive`.
pub(crate) async fn respond(
    spec: &AgentSpec,
    mut body: Value,
    archive: &mut Archive,
) -> Result<Vec<Value>, String> {
    let mut session = Session::new(spec)?;
    body["store"] = json!(false);
    body["stream"] = json!(true);
    body["prompt_cache_key"] = json!(session.id);
    if let Some(tier) = crate::catalog::openai_service_tier(spec.speed()) {
        body["service_tier"] = json!(tier);
    }
    let (items, usage) = session.respond(&body).await?;
    archive.record("direct_usage", usage)?;
    Ok(items)
}

pub(crate) async fn analyze(
    spec: &AgentSpec,
    brief: &str,
    position: &str,
    archive: &mut Archive,
) -> Result<String, String> {
    let mut session = Session::new(spec)?;
    let mut body = json!({
        "model": spec.model, "instructions":brief, "input":[user_message(position)],
        "tools":[], "store":false, "stream":true, "prompt_cache_key":session.id,
    });
    if let Some(effort) = &spec.effort {
        body["reasoning"] = json!({"effort":effort});
    }
    if let Some(tier) = crate::catalog::openai_service_tier(spec.speed()) {
        body["service_tier"] = json!(tier);
    }
    let (items, usage) = session.respond(&body).await?;
    archive.record("direct_usage", usage)?;
    let text = items
        .iter()
        .filter(|i| i["type"] == "message")
        .flat_map(|i| i["content"].as_array().into_iter().flatten())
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
    let mut session = Session::new(spec)?;
    let mut body = body.clone();
    let no_conversation = "the player has no conversation yet";
    (body["input"].as_array_mut().ok_or(no_conversation)?).push(user_message(prompt));
    for _ in 0..3 {
        let (items, usage) = session.respond_cancellable(&body, cancel).await?;
        archive.record("direct_usage", usage)?;
        let refused: Vec<Value> = (items.iter())
            .filter(|i| i["type"] == "function_call")
            .map(|i| {
                json!({"type": "function_call_output", "call_id": i["call_id"],
                "output": crate::runner::aside::NO_TOOLS})
            })
            .collect();
        if refused.is_empty() {
            let text: Vec<&str> = (items.iter())
                .filter(|i| i["type"] == "message")
                .flat_map(|i| i["content"].as_array().into_iter().flatten())
                .filter_map(|b| b["text"].as_str())
                .collect();
            return Ok(text.join("\n"));
        }
        let input = body["input"].as_array_mut().expect("checked");
        input.extend(items);
        input.extend(refused);
    }
    Err("it kept calling tools instead of answering".into())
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

pub(crate) fn tool_call(item: &Value) -> (&str, Value) {
    (
        item["name"].as_str().unwrap_or(""),
        serde_json::from_str(item["arguments"].as_str().unwrap_or("{}")).unwrap_or(Value::Null),
    )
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
        seen_prompts,
    } = opening;
    let playbook = sandbox.playbook.as_deref();
    let mut instructions = direct_instructions(playbook, clocked)?;
    instructions.push_str(&guidance);
    let mut session = Session::new(spec)?;
    archive.record("direct_instructions", json!({"instructions": instructions}))?;
    let mut input = vec![];
    give(archive, &mut input, user_message(&first))?;
    let mut direct = Direct::new(client, job, sandbox, advice, seen_prompts);
    let tools = direct.tools();
    let keep = spec.context_results.unwrap_or(DEFAULT_KEEP_RESULTS);
    let limit = context_limit(spec, &session.auth);
    let mut game_results: Vec<usize> = vec![];
    let mut steer_rx = seat.asides.prompts();
    loop {
        let mut reasoning = json!({"summary": "detailed"});
        if let Some(effort) = &spec.effort {
            reasoning["effort"] = json!(effort);
        }
        let mut body = json!({
            "model": spec.model.as_deref().ok_or("an openai agent needs a model")?,
            "instructions": instructions,
            "input": input,
            "tools": tools,
            "tool_choice": "auto",
            "parallel_tool_calls": false,
            "reasoning": reasoning,
            "store": false,
            "stream": true,
            "include": ["reasoning.encrypted_content"],
            "prompt_cache_key": session.id,
        });
        if let Some(tier) = crate::catalog::openai_service_tier(spec.speed()) {
            body["service_tier"] = json!(tier);
        }
        archive.record(
            "direct_request",
            json!({"model": spec.model, "items": input.len(), "service_tier": body.get("service_tier")}),
        )?;
        let body = std::sync::Arc::new(body);
        seat.asides
            .keep(crate::runner::aside::Fork::OpenAi(body.clone()));
        let cancel = CancellationToken::new();
        let (items, usage) = tokio::select! {
            biased;
            state = crate::runner::aside::wait_for_prompt(&mut steer_rx, direct.seen_prompts), if !direct.over => {
                cancel.cancel();
                if let Some(text) = direct.steer(archive,&state)? {
                    give(archive, &mut input, user_message(&text))?;
                }
                continue;
            }
            reply = session.respond_cancellable(&body, &cancel) => reply?,
        };
        let size = usage["input_tokens"].as_u64().unwrap_or(0);
        let cached = (usage["input_tokens_details"]["cached_tokens"].as_u64()).unwrap_or(0);
        tally.request(
            cached,
            0,
            size.saturating_sub(cached),
            usage["output_tokens"].as_u64().unwrap_or(0),
        );
        archive.record("direct_usage", usage)?;
        let mut calls = vec![];
        let mut said = String::new();
        for item in items {
            match item["type"].as_str() {
                Some("reasoning") => {
                    let text: Vec<&str> = (item["summary"].as_array().into_iter().flatten())
                        .filter_map(|s| s["text"].as_str())
                        .collect();
                    if !text.is_empty() {
                        archive.record("native_event", json!({"type": "item.completed",
                            "item": {"id": item["id"], "type": "reasoning", "text": text.join("\n\n")}}))?;
                    }
                }
                Some("message") => {
                    let text: Vec<&str> = (item["content"].as_array().into_iter().flatten())
                        .filter_map(|c| c["text"].as_str())
                        .collect();
                    said = text.join("\n");
                    archive.record(
                        "native_event",
                        json!({"type": "item.completed",
                        "item": {"id": item["id"], "type": "agent_message", "text": said}}),
                    )?;
                }
                Some("function_call") => {
                    archive.record(
                        "native_event",
                        json!({"type": "item.completed", "item": {"id": item["id"],
                        "type": "function_call", "call_id": item["call_id"],
                        "name": item["name"], "arguments": item["arguments"]}}),
                    )?;
                    calls.push(item.clone());
                }
                _ => {}
            }
            input.push(item);
        }
        if calls.is_empty() {
            match direct.no_calls(archive, said).await? {
                Next::Message(text) => {
                    give(archive, &mut input, user_message(&text))?;
                }
                Next::Done(review) => return Ok(Ok(review)),
            }
            continue;
        }
        for item in calls {
            let (name, args) = tool_call(&item);
            let output = match direct.dispatch(archive, name, args).await? {
                Output::Closed => return Ok(Ok(String::new())),
                Output::Game(text) => {
                    game_results.push(input.len());
                    text
                }
                Output::Other(text) => text,
            };
            give(
                archive,
                &mut input,
                json!({"type": "function_call_output", "call_id": item["call_id"], "output": output}),
            )?;
        }
        if let Some(text) = direct.steer(archive, &steer_rx.borrow())? {
            give(archive, &mut input, user_message(&text))?;
        }
        let pruned = prune(&mut input, &mut game_results, keep, size, limit);
        if !pruned.is_empty() {
            tally.cleared();
            archive.record(
                "direct_pruned",
                json!({"call_ids": pruned, "output": PRUNED}),
            )?;
        }
    }
}

const PRUNED: &str = "[an earlier game update, left out to save room: state shows the whole game, log rereads its entries]";

pub(crate) fn user_message(text: &str) -> Value {
    json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]})
}

/// Adds an item to the model's input, recording it as the model will see it.
fn give(archive: &mut Archive, input: &mut Vec<Value>, item: Value) -> Result<(), String> {
    archive.record("direct_input", item.clone())?;
    input.push(item);
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn game_results_are_replaced_only_past_the_limit_and_a_batch_at_a_time() {
        let mut input: Vec<_> = (0..100)
            .map(|n| json!({"type": "function_call_output", "call_id": n, "output": "update"}))
            .collect();
        let mut results: Vec<usize> = (0..100).collect();
        let pruned = |input: &[serde_json::Value]| {
            (input.iter())
                .filter(|i| i["output"] == super::PRUNED)
                .count()
        };
        assert!(super::prune(&mut input, &mut results, 60, 1_000, 1_000).is_empty());
        assert_eq!(pruned(&input), 0);

        let ids = super::prune(&mut input, &mut results, 60, 1_001, 1_000);
        assert_eq!(ids, (0..40).map(|n| json!(n)).collect::<Vec<_>>());
        assert_eq!((pruned(&input), results.len()), (40, 60));
        assert_eq!(input[40]["output"], "update");

        // Still over the limit: nothing more until another batch has gathered.
        results.extend(100..119);
        assert!(super::prune(&mut input, &mut results, 60, 1_001, 1_000).is_empty());
    }

    #[test]
    fn the_limit_is_most_of_the_window_codex_lists_for_the_model() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("models_cache.json"),
            r#"{"models":[{"slug":"small","context_window":200000}]}"#,
        )
        .unwrap();
        let auth = super::Auth::ChatGpt {
            file: dir.path().join("auth.json"),
        };
        let mut spec = crate::runner::default_agents().remove(0);
        spec.model = Some("small".into());
        assert_eq!(super::context_limit(&spec, &auth), 120_000);
        spec.model = Some("unlisted".into());
        assert_eq!(
            super::context_limit(&spec, &auth),
            super::DEFAULT_CONTEXT_TOKENS
        );
        spec.context_tokens = Some(90_000);
        assert_eq!(super::context_limit(&spec, &auth), 90_000);
    }

    #[test]
    fn an_overloaded_reply_is_waited_out_for_as_long_as_it_asks() {
        let stream = r#"event: error
data: {"error":{"code":"server_is_overloaded","headers":{"retry-after":"323","retry-after-ms":"323000"},"message":"Our servers are currently overloaded."},"type":"error"}
"#;
        assert_eq!(
            super::retry_after(200, stream),
            Some(std::time::Duration::from_secs(323))
        );
        let failed = r#"data: {"type":"response.failed","response":{"error":{"code":"server_is_overloaded"}}}"#;
        assert_eq!(
            super::retry_after(200, failed),
            Some(std::time::Duration::from_secs(30))
        );
        let other = r#"data: {"type":"error","error":{"code":"invalid_prompt"}}"#;
        assert_eq!(super::retry_after(200, other), None);
        assert_eq!(super::retry_after(400, "{}"), None);
    }

    use super::*;

    #[test]
    fn streamed_responses_give_their_items_and_usage() {
        let text = "event: x\ndata: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"model\":\"served-model\",\"service_tier\":\"default\",\"usage\":{\"input_tokens\":3}}}\n";
        let mut recorded = vec![];
        let (items, usage) = parse_stream(text, |usage| recorded.push(usage.clone())).unwrap();
        assert_eq!(items, [json!({"type":"message"})]);
        assert_eq!(usage["input_tokens"], 3);
        assert_eq!(usage["response_model"], "served-model");
        assert_eq!(usage["service_tier"], "default");
        assert_eq!(recorded, [usage]);
        assert!(
            parse_stream("data: {\"type\":\"response.failed\"}\n", |_| {
                panic!("no usage reported");
            })
            .is_err()
        );
        assert!(parse_stream("data: {\"type\":\"response.created\"}\n", |_| {}).is_err());
    }

    #[test]
    fn streamed_failures_and_incomplete_responses_report_spent_tokens() {
        for kind in ["response.failed", "response.incomplete"] {
            let event = json!({
                "type": kind,
                "response": {
                    "service_tier": "priority",
                    "usage": { "input_tokens": 18, "output_tokens": 4 },
                },
            });
            let mut recorded = vec![];
            let response = parse_stream(&format!("data: {event}\n"), |usage| {
                recorded.push(usage.clone());
            });
            assert!(response.is_err());
            assert_eq!(
                recorded,
                [json!({"input_tokens": 18, "output_tokens": 4, "service_tier": "priority"})]
            );
        }
    }

    #[test]
    fn timestamps_are_rfc3339() {
        let t = std::time::UNIX_EPOCH + Duration::from_secs(1_794_863_720);
        assert_eq!(rfc3339(t), "2026-11-16T21:15:20Z");
    }
}
