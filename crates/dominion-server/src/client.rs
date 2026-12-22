//! A thin terminal client: prints a seat's text view and reads option numbers.

use crate::hub::NewGame;
use rmcp::model::CallToolRequestParams;
use rmcp::service::{RunningService, ServiceError};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::common::client_side_sse::FixedInterval;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::time::Instant;

/// A tool call's outcome: its text content, structured content, and whether it failed.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Reply {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub model_prompts: Vec<String>,
    pub ok: bool,
    pub text: String,
    pub json: Option<Value>,
}

impl Reply {
    pub(crate) fn game_over(&self) -> bool {
        self.json
            .as_ref()
            .is_some_and(|v| crate::harness::game_state(v)["game"]["running"] == false)
    }
}

/// Why a tool call got no [`Reply`].
#[derive(Debug, thiserror::Error)]
pub enum CallError {
    /// The server wouldn't run the call: no such tool, or arguments it doesn't take.
    #[error("{0}")]
    Refused(String),
    /// The server couldn't be reached, or went away before it answered.
    #[error("{0}")]
    Lost(String),
}

pub struct Client {
    service: RunningService<RoleClient, ()>,
    clock_cues: bool,
    note_cues: bool,
    /// Prompts already delivered to the model (by observations or mid-turn steers).
    prompts_seen: Arc<AtomicUsize>,
}

// Use the same provider for rmcp's reqwest clients as for the game transports.
pub(crate) fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

impl Client {
    pub async fn connect(url: &str) -> Result<Client, String> {
        Self::connect_authenticated(url, None).await
    }

    pub async fn connect_authenticated(url: &str, token: Option<String>) -> Result<Client, String> {
        install_tls_provider();
        // A response stream that breaks is resumed a few times, not forever, so a call to
        // a server that is gone fails.
        let mut retry = FixedInterval::default();
        retry.max_times = Some(3);
        let mut config = StreamableHttpClientTransportConfig::with_uri(url.to_string());
        config.auth_header = token;
        config.retry_config = Arc::new(retry);
        let transport = StreamableHttpClientTransport::from_config(config);
        let service = ().serve(transport).await.map_err(|e| format!("connecting to {url}: {e}"))?;
        Ok(Client {
            service,
            clock_cues: false,
            note_cues: false,
            prompts_seen: Arc::new(AtomicUsize::new(0)),
        })
    }

    pub(crate) fn with_clock_cues(mut self, enabled: bool) -> Self {
        self.clock_cues = enabled;
        self
    }

    /// Asks for the `NOTES` lines: for a seat whose transcript keeps what its model says.
    pub(crate) fn with_note_cues(mut self, enabled: bool) -> Self {
        self.note_cues = enabled;
        self
    }

    /// Notes that the model has seen at least `count` prompts, so subsequent tool calls
    /// tell the server not to repeat them or reject steered actions.
    pub(crate) fn note_prompts_seen(&self, count: usize) {
        self.prompts_seen.fetch_max(count, Ordering::Relaxed);
    }

    pub async fn call(&self, tool: &'static str, args: Value) -> Result<Reply, CallError> {
        let Value::Object(args) = args else {
            return Err(CallError::Refused(
                "tool arguments must be an object".into(),
            ));
        };
        let mut request = CallToolRequestParams::new(tool).with_arguments(args);
        if self.clock_cues {
            request
                .meta
                .get_or_insert_with(Default::default)
                .insert(crate::mcp::play::CLOCK_CUES_META.into(), Value::Bool(true));
        }
        if self.note_cues {
            request
                .meta
                .get_or_insert_with(Default::default)
                .insert(crate::mcp::play::NOTE_CUES_META.into(), Value::Bool(true));
        }
        let seen = self.prompts_seen.load(Ordering::Relaxed);
        if seen > 0 {
            request
                .meta
                .get_or_insert_with(Default::default)
                .insert(crate::mcp::play::PROMPTS_SEEN_META.into(), json!(seen));
        }
        let result = self.service.call_tool(request).await.map_err(|e| match e {
            ServiceError::McpError(e) => CallError::Refused(format!("{tool}: {}", e.message)),
            e => CallError::Lost(format!("{tool}: {e}")),
        })?;
        let text = result
            .content
            .iter()
            .filter_map(|c| c.as_text().map(|t| t.text.clone()))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(Reply {
            model_prompts: result
                .meta
                .as_ref()
                .and_then(|m| m.get("dominion/modelPrompts"))
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            ok: result.is_error != Some(true),
            text,
            json: result.structured_content,
        })
    }

    pub async fn close(self) {
        let _ = self.service.cancel().await;
    }
}

/// What the player typed.
#[derive(Debug, PartialEq, Eq)]
enum Input {
    /// Option numbers, and a pre-answer for the Way question.
    Indices(Vec<u32>, Option<String>),
    Name(String),
    Quit,
}

fn parse(line: &str) -> Result<Input, String> {
    let line = line.trim();
    if line == "q" || line == "quit" {
        return Ok(Input::Quit);
    }
    if let Some(name) = line
        .strip_prefix("name ")
        .or_else(|| line.strip_prefix('='))
    {
        return Ok(Input::Name(name.trim().to_string()));
    }
    let (line, way) = match line.split_once("way") {
        Some((indices, way)) => {
            let way = way.trim_start_matches([':', ' ']).trim().trim_matches('"');
            if way.is_empty() {
                return Err("`way` needs \"none\" or a Way's name".into());
            }
            (indices, Some(way.to_string()))
        }
        None => (line, None),
    };
    line.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse()
                .map_err(|_| format!("{s:?} is not an option number"))
        })
        .collect::<Result<_, _>>()
        .map(|indices| Input::Indices(indices, way))
}

/// How long the terminal client waits for a reply; its longest call waits a minute.
const REPLY_TIMEOUT: Duration = Duration::from_secs(90);

/// One seat's connection, which outlives a server restart: every call carries the token,
/// so a new MCP session serves as well as the lost one.
struct Seat {
    url: String,
    client: Client,
    token: String,
    reconnect: Duration,
}

impl Seat {
    /// Connects again after a call failed with `lost`, trying for `reconnect` (games
    /// outlive a restarting server).
    async fn reconnect(&mut self, lost: &str) -> Result<(), String> {
        println!(
            "Lost the server ({lost}); trying to reach it for {}s...",
            self.reconnect.as_secs()
        );
        let deadline = Instant::now() + self.reconnect;
        loop {
            let error = match Client::connect(&self.url).await {
                Ok(client) => {
                    self.client = client;
                    println!("Connected again.");
                    return Ok(());
                }
                Err(e) => e,
            };
            if Instant::now() >= deadline {
                return Err(format!("lost the server: {error}"));
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// One call. No reply in `REPLY_TIMEOUT` counts as a lost server, since a server cut
    /// off without a word would otherwise be waited on forever.
    async fn call_once(&self, tool: &'static str, args: Value) -> Result<Reply, CallError> {
        match tokio::time::timeout(REPLY_TIMEOUT, self.client.call(tool, args)).await {
            Ok(reply) => reply,
            Err(_) => Err(CallError::Lost(format!("{tool}: no reply"))),
        }
    }

    /// Calls a tool that may be called twice, again after reconnecting if the server
    /// went away.
    async fn call(&mut self, tool: &'static str, mut args: Value) -> Result<Reply, String> {
        args["token"] = json!(self.token);
        loop {
            match self.call_once(tool, args.clone()).await {
                Ok(reply) if reply.ok => return Ok(reply),
                Ok(reply) => return Err(reply.text),
                Err(CallError::Refused(e)) => return Err(e),
                Err(CallError::Lost(e)) => self.reconnect(&e).await?,
            }
        }
    }

    async fn view(&mut self) -> Result<Reply, String> {
        self.call("view", json!({})).await
    }

    /// The view once this seat must decide or the game is over.
    async fn wait(&mut self) -> Result<Reply, String> {
        loop {
            let reply = self
                .call("wait_for_decision", json!({ "timeout_ms": 60_000 }))
                .await?;
            if !running(&reply) || decision_id(&reply).is_some() {
                return Ok(reply);
            }
        }
    }
}

fn running(view: &Reply) -> bool {
    view.json.as_ref().map(|v| &v["game"]["running"]) != Some(&Value::Bool(false))
}

fn decision_id(view: &Reply) -> Option<String> {
    Some(view.json.as_ref()?["decision"]["id"].as_str()?.to_string())
}

/// Plays one seat from the terminal: `new` creates a game and takes its first seat;
/// otherwise `seat` is (game id, token). After losing the server it tries to reach it
/// again for `reconnect` before giving up.
pub async fn play(
    url: &str,
    new: Option<NewGame>,
    seat: Option<(String, String)>,
    reconnect: Duration,
) -> Result<(), String> {
    if new.is_none() && seat.is_none() {
        return Err("give --new, or --game and --token".into());
    }
    let client = Client::connect(url).await?;
    let ok = |reply: Result<Reply, CallError>| match reply {
        Ok(reply) if reply.ok => Ok(reply),
        Ok(reply) => Err(reply.text),
        Err(e) => Err(e.to_string()),
    };
    let (token, joined) = match (new, seat) {
        (Some(req), _) => {
            let args = serde_json::to_value(&req).unwrap();
            let reply = ok(client.call("create_game", args).await)?;
            let created = reply.json.ok_or("create_game returned no game")?;
            let seats = created["seats"].as_array().cloned().unwrap_or_default();
            println!(
                "Game {}. You are seat 0.",
                created["game_id"].as_str().unwrap_or("?")
            );
            for s in seats.iter().skip(1) {
                println!(
                    "  seat {} ({}) joins with: --game {} --token {}",
                    s["seat"],
                    s["name"].as_str().unwrap_or("?"),
                    created["game_id"].as_str().unwrap_or("?"),
                    s["token"].as_str().unwrap_or("?")
                );
            }
            let token = seats
                .first()
                .and_then(|s| s["token"].as_str())
                .ok_or("create_game returned no seats")?
                .to_string();
            (token, None)
        }
        (None, Some((game, token))) => {
            let args = json!({ "game_id": game, "token": token });
            (token, Some(ok(client.call("join_game", args).await)?))
        }
        (None, None) => unreachable!(),
    };
    let mut seat = Seat {
        url: url.to_string(),
        client,
        token,
        reconnect,
    };
    let mut view = match joined {
        Some(view) => view,
        None => seat.view().await?,
    };
    let stdin = std::io::stdin();
    'game: loop {
        println!("\n{}", view.text);
        if !running(&view) {
            break;
        }
        let Some(id) = decision_id(&view) else {
            println!("Waiting for the other players...");
            view = seat.wait().await?;
            continue;
        };
        view = loop {
            print!("> ");
            std::io::stdout().flush().map_err(|e| e.to_string())?;
            let mut line = String::new();
            if stdin
                .lock()
                .read_line(&mut line)
                .map_err(|e| e.to_string())?
                == 0
            {
                break 'game;
            }
            let args = match parse(&line) {
                Ok(Input::Quit) => break 'game,
                Ok(Input::Indices(indices, way)) => {
                    let mut args =
                        json!({ "token": seat.token, "decision_id": id, "indices": indices });
                    if let Some(way) = way {
                        args["way"] = json!(way);
                    }
                    args
                }
                Ok(Input::Name(name)) => {
                    json!({ "token": seat.token, "decision_id": id, "name": name })
                }
                Err(e) => {
                    println!(
                        "{e}; type option numbers (space separated, then optionally \
                         `way none` or `way <Way>`), `name <card>`, or q"
                    );
                    continue;
                }
            };
            match seat.call_once("answer", args).await {
                Ok(reply) if reply.ok => break reply,
                Ok(reply) => println!("{}", reply.text),
                Err(CallError::Refused(e)) => return Err(e),
                // The answer may or may not have arrived; the view tells.
                Err(CallError::Lost(e)) => seat.reconnect(&e).await?,
            }
            // The decision may have been answered from elsewhere with this token.
            let now = seat.view().await?;
            if decision_id(&now).as_ref() != Some(&id) {
                break now;
            }
        };
    }
    seat.client.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_indices_names_ways_and_quit() {
        assert_eq!(parse("2 0,1\n"), Ok(Input::Indices(vec![2, 0, 1], None)));
        assert_eq!(parse("\n"), Ok(Input::Indices(vec![], None)));
        assert_eq!(
            parse("3 way none"),
            Ok(Input::Indices(vec![3], Some("none".into())))
        );
        assert_eq!(
            parse("3 way: \"Way of the Ox\""),
            Ok(Input::Indices(vec![3], Some("Way of the Ox".into())))
        );
        assert!(parse("3 way").is_err());
        assert_eq!(parse("name Gold"), Ok(Input::Name("Gold".into())));
        assert_eq!(parse("q"), Ok(Input::Quit));
        assert!(parse("two").is_err());
    }
}
