//! A series' coach: a model working through the coach's tools in one stage. The server
//! owns the clock. When it runs out the job turns `warned`, and the coach is told so
//! at once: a direct agent in its conversation, a CLI by starting it over from its notebook
//! and draft, as nothing can be said to one that is thinking.

use super::aside::Fork;
use super::direct::{self, Conversation, Next, Output};
use super::{
    AgentSpec, Coaching, GRACE, MAX_RETRY, Program, RECONNECT, Settings, permanent_harness_error,
};
use crate::archive::Archive;
use crate::arena::{CoachReply, coach_tools};
use crate::harness::{Sandbox, bridge::Bridge, process::Harness};
use crate::house::CoachJob;
use dominion_protocol::api::ApiError;
use dominion_protocol::series::SeriesStage;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// The playbook's files a coach is given at the start, where the playbook has them.
const READING: [&str; 3] = [
    "skills/coach-series/SKILL.md",
    "skills/kingdom-analysis/SKILL.md",
    "context/strategy.md",
];
const NATIVE_PLAYBOOK: &str = "Your working directory is the read-only Dominion playbook. Read its files as needed, and run `python3 data/card-ratings.py NAME ...` for the community ratings of cards. Do not delegate or ask a person for help.";
const DIRECT_PLAYBOOK: &str = "The Dominion playbook is open to you, read-only. read_file reads its files and card_ratings is its `python3 data/card-ratings.py` lookup.";
const NO_PLAYBOOK: &str = "Work only through your coach's tools. Never ask a person for help.";
/// Times a call is made again when the server can't be reached.
const TRIES: u32 = 5;

/// What a coach's tool call came to.
#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct Answer {
    pub ok: bool,
    pub text: String,
    /// The coach has nothing more to do: it submitted, or its stage is over.
    pub done: bool,
}

/// The coach's tools on the server, as the coach of one stage.
pub(crate) struct CoachClient {
    pub round_robin: bool,
    url: String,
    token: String,
    agent: ureq::Agent,
}

impl CoachClient {
    pub fn new(server: &str, job: &CoachJob) -> Result<Self, String> {
        let base = server
            .trim_end_matches('/')
            .strip_suffix("/mcp")
            .ok_or("coaching requires the server's /mcp endpoint")?;
        Ok(Self {
            url: format!("{base}/api/series/coach"),
            round_robin: job.round_robin,
            token: job.token.clone(),
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(20)))
                .http_status_as_error(false)
                .max_redirects(0)
                .build()
                .into(),
        })
    }

    /// Where the coach's transcript goes.
    fn transcript(&self) -> String {
        format!("{}/transcript", self.url)
    }

    pub async fn call(&self, tool: &str, args: &Value) -> Result<Answer, String> {
        let body = serde_json::to_vec(args).map_err(|e| e.to_string())?;
        let mut tried = 0;
        loop {
            tried += 1;
            let (agent, body) = (self.agent.clone(), body.clone());
            let (url, token) = (format!("{}/{tool}", self.url), self.token.clone());
            let sent = tokio::task::spawn_blocking(move || {
                let mut reply = agent
                    .post(&url)
                    .header("Authorization", &format!("Bearer {token}"))
                    .header("Content-Type", "application/json")
                    .send(body.as_slice())
                    .map_err(|e| e.to_string())?;
                let text = (reply.body_mut().read_to_string()).map_err(|e| e.to_string())?;
                Ok::<_, String>((reply.status(), text))
            })
            .await
            .map_err(|e| e.to_string())?;
            let error = match sent {
                Ok((status, text)) if status.is_success() => {
                    let reply: CoachReply =
                        serde_json::from_str(&text).map_err(|e| format!("{tool}: {e}"))?;
                    return Ok(Answer {
                        ok: true,
                        text: reply.text,
                        done: reply.done,
                    });
                }
                Ok((status, text)) if status.is_client_error() => {
                    let text = serde_json::from_str(&text).map_or(text, |e: ApiError| e.error);
                    return Ok(Answer {
                        ok: false,
                        text,
                        done: status == 403,
                    });
                }
                Ok((status, _)) => format!("HTTP {status}"),
                Err(error) => error,
            };
            if tried == TRIES {
                return Err(format!("the coach's {tool}: {error}"));
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    async fn archived(
        &self,
        archive: &mut Archive,
        tool: &str,
        args: Value,
    ) -> Result<Answer, String> {
        archive.record(
            "request",
            json!({"source": "series", "tool": tool, "arguments": args}),
        )?;
        let answer = self.call(tool, &args).await;
        let (kind, data) = match &answer {
            Ok(reply) => (
                "response",
                json!({"source": "series", "tool": tool, "reply": reply}),
            ),
            Err(error) => (
                "transport_error",
                json!({"source": "series", "tool": tool, "error": error}),
            ),
        };
        archive.record(kind, data)?;
        answer
    }
}

/// Waits until the coach's time has run out.
async fn warned(rx: &mut watch::Receiver<bool>) {
    if rx.wait_for(|warned| *warned).await.is_err() {
        std::future::pending().await
    }
}

/// A coach's conversation with a direct API.
struct Coach<'a> {
    client: &'a CoachClient,
    job: &'a CoachJob,
    sandbox: &'a Sandbox,
    warned: watch::Receiver<bool>,
    /// It knows its time has run out.
    told: bool,
    done: bool,
    nudges: u32,
}

impl Coach<'_> {
    fn submit(&self) -> &'static str {
        coach_tools::submit(self.job.stage)
    }
}

impl Conversation for Coach<'_> {
    fn tools(&self) -> Vec<Value> {
        let mut tools = coach_tools::tools(self.job.stage, self.client.round_robin);
        if self.sandbox.playbook.is_some() {
            tools.extend(direct::playbook_tools());
        }
        tools
    }

    fn keep(&self, _: Fork) {}

    fn hurried(&self) -> bool {
        self.told
    }

    async fn interrupted(&mut self) {
        match self.told {
            true => std::future::pending().await,
            false => warned(&mut self.warned).await,
        }
    }

    fn news(&mut self, archive: &mut Archive) -> Result<Option<String>, String> {
        if self.told || self.done || !*self.warned.borrow() {
            return Ok(None);
        }
        self.told = true;
        archive.record("coach_warned", json!({}))?;
        Ok(Some(format!(
            "TIME IS UP. This is your one warning: call `{}` now with the best you have. You \
             have {} seconds, and then your last draft is used.",
            self.submit(),
            self.job.warning_seconds
        )))
    }

    async fn no_calls(&mut self, archive: &mut Archive, said: String) -> Result<Next, String> {
        if self.done {
            return Ok(Next::Done(said));
        }
        if self.job.stage == SeriesStage::Play {
            (self.client.archived(archive, "finish", json!({}))).await?;
            return Ok(Next::Done(said));
        }
        self.nudges += 1;
        if self.nudges > direct::MAX_NUDGES {
            return Err("the coach stopped before it submitted".into());
        }
        Ok(Next::Message(format!(
            "You haven't submitted. Go on, and finish with `{}`.",
            self.submit()
        )))
    }

    async fn dispatch(
        &mut self,
        archive: &mut Archive,
        name: &str,
        args: Value,
    ) -> Result<Output, String> {
        if coach_tools::TOOLS.contains(&name) {
            let answer = self.client.archived(archive, name, args).await?;
            self.done |= answer.done;
            return Ok(match (answer.done, answer.ok) {
                (true, _) => Output::Closed,
                (_, true) => Output::Other(answer.text),
                (_, false) => Output::Other(format!("ERROR: {}", answer.text)),
            });
        }
        direct::playbook(self.sandbox, archive, name, &args).await
    }
}

/// How a session ended without failing.
#[derive(Debug, PartialEq, Eq)]
enum Ended {
    Done,
    /// Its time ran out as it worked: it is started over to submit what it has.
    Late,
}

/// `spec` for a coach with a minute left: at high effort a model can think longer than
/// that before it calls a tool.
pub(crate) fn hurry(spec: &AgentSpec) -> AgentSpec {
    let mut spec = spec.clone();
    if spec.effort.is_some() && spec.program.efforts().contains(&"low") {
        spec.effort = Some("low".into());
    }
    spec
}

/// The coach's instructions: the rules, how it works, and what it should have read.
fn instructions(rules: &str, playbook: Option<&Path>, native: bool) -> Result<String, String> {
    let mut out = rules.trim().to_string();
    out.push_str("\n\n# How you work\n\n");
    let Some(dir) = playbook else {
        out.push_str(NO_PLAYBOOK);
        return Ok(out);
    };
    out.push_str(if native {
        NATIVE_PLAYBOOK
    } else {
        DIRECT_PLAYBOOK
    });
    // A CLI loads the playbook's AGENTS.md itself.
    let agents = (!native).then_some("AGENTS.md");
    for name in agents.into_iter().chain(READING) {
        let path = dir.join(name);
        match std::fs::read_to_string(&path) {
            Ok(text) => out.push_str(&format!("\n\n# {name}\n\n{}", text.trim())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Ok(out)
}

async fn session(
    spec: &AgentSpec,
    sandbox: &Sandbox,
    job: &CoachJob,
    client: &Arc<CoachClient>,
    mut warning: watch::Receiver<bool>,
    archive: &mut Archive,
) -> Result<Ended, String> {
    let late = *warning.borrow();
    let rules = client.archived(archive, "rules", json!({})).await?;
    let state = client.archived(archive, "series", json!({})).await?;
    if rules.done || state.done {
        return Ok(Ended::Done);
    }
    if let Some(refused) = [&rules, &state].into_iter().find(|a| !a.ok) {
        return Err(refused.text.clone());
    }
    let native = !matches!(spec.program, Program::OpenAi | Program::Anthropic);
    let instructions = instructions(&rules.text, sandbox.playbook.as_deref(), native)?;
    let hurried;
    let spec = match late {
        true => {
            hurried = hurry(spec);
            &hurried
        }
        false => spec,
    };
    if native {
        let mut harness = Harness::new(spec, sandbox, &archive.dir)?;
        harness.set_brief(spec, instructions)?;
        let mut bridge =
            Bridge::coach(client.clone(), job.stage, Some(&harness.bridge_socket())).await?;
        let records = bridge.records.take().expect("new bridge");
        harness.enable_mcp(spec, &bridge.url, records, &bridge.tools)?;
        return tokio::select! {
            biased;
            () = warned(&mut warning), if !late => Ok(Ended::Late),
            answer = harness.ask(spec, state.text, archive) => {
                answer?;
                match client.archived(archive, "series", json!({})).await?.done {
                    true => Ok(Ended::Done),
                    // Nothing was due: stopping is as good as saying so.
                    false if job.stage == SeriesStage::Play => {
                        client.archived(archive, "finish", json!({})).await?;
                        Ok(Ended::Done)
                    }
                    false => Err("the coach stopped before it submitted".into()),
                }
            }
        };
    }
    let coach = Coach {
        client,
        job,
        sandbox,
        warned: warning,
        told: late,
        done: false,
        nudges: 0,
    };
    match spec.program {
        Program::OpenAi => {
            crate::openai::converse(spec, instructions, &state.text, coach, archive).await??
        }
        _ => crate::anthropic::converse(spec, instructions, &state.text, coach, archive).await??,
    };
    Ok(Ended::Done)
}

async fn attempt(
    spec: &AgentSpec,
    sandbox: &Sandbox,
    job: &CoachJob,
    server: &str,
    logs: &Path,
    warning: watch::Receiver<bool>,
    stop: &CancellationToken,
) -> Result<Ended, String> {
    let client = Arc::new(CoachClient::new(server, job)?);
    let mut archive = Archive::create(logs)?;
    eprintln!(
        "dominion agents: {} coaching side {} in round {} of series {}: archive {}",
        spec.name,
        job.side,
        job.round,
        job.series,
        archive.dir.display()
    );
    archive.publish_to(client.transcript(), job.token.clone())?;
    archive.record(
        "seat",
        json!({"agent": spec, "coaching": job, "server": server}),
    )?;
    let result = tokio::select! {
        result = session(spec, sandbox, job, &client, warning, &mut archive) => result,
        // Its job is over once it submits: it has a moment to end its turn.
        () = async { stop.cancelled().await; tokio::time::sleep(GRACE).await } => Ok(Ended::Done),
    };
    let how = result.as_ref().map(|ended| format!("{ended:?}"));
    archive.record("seat_finished", json!({"result": how}))?;
    archive.finish_publish().await;
    result
}

/// Coaches `job`'s stage until it has submitted or `stop`, starting over whatever fails.
pub(super) async fn keep_coaching(
    spec: AgentSpec,
    job: CoachJob,
    mut warning: watch::Receiver<bool>,
    settings: Settings,
    logs: PathBuf,
    stop: CancellationToken,
) {
    let mut retry = RECONNECT;
    while !stop.is_cancelled() {
        let late = *warning.borrow();
        let result = async {
            let (sandbox, _) = super::given_sandbox(&spec, &settings).await?;
            let warning = warning.clone();
            attempt(
                &spec,
                &sandbox,
                &job,
                &settings.server,
                &logs,
                warning,
                &stop,
            )
            .await
        }
        .await;
        let error = match result {
            Ok(Ended::Done) => return,
            Ok(Ended::Late) => continue,
            Err(error) => error,
        };
        if stop.is_cancelled() {
            return;
        }
        let who = format!("{} coaching series {}", spec.name, job.series);
        if permanent_harness_error(&error) {
            eprintln!("dominion agents: {who}: {error}; stopped");
            return;
        }
        eprintln!(
            "dominion agents: {who}: {error}; retrying in {} seconds",
            retry.as_secs()
        );
        tokio::select! {
            () = stop.cancelled() => return,
            () = warned(&mut warning), if !late => {}
            () = tokio::time::sleep(if late { RECONNECT } else { retry }) => {}
        }
        retry = (retry * 2).min(MAX_RETRY);
    }
}

/// Starts and stops coaches to match `jobs`, and warns those whose time ran out; the tasks
/// of the coaches it stopped, which may still be finishing.
pub(super) fn reconcile(
    settings: &Settings,
    known: &HashMap<String, AgentSpec>,
    coaching: &mut HashMap<String, Coaching>,
    jobs: &[CoachJob],
    logs: &Path,
) -> Vec<JoinHandle<()>> {
    let over: Vec<String> = (coaching.keys())
        .filter(|token| !jobs.iter().any(|j| j.token == **token))
        .cloned()
        .collect();
    let stopped = (over.iter())
        .filter_map(|token| coaching.remove(token))
        .map(|c| {
            c.stop.cancel();
            c.task
        })
        .collect();
    for job in jobs {
        if let Some(c) = coaching.get(&job.token) {
            c.warned
                .send_if_modified(|warned| std::mem::replace(warned, job.warned) != job.warned);
            continue;
        }
        let Some(spec) = known.get(&job.agent) else {
            eprintln!(
                "dominion agents: no agent {} here to coach series {}",
                job.agent, job.series
            );
            continue;
        };
        let stop = CancellationToken::new();
        let (warned, warning) = watch::channel(job.warned);
        let task = tokio::spawn(keep_coaching(
            spec.clone(),
            job.clone(),
            warning,
            settings.clone(),
            logs.to_path_buf(),
            stop.clone(),
        ));
        coaching.insert(job.token.clone(), Coaching { warned, stop, task });
    }
    stopped
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serves a coach's tools: `submit_pick` is accepted, anything else is over.
    async fn served() -> String {
        async fn tool(
            axum::extract::Path(tool): axum::extract::Path<String>,
        ) -> axum::response::Response {
            use axum::response::IntoResponse;
            match tool.as_str() {
                "series" => axum::Json(json!({"text": "Round 1"})).into_response(),
                "submit_pick" => axum::Json(json!({"text": "In", "done": true})).into_response(),
                "cards" => (
                    axum::http::StatusCode::BAD_REQUEST,
                    r#"{"error":"no card"}"#,
                )
                    .into_response(),
                _ => (axum::http::StatusCode::FORBIDDEN, r#"{"error":"over"}"#).into_response(),
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let app = axum::Router::new().route("/api/series/coach/{tool}", axum::routing::post(tool));
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    #[tokio::test]
    async fn a_direct_coach_is_warned_once_as_it_thinks_and_ends_when_it_submits() {
        let job = CoachJob {
            series: "s1".into(),
            round_robin: false,
            round: 1,
            stage: SeriesStage::Pick,
            side: 0,
            agent: "a".into(),
            token: "t".into(),
            warned: false,
            warning_seconds: 60,
        };
        let client = CoachClient::new(&served().await, &job).unwrap();
        let sandbox = Sandbox::default();
        let dir = tempfile::tempdir().unwrap();
        let mut archive = Archive::create(dir.path()).unwrap();
        let (warn, warned) = watch::channel(false);
        let mut coach = Coach {
            client: &client,
            job: &job,
            sandbox: &sandbox,
            warned,
            told: false,
            done: false,
            nudges: 0,
        };
        let soon = Duration::from_millis(50);
        assert!(coach.news(&mut archive).unwrap().is_none());
        assert!(
            tokio::time::timeout(soon, coach.interrupted())
                .await
                .is_err()
        );
        warn.send(true).unwrap();
        coach.interrupted().await;
        let news = coach.news(&mut archive).unwrap().unwrap();
        assert!(news.contains("call `submit_pick` now") && news.contains("60 seconds"));
        assert!(coach.hurried());
        assert!(
            tokio::time::timeout(soon, coach.interrupted())
                .await
                .is_err()
        );
        assert!(coach.news(&mut archive).unwrap().is_none());

        let mut call =
            async |tool: &str| match coach.dispatch(&mut archive, tool, json!({})).await.unwrap() {
                Output::Other(text) => text,
                Output::Closed => "closed".into(),
                Output::Game(_) => unreachable!(),
            };
        assert_eq!(call("series").await, "Round 1");
        assert_eq!(call("cards").await, "ERROR: no card");
        assert!(call("read_file").await.contains("no tool named"));
        assert_eq!(call("submit_pick").await, "closed");
        assert_eq!(call("save_draft").await, "closed");
        assert!(coach.done);
    }

    #[test]
    fn a_coach_is_given_the_playbook_to_start_with() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("context")).unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "Agents.").unwrap();
        std::fs::write(dir.path().join("context/strategy.md"), "Strategy.").unwrap();
        let direct = instructions("Rules.", Some(dir.path()), false).unwrap();
        assert!(direct.starts_with("Rules."));
        assert!(direct.contains("Agents.") && direct.contains("Strategy."));
        let native = instructions("Rules.", Some(dir.path()), true).unwrap();
        assert!(!native.contains("Agents.") && native.contains("Strategy."));
    }
}
