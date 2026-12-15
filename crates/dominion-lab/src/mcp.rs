//! Stdio only. Requests carry scripts, never paths or shell commands.
use anyhow::Result;
use dominion_lab::{
    Lab,
    spec::{Audit, Compare, Fork, Inspect, Named, Results, Resume, Simulate, Timeline},
};
use rmcp::{
    ErrorData, ServerHandler, ServiceExt,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    tool, tool_handler, tool_router,
};
use serde_json::Value;

pub const HELP: &str = include_str!("../POLICIES.md");

#[derive(Clone)]
struct Server(Lab);
type Reply = Result<CallToolResult, ErrorData>;
impl Server {
    async fn call(&self, work: impl FnOnce(Lab) -> Result<Value> + Send + 'static) -> Reply {
        let lab = self.0.clone();
        let result = tokio::task::spawn_blocking(move || work(lab)).await;
        Ok(match result {
            Ok(Ok(value)) => CallToolResult::structured(value),
            Ok(Err(e)) => CallToolResult::error(vec![ContentBlock::text(format!("{e:#}"))]),
            Err(e) => CallToolResult::error(vec![ContentBlock::text(e.to_string())]),
        })
    }
}

#[tool_router]
impl Server {
    #[tool(
        description = "How to write partial Rhai policies, group uncovered choices, and control experiments."
    )]
    fn policy_help(&self) -> String {
        HELP.to_string()
    }

    #[tool(
        description = "Play local two-player deals until real endings, decisions the scripts cannot cover, or explicit checkpoints. Returns counts and examples."
    )]
    async fn simulate(&self, Parameters(s): Parameters<Simulate>) -> Reply {
        self.call(move |lab| lab.simulate(s)).await
    }

    #[tool(
        description = "Extend every open case or a labelled group with new rules. Creates a child run preserving the parent and unchanged cases."
    )]
    async fn resume(&self, Parameters(s): Parameters<Resume>) -> Reply {
        self.call(move |lab| lab.resume(s)).await
    }

    #[tool(
        description = "Branch any recorded decision, force one answer, or sample hidden worlds consistent with the deciding player's knowledge. Pair siblings by using identical samples and sample_seed."
    )]
    async fn fork(&self, Parameters(s): Parameters<Fork>) -> Reply {
        self.call(move |lab| lab.fork(s)).await
    }

    #[tool(
        description = "Show a decision, a player's hand and recent public log. Use at to replay an earlier decision, full for the full seat view."
    )]
    async fn inspect(&self, Parameters(s): Parameters<Inspect>) -> Reply {
        self.call(move |lab| lab.inspect(s)).await
    }

    #[tool(
        description = "Find exact rewind indices for recorded choices by turn, player or text. Includes both seats’ private answers, for offline study."
    )]
    async fn timeline(&self, Parameters(s): Parameters<Timeline>) -> Reply {
        self.call(move |lab| lab.timeline(s)).await
    }

    #[tool(
        description = "Check recorded decisions against a Rhai predicate on the deciding seat's view s and answer (picks, named). Returns the first match per case as positions usable by fork."
    )]
    async fn audit(&self, Parameters(s): Parameters<Audit>) -> Reply {
        self.call(move |lab| lab.audit(s)).await
    }

    #[tool(
        description = "Inspect a page of individual case summaries and their seeds, outcomes, role swaps and deck counts."
    )]
    async fn results(&self, Parameters(s): Parameters<Results>) -> Reply {
        self.call(move |lab| lab.results(s)).await
    }

    #[tool(
        description = "Read the run's original setup, limits, scripts and rules for editing. Cases are available through results."
    )]
    async fn run_spec(&self, Parameters(s): Parameters<Named>) -> Reply {
        self.call(move |lab| lab.run_spec(&s.name)).await
    }

    #[tool(
        description = "Count all saved, unfinished and scored cases. Shows frequent stops, errors, and case numbers to inspect."
    )]
    async fn pending_decisions(&self, Parameters(s): Parameters<Named>) -> Reply {
        self.call(move |lab| lab.pending(&s.name)).await
    }

    #[tool(
        description = "Compare matched deals or sibling forks from a policy role's perspective. Incomplete outcomes remain unknown."
    )]
    async fn compare(&self, Parameters(s): Parameters<Compare>) -> Reply {
        self.call(move |lab| lab.compare(s)).await
    }

    #[tool(description = "Ask workers to stop between cases. Saved cases stay intact.")]
    async fn pause(&self, Parameters(s): Parameters<Named>) -> Reply {
        self.call(move |lab| lab.pause(&s.name)).await
    }

    #[tool(
        description = "Finish missing cases using the exact saved plan after a timeout, pause or restart. Use resume for new policy rules."
    )]
    async fn continue_run(&self, Parameters(s): Parameters<Named>) -> Reply {
        self.call(move |lab| lab.continue_run(&s.name)).await
    }

    #[tool(description = "List local experiment names, ancestry and batch progress.")]
    async fn list_runs(&self) -> Reply {
        self.call(|lab| lab.list()).await
    }
}
#[tool_handler(
    name = "dominion-lab",
    instructions = "Private, local Dominion experiments. Start with policy_help. Only simulate trusted scripts. Stop on gaps, inspect, then resume or fork using a fresh name. Check complete before using outcomes. No live games or Arena credentials."
)]
impl ServerHandler for Server {}

#[tokio::main(worker_threads = 2)]
pub async fn run(lab: Lab) -> Result<()> {
    Server(lab)
        .serve(rmcp::transport::stdio())
        .await?
        .waiting()
        .await?;
    Ok(())
}
