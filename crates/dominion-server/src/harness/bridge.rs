use crate::runner::analyst::Advice;
use crate::runner::coach::CoachClient;
use crate::{archive::Archive, arena::coach_tools, client::Client, house::Job};
use dominion_protocol::series::SeriesStage;
use rmcp::model::*;
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// The dominion/play@1 tools a seat may be offered ([`offered`]). The legacy ones (view,
/// answer, ...) return the raw JSON view as their text, so they're left out.
pub const TOOLS: [&str; 9] = [
    "state",
    "step",
    "wait",
    "advise",
    "cards",
    "log",
    "turns",
    "play_treasures",
    "resign",
];

/// The tools `job`'s seat is offered: all of [`TOOLS`] but `resign` where the game is
/// someone else's to give up: an official account's, or a person's seat the agent is
/// attached to.
pub fn offered(job: &Job) -> Vec<&'static str> {
    let resign = !job.official && !job.attached;
    TOOLS
        .into_iter()
        .filter(|tool| resign || *tool != "resign")
        .collect()
}

/// Whether the bridge serves a tool called `name`, to a seat or a coach.
pub(super) fn served(name: &str) -> bool {
    TOOLS.contains(&name) || coach_tools::TOOLS.contains(&name)
}

pub struct Record {
    kind: &'static str,
    data: Value,
    saved: oneshot::Sender<Result<(), String>>,
}

impl Record {
    pub fn pending_change(&self) -> i32 {
        match self.kind {
            "request" => 1,
            "response" | "transport_error" => -1,
            _ => 0,
        }
    }

    pub fn save(self, archive: &mut Archive) -> Result<(), String> {
        let result = archive.record(self.kind, self.data);
        let _ = self.saved.send(result.clone());
        result
    }
}

/// Where a bridge's calls are recorded, each before it goes on.
#[derive(Clone)]
struct Journal(mpsc::Sender<Record>);

#[derive(Clone)]
struct SeatBridge {
    client: Arc<Client>,
    token: String,
    journal: Journal,
    official: bool,
    tools: Vec<&'static str>,
    advice: Advice,
}

impl Journal {
    async fn record(&self, kind: &'static str, data: Value) -> Result<(), ErrorData> {
        let (saved, received) = oneshot::channel();
        self.0
            .send(Record { kind, data, saved })
            .await
            .map_err(|_| ErrorData::internal_error("archive closed", None))?;
        received
            .await
            .map_err(|_| ErrorData::internal_error("archive closed", None))?
            .map_err(|e| ErrorData::internal_error(e, None))
    }
}

fn tools(offered: &[&str]) -> Vec<Tool> {
    offered
        .iter()
        .map(|name| {
            let mut tool = crate::mcp::tool_definition(name).expect("game tool");
            tool.output_schema = None;
            let schema = Arc::make_mut(&mut tool.input_schema);
            if let Some(Value::Object(properties)) = schema.get_mut("properties") {
                properties.remove("token");
            }
            if let Some(Value::Array(required)) = schema.get_mut("required") {
                required.retain(|v| v != "token");
            }
            tool
        })
        .collect()
}

impl ServerHandler for SeatBridge {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::default();
        info.capabilities = ServerCapabilities::builder().enable_tools().build();
        info.instructions = Some("Play your assigned Dominion seat through dominion/play@1: state, then step with decision/indices/expect, or wait when decision is null. Results are text: what changed since your last decision, new card text, then your next decision; state shows the whole game. Stop at GAME OVER. cards, log and turns (what each turn did, by turn number) provide references. Seat credentials are supplied by the server; do not create or join another game.".into());
        info
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult {
            tools: tools(&self.tools),
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let tool = (self.tools.iter())
            .copied()
            .find(|name| *name == request.name)
            .ok_or_else(|| ErrorData::invalid_params("tool unavailable for this seat", None))?;
        let mut args = request.arguments.unwrap_or_default();
        if args.contains_key("token") || args.contains_key("game_id") {
            return Err(ErrorData::invalid_params(
                "seat identity cannot be overridden",
                None,
            ));
        }
        if !self.official && !matches!(tool, "card" | "cards" | "log" | "turns") {
            args.insert("token".into(), json!(self.token));
        }
        self.journal
            .record(
                "request",
                json!({"source":"dominion", "tool":tool, "arguments":args}),
            )
            .await?;
        let mut reply = match tokio::time::timeout(
            crate::mcp::MAX_WAIT + std::time::Duration::from_secs(30),
            self.client.call(tool, Value::Object(args)),
        )
        .await
        {
            Ok(Ok(reply)) => reply,
            result => {
                let error = match result {
                    Ok(Err(e)) => e.to_string(),
                    _ => "game tool timed out".into(),
                };
                self.journal
                    .record(
                        "transport_error",
                        json!({"source":"dominion", "tool":tool,"error":error}),
                    )
                    .await?;
                return Err(ErrorData::internal_error(error, None));
            }
        };
        self.advice.deliver(&mut reply);
        self.journal
            .record(
                "response",
                json!({"source":"dominion", "tool":tool, "reply":reply}),
            )
            .await?;
        // Only the text reaches the model: the structured view repeats the whole game at
        // every step, about ten times the text's size. The archive above keeps both.
        let mut result = CallToolResult::success(vec![ContentBlock::text(reply.text)]);
        result.is_error = Some(!reply.ok);
        Ok(result.into())
    }
}

/// A coach's tools, for a CLI.
#[derive(Clone)]
struct CoachBridge {
    client: Arc<CoachClient>,
    stage: SeriesStage,
    journal: Journal,
}

impl ServerHandler for CoachBridge {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::default();
        info.capabilities = ServerCapabilities::builder().enable_tools().build();
        info.instructions = Some(
            "Coach your player in a Dominion series: series shows where it stands, and your \
             work ends when you submit it or finish."
                .into(),
        );
        info
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = coach_tools::tools(self.stage, self.client.round_robin)
            .into_iter()
            .map(|t| {
                let text = |key: &str| t[key].as_str().unwrap_or_default().to_string();
                let schema = t["parameters"].as_object().cloned().unwrap_or_default();
                Tool::new(text("name"), text("description"), Arc::new(schema))
            });
        Ok(ListToolsResult {
            tools: tools.collect(),
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let tool = request.name.as_ref();
        if !coach_tools::TOOLS.contains(&tool) {
            return Err(ErrorData::invalid_params("no such tool", None));
        }
        let args = Value::Object(request.arguments.unwrap_or_default());
        let call = json!({"source": "series", "tool": tool, "arguments": args});
        self.journal.record("request", call).await?;
        let answer = match self.client.call(tool, &args).await {
            Ok(answer) => answer,
            Err(error) => {
                let failed = json!({"source": "series", "tool": tool, "error": error});
                self.journal.record("transport_error", failed).await?;
                return Err(ErrorData::internal_error(error, None));
            }
        };
        let reply = json!({"source": "series", "tool": tool, "reply": answer});
        self.journal.record("response", reply).await?;
        let mut result = CallToolResult::success(vec![ContentBlock::text(answer.text)]);
        result.is_error = Some(!answer.ok);
        Ok(result.into())
    }
}

pub struct Bridge {
    pub url: String,
    /// The names of the tools it serves.
    pub tools: Vec<&'static str>,
    pub records: Option<mpsc::Receiver<Record>>,
    task: tokio::task::JoinHandle<()>,
}

impl Bridge {
    /// Serves an already bound seat client on the sandbox socket or a loopback port.
    pub async fn start(
        client: Arc<Client>,
        job: &Job,
        socket: Option<&std::path::Path>,
        advice: Advice,
    ) -> Result<Self, String> {
        let (journal, records) = mpsc::channel(32);
        let tools = offered(job);
        let bridge = SeatBridge {
            client: client.clone(),
            advice,
            token: job.token.clone(),
            journal: Journal(journal),
            official: job.official,
            tools: tools.clone(),
        };
        Self::serve(bridge, tools, records, socket).await
    }

    /// Serves a coach its tools for `stage`.
    pub(crate) async fn coach(
        client: Arc<CoachClient>,
        stage: SeriesStage,
        socket: Option<&std::path::Path>,
    ) -> Result<Self, String> {
        let (journal, records) = mpsc::channel(32);
        let bridge = CoachBridge {
            client,
            stage,
            journal: Journal(journal),
        };
        Self::serve(bridge, coach_tools::TOOLS.to_vec(), records, socket).await
    }

    async fn serve(
        bridge: impl ServerHandler + Clone,
        tools: Vec<&'static str>,
        records: mpsc::Receiver<Record>,
        socket: Option<&std::path::Path>,
    ) -> Result<Self, String> {
        let path = format!("/seat/{:032x}/mcp", rand::random::<u128>());
        let service = StreamableHttpService::new(
            move || Ok(bridge.clone()),
            Arc::new(LocalSessionManager::default()),
            StreamableHttpServerConfig::default(),
        );
        let router = axum::Router::new().nest_service(&path, service);
        let (url, task) = match socket {
            Some(socket) => {
                let listener = tokio::net::UnixListener::bind(socket)
                    .map_err(|e| format!("{}: {e}", socket.display()))?;
                let url = format!("http://127.0.0.1:{}{path}", super::sandbox::BRIDGE_PORT);
                (
                    url,
                    tokio::spawn(async move {
                        let _ = axum::serve(listener, router).await;
                    }),
                )
            }
            None => {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .map_err(|e| e.to_string())?;
                let url = format!(
                    "http://{}{path}",
                    listener.local_addr().map_err(|e| e.to_string())?
                );
                (
                    url,
                    tokio::spawn(async move {
                        let _ = axum::serve(listener, router).await;
                    }),
                )
            }
        };
        Ok(Self {
            url,
            tools,
            records: Some(records),
            task,
        })
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
pub(crate) fn test_job(official: bool, attached: bool) -> Job {
    Job {
        options: Default::default(),
        official,
        official_account: None,
        transcript: false,
        configuration: None,
        agent: "a".into(),
        brief: None,
        debrief: None,
        game_id: "g1".into(),
        seat: 0,
        name: "a".into(),
        token: "t".into(),
        attached,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_agents_own_arena_seat_may_resign() {
        let resigns =
            |official, attached| offered(&test_job(official, attached)).contains(&"resign");
        assert!(resigns(false, false));
        assert!(!resigns(true, false));
        assert!(!resigns(false, true));
        let names: Vec<_> = tools(&offered(&test_job(false, false)))
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert!(names.iter().any(|n| n == "resign"));
    }
}
