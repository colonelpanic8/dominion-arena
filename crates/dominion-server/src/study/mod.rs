//! Resumable kingdom studies. Researchers and Arena players never share sessions.
mod deliberation;
mod games;
mod journal;
mod remote;
mod report;
mod research;
mod rounds;
mod spec;
#[cfg(test)]
mod tests;
mod verify;

use crate::config::Config;
use deliberation::Selection;
use journal::Journal;
use remote::Live;
use rounds::{Candidate, Outcome};
use serde_json::json;
use spec::{Plan, Spec};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub struct Args {
    /// Parent directory for study journals.
    #[arg(long, global = true)]
    studies_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Resolve setup and check model and player availability without starting a study.
    Check {
        file: PathBuf,
        #[arg(long)]
        offline: bool,
    },
    /// Start a new study. Each name has an independent journal.
    Run {
        file: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long)]
        pause_before_play: bool,
        /// Reuse blind first-round submissions from a matching study.
        #[arg(long)]
        reuse_proposals: Option<String>,
    },
    /// Continue from the last durable step.
    Resume {
        name: String,
        /// Retry an uncertain creation only after verifying this seat tag is absent.
        #[arg(long)]
        confirm_missing: Option<String>,
    },
    /// Show progress, T3 conversations and game links.
    Status { name: String },
    /// Show the evidence and the current recommendation, including partial studies.
    Report {
        name: String,
        /// Write an offline, self-contained report including private prompts and game logs.
        #[arg(long)]
        html: Option<PathBuf>,
    },
    /// Attach a fixed solo replay to an existing plan without contacting any services.
    Verify {
        name: String,
        plan_id: String,
        file: PathBuf,
    },
}

struct Study<'a, R> {
    name: &'a str,
    plan: &'a Plan,
    log: Journal,
    remote: R,
    server: String,
    confirm_missing: Option<String>,
}

impl<R> Study<'_, R> {
    fn origin(&self, plan: &Candidate) -> Option<(&str, &serde_json::Value)> {
        self.log
            .records
            .iter()
            .filter_map(|(key, answer)| {
                let slot = key.strip_prefix("answer-")?;
                let (phase, tail) = slot.split_once('-')?;
                let (round, _) = tail.split_once('-')?;
                let order = match phase {
                    "proposal" => 0,
                    "critique" => 1,
                    "counter" => 2,
                    _ => return None,
                };
                let v = if phase == "critique" {
                    &answer["alternative"]
                } else {
                    answer
                };
                (v["brief"] == plan.brief
                    && v["response"].as_str().unwrap_or_default() == plan.response
                    && v["prediction"] == plan.prediction)
                    .then_some(((round.parse::<usize>().ok()?, order), slot, v))
            })
            .min_by_key(|item| item.0)
            .map(|(_, slot, v)| (slot, v))
    }

    fn game_link(&self, id: &str) -> String {
        format!(
            "{}/game/{id}",
            self.server.trim_end_matches('/').trim_end_matches("/mcp")
        )
    }

    fn show(&self, detail: bool) -> Result<(), String> {
        let n = self.plan.spec.budget.rounds;
        let completed = self.log.count("outcome-");
        let next = completed + 1;
        let phase = if completed > n {
            "complete"
        } else if self.log.has(&format!("pause-{next}")) && !self.log.has(&format!("play-{next}")) {
            "paused before play"
        } else if self.log.count(&format!("request-review-{next}-")) > 0 {
            "reviewing"
        } else if self.log.has(&format!("play-{next}")) {
            "playing"
        } else if self.log.has(&format!("pool-{next}")) || next > n {
            "selecting"
        } else if self.log.count(&format!("request-critique-{next}-")) > 0 {
            "critiquing"
        } else {
            "proposing"
        };
        println!(
            "{} — {phase}. {completed}/{} batches complete, {}/{} games created",
            self.name,
            n + 1,
            self.log.count("created-"),
            self.plan.spec.budget.max_games
        );
        if let Some(source) = &self.plan.spec.reuse_proposals {
            println!("Initial proposals from {source}");
        }
        let calls = self.log.count("request-");
        let cap = self
            .plan
            .spec
            .budget
            .max_research_calls
            .map(|n| format!("/{n}"))
            .unwrap_or_default();
        println!("{calls}{cap} research calls reserved (including retries)");
        for (key, record) in &self.log.records {
            if let Some(turn) = key.strip_prefix("native-") {
                let ms = record["duration_ms"].as_u64().unwrap_or_default();
                let usage = &record["usage"];
                let tokens = usage["output_tokens"]
                    .as_u64()
                    .map(|n| format!(", {n} output tokens"))
                    .unwrap_or_default();
                println!("  {turn} — {:.1}s{tokens}", ms as f64 / 1000.);
            }
        }
        if completed > 0 {
            let latest: Outcome = self.log.get(&format!("outcome-{completed}"))?;
            let label = if completed <= n {
                "Exploration leader"
            } else if latest.tied {
                "Validation tied. Retained for reference"
            } else if latest.leader != latest.plans[0] {
                "Reversal in validation. Winning rival"
            } else {
                "Leader also won validation"
            };
            let finalists: BTreeMap<String, Candidate> =
                self.log.get(&format!("pool-{}", completed.min(n)))?;
            println!("{label} — {}", latest.leader);
            if detail {
                println!("{}", finalists[&latest.leader].instructions());
            }
        }
        for (key, v) in &self.log.records {
            if let Some(id) = key.strip_prefix("thread-") {
                println!("{id} {}", v["link"].as_str().unwrap_or(""));
            }
            if let Some(slot) = key.strip_prefix("created-") {
                let result = self.log.records.get(&format!("report-{slot}"));
                let status = match result {
                    None => "pending",
                    Some(r) if games::points(r, 0).is_none() => "unscored",
                    Some(_) => "settled",
                };
                println!(
                    "{status} {}",
                    self.game_link(v.as_str().unwrap_or_default())
                );
            }
        }
        if !detail {
            return Ok(());
        }
        let mut pool = BTreeMap::<String, Candidate>::new();
        for i in 1..=n + 1 {
            if self.log.has(&format!("pool-{i}")) {
                pool = self.log.get(&format!("pool-{i}"))?;
            }
            let pending = !self.log.has(&format!("selection-{i}"));
            if pending && !self.log.has(&format!("pool-{i}")) {
                for (key, answer) in &self.log.records {
                    if ["proposal", "critique", "counter"]
                        .iter()
                        .any(|phase| key.starts_with(&format!("answer-{phase}-{i}-")))
                    {
                        println!("{key} — {answer}");
                    }
                }
                break;
            }
            let selection: Selection = if pending {
                Selection {
                    chosen: vec![],
                    ties: vec![],
                }
            } else {
                self.log.get(&format!("selection-{i}"))?
            };
            let title = if i > n {
                "Validation".into()
            } else {
                format!("Round {i}")
            };
            if pending {
                println!(
                    "\n{title} — Awaiting selection, {} ballots recorded",
                    self.log.count(&format!("answer-vote-{i}-"))
                );
            } else {
                println!("\n{title} — {}", selection.chosen.join(" vs "));
            }
            for id in selection.chosen.iter().chain(
                pool.keys()
                    .filter(|id| i <= n && !selection.chosen.contains(id)),
            ) {
                let plan = &pool[id];
                let status = if selection.chosen.contains(id) {
                    "selected"
                } else if pending {
                    "pending"
                } else {
                    "other"
                };
                let origin = self.origin(plan).map_or("plan", |(slot, _)| slot);
                println!(
                    "{id} ({status} {origin})  {}\nAssumption — {}\nPrediction — {}",
                    plan.instructions(),
                    plan.assumption,
                    plan.prediction
                );
                for source in ["model", "manual"] {
                    let key = format!("verify-{source}-{id}");
                    if self.log.has(&key) {
                        let check: verify::Check = self.log.get(&key)?;
                        println!("Solo ({source}) — {}", check.summary());
                        for r in check.runs {
                            println!(
                                "  Seed {} · {} · turn {} · {} VP — {}",
                                r.seed, r.status, r.turn, r.vp, r.reason
                            );
                        }
                    }
                }
            }
            for (key, v) in &self.log.records {
                if let Some(id) = key.strip_prefix(&format!("answer-vote-{i}-")) {
                    println!("{id} ranked {} — {}", v["ranking"], v["reason"]);
                }
                if let Some(id) = key.strip_prefix(&format!("answer-critique-{i}-")) {
                    println!("{id} objected — {}", v["objection"]);
                }
            }
            for tie in selection.ties {
                println!("Seeded tie-break, eliminated the last of {tie:?}");
            }
            if !self.log.has(&format!("outcome-{i}")) {
                break;
            }
            let result: Outcome = self.log.get(&format!("outcome-{i}"))?;
            let mut scores = BTreeMap::<String, [u32; 3]>::new();
            for pair in &result.pairs {
                for seat in 0..2 {
                    let entry = scores
                        .entry(format!("{} in seat {}", pair.player, seat + 1))
                        .or_default();
                    entry[2 - pair.points[seat] as usize] += 1;
                }
                println!(
                    "{} games {} / {} — first plan scores {} / {}",
                    pair.player,
                    pair.games[0],
                    pair.games[1],
                    pair.points[0] as f32 / 2.,
                    pair.points[1] as f32 / 2.
                );
            }
            for (group, [wins, draws, losses]) in scores {
                println!(
                    "{} with {group} — {wins} wins, {draws} draws, {losses} losses",
                    result.plans[0]
                );
            }
            if result.tied {
                println!("Unresolved tie");
            } else if i > n && result.leader != result.plans[0] {
                println!(
                    "Validation reversed the result. {} won this batch.",
                    result.leader
                );
            } else {
                println!("Batch winner {}", result.leader);
            }
            for v in result.reviews {
                println!("{}\nNext experiment — {}", v["finding"], v["next"]);
            }
        }
        Ok(())
    }
}

fn read(path: &Path) -> Result<Plan, String> {
    let s = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str::<Spec>(&s)
        .map_err(|e| e.to_string())?
        .prepare()
}

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("use a simple study name containing letters, digits, - or _".into());
    }
    Ok(())
}

fn baseline(plan: &mut Plan, source: &Journal) -> Result<serde_json::Value, String> {
    let manifest: serde_json::Value = source.get("manifest")?;
    let original: Plan =
        serde_json::from_value(manifest["plan"].clone()).map_err(|e| e.to_string())?;
    if plan.brief != original.brief
        || plan.spec.participants.propose != original.spec.participants.propose
    {
        return Err("reusing proposals requires the same resolved board and proposers".into());
    }
    let mut answers = BTreeMap::new();
    for id in &plan.spec.participants.propose {
        if json!(plan.spec.researchers[id]) != json!(original.spec.researchers[id]) {
            return Err(format!("researcher {id} changed since the original study"));
        }
        let key = format!("answer-proposal-1-{id}");
        let answer: serde_json::Value = source.get(&key)?;
        if !Candidate::valid(&answer, &BTreeMap::new()) {
            return Err(format!("incompatible initial proposal from {id}"));
        }
        answers.insert(key, answer);
    }
    plan.deliberation_seed = original.deliberation_seed;
    Ok(json!(answers))
}

pub async fn run(args: Args, config: &Config) -> Result<(), String> {
    let mut export = None;
    let mut manual = None;
    let (name, new, confirm_missing, detail) = match args.command {
        Command::Check { file, offline } => {
            let plan = read(&file)?;
            println!("{}{}", plan.schedule(), plan.brief);
            if !offline {
                Live::connect(config, &plan, false)
                    .await?
                    .check(&plan)
                    .await?;
            }
            return Ok(());
        }
        Command::Run {
            file,
            name,
            pause_before_play,
            reuse_proposals,
        } => {
            let mut plan = read(&file)?;
            plan.spec.pause_before_play |= pause_before_play;
            if let Some(source) = reuse_proposals {
                check_name(&source)?;
                plan.spec.reuse_proposals = Some(source);
            }
            (name, Some(plan), None, None)
        }
        Command::Resume {
            name,
            confirm_missing,
        } => (name, None, confirm_missing, None),
        Command::Status { name } => (name, None, None, Some(false)),
        Command::Report { name, html } => {
            export = html;
            (name, None, None, Some(true))
        }
        Command::Verify {
            name,
            plan_id,
            file,
        } => {
            check_name(&plan_id)?;
            manual = Some((plan_id, file));
            (name, None, None, Some(true))
        }
    };
    check_name(&name)?;
    let dir = args
        .studies_dir
        .or_else(|| config.studies_dir())
        .ok_or("set studies_dir or HOME")?
        .join(&name);
    let mut log = Journal::open(&dir, detail.is_none() || manual.is_some())?;
    let mut plan = if let Some(plan) = new {
        if !log.records.is_empty() {
            return Err("study exists, use resume".into());
        }
        println!("{}", plan.schedule());
        plan
    } else {
        let manifest: serde_json::Value = log.get("manifest")?;
        serde_json::from_value(manifest["plan"].clone()).map_err(|e| e.to_string())?
    };
    if let Some(detail) = detail {
        let server = log.records["manifest"]["endpoint"]["arena"]
            .as_str()
            .ok_or("missing Arena URL")?
            .to_owned();
        let mut study = Study {
            name: &name,
            plan: &plan,
            log,
            remote: (),
            server,
            confirm_missing,
        };
        if let Some((id, file)) = manual {
            return study.manual(&id, &file);
        }
        if let Some(path) = export {
            return study.export(&path, &dir);
        }
        return study.show(detail);
    }
    let server = config.server();
    let settings = config
        .t3code
        .as_ref()
        .filter(|_| plan.spec.researchers.values().any(|r| r.native.is_none()));
    let endpoint = json!({"arena":server,"t3":settings.map(|s|&s.url),"environment":settings.map(|s|&s.environment_id)});
    if log.has("manifest") && log.records["manifest"]["endpoint"] != endpoint {
        return Err("study endpoints changed".into());
    }
    let initial = if let Some(source) = &plan.spec.reuse_proposals
        && !log.has("manifest")
    {
        let journal = Journal::open(&dir.with_file_name(source), false)?;
        baseline(&mut plan, &journal)?
    } else {
        serde_json::Value::Null
    };
    let planning_only = plan.spec.pause_before_play && !log.has("pause-1");
    let remote = Live::connect(config, &plan, planning_only).await?;
    let players = remote.check(&plan).await?;
    if !log.has("manifest") {
        log.put(
            "manifest",
            &json!({"plan":plan,"baseline":initial,"players":players,"endpoint":endpoint,"commit":crate::commit()}),
        )?;
    }
    if !planning_only {
        let saved = &log.records["manifest"]["players"];
        if saved.is_null() && !log.has("players") {
            log.put("players", &players)?;
        } else if log.records.get("players").unwrap_or(saved) != &players {
            return Err("Arena player models changed".into());
        }
    }
    if plan.spec.reuse_proposals.is_some() {
        for id in &plan.spec.participants.propose {
            let key = format!("answer-proposal-1-{id}");
            if !log.has(&key) {
                let answer = log.records["manifest"]["baseline"][&key].clone();
                log.put(&key, &answer)?;
            }
        }
    }
    let mut study = Study {
        name: &name,
        plan: &plan,
        log,
        remote,
        server,
        confirm_missing,
    };
    let result = study.execute().await;
    study.show(true)?;
    result
}
