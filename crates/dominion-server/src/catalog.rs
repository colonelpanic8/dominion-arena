//! The models the runner's agents may play with, found in each provider's own catalog
//! (`[[catalogs]]`): every model a pattern allows, at every effort allowed, is an agent
//! of its own, named after them ("Opus 5.5 High"), and has its account made when it is
//! first seated. An `[[agents]]` profile of the same program, model and effort takes
//! its place under the profile's name.

use crate::house::{Offer, OfferedModel};
use crate::runner::{AgentSpec, Program};
use dominion_protocol::lobby::InferenceSpeed;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogSpec {
    /// `claude`, `codex`, `antigravity` or `openai`.
    pub program: Program,
    /// Model ids to offer, `*` matching anything (default: every model it lists).
    #[serde(default)]
    pub models: Vec<String>,
    /// Model ids not to offer, `*` matching anything.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Efforts to offer each model at, where it has them (default: all it has).
    pub efforts: Option<Vec<String>>,
    /// Ends its agents' names, telling them from another program's agents of the same
    /// model ("GPT-6.2-Sol High Codex").
    pub tag: Option<String>,
    pub command: Option<String>,
    pub auth_dir: Option<PathBuf>,
    pub conversations_dir: Option<PathBuf>,
    pub instructions: Option<String>,
    pub response_seconds: Option<u32>,
    pub api_key_env: Option<String>,
    pub context_tokens: Option<u64>,
    pub context_results: Option<usize>,
}

/// A model a provider lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub name: String,
    /// The efforts it may be run at.
    pub efforts: Vec<String>,
    /// The model of each effort whose id names it (Antigravity's "gemini-4-argon-high"),
    /// run with no effort of its own.
    pub ids: Vec<(String, String)>,
    /// The speeds it may be run at beyond standard.
    pub speeds: Vec<InferenceSpeed>,
}

impl Found {
    /// The model to run at `effort`, and the effort to give it.
    fn variant(&self, effort: Option<&str>) -> (String, Option<String>) {
        match effort.and_then(|e| self.ids.iter().find(|(x, _)| x == e)) {
            Some((_, id)) => (id.clone(), None),
            None => (self.id.clone(), effort.map(String::from)),
        }
    }

    fn runs(&self, id: &str) -> bool {
        self.id == id || self.ids.iter().any(|(_, i)| i == id)
    }
}

impl Program {
    /// What runs it, for people.
    pub fn label(self) -> &'static str {
        match self {
            Program::Claude => "Claude Code",
            Program::Codex => "Codex",
            Program::Antigravity => "Antigravity",
            Program::T3Code => "T3 Code",
            Program::OpenAi => "OpenAI",
            Program::Anthropic => "Claude API",
            Program::External => "Program",
        }
    }

    /// The efforts its agents may be given.
    pub fn efforts(self) -> &'static [&'static str] {
        match self {
            Program::Claude => &["low", "medium", "high", "xhigh", "max"],
            Program::Codex => &["minimal", "low", "medium", "high", "xhigh", "max", "ultra"],
            Program::Antigravity => &["low", "medium", "high", "xhigh", "max"],
            Program::OpenAi => &["minimal", "low", "medium", "high", "xhigh"],
            Program::Anthropic => &["low", "medium", "high", "xhigh", "max"],
            Program::T3Code | Program::External => &[],
        }
    }

    /// Its native login and configuration directory.
    pub fn native_dir(self) -> Option<PathBuf> {
        let (var, dir) = match self {
            Program::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
            Program::Codex | Program::OpenAi => ("CODEX_HOME", ".codex"),
            Program::Antigravity => ("GEMINI_HOME", ".gemini"),
            Program::T3Code | Program::Anthropic | Program::External => return None,
        };
        std::env::var_os(var)
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(dir)))
    }
}

impl CatalogSpec {
    pub fn validate(&self) -> Result<(), String> {
        if matches!(
            self.program,
            Program::T3Code | Program::Anthropic | Program::External
        ) {
            return Err(format!(
                "{:?} models aren't listed in a catalog: offer them as [[agents]]",
                self.program
            ));
        }
        for effort in self.efforts.iter().flatten() {
            if !self.program.efforts().contains(&effort.as_str()) {
                return Err(format!("unsupported {:?} effort {effort:?}", self.program));
            }
        }
        if self.program != Program::OpenAi
            && (self.api_key_env.is_some()
                || self.context_results.is_some()
                || self.context_tokens.is_some())
        {
            return Err(
                "api_key_env, context_results and context_tokens require program = \"openai\""
                    .into(),
            );
        }
        if !self.program.keeps_conversations() && self.conversations_dir.is_some() {
            return Err(
                "conversations_dir requires program = \"claude\" or \"antigravity\"".into(),
            );
        }
        Ok(())
    }

    /// Whether the patterns allow `model`, by its id or that of one of its efforts.
    /// `model` as far as the patterns allow it: an effort whose id names it goes when that
    /// id is excluded, or isn't allowed and neither is the model's own.
    fn allowed(&self, mut model: Found) -> Option<Found> {
        let include = |id: &str| self.models.is_empty() || self.models.iter().any(|p| glob(p, id));
        let exclude = |id: &str| self.exclude.iter().any(|p| glob(p, id));
        if exclude(&model.id) {
            return None;
        }
        if model.ids.is_empty() {
            return include(&model.id).then_some(model);
        }
        let whole = include(&model.id);
        model
            .ids
            .retain(|(_, id)| (whole || include(id)) && !exclude(id));
        let ids = model.ids.clone();
        model.efforts.retain(|e| ids.iter().any(|(x, _)| x == e));
        (!model.ids.is_empty()).then_some(model)
    }

    /// Every model the provider lists now, before this catalog's `models`/`exclude`
    /// filters. Antigravity's are asked of its CLI, so this blocks.
    pub fn discover_all(&self) -> Result<Vec<Found>, String> {
        let dir = (self.auth_dir.clone())
            .or_else(|| self.program.native_dir())
            .ok_or("no provider directory: set auth_dir (or HOME)")?;
        match self.program {
            Program::Claude => claude_catalog(&dir),
            Program::Codex => codex_catalog(&read(&dir.join("models_cache.json"))?, false),
            Program::OpenAi => codex_catalog(
                &read(&dir.join("models_cache.json"))?,
                self.api_key_env.is_some(),
            ),
            Program::Antigravity => {
                let mut cmd = std::process::Command::new(self.command.as_deref().unwrap_or("agy"));
                cmd.arg("models");
                if self.auth_dir.is_some() {
                    cmd.env("GEMINI_HOME", &dir);
                }
                Ok(antigravity_models(
                    &run(cmd, LIST_TIMEOUT).map_err(|e| format!("agy models: {e}"))?,
                ))
            }
            Program::T3Code | Program::Anthropic | Program::External => Ok(vec![]),
        }
    }

    /// The models the provider lists now that this catalog's patterns allow. Antigravity's
    /// are asked of its CLI, so this blocks.
    pub fn discover(&self) -> Result<Vec<Found>, String> {
        let found = self.discover_all()?;
        Ok(self.filter(found))
    }

    /// Filters a raw discovery list through this catalog's `models` and `exclude` globs.
    pub fn filter(&self, found: Vec<Found>) -> Vec<Found> {
        found.into_iter().filter_map(|m| self.allowed(m)).collect()
    }

    /// The agent playing `model` at `effort`.
    fn agent(&self, model: &Found, effort: Option<&str>) -> AgentSpec {
        let (id, own_effort) = model.variant(effort);
        AgentSpec {
            name: agent_name(&model.name, effort, self.tag.as_deref()),
            program: self.program,
            model: Some(id),
            command: self.command.clone(),
            args: vec![],
            metadata_file: None,
            model_name: None,
            model_version: None,
            about: None,
            instructions: self.instructions.clone(),
            effort: own_effort,
            opening_analyst: None,
            fast_mode: false,
            speed: None,
            speeds: model.speeds.clone(),
            response_seconds: self.response_seconds,
            history_turns: None,
            auth_dir: self.auth_dir.clone(),
            playbook_dir: None,
            playbook_supplements: vec![],
            conversations_dir: self.conversations_dir.clone(),
            provider_instance: None,
            options: BTreeMap::new(),
            api_key_env: self.api_key_env.clone(),
            context_tokens: self.context_tokens,
            context_results: self.context_results,
        }
    }
}

/// How long a CLI may take to list its models.
const LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// `cmd`'s output, if it succeeds within `timeout`; it is killed after.
fn run(mut cmd: std::process::Command, timeout: std::time::Duration) -> Result<String, String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = (cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped()))
    .spawn()
    .map_err(|e| e.to_string())?;
    // Read as it goes, so a full pipe can't hold it up.
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let err = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer in {} seconds", timeout.as_secs()));
            }
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    match status.success() {
        true => Ok(out),
        false => Err(err.trim().to_string()),
    }
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| {
        format!(
            "{}: {e}; start the provider's CLI once to fill its model catalog",
            path.display()
        )
    })
}

/// `pattern` with `*` matching any run of characters.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// Claude Code's catalog (`cache/model-catalog/*-cc.json`), the most recently fetched.
fn claude_catalog(dir: &Path) -> Result<Vec<Found>, String> {
    let folder = dir.join("cache/model-catalog");
    let entries = std::fs::read_dir(&folder).map_err(|e| {
        format!(
            "{}: {e}; start Claude Code once to fill its model catalog",
            folder.display()
        )
    })?;
    let newest = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with("-cc.json"))
        .filter_map(|e| serde_json::from_str::<Value>(&read(&e.path()).ok()?).ok())
        .max_by_key(|c| c["fetchedAt"].as_u64().unwrap_or(0))
        .ok_or_else(|| format!("{}: no Claude Code catalog", folder.display()))?;
    claude_models(&newest)
}

fn claude_models(catalog: &Value) -> Result<Vec<Found>, String> {
    let models = catalog["catalog"]["config"]["models"]
        .as_array()
        .ok_or("Claude Code's catalog has no models")?;
    Ok(models
        .iter()
        .filter_map(|m| {
            let levels = match m["runtime"]["effort_levels"].as_array() {
                Some(levels) => levels.iter().filter_map(|l| l.as_str()).collect(),
                None => (m["thinking"]["effort_options"].as_array().into_iter())
                    .flatten()
                    .filter_map(|o| o["id"].as_str())
                    .collect::<Vec<_>>(),
            };
            let fast = (m["fast_mode"]["options"].as_array().into_iter())
                .flatten()
                .any(|o| o["id"] == "fast");
            Some(Found {
                id: m["id"].as_str()?.into(),
                name: m["name"].as_str().or(m["id"].as_str())?.into(),
                efforts: levels.into_iter().map(String::from).collect(),
                ids: vec![],
                speeds: fast.then_some(InferenceSpeed::Fast).into_iter().collect(),
            })
        })
        .collect())
}

/// Codex's `models_cache.json`: the models it lists, those of its API with `api`.
fn codex_catalog(text: &str, api: bool) -> Result<Vec<Found>, String> {
    let catalog: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let models = catalog["models"]
        .as_array()
        .ok_or("Codex model catalog has no models")?;
    let mut listed: Vec<&Value> = (models.iter())
        .filter(|m| m["visibility"] == "list" && (!api || m["supported_in_api"] == true))
        .collect();
    listed.sort_by_key(|m| m["priority"].as_i64().unwrap_or(i64::MAX));
    Ok(listed
        .into_iter()
        .filter_map(|m| {
            Some(Found {
                id: m["slug"].as_str()?.into(),
                name: m["display_name"].as_str().or(m["slug"].as_str())?.into(),
                efforts: (m["supported_reasoning_levels"].as_array().into_iter())
                    .flatten()
                    .filter_map(|l| l["effort"].as_str().map(String::from))
                    .collect(),
                ids: vec![],
                speeds: codex_speeds(m),
            })
        })
        .collect())
}

/// The speeds a Codex catalog model lists among its `service_tiers`, which Codex and the
/// Responses API take as `service_tier`.
fn codex_speeds(model: &Value) -> Vec<InferenceSpeed> {
    let mut speeds: Vec<InferenceSpeed> = (model["service_tiers"].as_array().into_iter())
        .flatten()
        .filter_map(|t| codex_speed(t["id"].as_str()?))
        .collect();
    speeds.sort();
    speeds.dedup();
    speeds
}

fn codex_speed(tier: &str) -> Option<InferenceSpeed> {
    match tier {
        "priority" => Some(InferenceSpeed::Fast),
        "ultrafast" => Some(InferenceSpeed::Ultrafast),
        _ => None,
    }
}

/// The `service_tier` Codex and the Responses API are asked for at `speed`.
pub fn openai_service_tier(speed: InferenceSpeed) -> Option<&'static str> {
    match speed {
        InferenceSpeed::Standard => None,
        InferenceSpeed::Fast => Some("priority"),
        InferenceSpeed::Ultrafast => Some("ultrafast"),
    }
}

/// The speeds the Messages API serves `model` at: fast mode (`speed: "fast"`) on these
/// models without a beta or a waitlist.
pub fn anthropic_speeds(model: &str) -> Vec<InferenceSpeed> {
    match model {
        "claude-opus-5-5" | "claude-fable-5-2" | "claude-mythos-5-2" => {
            vec![InferenceSpeed::Fast]
        }
        _ => vec![],
    }
}

/// `agy models`: an id and a name a line, the effort in both.
/// Models whose id and name end in an effort ("gemini-4-argon-high", "Gemini 4 Argon
/// (High)") are one model at each of them.
fn antigravity_models(out: &str) -> Vec<Found> {
    let order = Program::Antigravity.efforts();
    let mut models: Vec<Found> = vec![];
    for line in out.lines() {
        let Some((id, name)) = line.split_once('\t') else {
            continue;
        };
        let (id, name) = (id.trim(), name.trim());
        if id.is_empty() {
            continue;
        }
        let name = if name.is_empty() { id } else { name };
        let split = order.iter().find_map(|e| {
            let base_id = id.strip_suffix(&format!("-{e}"))?;
            let label = format!("({})", effort_label(e));
            let base_name = name.strip_suffix(&label)?.trim_end();
            Some((*e, base_id, base_name))
        });
        let Some((effort, base_id, base_name)) = split else {
            models.push(Found {
                id: id.into(),
                name: name.into(),
                efforts: vec![],
                ids: vec![],
                speeds: vec![],
            });
            continue;
        };
        let at = match models
            .iter()
            .position(|m| m.id == base_id && !m.ids.is_empty())
        {
            Some(at) => at,
            None => {
                models.push(Found {
                    id: base_id.into(),
                    name: base_name.into(),
                    efforts: vec![],
                    ids: vec![],
                    speeds: vec![],
                });
                models.len() - 1
            }
        };
        let model = &mut models[at];
        model.ids.push((effort.into(), id.into()));
        model.efforts.push(effort.into());
        model
            .efforts
            .sort_by_key(|e| order.iter().position(|o| o == e));
    }
    models
}

/// An agent's name from its model's: "Opus 5.5 High", within the longest seat name.
pub fn agent_name(model: &str, effort: Option<&str>, tag: Option<&str>) -> String {
    let clean = |s: &str| {
        let s: String = (s.chars())
            .map(|c| match c {
                c if c.is_ascii_alphanumeric() || "_-.()".contains(c) => c,
                _ => ' ',
            })
            .collect();
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let suffix: Vec<String> = [effort.map(effort_label), tag.map(clean)]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
    let suffix = suffix.join(" ");
    let room = crate::hub::MAX_NAME_CHARS - suffix.len().min(crate::hub::MAX_NAME_CHARS - 2) - 1;
    let model: String = clean(model)
        .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
        .chars()
        .take(room)
        .collect();
    let model = model.trim_end();
    match suffix.is_empty() {
        true => model.to_string(),
        false => format!("{model} {suffix}"),
    }
}

fn effort_label(effort: &str) -> String {
    match effort {
        "xhigh" => "XHigh".into(),
        e => {
            let mut chars = e.chars();
            (chars.next().into_iter())
                .flat_map(char::to_uppercase)
                .chain(chars)
                .collect()
        }
    }
}

/// Drops static Antigravity profiles whose model is absent from a live, non-empty
/// `agy models` listing for the same `auth_dir`, returning `(kept, dropped)` where each
/// dropped entry is `(agent_name, model_id)`. When no Antigravity catalog succeeded yet
/// (or it returned nothing), every profile is kept so transient discovery failures don't
/// withdraw working agents.
pub fn available_profiles(
    profiles: Vec<AgentSpec>,
    raw_catalogs: &[(CatalogSpec, Option<&[Found]>)],
) -> (Vec<AgentSpec>, Vec<(String, String)>) {
    let mut kept = Vec::with_capacity(profiles.len());
    let mut dropped = vec![];
    for profile in profiles {
        if profile.program == Program::Antigravity
            && let Some(model) = profile.model.as_deref()
        {
            let matching: Vec<&[Found]> = raw_catalogs
                .iter()
                .filter(|(c, _)| {
                    c.program == Program::Antigravity && c.auth_dir == profile.auth_dir
                })
                .filter_map(|(_, found)| found.filter(|f| !f.is_empty()))
                .collect();
            if !matching.is_empty() && !matching.iter().any(|f| f.iter().any(|m| m.runs(model))) {
                dropped.push((profile.name.clone(), model.to_string()));
                continue;
            }
        }
        kept.push(profile);
    }
    (kept, dropped)
}

/// What the runner offers: every catalog's models at each effort they and it allow,
/// a profile in place of the one of the same program, model and effort, then the other
/// profiles. Names repeated (ignoring case) are offered once, first come.
pub fn offers(
    profiles: &[AgentSpec],
    catalogs: &[(CatalogSpec, Vec<Found>)],
) -> Vec<(AgentSpec, Offer)> {
    let same = |p: &AgentSpec, s: &AgentSpec| {
        (p.program, &p.model, &p.effort, p.speed()) == (s.program, &s.model, &s.effort, s.speed())
    };
    let mut used = vec![false; profiles.len()];
    let mut out: Vec<(AgentSpec, Offer)> = vec![];
    let mut push = |mut spec: AgentSpec, mut model: OfferedModel, on_demand: bool| {
        spec.speeds = model.speeds.clone();
        if !spec.speed().offered(&spec.speeds) {
            eprintln!(
                "dominion agents: {} plays at standard speed: its model offers no {} inference",
                spec.name,
                spec.speed().label()
            );
            spec.speed = None;
            spec.fast_mode = false;
        }
        model.fast_mode = spec.speed() != InferenceSpeed::Standard;
        model.supplements = spec.playbook_supplements.clone();
        let canonical = dominion_protocol::lobby::SeatAgent {
            agent: spec.name.clone(),
            program: Some(model.program.clone()),
            model: Some(model.id.clone()),
            name: Some(model.name.clone()),
            effort: model.effort.clone(),
            ..Default::default()
        }
        .model_title();
        if !canonical.is_empty() {
            model.name = canonical;
        }
        if spec.model_name.is_none() && !model.name.is_empty() {
            spec.model_name = Some(model.name.clone());
        }
        let offer = Offer {
            name: spec.name.clone(),
            about: spec.about(),
            model: Some(model),
            on_demand,
        };
        out.push((spec, offer));
    };
    let offered = |program: Program, model: &Found, effort: Option<&str>| OfferedModel {
        program: program.label().into(),
        id: model.id.clone(),
        name: model.name.clone(),
        effort: effort.map(String::from),
        fast_mode: false,
        supplements: vec![],
        supports_clock_aware: program.supports_clock_aware(),
        speeds: model.speeds.clone(),
    };
    for (catalog, found) in catalogs {
        for model in found {
            let efforts: Vec<Option<&str>> = match model.efforts.is_empty() {
                true => vec![None],
                false => (model.efforts.iter())
                    .map(String::as_str)
                    .filter(|e| catalog.program.efforts().contains(e))
                    .filter(|e| {
                        catalog
                            .efforts
                            .as_ref()
                            .is_none_or(|a| a.iter().any(|a| a == e))
                    })
                    .map(Some)
                    .collect(),
            };
            for effort in efforts {
                let spec = catalog.agent(model, effort);
                let group = offered(catalog.program, model, effort);
                match (profiles.iter().enumerate()).find(|(_, p)| same(p, &spec)) {
                    Some((i, profile)) => {
                        used[i] = true;
                        push(profile.clone(), group, false);
                    }
                    None => push(spec, group, true),
                }
            }
        }
    }
    for (profile, _) in profiles.iter().zip(&used).filter(|(_, used)| !**used) {
        let id = profile.model.as_deref();
        let found = (catalogs.iter())
            .filter(|(c, _)| c.program == profile.program)
            .flat_map(|(_, found)| found)
            .find(|m| id.is_some_and(|id| m.runs(id)));
        let group = match found {
            Some(m) => {
                let effort = (m.ids.iter())
                    .find(|(_, i)| Some(i.as_str()) == id)
                    .map(|(e, _)| e.as_str())
                    .or(profile.effort.as_deref());
                offered(profile.program, m, effort)
            }
            None => OfferedModel {
                program: profile.program.label().into(),
                id: id.unwrap_or(&profile.name).into(),
                name: profile
                    .model_name
                    .as_deref()
                    .or(id)
                    .unwrap_or(&profile.name)
                    .into(),
                effort: profile.effort.clone(),
                fast_mode: false,
                supplements: vec![],
                supports_clock_aware: profile.program.supports_clock_aware(),
                speeds: match (profile.program, id) {
                    (Program::Anthropic, Some(id)) if profile.speeds.is_empty() => {
                        anthropic_speeds(id)
                    }
                    _ => profile.speeds.clone(),
                },
            },
        };
        push(profile.clone(), group, false);
    }
    // A name plays one agent wherever it is offered: a profile's is its own, and a name
    // two models come to is neither's.
    let key = |s: &AgentSpec| s.name.to_lowercase();
    let profiles: Vec<String> = out
        .iter()
        .filter(|(_, o)| !o.on_demand)
        .map(|(s, _)| key(s))
        .collect();
    let derived = |name: &String| {
        out.iter()
            .filter(|(s, o)| o.on_demand && key(s) == *name)
            .count()
    };
    let dropped: Vec<String> = (out.iter())
        .filter(|(s, o)| o.on_demand && (profiles.contains(&key(s)) || derived(&key(s)) > 1))
        .map(|(s, _)| key(s))
        .collect();
    let mut dropped = dropped;
    dropped.sort();
    dropped.dedup();
    for name in &dropped {
        eprintln!("dominion agents: {name:?} names more than one agent; not offered for a model");
    }
    out.retain(|(s, o)| !o.on_demand || !dropped.contains(&key(s)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalog(program: Program) -> CatalogSpec {
        CatalogSpec {
            program,
            models: vec![],
            exclude: vec![],
            efforts: None,
            tag: None,
            command: None,
            auth_dir: None,
            conversations_dir: None,
            instructions: None,
            response_seconds: None,
            api_key_env: None,
            context_tokens: None,
            context_results: None,
        }
    }

    fn found(id: &str, name: &str, efforts: &[&str]) -> Found {
        Found {
            id: id.into(),
            name: name.into(),
            efforts: efforts.iter().map(|e| e.to_string()).collect(),
            ids: vec![],
            speeds: vec![],
        }
    }

    #[test]
    fn globs() {
        assert!(glob("claude-*", "claude-opus-5-5"));
        assert!(glob("*-sol", "gpt-6.2-sol"));
        assert!(glob("gpt-*-sol*", "gpt-6.2-sol"));
        assert!(glob("gpt-6", "gpt-6"));
        assert!(!glob("gpt-6", "gpt-6.1"));
        assert!(!glob("claude-*", "gpt-6"));
        assert!(!glob("a*b*c", "acb"));
    }

    #[test]
    fn names_fit_a_seat() {
        assert_eq!(agent_name("Opus 5.5", Some("high"), None), "Opus 5.5 High");
        assert_eq!(
            agent_name("GPT-6.2-Sol", Some("xhigh"), Some("Codex")),
            "GPT-6.2-Sol XHigh Codex"
        );
        assert_eq!(
            agent_name("Gemini 4 Argon (High)", None, None),
            "Gemini 4 Argon (High)"
        );
        assert_eq!(
            agent_name("GPT-6.1 Terra/β", Some("low"), None),
            "GPT-6.1 Terra Low"
        );
        let long = agent_name(
            "An Extraordinarily Long Model Name Indeed",
            Some("medium"),
            None,
        );
        assert_eq!(long, "An Extraordinarily Long M Medium");
        assert_eq!(long.len(), crate::hub::MAX_NAME_CHARS);
    }

    #[test]
    fn reads_claude_codes_catalog() {
        let cache = json!({"fetchedAt": 1, "catalog": {"config": {"models": [
            {"id": "claude-opus-5-5", "name": "Opus 5.5",
             "runtime": {"effort_levels": ["low", "high", "max"]},
             "fast_mode": {"type": "toggle", "options": [{"id": "fast"}, {"id": "off"}]}},
            {"id": "claude-haiku-5-5", "name": "Haiku 5.5",
             "thinking": {"effort_options": [{"id": "low"}, {"id": "medium"}]}},
        ]}}});
        assert_eq!(
            claude_models(&cache).unwrap(),
            [
                Found {
                    speeds: vec![InferenceSpeed::Fast],
                    ..found("claude-opus-5-5", "Opus 5.5", &["low", "high", "max"])
                },
                found("claude-haiku-5-5", "Haiku 5.5", &["low", "medium"]),
            ]
        );
    }

    #[test]
    fn reads_codexs_catalog() {
        let cache = json!({"models": [
            {"slug": "gpt-b", "display_name": "B", "visibility": "list", "priority": 2,
             "supported_in_api": false,
             "supported_reasoning_levels": [{"effort": "high"}]},
            {"slug": "gpt-hidden", "visibility": "hide", "priority": 0},
            {"slug": "gpt-a", "display_name": "A", "visibility": "list", "priority": 1,
             "supported_in_api": true,
             "supported_reasoning_levels": [{"effort": "low"}, {"effort": "ultra"}],
             "service_tiers": [{"id": "ultrafast"}, {"id": "priority"}, {"id": "flex"}]},
        ]})
        .to_string();
        let ids = |api| -> Vec<String> {
            (codex_catalog(&cache, api).unwrap().into_iter())
                .map(|m| m.id)
                .collect()
        };
        assert_eq!(ids(false), ["gpt-a", "gpt-b"]);
        assert_eq!(ids(true), ["gpt-a"]);
        let speeds: Vec<Vec<InferenceSpeed>> = (codex_catalog(&cache, false).unwrap())
            .into_iter()
            .map(|m| m.speeds)
            .collect();
        use InferenceSpeed::{Fast, Ultrafast};
        assert_eq!(speeds, [vec![Fast, Ultrafast], vec![]]);
    }

    #[test]
    fn reads_agy_models_with_their_efforts() {
        let out = "Fetching available models...\n\
            gemini-4-argon-high\tGemini 4 Argon (High)\n\
            gemini-pro-orchestrator\tOrchestrator (Argon)\n\
            gemini-4-argon-low\tGemini 4 Argon (Low)\n";
        let argon = Found {
            ids: vec![
                ("high".into(), "gemini-4-argon-high".into()),
                ("low".into(), "gemini-4-argon-low".into()),
            ],
            ..found("gemini-4-argon", "Gemini 4 Argon", &["low", "high"])
        };
        let models = antigravity_models(out);
        assert_eq!(
            models,
            [
                argon.clone(),
                found("gemini-pro-orchestrator", "Orchestrator (Argon)", &[]),
            ]
        );

        // A profile of one of its models takes that effort's place.
        let profile = AgentSpec {
            name: "Argon High".into(),
            model: Some("gemini-4-argon-high".into()),
            ..catalog(Program::Antigravity).agent(&argon, None)
        };
        let offered = offers(&[profile], &[(catalog(Program::Antigravity), models)]);
        let names: Vec<(&str, Option<&str>, Option<&str>)> = (offered.iter())
            .map(|(s, o)| {
                let m = o.model.as_ref().unwrap();
                (s.name.as_str(), s.model.as_deref(), m.effort.as_deref())
            })
            .collect();
        assert_eq!(
            names,
            [
                (
                    "Gemini 4 Argon Low",
                    Some("gemini-4-argon-low"),
                    Some("low")
                ),
                ("Argon High", Some("gemini-4-argon-high"), Some("high")),
                (
                    "Orchestrator (Argon)",
                    Some("gemini-pro-orchestrator"),
                    None
                ),
            ]
        );
        assert!(offered.iter().all(|(s, _)| s.effort.is_none()));
        assert_eq!(offered[1].1.model.as_ref().unwrap().id, "gemini-4-argon");
    }

    #[test]
    fn offers_each_allowed_effort_with_profiles_in_place() {
        let mut claude = catalog(Program::Claude);
        claude.efforts = Some(vec!["high".into(), "max".into()]);
        let mut gpt = catalog(Program::OpenAi);
        gpt.models = vec!["gpt-6*".into()];
        let profile = AgentSpec {
            effort: Some("high".into()),
            ..catalog(Program::Claude).agent(&found("claude-opus-5-5", "", &[]), None)
        };
        let profile = AgentSpec {
            name: "Opus High".into(),
            ..profile
        };
        let codex_profile = AgentSpec {
            name: "Codex".into(),
            program: Program::Codex,
            model: None,
            ..profile.clone()
        };
        let catalogs = [
            (
                claude.clone(),
                vec![found(
                    "claude-opus-5-5",
                    "Opus 5.5",
                    &["low", "high", "max"],
                )],
            ),
            // OpenAI's API takes no max effort.
            (
                gpt.clone(),
                vec![found("gpt-6-sol", "GPT-6-Sol", &["high", "max"])],
            ),
        ];
        let offered = offers(&[codex_profile, profile], &catalogs);
        let names: Vec<(&str, bool, Option<&str>)> = (offered.iter())
            .map(|(s, o)| (s.name.as_str(), o.on_demand, s.effort.as_deref()))
            .collect();
        assert_eq!(
            names,
            [
                ("Opus High", false, Some("high")),
                ("Opus 5.5 Max", true, Some("max")),
                ("GPT-6-Sol High", true, Some("high")),
                ("Codex", false, Some("high")),
            ]
        );
        let opus = offered[0].1.model.clone().unwrap();
        assert_eq!(
            (opus.program.as_str(), opus.name.as_str()),
            ("Claude Code", "Opus 5.5")
        );
        assert_eq!(offered[1].0.model.as_deref(), Some("claude-opus-5-5"));
    }

    #[test]
    fn a_seat_plays_at_the_speeds_its_model_offers() {
        use dominion_protocol::lobby::{AgentSelection, InferenceSpeed::*, LaunchOptions};
        let provider = catalog(Program::OpenAi);
        let astra = Found {
            speeds: vec![Fast],
            ..found("gpt-6.2-astra", "Astra", &["high"])
        };
        let terra = found("gpt-6.1-terra", "Terra", &["high"]);
        let legacy = AgentSpec {
            name: "Astra High Fast".into(),
            fast_mode: true,
            ..provider.agent(&astra, Some("high"))
        };
        let stale = AgentSpec {
            name: "Terra High Fast".into(),
            fast_mode: true,
            ..provider.agent(&terra, Some("high"))
        };
        let offered = offers(&[legacy, stale], &[(provider, vec![astra, terra])]);
        let choices: Vec<_> = (offered.iter())
            .map(|(spec, offer)| {
                let m = offer.model.as_ref().unwrap();
                (
                    spec.name.as_str(),
                    spec.speed(),
                    m.fast_mode,
                    m.speeds.clone(),
                )
            })
            .collect();
        assert_eq!(
            choices,
            [
                ("Astra High", Standard, false, vec![Fast]),
                ("Terra High", Standard, false, vec![]),
                ("Astra High Fast", Fast, true, vec![Fast]),
                // Its model offers no fast inference: it plays at standard.
                ("Terra High Fast", Standard, false, vec![]),
            ]
        );
        let launch = |i: usize, json: &str| {
            let selection: AgentSelection = serde_json::from_str(json).unwrap();
            offered[i]
                .0
                .for_launch(selection.options())
                .map(|s| s.speed())
        };
        assert_eq!(
            launch(0, r#"{"agent":"Astra High","speed":"fast"}"#),
            Ok(Fast)
        );
        assert!(launch(0, r#"{"agent":"Astra High","speed":"ultrafast"}"#).is_err());
        assert!(launch(1, r#"{"agent":"Terra High","speed":"fast"}"#).is_err());
        assert_eq!(
            launch(1, r#"{"agent":"Terra High","speed":"standard"}"#),
            Ok(Standard)
        );
        assert_eq!(
            offered[2]
                .0
                .for_launch(LaunchOptions::default())
                .map(|s| s.speed()),
            Ok(Fast)
        );
        assert_eq!(
            launch(2, r#"{"agent":"Astra High Fast","speed":"standard"}"#),
            Ok(Standard)
        );
    }

    #[test]
    fn a_direct_anthropic_profile_offers_fast_mode_where_the_api_has_it() {
        let profile = |model: &str| AgentSpec {
            name: model.into(),
            program: Program::Anthropic,
            model: Some(model.into()),
            ..catalog(Program::Claude).agent(&found(model, "", &[]), None)
        };
        let offered = offers(
            &[profile("claude-opus-5-5"), profile("claude-sonnet-5-5")],
            &[],
        );
        let speeds: Vec<_> = (offered.iter())
            .map(|(s, o)| (s.speeds.clone(), o.model.as_ref().unwrap().speeds.clone()))
            .collect();
        assert_eq!(
            speeds,
            [
                (vec![InferenceSpeed::Fast], vec![InferenceSpeed::Fast]),
                (vec![], vec![])
            ]
        );
    }

    #[test]
    fn a_name_two_agents_come_to_never_moves_an_account() {
        let claude = catalog(Program::Claude);
        let profile = AgentSpec {
            name: "Atlas High".into(),
            effort: Some("high".into()),
            ..claude.agent(&found("claude-a", "", &[]), None)
        };
        let models = vec![
            found("claude-b", "Atlas", &["high", "low"]),
            found("claude-c", "Atlas", &["low"]),
            found("claude-d", "Other", &["low"]),
        ];
        let offered = offers(&[profile], &[(claude, models)]);
        let names: Vec<(&str, Option<&str>)> = (offered.iter())
            .map(|(s, _)| (s.name.as_str(), s.model.as_deref()))
            .collect();
        assert_eq!(
            names,
            [
                ("Other Low", Some("claude-d")),
                ("Atlas High", Some("claude-a"))
            ]
        );
    }

    #[test]
    fn patterns_apply_to_each_effort_an_id_names() {
        let argon = Found {
            ids: vec![
                ("low".into(), "gemini-4-argon-low".into()),
                ("high".into(), "gemini-4-argon-high".into()),
            ],
            ..found("gemini-4-argon", "Gemini 4 Argon", &["low", "high"])
        };
        let efforts = |models: &[&str], exclude: &[&str]| {
            let spec = CatalogSpec {
                models: models.iter().map(|m| m.to_string()).collect(),
                exclude: exclude.iter().map(|m| m.to_string()).collect(),
                ..catalog(Program::Antigravity)
            };
            spec.allowed(argon.clone()).map(|m| m.efforts)
        };
        assert_eq!(
            efforts(&["gemini-4-*"], &[]),
            Some(vec!["low".into(), "high".into()])
        );
        assert_eq!(
            efforts(&[], &["gemini-4-argon-high"]),
            Some(vec!["low".into()])
        );
        assert_eq!(
            efforts(&["gemini-4-argon-high"], &[]),
            Some(vec!["high".into()])
        );
        assert_eq!(efforts(&[], &["gemini-4-argon"]), None);
        assert_eq!(efforts(&["gpt-*"], &[]), None);
    }

    #[test]
    fn a_cli_that_hangs_is_given_up_on() {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "echo listed; sleep 10"]);
        let started = std::time::Instant::now();
        assert!(run(cmd, std::time::Duration::from_millis(200)).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "echo listed"]);
        assert_eq!(run(cmd, LIST_TIMEOUT).unwrap(), "listed\n");
    }

    #[test]
    fn external_agents_keep_distinct_ids_and_read_live_metadata_file() {
        let dir =
            std::env::temp_dir().join(format!("dominion-arena-ext-meta-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let meta_path = dir.join("model.json");
        std::fs::write(
            &meta_path,
            r#"{"model":"tactician/all_ppo_v2/iter_0110","modelName":"Tactician · all_ppo_v2 iter 110","version":"0eaecdd1"}"#,
        )
        .unwrap();

        let base = AgentSpec {
            program: Program::External,
            model: None,
            command: Some("/bin/true".into()),
            ..catalog(Program::External).agent(&found("", "", &[]), None)
        };
        let tgg_search = AgentSpec {
            name: "TGG Search".into(),
            about: Some("TGG with search".into()),
            ..base.clone()
        };
        let tgg_policy = AgentSpec {
            name: "TGG Policy".into(),
            about: Some("TGG alone".into()),
            ..base.clone()
        };
        let tac_search = AgentSpec {
            name: "Tactician Search".into(),
            about: Some("Tactician with MCTS".into()),
            metadata_file: Some(meta_path.clone()),
            ..base.clone()
        };
        let tac_policy = AgentSpec {
            name: "Tactician Policy".into(),
            about: Some("Tactician alone".into()),
            metadata_file: Some(meta_path.clone()),
            ..base
        };

        assert!(tac_search.validate().is_ok());

        let resolved: Vec<AgentSpec> = [tgg_search, tgg_policy, tac_search, tac_policy]
            .iter()
            .map(AgentSpec::with_external_metadata)
            .collect();
        let offered = offers(&resolved, &[]);

        // External profiles without a model keep distinct model ids instead of collapsing.
        let m0 = offered[0].1.model.as_ref().unwrap();
        let m1 = offered[1].1.model.as_ref().unwrap();
        assert_eq!(m0.id, "TGG Search");
        assert_eq!(m1.id, "TGG Policy");

        // External profiles sharing metadata_file pick up its model, display name, version,
        // and append the checkpoint label to each profile's own `about`.
        let m2 = offered[2].1.model.as_ref().unwrap();
        let m3 = offered[3].1.model.as_ref().unwrap();
        assert_eq!(m2.id, "tactician/all_ppo_v2/iter_0110");
        assert_eq!(m2.name, "Tactician · all_ppo_v2 iter 110");
        assert_eq!(m3.id, m2.id);
        assert_eq!(m3.name, m2.name);
        assert_eq!(
            offered[2].1.about,
            "Tactician with MCTS · Tactician · all_ppo_v2 iter 110 (0eaecdd1)"
        );
        assert_eq!(
            offered[3].1.about,
            "Tactician alone · Tactician · all_ppo_v2 iter 110 (0eaecdd1)"
        );
        assert_eq!(offered[2].0.model_version.as_deref(), Some("0eaecdd1"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn openai_catalog_only_requires_api_support_with_an_api_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("models_cache.json"),
            json!({"models": [
                {"slug": "gpt-7-preview", "display_name": "GPT-7-Preview", "visibility": "list",
                 "priority": 1, "supported_in_api": false,
                 "supported_reasoning_levels": [{"effort": "high"}]},
                {"slug": "gpt-6.3-astra", "display_name": "GPT-6.3-Astra", "visibility": "list",
                 "priority": 2, "supported_in_api": true,
                 "supported_reasoning_levels": [{"effort": "high"}]},
                {"slug": "gpt-5.6-luna", "display_name": "GPT-5.6-Luna", "visibility": "list",
                 "priority": 3, "supported_in_api": true,
                 "supported_reasoning_levels": [{"effort": "high"}]},
            ]})
            .to_string(),
        )
        .unwrap();

        let mut chatgpt = catalog(Program::OpenAi);
        chatgpt.auth_dir = Some(dir.path().to_path_buf());
        chatgpt.exclude = vec!["gpt-5*".into()];
        let chatgpt_ids: Vec<String> = chatgpt
            .discover()
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(chatgpt_ids, ["gpt-7-preview", "gpt-6.3-astra"]);

        let mut api = chatgpt;
        api.api_key_env = Some("OPENAI_API_KEY".into());
        let api_ids: Vec<String> = api.discover().unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(api_ids, ["gpt-6.3-astra"]);
    }

    #[test]
    fn new_model_version_gets_separate_on_demand_agents() {
        use dominion_protocol::lobby::InferenceSpeed::Fast;
        let provider = catalog(Program::OpenAi);
        let astra_63 = Found {
            speeds: vec![Fast],
            ..found(
                "gpt-6.3-astra",
                "GPT-6.3-Astra",
                &[
                    "low",
                    "medium",
                    "high",
                    "xhigh",
                    "max",
                    "ultra",
                    "persistent",
                ],
            )
        };
        let astra_62 = Found {
            speeds: vec![Fast],
            ..found("gpt-6.2-astra", "GPT-6.2-Astra", &["high"])
        };
        let pinned_62 = AgentSpec {
            name: "Astra High".into(),
            ..provider.agent(&astra_62, Some("high"))
        };
        let offered = offers(&[pinned_62], &[(provider, vec![astra_63, astra_62])]);
        let entries: Vec<_> = offered
            .iter()
            .map(|(spec, offer)| {
                (
                    spec.name.as_str(),
                    spec.model.as_deref(),
                    spec.effort.as_deref(),
                    offer.on_demand,
                    offer.model.as_ref().unwrap().speeds.clone(),
                )
            })
            .collect();
        assert_eq!(
            entries,
            [
                (
                    "GPT-6.3-Astra Low",
                    Some("gpt-6.3-astra"),
                    Some("low"),
                    true,
                    vec![Fast]
                ),
                (
                    "GPT-6.3-Astra Medium",
                    Some("gpt-6.3-astra"),
                    Some("medium"),
                    true,
                    vec![Fast]
                ),
                (
                    "GPT-6.3-Astra High",
                    Some("gpt-6.3-astra"),
                    Some("high"),
                    true,
                    vec![Fast]
                ),
                (
                    "GPT-6.3-Astra XHigh",
                    Some("gpt-6.3-astra"),
                    Some("xhigh"),
                    true,
                    vec![Fast]
                ),
                (
                    "Astra High",
                    Some("gpt-6.2-astra"),
                    Some("high"),
                    false,
                    vec![Fast]
                ),
            ]
        );
    }

    #[test]
    fn retired_antigravity_profiles_are_dropped_when_live_catalog_omits_them() {
        let mut agy = catalog(Program::Antigravity);
        agy.exclude = vec!["gemini-pro-*".into()];
        let neon = Found {
            ids: vec![("high".into(), "gemini-4-neon-high".into())],
            ..found("gemini-4-neon", "Gemini Neon", &["high"])
        };
        let orchestrator = found("gemini-pro-orchestrator", "Orchestrator (Carbon)", &[]);
        let live = vec![neon.clone(), orchestrator];

        let neon_profile = AgentSpec {
            name: "Neon High".into(),
            model: Some("gemini-4-neon-high".into()),
            ..agy.agent(&neon, None)
        };
        let retired_profile = AgentSpec {
            name: "Argon High".into(),
            model: Some("gemini-4-argon-high".into()),
            ..agy.agent(&neon, None)
        };
        let excluded_but_live = AgentSpec {
            name: "Orchestrator".into(),
            model: Some("gemini-pro-orchestrator".into()),
            ..agy.agent(&neon, None)
        };
        let claude_profile = AgentSpec {
            name: "Opus High".into(),
            program: Program::Claude,
            model: Some("claude-opus-5-5".into()),
            ..agy.agent(&neon, None)
        };

        let profiles = vec![
            neon_profile,
            retired_profile,
            excluded_but_live,
            claude_profile,
        ];

        // While discovery has not succeeded yet, profiles stay offered.
        let (kept, dropped) = available_profiles(profiles.clone(), &[(agy.clone(), None)]);
        assert_eq!(kept.len(), 4);
        assert!(dropped.is_empty());

        // Once live discovery succeeds, retired models are dropped while models present
        // in the raw listing (even if excluded by catalog globs) and other programs stay.
        let (kept, dropped) = available_profiles(profiles, &[(agy, Some(live.as_slice()))]);
        let kept_names: Vec<&str> = kept.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(kept_names, ["Neon High", "Orchestrator", "Opus High"]);
        assert_eq!(
            dropped,
            [("Argon High".into(), "gemini-4-argon-high".into())]
        );
    }
}
