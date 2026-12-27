use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use dominion_lab::{
    Lab,
    spec::{Audit, Compare, Inspect, Timeline},
};
use serde::de::DeserializeOwned;
use std::{
    env,
    io::{self, Read, Write},
    path::PathBuf,
};

mod mcp;

#[derive(Parser)]
#[command(
    version,
    about = "Run and branch local two-player Dominion policy experiments"
)]
struct Cli {
    /// Optional TOML file instead of $XDG_CONFIG_HOME/dominion-lab/config.toml.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Run storage. Defaults to $XDG_STATE_HOME/dominion-lab.
    #[arg(long, global = true)]
    state: Option<PathBuf>,
    /// Concurrent cases. The interpreter is local to each worker.
    #[arg(long, global = true)]
    jobs: Option<usize>,
    /// Finish current cases after this many seconds. MCP defaults to 20.
    #[arg(long, global = true)]
    seconds: Option<u64>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start a batch from a JSON or TOML file. Use - for JSON on stdin.
    Simulate { spec: PathBuf },
    /// Extend stopped cases with new policies in a new run. Takes a JSON/TOML spec.
    Resume { spec: PathBuf },
    /// Branch at a saved decision, optionally varying hidden cards. Takes a JSON/TOML spec.
    Fork { spec: PathBuf },
    /// Read a seat's position, decision, and recent public log.
    Inspect(Inspect),
    /// Search previously chosen moves and find the exact index to rewind.
    Timeline(Timeline),
    /// Check saved moves against a predicate and locate decisions to branch.
    Audit(Audit),
    /// Count unfinished decisions by group, with example case numbers.
    PendingDecisions { name: String },
    /// Compare siblings on matching deals or exact fork prefixes.
    Compare {
        left: String,
        right: String,
        #[arg(long)]
        role: Option<u8>,
    },
    /// Request a pause between cases.
    Pause { name: String },
    /// Recover a paused or interrupted batch from saved cases.
    Continue { name: String },
    /// List saved and in-progress runs.
    Runs,
    /// Print the immutable inputs including scripts.
    Plan { name: String },
    /// Stream every case as JSON Lines in case order.
    Export {
        name: String,
        #[arg(long)]
        events: bool,
        /// Include the whole public log in the same wording as inspect.
        #[arg(long)]
        log: bool,
        #[arg(long)]
        answers: bool,
    },
    /// Print the policy API and examples.
    PolicyHelp,
    /// Serve these tools locally over MCP stdio.
    Mcp,
}

fn read<T: DeserializeOwned>(path: PathBuf) -> Result<T> {
    if path.as_os_str() == "-" {
        let mut raw = String::new();
        io::stdin().read_to_string(&mut raw)?;
        return Ok(serde_json::from_str(&raw)?);
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("could not read {}", path.display()))?;
    if path.extension().is_some_and(|s| s == "toml") {
        Ok(toml::from_str(&text)?)
    } else {
        Ok(serde_json::from_str(&text)?)
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    state: Option<PathBuf>,
    jobs: Option<usize>,
    seconds: Option<u64>,
    mcp_seconds: Option<u64>,
}

fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|v| PathBuf::from(v).join(fallback)))
        .map(|p| p.join("dominion-lab"))
}

fn settings(given: Option<PathBuf>) -> Result<Settings> {
    let path = if let Some(p) = given {
        p
    } else if let Some(dir) = xdg("XDG_CONFIG_HOME", ".config") {
        let file = dir.join("config.toml");
        if !file.try_exists()? {
            return Ok(Settings::default());
        }
        file
    } else {
        return Ok(Settings::default());
    };
    toml::from_str(
        &std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?,
    )
    .with_context(|| format!("invalid settings in {}", path.display()))
}

fn main() -> Result<()> {
    match run() {
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
                || e.downcast_ref::<serde_json::Error>()
                    .is_some_and(|e| e.io_error_kind() == Some(io::ErrorKind::BrokenPipe)) =>
        {
            Ok(())
        }
        other => other,
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    if matches!(cli.command, Command::PolicyHelp) {
        return Ok(io::stdout().write_all(mcp::HELP.as_bytes())?);
    }
    let config = settings(cli.config)?;
    let root = cli
        .state
        .or(config.state)
        .or_else(|| xdg("XDG_STATE_HOME", ".local/state"))
        .context("set HOME or pass --state")?;
    let cap = cli.seconds.or(if matches!(cli.command, Command::Mcp) {
        Some(config.mcp_seconds.unwrap_or(20))
    } else {
        config.seconds
    });
    let lab = Lab::new(root, cli.jobs.or(config.jobs).unwrap_or(4), cap)?;
    let value = match cli.command {
        Command::Simulate { spec } => lab.simulate(read(spec)?)?,
        Command::Resume { spec } => lab.resume(read(spec)?)?,
        Command::Fork { spec } => lab.fork(read(spec)?)?,
        Command::Inspect(s) => lab.inspect(s)?,
        Command::Timeline(s) => lab.timeline(s)?,
        Command::Audit(s) => lab.audit(s)?,
        Command::PendingDecisions { name } => lab.pending(&name)?,
        Command::Compare { left, right, role } => lab.compare(Compare { left, right, role })?,
        Command::Pause { name } => lab.pause(&name)?,
        Command::Continue { name } => lab.continue_run(&name)?,
        Command::Runs => lab.list()?,
        Command::Plan { name } => lab.plan(&name)?,
        Command::Export {
            name,
            events,
            answers,
            log,
        } => {
            let mut out = io::BufWriter::new(io::stdout().lock());
            lab.export(&name, events, answers, log, &mut out)?;
            return Ok(out.flush()?);
        }
        Command::Mcp => return mcp::run(lab),
        Command::PolicyHelp => unreachable!(),
    };
    writeln!(io::stdout().lock(), "{}", serde_json::to_string(&value)?)?;
    Ok(())
}
