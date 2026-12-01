//! `dominion bench`: the dominion-bench benchmarks, run with the runner's own harnesses.
//!
//! - `kingdom`: kingdom-analysis cases (`cases/<id>/case.json`, `key.md`): checking them,
//!   their blind briefs and sandboxes, and blind evaluations across playbook revisions.
//! - `decision`: decision points captured from agents' archives (`decisions/<id>/`),
//!   replayed as they were or changed, and graded against their rubrics.

pub mod backend;
pub mod decision;
pub mod eval;
pub mod kingdom;
pub mod playbook;

use backend::{Backend, Model};
use clap::{Args, Subcommand};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Args)]
pub struct BenchArgs {
    /// The dominion-bench checkout (default $DOMINION_BENCH, else ~/projects/dominion-bench).
    #[arg(long, global = true)]
    bench_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: BenchCommand,
}

#[derive(Subcommand)]
enum BenchCommand {
    /// Kingdom-analysis cases and blind kingdom evaluations.
    Kingdom {
        #[command(subcommand)]
        command: KingdomCommand,
    },
    /// Decision-point counterfactual replays.
    Decision {
        #[command(subcommand)]
        command: Box<DecisionCommand>,
    },
}

#[derive(Subcommand)]
enum KingdomCommand {
    /// Validate case.json and key.md files and their card names.
    Check { cases: Vec<String> },
    /// One line per case.
    List,
    /// Print a case's blind kingdom brief.
    Render { case: String },
    /// Build a blind workspace: the playbook's files and kingdoms/<case>.md briefs.
    Sandbox {
        #[arg(long, alias = "agents")]
        playbook: Option<PathBuf>,
        /// A playbook git revision (default: its working tree).
        #[arg(long)]
        rev: Option<String>,
        dir: PathBuf,
        #[arg(required = true)]
        cases: Vec<String>,
    },
    /// Run blind kingdom evaluations across playbook revisions.
    Eval(Box<EvalArgs>),
}

#[derive(Args)]
struct ModelArgs {
    /// What answers (default: agy for kingdom eval, dry-run for decision run).
    #[arg(long, value_enum)]
    backend: Option<Backend>,
    /// The model (e.g. gemini-4-neon-high, gpt-6.2-astra, claude-opus-5-5).
    #[arg(long)]
    model: Option<String>,
    /// Reasoning effort, where the backend takes one.
    #[arg(long)]
    effort: Option<String>,
    /// The provider's credentials directory (agy default:
    /// ~/.local/state/dominion/antigravity-auth when it exists).
    #[arg(long)]
    auth_dir: Option<PathBuf>,
    /// The environment variable holding an API key (openai default: Codex's ChatGPT
    /// login; anthropic default: ANTHROPIC_API_KEY).
    #[arg(long)]
    api_key_env: Option<String>,
    /// Seconds one answer may take.
    #[arg(long)]
    timeout: Option<u64>,
    /// Directories put first on PATH in the native sandbox (default: sandbox_path from
    /// the settings file).
    #[arg(long)]
    sandbox_path: Vec<PathBuf>,
    /// Hosts the native sandbox may reach beyond the provider's (default: network_allow
    /// from the settings file).
    #[arg(long)]
    allow_host: Vec<String>,
}

impl ModelArgs {
    fn model(&self, backend: Backend, timeout: u64, config: &crate::config::Config) -> Model {
        let path = match self.sandbox_path.is_empty() {
            true => config.sandbox_path.clone().unwrap_or_default(),
            false => self.sandbox_path.clone(),
        };
        let hosts = match self.allow_host.is_empty() {
            true => config.network_allow.clone().unwrap_or_default(),
            false => self.allow_host.clone(),
        };
        Model {
            backend: self.backend.unwrap_or(backend),
            model: self.model.clone(),
            effort: self.effort.clone(),
            auth_dir: self.auth_dir.clone(),
            api_key_env: self.api_key_env.clone(),
            timeout: Duration::from_secs(self.timeout.unwrap_or(timeout)),
            sandbox: crate::harness::Sandbox {
                playbook: None,
                path,
                allow_hosts: hosts,
                forwarder: None,
            },
        }
    }
}

#[derive(Args)]
struct EvalArgs {
    /// Benchmark case ids from cases/.
    cases: Vec<String>,
    /// Comma-separated Kingdom pile names for an ad-hoc kingdom.
    #[arg(long)]
    kingdom: Option<String>,
    /// Comma-separated landscape names (with --kingdom).
    #[arg(long)]
    landscapes: Option<String>,
    /// Colonies and Platinum (with --kingdom).
    #[arg(long)]
    colonies: bool,
    /// Shelters (with --kingdom).
    #[arg(long)]
    shelters: bool,
    /// Players (with --kingdom).
    #[arg(long, default_value_t = 2)]
    players: u64,
    /// Extra setup notes (with --kingdom).
    #[arg(long, default_value = "")]
    setup_notes: String,
    /// An existing blind kingdom brief.
    #[arg(long)]
    kingdom_file: Option<PathBuf>,
    /// The id of --kingdom or --kingdom-file.
    #[arg(long = "id")]
    custom_id: Option<String>,
    /// The dominion-playbook git checkout (default $DOMINION_PLAYBOOK, else
    /// ~/projects/dominion-playbook).
    #[arg(long)]
    playbook: Option<PathBuf>,
    /// A playbook revision to evaluate (repeatable; WORKTREE is the working tree, the
    /// default).
    #[arg(long = "rev")]
    revs: Vec<String>,
    #[arg(long, value_enum, default_value = "inline")]
    mode: eval::Mode,
    #[command(flatten)]
    model: ModelArgs,
    /// Samples per (kingdom, revision).
    #[arg(long, default_value_t = 1)]
    samples: usize,
    #[arg(long, default_value_t = 2)]
    concurrency: usize,
    /// An instruction added to the prompt.
    #[arg(long)]
    instruction: Option<String>,
    /// Output directory (default: results/kingdom-eval-<timestamp> in the bench).
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Args)]
struct TransformArgs {
    /// The dominion-playbook checkout to patch the case's playbook files from.
    #[arg(long)]
    playbook: Option<PathBuf>,
    /// Its revision (default: the working tree; WORKTREE too).
    #[arg(long)]
    playbook_rev: Option<String>,
    /// Remove the prefix's thinking.
    #[arg(long)]
    strip_thinking: bool,
    /// Remove the prefix's assistant prose, keeping its tool calls.
    #[arg(long)]
    strip_prose: bool,
    /// Remove analyst notes from the prefix and state.
    #[arg(long)]
    strip_analyst: bool,
    /// A literal replacement 'OLD=>NEW' across the system prompt and messages
    /// (repeatable).
    #[arg(long)]
    replace: Vec<String>,
}

impl TransformArgs {
    fn transforms(&self) -> decision::Transforms {
        let patch = self.playbook.is_some() || self.playbook_rev.is_some();
        decision::Transforms {
            playbook: patch.then(|| {
                (
                    self.playbook.clone().unwrap_or_else(default_playbook),
                    self.playbook_rev.clone(),
                )
            }),
            strip_thinking: self.strip_thinking,
            strip_prose: self.strip_prose,
            strip_analyst: self.strip_analyst,
            replace: self.replace.clone(),
        }
    }
}

#[derive(Subcommand)]
enum DecisionCommand {
    /// List the decisions in an agent archive (its directory or interactions.jsonl).
    Inspect { archive: PathBuf },
    /// Capture a decision point into decisions/<id>/.
    Capture {
        archive: PathBuf,
        /// A decision id, #N (1-based), or part of an id.
        #[arg(long)]
        decision: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long = "tag")]
        tags: Vec<String>,
        #[arg(long)]
        best: Vec<String>,
        #[arg(long)]
        acceptable: Vec<String>,
        #[arg(long)]
        blunder: Vec<String>,
        /// Why the position is graded as it is.
        #[arg(long)]
        notes: Option<String>,
        /// The case's directory (default decisions/<id>).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// List the captured cases.
    List,
    /// Show a case, and what a counterfactual changes.
    Show {
        case: String,
        #[arg(long, value_enum, default_value = "exact")]
        mode: decision::Mode,
        /// Show the system prompt's diff.
        #[arg(long)]
        diff: bool,
        #[command(flatten)]
        transforms: TransformArgs,
    },
    /// Validate the captured cases.
    Check { cases: Vec<String> },
    /// Replay cases and grade the answers.
    Run {
        /// Case ids or directories (default: all).
        cases: Vec<String>,
        #[command(flatten)]
        model: ModelArgs,
        #[arg(long, value_enum, default_value = "exact")]
        mode: decision::Mode,
        #[arg(long, default_value_t = 1)]
        samples: usize,
        #[arg(long, default_value_t = 1)]
        concurrency: usize,
        /// The run's name in reports and comparisons.
        #[arg(long)]
        label: Option<String>,
        /// Where to write the JSON report.
        #[arg(long)]
        out: Option<PathBuf>,
        /// No progress line per trial.
        #[arg(long)]
        quiet: bool,
        /// Keep each trial's exchange (interactions.jsonl, the CLI's output) in
        /// DIR/<case>-s<N>/.
        #[arg(long)]
        archives: Option<PathBuf>,
        #[command(flatten)]
        transforms: TransformArgs,
    },
    /// Compare two run reports, A the baseline.
    Compare {
        report_a: PathBuf,
        report_b: PathBuf,
    },
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn default_bench() -> PathBuf {
    std::env::var_os("DOMINION_BENCH")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("projects/dominion-bench"))
}

/// $DOMINION_PLAYBOOK (or the older $DOMINION_AGENTS), else the checkout in ~/projects.
pub fn default_playbook() -> PathBuf {
    for var in ["DOMINION_PLAYBOOK", "DOMINION_AGENTS"] {
        if let Some(dir) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            return dir.into();
        }
    }
    let projects = home().join("projects");
    ["dominion-playbook", "dominion-agents"]
        .iter()
        .map(|name| projects.join(name))
        .find(|p| p.exists())
        .unwrap_or_else(|| projects.join("dominion-playbook"))
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    text.push('\n');
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn now() -> String {
    crate::openai::rfc3339(SystemTime::now())
}

fn csv(value: Option<&str>) -> Vec<String> {
    value
        .into_iter()
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

pub async fn run(args: BenchArgs, config: &crate::config::Config) -> Result<(), String> {
    let bench = args.bench_dir.unwrap_or_else(default_bench);
    match args.command {
        BenchCommand::Kingdom { command } => kingdom_command(command, &bench, config).await,
        BenchCommand::Decision { command } => decision_command(*command, &bench, config).await,
    }
}

async fn kingdom_command(
    command: KingdomCommand,
    bench: &Path,
    config: &crate::config::Config,
) -> Result<(), String> {
    let cases = kingdom::Cases::new(bench);
    match command {
        KingdomCommand::Check { cases: ids } => {
            let errors = cases.check(&ids)?;
            for e in &errors {
                eprintln!("error: {e}");
            }
            match errors.is_empty() {
                true => Ok(()),
                false => Err(format!("{} problem(s) in the cases", errors.len())),
            }
        }
        KingdomCommand::List => {
            cases.list()?.iter().for_each(|l| println!("{l}"));
            Ok(())
        }
        KingdomCommand::Render { case } => {
            print!("{}", cases.render(&case)?);
            Ok(())
        }
        KingdomCommand::Sandbox {
            playbook,
            rev,
            dir,
            cases: ids,
        } => {
            let playbook = playbook.unwrap_or_else(default_playbook);
            eval::sandbox(&dir, &playbook, rev.as_deref(), &cases, &ids, &[])?;
            println!("{}", dir.display());
            Ok(())
        }
        KingdomCommand::Eval(args) => kingdom_eval(*args, bench, &cases, config).await,
    }
}

async fn kingdom_eval(
    args: EvalArgs,
    bench: &Path,
    cases: &kingdom::Cases,
    config: &crate::config::Config,
) -> Result<(), String> {
    let playbook = args.playbook.clone().unwrap_or_else(default_playbook);
    let playbook = playbook
        .canonicalize()
        .map_err(|e| format!("{}: {e}", playbook.display()))?;
    let raw_revs = if args.revs.is_empty() {
        vec!["WORKTREE".to_string()]
    } else {
        args.revs.clone()
    };
    let revs: Vec<playbook::Rev> = (raw_revs.iter())
        .map(|r| playbook::Rev::resolve(&playbook, r))
        .collect::<Result<_, _>>()?;
    let mut kingdoms = vec![];
    for id in &args.cases {
        if !cases.dir.join(id).join("case.json").exists() {
            return Err(format!("case not found: {id}"));
        }
        kingdoms.push(eval::KingdomSpec {
            id: id.clone(),
            case: Some(id.clone()),
            markdown: None,
        });
    }
    if let Some(cards) = &args.kingdom {
        let k = kingdom::Kingdom {
            cards: csv(Some(cards)),
            landscapes: csv(args.landscapes.as_deref()),
            colonies: Some(args.colonies),
            shelters: Some(args.shelters),
            players: Some(args.players),
            setup_notes: args.setup_notes.clone(),
            ..kingdom::Kingdom::default()
        };
        let id = args.custom_id.as_deref().unwrap_or("custom-kingdom");
        kingdoms.push(eval::KingdomSpec::adhoc(id, &k)?);
    }
    if let Some(file) = &args.kingdom_file {
        let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned());
        let id = args.custom_id.clone().or(stem).unwrap_or_default();
        kingdoms.push(eval::KingdomSpec {
            id: eval::slugify(&id),
            case: None,
            markdown: Some(
                std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?,
            ),
        });
    }
    if kingdoms.is_empty() {
        return Err("give at least one case id, --kingdom, or --kingdom-file".into());
    }
    let out = args.out.clone().unwrap_or_else(|| {
        let stamp: String = now().chars().filter(char::is_ascii_digit).collect();
        bench
            .join("results")
            .join(format!("kingdom-eval-{}-{}", &stamp[..8], &stamp[8..]))
    });
    let settings = eval::Settings {
        playbook: &playbook,
        cases,
        model: args.model.model(Backend::Agy, 300, config),
        mode: args.mode,
        instruction: args.instruction.clone(),
    };
    let ok = eval::run(
        &settings,
        &revs,
        &kingdoms,
        args.samples.max(1),
        args.concurrency,
        &out,
    )
    .await?;
    if ok {
        Ok(())
    } else {
        Err("some evaluations failed".into())
    }
}

async fn decision_command(
    command: DecisionCommand,
    bench: &Path,
    config: &crate::config::Config,
) -> Result<(), String> {
    let decisions = bench.join("decisions");
    match command {
        DecisionCommand::Inspect { archive } => {
            let records = decision::capture::load_records(&archive)?;
            let found = decision::capture::list_decisions(&records);
            if found.is_empty() {
                return Err("no decisions found in archive".into());
            }
            println!("{}", decision::inspect_table(&found));
            Ok(())
        }
        DecisionCommand::Capture {
            archive,
            decision: selector,
            id,
            title,
            tags,
            best,
            acceptable,
            blunder,
            notes,
            out,
        } => {
            let options = decision::capture::CaptureOptions {
                title,
                tags,
                best,
                acceptable,
                blunder,
                notes: notes.unwrap_or_default(),
                now: now(),
            };
            let case = decision::capture::extract_case(&archive, &selector, &id, options)?;
            let dir = out.unwrap_or_else(|| decisions.join(&case.meta.id));
            case.save(&dir)?;
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
            let errors = case.validate(name.as_deref());
            println!("Captured {} -> {}", case.meta.id, dir.display());
            if let Some(o) = &case.meta.observed {
                println!(
                    "  observed: {} ({})",
                    o.canonical,
                    o.model.as_deref().unwrap_or("?")
                );
            }
            println!(
                "  prefix: {} messages, system={} chars, system_refs={}, options={}",
                case.context.messages.len(),
                case.context.system.chars().count(),
                case.context.system_refs.len(),
                case.options().len()
            );
            let reads = (case.context.messages.iter())
                .flat_map(|m| &m.tool_results)
                .filter(|r| r.file_ref.is_some())
                .count();
            println!("  playbook reads: {reads}");
            if errors.is_empty() {
                Ok(())
            } else {
                Err(format!(
                    "the captured case is invalid: {}",
                    errors.join("; ")
                ))
            }
        }
        DecisionCommand::List => {
            let dirs = decision::case_dirs(&decisions, &[])?;
            if dirs.is_empty() {
                println!("No decision cases in decisions/.");
            }
            for dir in dirs {
                let case = ir_load(&dir)?;
                let m = &case.meta;
                let observed = m.observed.as_ref().map_or("-", |o| o.canonical.as_str());
                let tags = if m.tags.is_empty() {
                    "-".into()
                } else {
                    m.tags.join(", ")
                };
                println!(
                    "{:<44}  observed={observed:<24}  tags=[{tags}]  {}",
                    m.id, m.title
                );
            }
            Ok(())
        }
        DecisionCommand::Show {
            case,
            mode,
            diff,
            transforms,
        } => {
            let dirs = decision::case_dirs(&decisions, &[case])?;
            let original = ir_load(&dirs[0])?;
            let t = transforms.transforms();
            let snapshot = t.snapshot()?;
            let (patched, notes) = t.apply(&original, snapshot.as_ref())?;
            println!(
                "{}",
                decision::show(&original, &patched, &notes, mode, diff, !t.strip_analyst)?
            );
            Ok(())
        }
        DecisionCommand::Check { cases } => {
            let dirs = decision::case_dirs(&decisions, &cases)?;
            let mut bad = 0;
            for dir in &dirs {
                let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
                let errors = match ir_load(dir) {
                    Ok(case) => case.validate(name.as_deref()),
                    Err(e) => vec![e],
                };
                for e in &errors {
                    eprintln!("FAIL {}: {e}", name.as_deref().unwrap_or("?"));
                }
                bad += usize::from(!errors.is_empty());
            }
            if bad > 0 {
                return Err(format!(
                    "{bad}/{} decision cases failed validation",
                    dirs.len()
                ));
            }
            println!("OK: {} decision case(s) valid.", dirs.len());
            Ok(())
        }
        DecisionCommand::Run {
            cases,
            model,
            mode,
            samples,
            concurrency,
            label,
            out,
            quiet,
            archives,
            transforms,
        } => {
            let dirs = decision::case_dirs(&decisions, &cases)?;
            if dirs.is_empty() {
                return Err("no decision cases found to run".into());
            }
            let t = transforms.transforms();
            let snapshot = t.snapshot()?;
            let mut loaded = vec![];
            let mut patches: Vec<String> = vec![];
            for dir in &dirs {
                let (case, notes) = t.apply(&ir_load(dir)?, snapshot.as_ref())?;
                for note in notes {
                    if !patches.contains(&note) {
                        patches.push(note);
                    }
                }
                loaded.push(case);
            }
            let model = model.model(Backend::DryRun, 180, config);
            let rev = transforms.playbook_rev.clone();
            let label = label.unwrap_or_else(|| {
                let mut label = format!(
                    "{}/{}-{}",
                    model.backend.name(),
                    model.model.as_deref().unwrap_or("default"),
                    mode.name()
                );
                if let Some(rev) = &rev {
                    label.push_str(&format!("@{rev}"));
                }
                label
            });
            let config_json = serde_json::json!({
                "backend": model.backend.name(), "model": model.model, "effort": model.effort,
                "mode": mode.name(), "samples": samples,
                "playbook": t.playbook.as_ref().map(|(p, _)| p.display().to_string()),
                "playbook_rev": rev, "patches": patches,
            });
            let replay = decision::Replay {
                model,
                mode,
                include_analyst: !t.strip_analyst,
                include_thinking: !t.strip_thinking,
                archives,
            };
            let graded =
                decision::run_trials(&loaded, &replay, samples.max(1), concurrency, quiet).await;
            let report = decision::grade::build_report(&label, &now(), config_json, &graded);
            println!("{}", decision::grade::report_markdown(&report));
            if let Some(out) = out {
                write_json(&out, &report)?;
                eprintln!("\nSaved report -> {}", out.display());
            }
            Ok(())
        }
        DecisionCommand::Compare { report_a, report_b } => {
            let a = decision::grade::load_report(&report_a)?;
            let b = decision::grade::load_report(&report_b)?;
            println!("{}", decision::grade::compare(&a, &b));
            Ok(())
        }
    }
}

fn ir_load(dir: &Path) -> Result<decision::ir::DecisionCase, String> {
    decision::ir::DecisionCase::load(dir)
}
