//! Blind kingdom evaluations: each (kingdom, playbook revision, sample) analyzed in a
//! sandbox holding only that revision's playbook files and the kingdom's brief, never a
//! case's key.

use super::backend::{self, Answer, Ask, Backend, Model};
use super::kingdom::{self, Cases, Kingdom};
use super::playbook::{self, Rev};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A kingdom to analyze: a case's, or an ad-hoc brief.
#[derive(Clone, Debug)]
pub struct KingdomSpec {
    pub id: String,
    pub case: Option<String>,
    pub markdown: Option<String>,
}

impl KingdomSpec {
    pub fn adhoc(id: &str, kingdom: &Kingdom) -> Result<Self, String> {
        for name in kingdom.cards.iter().chain(&kingdom.landscapes) {
            if kingdom::resolve(name).is_none() {
                return Err(format!("unknown card or landscape: {name:?}"));
            }
        }
        Ok(Self {
            id: slugify(id),
            case: None,
            markdown: Some(kingdom::render(kingdom)),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Mode {
    /// One message with the playbook's analysis files, the brief and its card ratings.
    Inline,
    /// The agent reads the sandbox and runs the ratings lookup itself.
    Agent,
}

/// One analysis, as `results.json` and its `.json` beside the `.md` keep it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvalResult {
    pub kingdom_id: String,
    pub rev_label: String,
    pub resolved_sha: String,
    pub dirty: bool,
    pub sample_index: usize,
    pub backend: Backend,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub duration_s: f64,
    #[serde(default)]
    pub response: String,
    #[serde(default)]
    pub tool_calls: Vec<String>,
    #[serde(default)]
    pub usage: Value,
    pub error: Option<String>,
    pub out_md: Option<String>,
    /// The agent's exchange (`interactions.jsonl`), kept beside the analysis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    #[serde(skip)]
    transcript_text: Option<String>,
}

pub fn slugify(text: &str) -> String {
    let re = regex::Regex::new(r"[^A-Za-z0-9._-]+").expect("slug pattern");
    let slug = re
        .replace_all(text.trim(), "-")
        .trim_matches('-')
        .to_string();
    if slug.is_empty() { "item".into() } else { slug }
}

pub const ANALYSIS_FILES: [&str; 4] = [
    "AGENTS.md",
    "context/strategy.md",
    "skills/kingdom-analysis/SKILL.md",
    "skills/interaction-spotting/SKILL.md",
];

const AGENT_BRIEF: &str = "You are a Dominion strategy analyst working inside a blind evaluation sandbox.\nRead only files inside this workspace (AGENTS.md, context/*, skills/*, kingdoms/*)\nand run `python3 data/card-ratings.py` as instructed by the playbook.\nNever modify files or access anything outside this workspace.";

/// The inline system prompt (the playbook's analysis files) and message (the brief, and
/// the ratings of its cards).
pub async fn inline_prompt(
    sandbox: &Path,
    kingdom_id: &str,
    extra: Option<&str>,
    tools: &crate::harness::Sandbox,
) -> Result<(String, String), String> {
    let mut sections = vec![];
    for rel in ANALYSIS_FILES {
        if let Ok(text) = std::fs::read_to_string(sandbox.join(rel)) {
            sections.push(format!("=== PLAYBOOK FILE: {rel} ===\n\n{}", text.trim()));
        }
    }
    let system = format!(
        "You are a Dominion strategy analyst working in an offline blind kingdom evaluation.\nThe full playbook files for this evaluation are included below. Follow the `kingdom-analysis` skill carefully and return your complete kingdom analysis (recommended plan, 4/3 and 5/2 openings, buy priorities and target deck ratios/copy counts for the first few shuffles, key interactions, and endgame).\n\n{}",
        sections.join("\n\n")
    );
    let brief_path = sandbox.join("kingdoms").join(format!("{kingdom_id}.md"));
    let brief = std::fs::read_to_string(&brief_path)
        .map_err(|e| format!("{}: {e}", brief_path.display()))?;
    let brief = brief.trim();
    let mut parts = vec![format!("=== KINGDOM BRIEF ({kingdom_id}) ===\n\n{brief}")];
    let names = kingdom::brief_names(brief);
    if sandbox.join("data/card-ratings.py").exists() && !names.is_empty() {
        let ratings =
            crate::runner::direct::card_ratings(tools, sandbox, &json!({"names": names})).await?;
        if !ratings.trim().is_empty() {
            parts.push(format!(
                "=== CARD RATINGS LOOKUP (for step 5, after forming your own view) ===\n\n{}",
                ratings.trim()
            ));
        }
    }
    parts.push("Produce the full kingdom analysis now. Be explicit about openings (4/3 and 5/2), target copy counts and Action/draw ratios across the first few shuffles, how the deck handles Actions in steady state, key interactions, and the endgame.".into());
    parts.extend(extra.map(|e| e.trim().to_string()));
    Ok((system, parts.join("\n\n")))
}

/// The agent-mode message: read the brief and follow the playbook.
pub fn agent_prompt(kingdom_id: &str, extra: Option<&str>) -> String {
    let mut prompt = format!(
        "Analyze the Dominion kingdom in `kingdoms/{kingdom_id}.md` using the playbook in this workspace (`AGENTS.md`, `context/strategy.md`, and `skills/kingdom-analysis/SKILL.md`). Follow the `kingdom-analysis` skill in full, including looking up card ratings with `python3 data/card-ratings.py` at step 5. Do not edit any files. Return your complete kingdom analysis (recommended plan, 4/3 and 5/2 openings, buy priorities and target deck ratios/copy counts for the first few shuffles, key interactions, and endgame)."
    );
    if let Some(extra) = extra {
        prompt.push_str("\n\n");
        prompt.push_str(extra.trim());
    }
    prompt
}

/// Builds a blind sandbox: the playbook's files at `rev`, and each kingdom's brief in
/// `kingdoms/<id>.md`.
pub fn sandbox(
    dest: &Path,
    playbook: &Path,
    rev: Option<&str>,
    cases: &Cases,
    case_ids: &[String],
    extra: &[(String, String)],
) -> Result<(), String> {
    playbook::populate(playbook, rev, dest)?;
    let dir = dest.join("kingdoms");
    std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let write = |id: &str, text: &str| {
        let path = dir.join(format!("{id}.md"));
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    for id in case_ids {
        write(id, &cases.render(id)?)?;
    }
    for (id, text) in extra {
        write(id, text)?;
    }
    Ok(())
}

pub struct Settings<'a> {
    pub playbook: &'a Path,
    pub cases: &'a Cases,
    pub model: Model,
    pub mode: Mode,
    pub instruction: Option<String>,
}

async fn run_single(
    settings: &Settings<'_>,
    rev: &Rev,
    kingdom: &KingdomSpec,
    sample: usize,
) -> EvalResult {
    let start = std::time::Instant::now();
    let model = &settings.model;
    let mut result = EvalResult {
        kingdom_id: kingdom.id.clone(),
        rev_label: rev.label.clone(),
        resolved_sha: rev.resolved_sha.clone(),
        dirty: rev.dirty,
        sample_index: sample,
        backend: model.backend,
        model: model.model.clone(),
        effort: model.effort.clone(),
        duration_s: 0.0,
        response: String::new(),
        tool_calls: vec![],
        usage: json!({}),
        error: None,
        out_md: None,
        transcript: None,
        transcript_text: None,
    };
    let outcome = analyze(settings, rev, kingdom).await;
    result.duration_s = (start.elapsed().as_secs_f64() * 100.0).round() / 100.0;
    match outcome {
        Ok((answer, transcript)) => {
            result.response = answer.text;
            result.tool_calls = answer.tool_calls;
            result.usage = answer.usage;
            result.transcript_text = transcript;
        }
        Err(e) => result.error = Some(e),
    }
    result
}

/// The analysis, and the agent's archive as text, if it kept one.
async fn analyze(
    settings: &Settings<'_>,
    rev: &Rev,
    kingdom: &KingdomSpec,
) -> Result<(Answer, Option<String>), String> {
    let model = &settings.model;
    let temp = backend::scratch("keval-")?;
    let dir = temp.path().join("sandbox");
    let extra: Vec<(String, String)> = (kingdom.markdown.iter())
        .map(|md| (kingdom.id.clone(), md.clone()))
        .collect();
    let cases: Vec<String> = kingdom.case.iter().cloned().collect();
    sandbox(
        &dir,
        settings.playbook,
        rev.rev.as_deref(),
        settings.cases,
        &cases,
        &extra,
    )?;
    let extra = settings.instruction.as_deref();
    let (system, prompt) = match settings.mode {
        Mode::Inline => inline_prompt(&dir, &kingdom.id, extra, &model.sandbox).await?,
        Mode::Agent => (AGENT_BRIEF.to_string(), agent_prompt(&kingdom.id, extra)),
    };
    let archive = backend::archive_in(&temp);
    let answer = match model.backend {
        Backend::DryRun => {
            let brief =
                std::fs::read_to_string(dir.join("kingdoms").join(format!("{}.md", kingdom.id)))
                    .unwrap_or_default();
            let strategy =
                std::fs::read_to_string(dir.join("context/strategy.md")).unwrap_or_default();
            let info = json!({
                "sandbox": dir, "kingdom_id": kingdom.id, "brief_chars": brief.chars().count(),
                "strategy_chars": strategy.chars().count(), "system_chars": system.chars().count(),
                "prompt": prompt,
            });
            return Ok((
                Answer {
                    text: serde_json::to_string_pretty(&info).unwrap_or_default(),
                    ..Answer::default()
                },
                None,
            ));
        }
        Backend::Openai | Backend::Anthropic => {
            if settings.mode == Mode::Agent {
                return Err("agent mode needs a native backend (agy, codex or claude)".into());
            }
            backend::ask_direct(model, &system, &prompt, &archive).await
        }
        Backend::Agy | Backend::Codex | Backend::Claude => {
            let ask = Ask {
                system: &system,
                prompt,
                playbook: (settings.mode == Mode::Agent).then_some(dir.as_path()),
                schema: None,
            };
            backend::ask_native(model, ask, &archive).await
        }
    };
    let transcript = std::fs::read_to_string(archive.join("interactions.jsonl")).ok();
    answer.map(|a| (a, transcript))
}

fn excerpt(md: &str) -> String {
    let lines: Vec<&str> = (md.lines().map(str::trim))
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .take(3)
        .collect();
    let space = regex::Regex::new(r"\s+").expect("space pattern");
    let snippet = space.replace_all(&lines.join(" "), " ").replace('|', "\\|");
    let short: String = snippet.chars().take(220).collect();
    if snippet.chars().count() > 220 {
        format!("{short}...")
    } else {
        short
    }
}

pub fn summary(
    playbook: &Path,
    revs: &[Rev],
    kingdoms: &[KingdomSpec],
    results: &[EvalResult],
    out: &Path,
) -> String {
    let quoted = |items: Vec<&str>| {
        items
            .iter()
            .map(|s| format!("`{s}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut lines = vec![
        "# Kingdom Evaluation Benchmark".to_string(),
        String::new(),
        format!("- **Playbook:** `{}`", playbook.display()),
        format!(
            "- **Revisions:** {}",
            quoted(revs.iter().map(|r| r.label.as_str()).collect())
        ),
        format!(
            "- **Kingdoms:** {}",
            quoted(kingdoms.iter().map(|k| k.id.as_str()).collect())
        ),
    ];
    if let Some(first) = results.first() {
        lines.push(format!(
            "- **Backend:** `{}` / `{}`",
            first.backend.name(),
            first.model.as_deref().unwrap_or("default")
        ));
    }
    lines.push(String::new());
    if let [a, b, ..] = revs {
        lines.extend([
            format!("## Playbook diff (`{}` -> `{}`)", a.label, b.label),
            String::new(),
            "```".into(),
            playbook::diff_stat(playbook, a, b),
            "```".into(),
            String::new(),
        ]);
    }
    lines.extend([
        "## Results".into(),
        String::new(),
        "| Kingdom | Revision | Sample | Time | Status | Output | Opening / Excerpt |".into(),
        "| --- | --- | ---: | ---: | --- | --- | --- |".into(),
    ]);
    for r in results {
        let status = match &r.error {
            None => "OK".to_string(),
            Some(e) => format!("ERR: {}", e.chars().take(60).collect::<String>()),
        };
        let rel = (r.out_md.as_deref())
            .map(|p| {
                Path::new(p)
                    .strip_prefix(out)
                    .unwrap_or(Path::new(p))
                    .display()
                    .to_string()
            })
            .unwrap_or_default();
        lines.push(format!(
            "| `{}` | `{}` | {} | {:.1}s | {status} | [{rel}]({rel}) | {} |",
            r.kingdom_id,
            r.rev_label,
            r.sample_index + 1,
            r.duration_s,
            excerpt(&r.response)
        ));
    }
    lines.push(String::new());
    lines.join("\n")
}

/// Runs every (kingdom, revision, sample), writing each analysis and the summary into
/// `out`. Whether every run succeeded.
pub async fn run(
    settings: &Settings<'_>,
    revs: &[Rev],
    kingdoms: &[KingdomSpec],
    samples: usize,
    concurrency: usize,
    out: &Path,
) -> Result<bool, String> {
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let tasks: Vec<(&KingdomSpec, &Rev, usize)> = (kingdoms.iter())
        .flat_map(|k| {
            revs.iter()
                .flat_map(move |r| (0..samples).map(move |s| (k, r, s)))
        })
        .collect();
    let workers = concurrency.clamp(1, tasks.len().max(1));
    let mut runs = futures_util::stream::iter(tasks.iter().enumerate())
        .map(|(i, &(k, r, s))| async move { (i, run_single(settings, r, k, s).await) })
        .buffer_unordered(workers);
    let mut results: Vec<(usize, EvalResult)> = vec![];
    while let Some((i, mut result)) = runs.next().await {
        save(&mut result, out)?;
        let status = match &result.error {
            None => "OK".to_string(),
            Some(e) => format!("ERR={e}"),
        };
        eprintln!(
            "[{} | {} | #{}] {status} ({:.1}s, {} chars, {} tools)",
            result.kingdom_id,
            result.rev_label,
            result.sample_index + 1,
            result.duration_s,
            result.response.chars().count(),
            result.tool_calls.len()
        );
        results.push((i, result));
    }
    results.sort_by_key(|(i, _)| *i);
    let results: Vec<EvalResult> = results.into_iter().map(|(_, r)| r).collect();
    let text = summary(settings.playbook, revs, kingdoms, &results, out);
    write(&out.join("summary.md"), &text)?;
    super::write_json(&out.join("results.json"), &results)?;
    println!("{text}");
    eprintln!("Saved evaluation bundle -> {}", out.display());
    Ok(results.iter().all(|r| r.error.is_none()))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes a run's analysis (`.md`), its record (`.json`) and its exchange.
fn save(result: &mut EvalResult, out: &Path) -> Result<(), String> {
    let dir: PathBuf = out.join(slugify(&result.rev_label));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stem = format!("{}-s{}", result.kingdom_id, result.sample_index + 1);
    let md = dir.join(format!("{stem}.md"));
    write(&md, &result.response)?;
    result.out_md = Some(md.display().to_string());
    if let Some(text) = result.transcript_text.take() {
        let path = dir.join(format!("{stem}.interactions.jsonl"));
        write(&path, &text)?;
        result.transcript = Some(path.display().to_string());
    }
    super::write_json(&dir.join(format!("{stem}.json")), result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::playbook::tests::playbook_repo;

    #[tokio::test]
    async fn a_dry_run_evaluates_each_kingdom_at_each_revision() {
        let repo = playbook_repo();
        let bench = crate::bench::kingdom::tests::bench();
        let cases = Cases::new(bench.path());
        let out = tempfile::tempdir().unwrap();
        let revs = [
            Rev::resolve(repo.path(), "HEAD").unwrap(),
            Rev::resolve(repo.path(), "WORKTREE").unwrap(),
        ];
        let adhoc = Kingdom {
            cards: vec!["Smithy".into(), "Knights".into()],
            landscapes: vec!["Hasty".into()],
            ..Kingdom::default()
        };
        let kingdoms = [
            KingdomSpec {
                id: "good-case".into(),
                case: Some("good-case".into()),
                markdown: None,
            },
            KingdomSpec::adhoc("my kingdom!", &adhoc).unwrap(),
        ];
        assert_eq!(kingdoms[1].id, "my-kingdom");
        let unknown = Kingdom {
            cards: vec!["Nope".into()],
            ..Kingdom::default()
        };
        assert!(KingdomSpec::adhoc("x", &unknown).is_err());
        for mode in [Mode::Inline, Mode::Agent] {
            let settings = Settings {
                playbook: repo.path(),
                cases: &cases,
                model: Model {
                    backend: Backend::DryRun,
                    model: None,
                    effort: None,
                    auth_dir: None,
                    api_key_env: None,
                    timeout: std::time::Duration::from_secs(5),
                    sandbox: crate::harness::Sandbox::default(),
                },
                mode,
                instruction: Some("Be brief.".into()),
            };
            let dir = out.path().join(format!("{mode:?}"));
            assert!(run(&settings, &revs, &kingdoms, 2, 3, &dir).await.unwrap());
            let results: Vec<EvalResult> =
                serde_json::from_str(&std::fs::read_to_string(dir.join("results.json")).unwrap())
                    .unwrap();
            let order: Vec<(&str, &str, usize)> = (results.iter())
                .map(|r| (r.kingdom_id.as_str(), r.rev_label.as_str(), r.sample_index))
                .collect();
            let (head, tree) = (revs[0].label.as_str(), revs[1].label.as_str());
            assert_eq!(
                order,
                [
                    ("good-case", head, 0),
                    ("good-case", head, 1),
                    ("good-case", tree, 0),
                    ("good-case", tree, 1),
                    ("my-kingdom", head, 0),
                    ("my-kingdom", head, 1),
                    ("my-kingdom", tree, 0),
                    ("my-kingdom", tree, 1),
                ]
            );
            for result in &results {
                let info: Value = serde_json::from_str(&result.response).unwrap();
                let prompt = info["prompt"].as_str().unwrap();
                assert!(prompt.ends_with("Be brief."));
                if mode == Mode::Inline {
                    assert!(
                        prompt.contains(&format!("=== KINGDOM BRIEF ({}) ===", result.kingdom_id))
                    );
                    let version = if result.rev_label == head { 1 } else { 2 };
                    assert_eq!(
                        info["strategy_chars"],
                        format!("# Strategy v{version}\nline 2\nline 3\n").len()
                    );
                } else {
                    assert!(prompt.contains(&format!("kingdoms/{}.md", result.kingdom_id)));
                }
                let md = PathBuf::from(result.out_md.as_ref().unwrap());
                assert_eq!(std::fs::read_to_string(&md).unwrap(), result.response);
                assert!(md.with_extension("json").exists());
            }
            let summary = std::fs::read_to_string(dir.join("summary.md")).unwrap();
            assert!(
                summary.contains("context/strategy.md"),
                "the playbook diff: {summary}"
            );
            assert!(summary.contains(&format!("| `my-kingdom` | `{tree}` | 2 |")));
            assert!(!summary.contains("ERR"));
        }
    }

    #[test]
    fn excerpts_skip_headings_and_escape_tables() {
        assert_eq!(
            excerpt("# Plan\n\nOpen Witch | Silver.\nThen  draw."),
            "Open Witch \\| Silver. Then draw."
        );
        assert_eq!(slugify(" a/b c "), "a-b-c");
        assert_eq!(slugify("///"), "item");
    }
}
