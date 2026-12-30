//! The server's agent runner. Each native harness receives game observations and
//! returns structured actions; only Dominion's bridge holds the seat credentials.

use crate::house::{CoachJob, FromRunner, Job, Offer, ToRunner};
pub use clock_guard::ClockGuardSettings;
pub use dominion_protocol::lobby::RunnerStrategy;
use dominion_protocol::lobby::{AgentSetup, InferenceSpeed};
pub(crate) mod analyst;
pub(crate) mod aside;
pub(crate) mod clock_guard;
pub(crate) mod coach;
pub(crate) mod direct;
pub(crate) mod provider;
pub(crate) mod strategy;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const RECONNECT: Duration = Duration::from_secs(5);
const GRACE: Duration = Duration::from_secs(30);
/// The longest a seat waits between attempts.
const MAX_RETRY: Duration = Duration::from_secs(60);
/// The longest an official seat waits between attempts: its clock runs meanwhile.
const OFFICIAL_MAX_RETRY: Duration = Duration::from_secs(10);
/// An attempt that played this long before failing starts the backoff again.
const SETTLED: Duration = Duration::from_secs(120);
/// How often the providers' catalogs are read again.
const REDISCOVER: Duration = Duration::from_secs(600);
/// How often external agents' `metadata_file`s are checked for live updates.
const METADATA_POLL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Program {
    Claude,
    Codex,
    #[serde(alias = "gemini")]
    Antigravity,
    /// T3 Code's MCP server, with one persistent conversation per seat.
    T3Code,
    /// OpenAI's Responses API called directly (`crate::openai`), with no CLI.
    OpenAi,
    /// Anthropic's Messages API called directly (`crate::anthropic`), with no CLI.
    Anthropic,
    /// A program of its own (`crate::external`): `command` with `args`, started for each
    /// seat with the seat's token, playing over the HTTP API until the game is over.
    External,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpeningAnalyst {
    pub model: String,
    pub effort: String,
    /// Target from the first playable opening observation to requesting the move.
    #[serde(default = "default_opening_target")]
    pub target_seconds: u32,
    /// Revisit strategy as public scores and supply piles change.
    #[serde(default)]
    pub background: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockAwareSettings {
    pub analyst: String,
    #[serde(default = "default_opening_target")]
    pub target_seconds: u32,
    #[serde(default)]
    pub background: bool,
}

impl ClockAwareSettings {
    pub(crate) fn resolve(&self, agents: &[AgentSpec]) -> Result<provider::AnalysisPlan, String> {
        let model = agents
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&self.analyst))
            .ok_or_else(|| {
                format!(
                    "clock_aware.analyst names an unknown agent profile: {}",
                    self.analyst
                )
            })?;
        if model.program == Program::T3Code {
            return Err("T3 Code does not offer isolated analysis".into());
        }
        if model.program == Program::External {
            return Err("an external program does not offer isolated analysis".into());
        }
        Ok(provider::AnalysisPlan {
            model: model.clone(),
            target_seconds: self.target_seconds,
            background: self.background,
        })
    }
}

fn default_opening_target() -> u32 {
    45
}

/// Dynamic metadata an external agent writes to its `metadata_file` (JSON) so upgrades
/// surface in the lobby, player page and game history without restarting `dominion`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMetadata {
    /// Short model / checkpoint identifier (e.g. `"tactician/all_ppo_v2/iter_0110"`).
    #[serde(default)]
    pub model: Option<String>,
    /// Display name for the model / checkpoint (e.g. `"Tactician · all_ppo_v2 iter 110"`).
    #[serde(default)]
    pub model_name: Option<String>,
    /// Optional full description overriding the profile's `about`.
    #[serde(default)]
    pub about: Option<String>,
    /// Optional model / checkpoint version recorded in each game's `AgentSetup`.
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSpec {
    pub name: String,
    pub program: Program,
    pub model: Option<String>,
    pub command: Option<String>,
    /// external: the arguments `command` is started with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// external: optional JSON file supplying live metadata (`model`, `modelName`, `about`,
    /// `version`), polled by the runner and re-read at each seat start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_file: Option<PathBuf>,
    /// Resolved display name from `metadata_file` (not read from config TOML).
    #[serde(skip)]
    pub(crate) model_name: Option<String>,
    /// Resolved version from `metadata_file` (not read from config TOML).
    #[serde(skip)]
    pub(crate) model_version: Option<String>,
    pub about: Option<String>,
    pub instructions: Option<String>,
    /// Legacy: `speed = "fast"`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast_mode: bool,
    /// The speed it plays at unless a seat asks for another (default standard); one of
    /// its model's `speeds`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<InferenceSpeed>,
    /// The speeds its model offers beyond standard. A catalog's model comes with those its
    /// provider lists, and so does a profile of it; a direct Anthropic model with those of
    /// `catalog::anthropic_speeds`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speeds: Vec<InferenceSpeed>,
    /// Optional concurrent Antigravity analysis of the public opening in clocked games.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening_analyst: Option<OpeningAnalyst>,
    /// Native reasoning effort.
    pub effort: Option<String>,
    /// Maximum model inactivity between events, excluding MCP calls (default 300 seconds).
    pub response_seconds: Option<u32>,
    /// Legacy setting, accepted for compatibility. Native sessions retain their own context.
    pub history_turns: Option<usize>,
    /// Provider's native credential/config directory (default its standard location).
    pub auth_dir: Option<PathBuf>,
    /// Optional per-agent dominion-playbook checkout, overriding the runner's `playbook_dir`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playbook_dir: Option<PathBuf>,
    /// Supplements of the playbook for this agent alone, added in order: each
    /// `supplements/<name>/` (`harness::compose`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub playbook_supplements: Vec<String>,
    /// claude, antigravity: where seats keep their conversations, a folder each, so what
    /// counts the CLI's usage from them counts the seats' (default
    /// `<auth_dir>/projects/dominion-arena` for claude,
    /// `<auth_dir>/antigravity-cli/conversations/dominion-arena` for antigravity).
    pub conversations_dir: Option<PathBuf>,
    /// T3 Code's provider instance (account), when program is t3code.
    pub provider_instance: Option<String>,
    /// Options T3 Code advertises for this model, when program is t3code.
    #[serde(default)]
    pub options: BTreeMap<String, crate::t3::OptionValue>,
    /// openai: the environment variable holding an API key; without it the agent signs in
    /// with Codex's ChatGPT login (`auth.json` in `auth_dir`, default `$CODEX_HOME`).
    /// anthropic: the one holding its API key (default `ANTHROPIC_API_KEY`).
    pub api_key_env: Option<String>,
    /// openai, anthropic: the input tokens a conversation may reach before its old game
    /// updates are left out (default: most of the model's context window, see
    /// docs/agents.md).
    pub context_tokens: Option<u64>,
    /// openai, anthropic: the game updates kept when old ones are left out (default 60).
    pub context_results: Option<usize>,
}

impl Program {
    /// Whether its CLI's own conversations are kept after a seat ends.
    pub(crate) fn keeps_conversations(self) -> bool {
        matches!(self, Self::Claude | Self::Antigravity)
    }

    /// Whether its seats are given the playbook.
    pub(crate) fn reads_playbook(self) -> bool {
        !matches!(self, Self::T3Code | Self::External)
    }

    /// Whether it can ask for a speed other than standard, for the models that have one.
    pub(crate) fn selects_speed(self) -> bool {
        matches!(
            self,
            Self::OpenAi | Self::Codex | Self::Claude | Self::Anthropic
        )
    }

    pub(crate) fn supports_clock_aware(self) -> bool {
        !matches!(self, Self::T3Code | Self::External)
    }
}

impl AgentSpec {
    pub(super) fn for_launch(
        &self,
        options: dominion_protocol::lobby::LaunchOptions,
    ) -> Result<Self, String> {
        let mut spec = self.clone();
        if let Some(speed) = options.speed {
            if !speed.offered(&spec.speeds) {
                return Err(format!(
                    "{} does not offer {} inference",
                    spec.name,
                    speed.label()
                ));
            }
            spec.speed = Some(speed);
            spec.fast_mode = false;
        }
        Ok(spec)
    }

    /// The speed it plays at.
    pub fn speed(&self) -> InferenceSpeed {
        match (self.speed, self.fast_mode) {
            (Some(speed), _) => speed,
            (None, true) => InferenceSpeed::Fast,
            (None, false) => InferenceSpeed::Standard,
        }
    }

    /// What plays it: "Claude Code, claude-opus-5-5, high effort".
    pub fn about(&self) -> String {
        self.about.clone().unwrap_or_else(|| {
            let parts = [Some(self.program.label().to_string()), self.model.clone()]
                .into_iter()
                .chain([self.effort.as_ref().map(|e| format!("{e} effort"))]);
            parts.flatten().collect::<Vec<_>>().join(", ")
        })
    }
    /// Applies live metadata from `metadata_file`, if configured and readable.
    pub(crate) fn with_external_metadata(&self) -> Self {
        let Some(path) = &self.metadata_file else {
            return self.clone();
        };
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(_) => return self.clone(),
        };
        let meta: ExternalMetadata = match serde_json::from_str(&raw) {
            Ok(meta) => meta,
            Err(e) => {
                eprintln!("dominion agents: {}: {e}", path.display());
                return self.clone();
            }
        };
        self.apply_external_metadata(meta)
    }

    fn apply_external_metadata(&self, meta: ExternalMetadata) -> Self {
        let non_empty =
            |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let model = non_empty(meta.model);
        let model_name = non_empty(meta.model_name);
        let version = non_empty(meta.version);
        let about_override = non_empty(meta.about);

        let mut out = self.clone();
        if let Some(m) = model.clone() {
            out.model = Some(m);
        }
        out.model_name = model_name.clone();
        out.model_version = version.clone();
        out.about = match about_override {
            Some(about) => Some(about),
            None => {
                let label = model_name.or(model);
                let suffix = match (label, version) {
                    (Some(l), Some(v)) => Some(format!("{l} ({v})")),
                    (Some(l), None) => Some(l),
                    (None, Some(v)) => Some(v),
                    (None, None) => None,
                };
                match (out.about, suffix) {
                    (Some(base), Some(suf)) => Some(format!("{base} · {suf}")),
                    (Some(base), None) => Some(base),
                    (None, Some(suf)) => Some(suf),
                    (None, None) => None,
                }
            }
        };
        out
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() || self.name.trim() != self.name {
            return Err("agent name must be nonempty without surrounding whitespace".into());
        }
        if !self.playbook_supplements.is_empty() && !self.program.reads_playbook() {
            return Err(format!("{}: its program is given no playbook", self.name));
        }
        for (i, name) in self.playbook_supplements.iter().enumerate() {
            if self.playbook_supplements[..i].contains(name) {
                return Err(format!("{}: playbook supplement {name:?} twice", self.name));
            }
        }
        if self.speed() != InferenceSpeed::Standard && !self.program.selects_speed() {
            return Err(format!(
                "{}: a speed requires openai, codex, claude or anthropic",
                self.name
            ));
        }
        if self.fast_mode && self.speed.is_some() {
            return Err(format!("{}: give speed or fast_mode, not both", self.name));
        }
        if let Some(analyst) = &self.opening_analyst
            && (self.program != Program::Antigravity
                || analyst.model.trim().is_empty()
                || !self.program.efforts().contains(&analyst.effort.as_str()))
        {
            return Err(format!(
                "{}: opening_analyst requires Antigravity, a model and a supported effort",
                self.name
            ));
        }
        let external = self.program == Program::External;
        if external && self.command.as_deref().is_none_or(|c| c.trim().is_empty()) {
            return Err(format!("{}: an external agent needs a command", self.name));
        }
        if !external && !self.args.is_empty() {
            return Err(format!(
                "{}: args require program = \"external\"",
                self.name
            ));
        }
        if !external && self.metadata_file.is_some() {
            return Err(format!(
                "{}: metadata_file requires program = \"external\"",
                self.name
            ));
        }
        if self.response_seconds == Some(0) {
            return Err("response_seconds must be positive".into());
        }
        if self.program != Program::T3Code
            && (!self.options.is_empty() || self.provider_instance.is_some())
        {
            return Err(format!(
                "{}: options and provider_instance require program = \"t3code\"",
                self.name
            ));
        }
        if !self.program.keeps_conversations() && self.conversations_dir.is_some() {
            return Err(format!(
                "{}: conversations_dir requires program = \"claude\" or \"antigravity\"",
                self.name
            ));
        }
        let direct = matches!(self.program, Program::OpenAi | Program::Anthropic);
        if direct && self.model.is_none() {
            return Err(format!("{}: a direct API agent needs a model", self.name));
        }
        if !direct
            && (self.api_key_env.is_some()
                || self.context_results.is_some()
                || self.context_tokens.is_some())
        {
            return Err(format!(
                "{}: api_key_env, context_results and context_tokens require program = \"openai\" or \"anthropic\"",
                self.name
            ));
        }
        if let Some(effort) = &self.effort
            && !self.program.efforts().contains(&effort.as_str())
        {
            return Err(format!("unsupported {:?} effort {effort:?}", self.program));
        }
        Ok(())
    }
}

pub fn default_agents() -> Vec<AgentSpec> {
    [
        ("Claude Opus", Program::Claude, Some("opus")),
        ("Claude Sonnet", Program::Claude, Some("sonnet")),
        ("Codex", Program::Codex, None),
    ]
    .into_iter()
    .map(|(name, program, model)| AgentSpec {
        name: name.into(),
        program,
        model: model.map(String::from),
        command: None,
        args: vec![],
        metadata_file: None,
        model_name: None,
        model_version: None,
        about: None,
        instructions: None,
        effort: None,
        fast_mode: false,
        speed: None,
        speeds: vec![],
        response_seconds: None,
        history_turns: None,
        opening_analyst: None,
        api_key_env: None,
        context_tokens: None,
        context_results: None,
        auth_dir: None,
        playbook_dir: None,
        playbook_supplements: vec![],
        conversations_dir: None,
        provider_instance: None,
        options: BTreeMap::new(),
    })
    .collect()
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub socket: PathBuf,
    pub server: String,
    pub agents: Vec<AgentSpec>,
    pub analysis: Option<provider::AnalysisPlan>,
    /// Answers for a seat about to run out of time.
    pub clock_guard: ClockGuardSettings,
    /// Providers whose models are each offered, at each effort.
    pub catalogs: Vec<crate::catalog::CatalogSpec>,
    /// Workspaces and durable archives.
    pub dir: PathBuf,
    pub t3code: Option<crate::t3::Settings>,
    /// The playbook, tools and hosts native seats run with.
    pub sandbox: crate::harness::Sandbox,
}

type Key = (String, u8);

/// A coach at work, by its job's token.
struct Coaching {
    warned: tokio::sync::watch::Sender<bool>,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

struct Playing {
    job: Job,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

/// Runs until the process is stopped, reconnecting to a server that goes away; the
/// agents playing meanwhile go on.
pub async fn run(settings: Settings) -> Result<(), String> {
    let stop = CancellationToken::new();
    let signal = stop.clone();
    let handler = tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        signal.cancel();
    });
    let result = run_until(settings, stop).await;
    handler.abort();
    result
}

pub async fn run_until(settings: Settings, stop: CancellationToken) -> Result<(), String> {
    let logs = settings.dir.join("archives");
    std::fs::create_dir_all(&logs).map_err(|e| format!("{}: {e}", logs.display()))?;
    for spec in &settings.agents {
        if spec.playbook_supplements.is_empty() {
            continue;
        }
        let dir = (spec.playbook_dir.as_ref())
            .or(settings.sandbox.playbook.as_ref())
            .ok_or_else(|| format!("{}: playbook supplements need a playbook", spec.name))?;
        for name in &spec.playbook_supplements {
            if !dir.join(crate::harness::SUPPLEMENTS).join(name).is_dir() {
                return Err(format!(
                    "{}: the playbook {} has no supplement {name:?}",
                    spec.name,
                    dir.display()
                ));
            }
        }
    }
    if settings.agents.iter().any(|a| a.program == Program::T3Code) {
        let t3 = settings
            .t3code
            .as_ref()
            .ok_or("a t3code agent needs [t3code] settings")?;
        let mut archive = crate::archive::Archive::create(&logs)?;
        let client = t3.connect().await?;
        for spec in (settings.agents.iter()).filter(|a| a.program == Program::T3Code) {
            crate::t3::validate(t3, &client, spec, &mut archive).await?;
        }
        client.close().await;
    }
    // What the seats report to the server, kept while it is away.
    let (report, mut reports) = unbounded_channel();
    let (offered, mut offers) = tokio::sync::watch::channel(vec![]);
    let discovery = tokio::spawn(discover(settings.clone(), offered, stop.clone()));
    tokio::select! {
        _ = stop.cancelled() => return Ok(()),
        _ = offers.changed() => {},
    }
    // Every agent offered since it started, by name: a game goes on with one no longer offered.
    let mut known: HashMap<String, AgentSpec> = HashMap::new();
    let mut playing: HashMap<Key, Playing> = HashMap::new();
    let mut coaching: HashMap<String, Coaching> = HashMap::new();
    let mut stopping: Vec<JoinHandle<()>> = vec![];
    let mut said_unreachable = false;
    let connected = async {
        loop {
            let stream = match UnixStream::connect(&settings.socket).await {
                Ok(stream) => stream,
                Err(e) => {
                    if !said_unreachable {
                        eprintln!(
                            "dominion agents: {}: {e}; retrying",
                            settings.socket.display()
                        );
                        said_unreachable = true;
                    }
                    tokio::time::sleep(RECONNECT).await;
                    continue;
                }
            };
            said_unreachable = false;
            eprintln!(
                "dominion agents: connected to {}",
                settings.socket.display()
            );
            let (read, mut write) = stream.into_split();
            let agents = remember(&mut known, &offers.borrow_and_update());
            let hello = FromRunner::Hello { agents };
            if send(&mut write, &hello).await.is_err() {
                tokio::time::sleep(RECONNECT).await;
                continue;
            }
            let mut lines = BufReader::new(read).lines();
            // The jobs the server told last: an agent offered later may play one it skipped.
            let mut told: Vec<Job> = vec![];
            let mut coaches: Vec<CoachJob> = vec![];
            loop {
                tokio::select! {
                    line = lines.next_line() => {
                        let Ok(Some(line)) = line else { break };
                        match serde_json::from_str::<ToRunner>(&line) {
                            Ok(ToRunner::Jobs { jobs, coaching: wanted }) => {
                                told = jobs;
                                coaches = wanted;
                                stopping.retain(|task| !task.is_finished());
                                stopping.extend(reconcile(&settings, &known, &mut playing, told.clone(), &logs, &report));
                                stopping.extend(coach::reconcile(&settings, &known, &mut coaching, &coaches, &logs));
                            }
                            Ok(ToRunner::Refused { agent, reason }) => {
                                eprintln!("dominion agents: the server refused {agent}: {reason}");
                            }
                            Err(_) => eprintln!("dominion agents: the server said {line}"),
                        }
                    }
                    changed = offers.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let agents = remember(&mut known, &offers.borrow_and_update());
                        stopping.extend(reconcile(&settings, &known, &mut playing, told.clone(), &logs, &report));
                        stopping.extend(coach::reconcile(&settings, &known, &mut coaching, &coaches, &logs));
                        if send(&mut write, &FromRunner::Offers { agents }).await.is_err() {
                            break;
                        }
                    }
                    Some(message) = reports.recv() => {
                        if send(&mut write, &message).await.is_err() {
                            break;
                        }
                    }
                }
            }
            eprintln!("dominion agents: lost the server; reconnecting");
            tokio::time::sleep(RECONNECT).await;
        }
    };
    tokio::select! {
        _ = stop.cancelled() => {},
        () = connected => {},
    }
    discovery.abort();
    for p in playing.values() {
        p.stop.cancel();
    }
    for c in coaching.values() {
        c.stop.cancel();
    }
    let coaches = coaching.into_values().map(|c| c.task);
    for task in (playing.into_values().map(|p| p.task))
        .chain(coaches)
        .chain(stopping)
    {
        let _ = task.await;
    }
    Ok(())
}

async fn send(
    write: &mut tokio::net::unix::OwnedWriteHalf,
    message: &FromRunner,
) -> std::io::Result<()> {
    let mut line = serde_json::to_string(message).expect("serializable");
    line.push('\n');
    write.write_all(line.as_bytes()).await
}

/// Keeps the agents of `offered` among those `known`; their offers.
fn remember(known: &mut HashMap<String, AgentSpec>, offered: &[(AgentSpec, Offer)]) -> Vec<Offer> {
    for (spec, _) in offered {
        known.insert(spec.name.clone(), spec.clone());
    }
    offered.iter().map(|(_, offer)| offer.clone()).collect()
}

/// Reads the providers' catalogs now and every [`REDISCOVER`], and polls any external
/// agents' `metadata_file`s every [`METADATA_POLL`], publishing what the runner offers
/// whenever it changes. A catalog that can't be read keeps what it last listed.
async fn discover(
    settings: Settings,
    offered: tokio::sync::watch::Sender<Vec<(AgentSpec, Offer)>>,
    stop: CancellationToken,
) {
    let mut listed: Vec<Option<Vec<crate::catalog::Found>>> = vec![None; settings.catalogs.len()];
    let mut dropped_warned: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();
    let mut first = true;
    let has_metadata_files = settings.agents.iter().any(|a| a.metadata_file.is_some());
    let mut next_catalog_refresh = tokio::time::Instant::now();
    loop {
        let now = tokio::time::Instant::now();
        if first || now >= next_catalog_refresh {
            let catalogs = settings.catalogs.clone();
            let read = tokio::task::spawn_blocking(move || {
                catalogs
                    .iter()
                    .map(|c| c.discover_all())
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            for ((catalog, found), last) in settings.catalogs.iter().zip(read).zip(&mut listed) {
                match found {
                    Ok(found) => *last = Some(found),
                    Err(e) => eprintln!("dominion agents: {:?} models: {e}", catalog.program),
                }
            }
            next_catalog_refresh = tokio::time::Instant::now() + REDISCOVER;
        }
        let agents: Vec<AgentSpec> = settings
            .agents
            .iter()
            .map(AgentSpec::with_external_metadata)
            .collect();
        let raw_catalogs: Vec<_> = settings
            .catalogs
            .iter()
            .cloned()
            .zip(listed.iter().map(|l| l.as_deref()))
            .collect();
        let (agents, dropped) = crate::catalog::available_profiles(agents, &raw_catalogs);
        let dropped_now: std::collections::HashSet<(String, String)> =
            dropped.into_iter().collect();
        for (name, model) in &dropped_now {
            if !dropped_warned.contains(&(name.clone(), model.clone())) {
                eprintln!(
                    "dominion agents: {name} not offered: Antigravity no longer lists {model}"
                );
            }
        }
        dropped_warned = dropped_now;
        let catalogs: Vec<_> = (settings.catalogs.iter().cloned())
            .zip(listed.iter().map(|l| l.clone().unwrap_or_default()))
            .map(|(spec, found)| {
                let filtered = spec.filter(found);
                (spec, filtered)
            })
            .collect();
        let offers = crate::catalog::offers(&agents, &catalogs);
        offered.send_if_modified(|old| {
            let same = old.len() == offers.len()
                && old
                    .iter()
                    .zip(&offers)
                    .all(|((a, x), (b, y))| a == b && x == y);
            if !same {
                *old = offers;
            }
            !same || std::mem::take(&mut first)
        });
        let wait = if has_metadata_files {
            METADATA_POLL
        } else {
            REDISCOVER
        };
        tokio::select! {
            _ = stop.cancelled() => return,
            () = tokio::time::sleep(wait) => {},
        }
    }
}

/// Starts and stops seats to match `jobs`; returns the tasks of the seats it stopped,
/// which may still be finishing.
fn reconcile(
    settings: &Settings,
    known: &HashMap<String, AgentSpec>,
    playing: &mut HashMap<Key, Playing>,
    jobs: Vec<Job>,
    logs: &Path,
    report: &UnboundedSender<FromRunner>,
) -> Vec<JoinHandle<()>> {
    let wanted: HashMap<Key, Job> = (jobs.into_iter())
        .map(|j| ((j.game_id.clone(), j.seat), j))
        .collect();
    let stopped: Vec<Key> = (playing.iter())
        .filter(|(key, p)| wanted.get(*key) != Some(&p.job) || p.stop.is_cancelled())
        .map(|(key, _)| key.clone())
        .collect();
    let stopped: Vec<JoinHandle<()>> = (stopped.iter())
        .filter_map(|key| playing.remove(key))
        .map(|p| {
            p.stop.cancel();
            p.task
        })
        .collect();
    for (key, job) in wanted {
        if playing.contains_key(&key) {
            continue;
        }
        let Some(spec) = known.get(&job.agent) else {
            eprintln!(
                "dominion agents: no agent {} here for game {}",
                job.agent, job.game_id
            );
            continue;
        };
        eprintln!(
            "dominion agents: {} plays seat {} of game {}",
            spec.name, job.seat, job.game_id
        );
        let stop = CancellationToken::new();
        let log = logs.to_path_buf();
        let task = tokio::spawn(keep_playing(
            spec.clone(),
            job.clone(),
            settings.clone(),
            log,
            stop.clone(),
            report.clone(),
        ));
        playing.insert(key, Playing { job, stop, task });
    }
    stopped
}

async fn keep_playing(
    spec: AgentSpec,
    job: Job,
    settings: Settings,
    logs: PathBuf,
    stop: CancellationToken,
    report: UnboundedSender<FromRunner>,
) {
    let whole = settings.clone();
    let Settings {
        server,
        t3code,
        analysis,
        clock_guard,
        dir,
        ..
    } = settings;
    let notices = clock_guard::Notices::default();
    let guarding = stop.child_token();
    let _guarding = guarding.clone().drop_guard();
    tokio::spawn(clock_guard::run(
        clock_guard,
        server.clone(),
        job.clone(),
        notices.clone(),
        dir.join("clock-guard.jsonl"),
        guarding,
    ));
    let max_retry = match job.official {
        true => OFFICIAL_MAX_RETRY,
        false => MAX_RETRY,
    };
    let mut retry = RECONNECT;
    while !stop.is_cancelled() {
        let mut archived = String::new();
        let started = std::time::Instant::now();
        let result = async {
            let mut archive = crate::archive::Archive::create(&logs)?;
            eprintln!(
                "dominion agents: {} in {}: archive {}",
                spec.name,
                job.game_id,
                archive.dir.display()
            );
            let (sandbox, source) = given_sandbox(&spec, &whole).await?;
            let setup = setup(&spec, &sandbox, source.as_deref(), job.options).await;
            archive.record("setup", serde_json::to_value(&setup).expect("serializable"))?;
            archived = (archive.dir.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !job.official && !job.attached {
                let _ = report.send(FromRunner::Attempt {
                    game_id: job.game_id.clone(),
                    seat: job.seat,
                    archive: archived.clone(),
                    setup: Box::new(setup),
                });
            }
            let cancelled = CancellationToken::new();
            let play = async {
                match (spec.program, &t3code) {
                    (Program::T3Code, None) => Err("a t3code agent needs [t3code] settings".into()),
                    (Program::T3Code, Some(t3)) => {
                        crate::t3::play(t3, &spec, &job, &server, &mut archive, cancelled.clone())
                            .await
                    }
                    (Program::External, _) => {
                        crate::external::play(&spec, &job, &server, &mut archive, cancelled.clone())
                            .await
                    }
                    _ => {
                        provider::play_with_plan(
                            analysis.as_ref(),
                            &spec,
                            &sandbox,
                            &job,
                            &server,
                            &mut archive,
                            cancelled.clone(),
                            notices.clone(),
                        )
                        .await
                    }
                }
            };
            tokio::pin!(play);
            tokio::select! {
                result = &mut play => result,
                _ = stop.cancelled() => match tokio::time::timeout(GRACE, &mut play).await {
                    Ok(result) => result,
                    Err(_) => { cancelled.cancel(); play.await }
                }
            }
        }
        .await;
        let Err(error) = result else { return };
        if stop.is_cancelled() {
            return;
        }
        if !job.official && !job.attached && !archived.is_empty() {
            let _ = report.send(FromRunner::Failed {
                game_id: job.game_id.clone(),
                seat: job.seat,
                archive: archived,
                error: error.clone(),
            });
        }
        // Stop retrying only on deterministic, non-recoverable failures (a sandbox rule
        // violation or a retired/unrecognized model ID). Transient failures (provider
        // outages, quota resets, a model ending its turn early) keep retrying for as long
        // as the game wants the seat.
        if permanent_harness_error(&error) {
            eprintln!(
                "dominion agents: {} in {}: {error}; stopped",
                spec.name, job.game_id
            );
            return;
        }
        eprintln!(
            "dominion agents: {} in {}: {error}; retrying in {} seconds",
            spec.name,
            job.game_id,
            retry.as_secs()
        );
        tokio::select! {
            _ = stop.cancelled() => return,
            () = tokio::time::sleep(retry) => {},
        }
        retry = match started.elapsed() > SETTLED {
            true => RECONNECT,
            false => (retry * 2).min(max_retry),
        };
    }
}

/// What `spec`'s sessions run in, with its playbook and supplements put together, and the
/// checkout the playbook is from.
async fn given_sandbox(
    spec: &AgentSpec,
    settings: &Settings,
) -> Result<(crate::harness::Sandbox, Option<PathBuf>), String> {
    let mut sandbox = settings.sandbox.clone();
    let source = (spec.playbook_dir.clone()).or_else(|| sandbox.playbook.clone());
    sandbox.playbook = source.clone();
    if let Some(source) = source.clone().filter(|_| spec.program.reads_playbook()) {
        let supplements = spec.playbook_supplements.clone();
        let cache = settings.dir.join("playbooks");
        let given = tokio::task::spawn_blocking(move || {
            crate::harness::compose(&source, &supplements, &cache)
        });
        sandbox.playbook = Some(given.await.map_err(|e| e.to_string())??);
    }
    Ok((sandbox, source))
}

/// What plays a seat: the agent's profile, this build, and the playbook it is given.
async fn setup(
    spec: &AgentSpec,
    sandbox: &crate::harness::Sandbox,
    source: Option<&Path>,
    options: dominion_protocol::lobby::LaunchOptions,
) -> AgentSetup {
    let spec = spec.with_external_metadata();
    let dir = sandbox
        .playbook
        .clone()
        .filter(|_| spec.program.reads_playbook());
    let source = source.map(Path::to_path_buf);
    let supplements = spec.playbook_supplements.clone();
    let playbook = match dir {
        None => None,
        Some(dir) => tokio::task::spawn_blocking(move || {
            let source = source.unwrap_or_else(|| dir.clone());
            crate::harness::playbook(&source, &dir, &supplements)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r)
        .inspect_err(|e| eprintln!("dominion agents: {e}"))
        .ok(),
    };
    AgentSetup {
        agent: spec.name.clone(),
        runner_strategy: options.strategy,
        speed: options
            .speed
            .or(Some(spec.speed()).filter(|s| *s != InferenceSpeed::Standard)),
        program: spec.program.label().into(),
        model: spec.model.clone(),
        model_name: spec.model_name.clone(),
        effort: spec.effort.clone(),
        version: spec.model_version.clone().or_else(crate::commit),
        playbook,
    }
}

fn permanent_harness_error(error: &str) -> bool {
    error.contains("native harness attempted a forbidden tool")
        || error.contains("native harness exposed forbidden tools")
        || error.contains("is not recognized as a known model")
}

#[cfg(test)]
mod tests {
    use super::permanent_harness_error;

    #[test]
    fn stops_retrying_on_unrecognized_model_and_sandbox_violations() {
        assert!(permanent_harness_error(
            "Antigravity: Antigravity failed: {\"event\":\"result\",\"result\":{\"error\":\"invalid model selection (--model \\\"gemini-4-argon-high\\\" --effort \\\"\\\"): model gemini-4-argon-high is not recognized as a known model or custom model in settings\"}}"
        ));
        assert!(permanent_harness_error(
            "native harness attempted a forbidden tool"
        ));
        assert!(permanent_harness_error(
            "native harness exposed forbidden tools"
        ));
        assert!(!permanent_harness_error(
            "Antigravity failed: Individual quota reached. Resets in 1h44m."
        ));
    }
}
