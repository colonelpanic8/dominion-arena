//! Decision-point counterfactual replays: a decision taken out of a game's archive,
//! replayed (as it was, or with another playbook, without the agent's thinking, ...) and
//! the model's answers graded against the case's rubric.

pub mod capture;
pub mod grade;
pub mod ir;
pub mod transform;

#[cfg(test)]
mod tests;

use super::backend::{self, Ask, Backend, Model};
use super::playbook::Snapshot;
use capture::{STEP_TOOL_NAME, step_schema};
use futures_util::StreamExt;
use grade::Trial;
use ir::DecisionCase;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Mode {
    /// The exact prefix the agent saw.
    Exact,
    /// A history-free prompt from the game state.
    Clean,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Clean => "clean",
        }
    }
}

/// The cases a selector names (an id under `decisions/`, or a case's directory), or all.
pub fn case_dirs(decisions: &Path, selectors: &[String]) -> Result<Vec<PathBuf>, String> {
    let is_case = |p: &Path| p.join("case.json").exists();
    if selectors.is_empty() {
        let Ok(entries) = std::fs::read_dir(decisions) else {
            return Ok(vec![]);
        };
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir() && is_case(p))
            .collect();
        dirs.sort();
        return Ok(dirs);
    }
    selectors
        .iter()
        .map(|sel| {
            let path = PathBuf::from(sel);
            if path.is_dir() && is_case(&path) {
                Ok(path)
            } else if is_case(&decisions.join(sel)) {
                Ok(decisions.join(sel))
            } else {
                Err(format!("decision case not found: {sel}"))
            }
        })
        .collect()
}

/// What changes a case before it is replayed.
#[derive(Clone, Debug, Default)]
pub struct Transforms {
    /// The playbook to patch from, and its revision (`None`: the working tree).
    pub playbook: Option<(PathBuf, Option<String>)>,
    pub strip_thinking: bool,
    pub strip_prose: bool,
    pub strip_analyst: bool,
    /// `OLD=>NEW` replacements.
    pub replace: Vec<String>,
}

impl Transforms {
    /// The playbook files to patch with, taken out once for every case.
    pub fn snapshot(&self) -> Result<Option<Snapshot>, String> {
        self.playbook
            .as_ref()
            .map(|(root, rev)| Snapshot::new(root, rev.as_deref()))
            .transpose()
    }

    pub fn apply(
        &self,
        case: &DecisionCase,
        snapshot: Option<&Snapshot>,
    ) -> Result<(DecisionCase, Vec<String>), String> {
        let mut patched = case.clone();
        let mut notes = vec![];
        if let Some(snapshot) = snapshot {
            let (next, applied) = transform::patch_playbook(&patched, snapshot)?;
            patched = next;
            notes.extend(applied);
        }
        if self.strip_thinking {
            patched = transform::strip_thinking(&patched);
            notes.push("strip_thinking".into());
        }
        if self.strip_prose {
            patched = transform::strip_prose(&patched);
            notes.push("strip_assistant_prose".into());
        }
        if self.strip_analyst {
            let (next, removed) = transform::strip_analyst_notes(&patched);
            patched = next;
            notes.push(format!("strip_analyst({removed} lines)"));
        }
        for pair in &self.replace {
            let (old, new) = pair
                .split_once("=>")
                .ok_or_else(|| format!("--replace expects 'OLD=>NEW', got {pair:?}"))?;
            let (next, count) = transform::replace_text(&patched, old, new);
            patched = next;
            notes.push(format!("replace({count}x)"));
        }
        Ok((patched, notes))
    }
}

/// How a run replays each case.
pub struct Replay {
    pub model: Model,
    pub mode: Mode,
    pub include_analyst: bool,
    pub include_thinking: bool,
    /// Where each trial's exchange is kept (`<case>-s<N>/`), else nowhere.
    pub archives: Option<PathBuf>,
}

impl Replay {
    fn prompt(&self, case: &DecisionCase) -> String {
        match self.mode {
            Mode::Clean => capture::clean_state_prompt(case, self.include_analyst),
            Mode::Exact => transform::single_shot(&transform::transcript_prompt(
                case,
                &capture::replay_instruction(case),
                self.include_thinking,
            )),
        }
    }
}

/// A model's answer before grading.
#[derive(Default)]
struct Response {
    parsed: Option<Map<String, Value>>,
    raw: String,
    thinking: Option<String>,
    usage: Value,
    error: Option<String>,
}

fn tool_call_answer(raw: &str, parsed: Option<Map<String, Value>>) -> Response {
    let error = parsed
        .is_none()
        .then(|| "no tool call or JSON object in response".to_string());
    Response {
        parsed,
        raw: raw.into(),
        error,
        ..Response::default()
    }
}

/// The tools of a direct replay: the direct agent's own (the game's and the playbook's;
/// not `resign`, which answers no decision), each other tool the prefix called as it was
/// named, and in a clean replay only `step`.
fn direct_tools(case: &DecisionCase, mode: Mode) -> Vec<Value> {
    let game: Vec<&str> = (crate::harness::GAME_TOOLS.into_iter())
        .filter(|t| *t != "resign")
        .collect();
    let mut tools: Vec<Value> = crate::runner::direct::tools(&game, true);
    if mode == Mode::Clean {
        tools.retain(|t| t["name"] == STEP_TOOL_NAME);
        return tools;
    }
    for call in case.context.messages.iter().flat_map(|m| &m.tool_calls) {
        if !tools.iter().any(|t| t["name"] == call.name.as_str()) {
            tools.push(json!({"type": "function", "name": call.name,
                "description": "A tool the agent called earlier in this game.",
                "parameters": {"type": "object"}}));
        }
    }
    tools
}

fn openai_input(case: &DecisionCase, replay: &Replay) -> Vec<Value> {
    if replay.mode == Mode::Clean {
        return vec![crate::openai::user_message(&replay.prompt(case))];
    }
    let mut items = vec![];
    let output = |r: &ir::ToolResult| json!({"type": "function_call_output", "call_id": r.call_id, "output": r.content});
    for message in &case.context.messages {
        match message.role.as_str() {
            "assistant" => {
                if !message.content.is_empty() {
                    items.push(json!({"type": "message", "role": "assistant",
                        "content": [{"type": "output_text", "text": message.content}]}));
                }
                for call in &message.tool_calls {
                    items.push(
                        json!({"type": "function_call", "call_id": call.id, "name": call.name,
                        "arguments": Value::Object(call.arguments.clone()).to_string()}),
                    );
                }
            }
            _ => {
                if message.role == "user" && !message.content.is_empty() {
                    items.push(crate::openai::user_message(&message.content));
                }
                items.extend(message.tool_results.iter().map(output));
            }
        }
    }
    items
}

fn anthropic_messages(case: &DecisionCase, replay: &Replay) -> Vec<Value> {
    if replay.mode == Mode::Clean {
        return vec![json!({"role": "user", "content": replay.prompt(case)})];
    }
    let mut messages: Vec<Value> = vec![];
    let mut push = |role: &str, blocks: Vec<Value>| {
        if blocks.is_empty() {
            return;
        }
        match messages.last_mut() {
            Some(last) if last["role"] == role => {
                let content = last["content"].as_array_mut().expect("content blocks");
                content.extend(blocks);
                // Tool results lead a user turn.
                content.sort_by_key(|b| b["type"] != "tool_result");
            }
            _ => messages.push(json!({"role": role, "content": blocks})),
        }
    };
    for message in &case.context.messages {
        let mut blocks = vec![];
        let results = message.tool_results.iter().map(|r| {
            json!({"type": "tool_result", "tool_use_id": r.call_id, "content": r.content, "is_error": !r.ok})
        });
        match message.role.as_str() {
            "assistant" => {
                if !message.content.is_empty() {
                    blocks.push(json!({"type": "text", "text": message.content}));
                }
                for call in &message.tool_calls {
                    blocks.push(json!({"type": "tool_use", "id": call.id, "name": call.name, "input": call.arguments}));
                }
                push("assistant", blocks);
            }
            _ => {
                blocks.extend(results);
                if message.role == "user" && !message.content.is_empty() {
                    blocks.push(json!({"type": "text", "text": message.content}));
                }
                push("user", blocks);
            }
        }
    }
    messages
}

async fn ask_direct(case: &DecisionCase, replay: &Replay, dir: &Path) -> Result<Response, String> {
    let model = &replay.model;
    let spec = model.spec()?;
    let mut archive = crate::archive::Archive::open(dir)?;
    let tools = direct_tools(case, replay.mode);
    match model.backend {
        Backend::Openai => {
            let mut body = json!({
                "model": spec.model, "instructions": case.context.system,
                "input": openai_input(case, replay), "tools": tools,
                "tool_choice": {"type": "function", "name": STEP_TOOL_NAME},
                "parallel_tool_calls": false,
            });
            if let Some(effort) = &spec.effort {
                body["reasoning"] = json!({"effort": effort, "summary": "detailed"});
            }
            let items = backend::within(
                model.timeout,
                crate::openai::respond(&spec, body, &mut archive),
            )
            .await?;
            let mut response = Response::default();
            let (mut thinking, mut said) = (vec![], vec![]);
            for item in &items {
                match item["type"].as_str() {
                    Some("function_call") if response.parsed.is_none() => {
                        let args = &item["arguments"];
                        let raw = args.as_str().map_or_else(|| args.to_string(), String::from);
                        response.parsed = match args {
                            Value::Object(map) => Some(map.clone()),
                            _ => backend::extract_json_object(&raw),
                        };
                        said.push(raw);
                    }
                    Some("reasoning") => thinking.extend(
                        (item["summary"].as_array().into_iter().flatten())
                            .filter_map(|s| s["text"].as_str().map(String::from)),
                    ),
                    Some("message") => said.extend(
                        (item["content"].as_array().into_iter().flatten())
                            .filter_map(|c| c["text"].as_str().map(String::from)),
                    ),
                    _ => {}
                }
            }
            drop(archive);
            let raw = said.join("\n");
            let parsed = response
                .parsed
                .take()
                .or_else(|| backend::extract_json_object(&raw));
            Ok(Response {
                thinking: Some(thinking.join("\n")).filter(|t| !t.is_empty()),
                usage: backend::transcript(dir).usage,
                ..tool_call_answer(&raw, parsed)
            })
        }
        Backend::Anthropic => {
            let mut body = json!({
                "model": spec.model, "max_tokens": 4096, "system": case.context.system,
                "messages": anthropic_messages(case, replay),
                "tools": tools.iter().map(crate::anthropic::messages_tool).collect::<Vec<_>>(),
                "tool_choice": {"type": "tool", "name": STEP_TOOL_NAME},
            });
            if let Some(effort) = &spec.effort {
                body["output_config"] = json!({"effort": effort});
            }
            let (content, usage) = backend::within(
                model.timeout,
                crate::anthropic::respond(&spec, body, &mut archive),
            )
            .await?;
            let (mut parsed, mut thinking, mut said) = (None, vec![], vec![]);
            for block in &content {
                match block["type"].as_str() {
                    Some("tool_use") if parsed.is_none() => {
                        parsed = block["input"].as_object().cloned();
                        said.push(block["input"].to_string());
                    }
                    Some("thinking") => {
                        thinking.extend(block["thinking"].as_str().map(String::from))
                    }
                    Some("text") => said.extend(block["text"].as_str().map(String::from)),
                    _ => {}
                }
            }
            let raw = said.join("\n");
            let parsed = parsed.or_else(|| backend::extract_json_object(&raw));
            Ok(Response {
                thinking: Some(thinking.join("\n")).filter(|t| !t.is_empty()),
                usage,
                ..tool_call_answer(&raw, parsed)
            })
        }
        other => Err(format!("{} is no direct agent", other.name())),
    }
}

async fn respond(case: &DecisionCase, sample: usize, replay: &Replay) -> Response {
    let model = &replay.model;
    if model.backend == Backend::DryRun {
        let prompt = replay.prompt(case);
        let (system, prompt) = (case.context.system.chars().count(), prompt.chars().count());
        let info = json!({
            "mode": replay.mode.name(), "system_chars": system, "prompt_chars": prompt,
            "approx_tokens": (system + prompt) / 4, "prefix_messages": case.context.messages.len(),
        });
        return Response {
            raw: serde_json::to_string_pretty(&info).unwrap_or_default(),
            usage: json!({"approx_input_tokens": info["approx_tokens"]}),
            error: Some("dry-run".into()),
            ..Response::default()
        };
    }
    let temp = match backend::scratch("dbench-") {
        Ok(t) => t,
        Err(e) => {
            return Response {
                error: Some(e),
                ..Response::default()
            };
        }
    };
    let dir = match &replay.archives {
        Some(root) => root.join(format!("{}-s{}", case.meta.id, sample + 1)),
        None => backend::archive_in(&temp),
    };
    let result = if model.backend.native() {
        let schema = step_schema();
        let system = transform::single_shot(&case.context.system);
        let ask = Ask {
            system: &system,
            prompt: replay.prompt(case),
            playbook: None,
            schema: Some(&schema),
        };
        backend::ask_native(model, ask, &dir).await.map(|answer| {
            let parsed = backend::extract_json_object(&answer.text);
            Response {
                error: parsed
                    .is_none()
                    .then(|| format!("no JSON decision in {} response", model.backend.name())),
                parsed,
                raw: answer.text,
                thinking: answer.thinking,
                usage: answer.usage,
            }
        })
    } else {
        ask_direct(case, replay, &dir).await
    };
    result.unwrap_or_else(|e| Response {
        error: Some(e),
        ..Response::default()
    })
}

/// One replay of `case`, graded.
pub async fn trial(case: &DecisionCase, sample: usize, replay: &Replay) -> Trial {
    let start = std::time::Instant::now();
    let response = respond(case, sample, replay).await;
    let model = &replay.model;
    let mut trial = Trial {
        case_id: case.meta.id.clone(),
        sample_index: sample,
        backend: model.backend.name().into(),
        model: model.model.clone(),
        effort: model.effort.clone(),
        mode: replay.mode.name().into(),
        canonical_action: String::new(),
        legal: false,
        tier: if response.error.as_deref() == Some("dry-run") {
            "dry-run"
        } else {
            "error"
        }
        .into(),
        score: 0.0,
        rationale: String::new(),
        parsed_arguments: None,
        duration_s: grade::round(start.elapsed().as_secs_f64(), 3),
        raw_output: response.raw,
        thinking: response.thinking,
        error: response.error,
        usage: response.usage,
    };
    let Some(parsed) = response.parsed else {
        return trial;
    };
    let (canonical, legal, problem) = capture::normalize_action(Some(&parsed), &case.meta.target);
    let (tier, score) = grade::grade_action(&canonical, legal, &case.meta.rubric);
    trial.rationale = parsed
        .get("why")
        .and_then(Value::as_str)
        .unwrap_or("")
        .into();
    trial.canonical_action = canonical;
    trial.legal = legal;
    trial.tier = tier;
    trial.score = score;
    trial.parsed_arguments = Some(parsed);
    trial.error = problem.or(trial.error);
    trial
}

/// Replays every case `samples` times, `concurrency` at once.
pub async fn run_trials(
    cases: &[DecisionCase],
    replay: &Replay,
    samples: usize,
    concurrency: usize,
    quiet: bool,
) -> Vec<(DecisionCase, Vec<Trial>)> {
    let tasks: Vec<(usize, usize)> = (0..cases.len())
        .flat_map(|c| (0..samples).map(move |s| (c, s)))
        .collect();
    let workers = concurrency.clamp(1, tasks.len().max(1));
    let mut runs = futures_util::stream::iter(tasks)
        .map(|(c, s)| async move { (c, trial(&cases[c], s, replay).await) })
        .buffer_unordered(workers);
    let mut by_case: Vec<Vec<Trial>> = vec![vec![]; cases.len()];
    while let Some((c, t)) = runs.next().await {
        if !quiet {
            let mut line = format!(
                "[{} #{}/{samples}] {} -> {} ({:.2}) [{:.1}s]",
                t.case_id,
                t.sample_index + 1,
                if t.canonical_action.is_empty() {
                    "<err>"
                } else {
                    &t.canonical_action
                },
                t.tier,
                t.score,
                t.duration_s
            );
            if !t.rationale.is_empty() {
                line.push_str(&format!(
                    " — {}",
                    t.rationale.chars().take(100).collect::<String>()
                ));
            }
            if let Some(e) = &t.error {
                line.push_str(&format!(" ERR={e}"));
            }
            eprintln!("{line}");
        }
        by_case[c].push(t);
    }
    cases
        .iter()
        .cloned()
        .zip(by_case)
        .map(|(case, mut trials)| {
            trials.sort_by_key(|t| t.sample_index);
            (case, trials)
        })
        .collect()
}

pub fn inspect_table(decisions: &[capture::DecisionSummary]) -> String {
    let mut lines = vec![
        format!(
            "{:>3}  {:>4}  {:<42}  {:<26}  Why",
            "#", "Turn", "Decision ID", "Chosen"
        ),
        "-".repeat(110),
    ];
    for d in decisions {
        let turn = d.turn.map_or("?".to_string(), |t| format!("T{t}"));
        let why = d.why.replace('\n', " ");
        let why = if why.chars().count() > 55 {
            format!("{}...", why.chars().take(52).collect::<String>())
        } else {
            why
        };
        lines.push(format!(
            "{:>3}  {turn:>4}  {:<42}  {:<26}  {why}",
            d.seq_index, d.decision_id, d.chosen
        ));
    }
    lines.join("\n")
}

/// What `show` prints of a case and its patched form.
pub fn show(
    original: &DecisionCase,
    patched: &DecisionCase,
    notes: &[String],
    mode: Mode,
    diff: bool,
    include_analyst: bool,
) -> Result<String, String> {
    let meta = &original.meta;
    let mut lines = vec![
        format!("Case:     {} ({})", meta.id, meta.domain),
        format!("Title:    {}", meta.title),
    ];
    if let Some(observed) = &meta.observed {
        let none = |v: &Option<String>| v.clone().unwrap_or_else(|| "None".into());
        lines.push(format!(
            "Observed: {} (model={}, harness={})",
            observed.canonical,
            none(&observed.model),
            none(&observed.harness)
        ));
        if !observed.rationale.is_empty() {
            lines.push(format!("Why:      {}", observed.rationale));
        }
    }
    let refs: Vec<&str> = patched
        .context
        .system_refs
        .iter()
        .map(|r| r.path.as_str())
        .collect();
    lines.push(format!(
        "Context:  system={} chars, messages={}, system_refs={refs:?}",
        patched.context.system.chars().count(),
        patched.context.messages.len()
    ));
    if !notes.is_empty() {
        lines.push(format!("Patches:  {}", notes.join(", ")));
    }
    lines.extend([String::new(), "Rubric:".into()]);
    for e in &meta.rubric.entries {
        let note = if e.note.is_empty() {
            String::new()
        } else {
            format!(" — {}", e.note)
        };
        lines.push(format!(
            "  [{:<10} {:.2}] {}{note}",
            e.tier,
            e.score,
            e.patterns.join(", ")
        ));
    }
    lines.extend([String::new(), "Legal options:".into()]);
    for option in original.options() {
        lines.push(format!(
            "  {:>2}: {}",
            option["index"].to_string(),
            ir::option_label(option)
        ));
    }
    if diff {
        let text = transform::system_diff(original, patched)?;
        lines.extend([String::new(), "System diff:".into()]);
        lines.push(if text.is_empty() {
            "(no system changes)".into()
        } else {
            text
        });
    }
    if mode == Mode::Clean {
        lines.extend([
            String::new(),
            "Clean-state prompt preview (first 1200 chars):".into(),
        ]);
        lines.push(
            capture::clean_state_prompt(patched, include_analyst)
                .chars()
                .take(1200)
                .collect(),
        );
    }
    Ok(lines.join("\n"))
}
