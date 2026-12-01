//! Tiered rubric grading, a run's report (`decision-bench-report@1`) and A/B comparison.

use super::ir::{DecisionCase, Rubric};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use std::marker::PhantomData;

pub const REPORT_SCHEMA: &str = "decision-bench-report@1";

/// A JSON object whose keys keep their order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ordered<V>(pub Vec<(String, V)>);

impl<V> Ordered<V> {
    pub fn get(&self, key: &str) -> Option<&V> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn bump(&mut self, key: &str)
    where
        V: From<u8> + std::ops::AddAssign,
    {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v += V::from(1),
            None => self.0.push((key.into(), V::from(1))),
        }
    }
}

impl<V: Serialize> Serialize for Ordered<V> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_map(self.0.iter().map(|(k, v)| (k, v)))
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Ordered<V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Entries<V>(PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for Entries<V> {
            type Value = Ordered<V>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = vec![];
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Ordered(entries))
            }
        }
        d.deserialize_map(Entries(PhantomData))
    }
}

/// One replay of a case.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    pub case_id: String,
    pub sample_index: usize,
    pub backend: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: String,
    #[serde(default)]
    pub canonical_action: String,
    #[serde(default)]
    pub legal: bool,
    #[serde(default = "error_tier")]
    pub tier: String,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub rationale: String,
    #[serde(default)]
    pub parsed_arguments: Option<Map<String, Value>>,
    #[serde(default)]
    pub duration_s: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub raw_output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "is_empty_object")]
    pub usage: Value,
}

fn error_tier() -> String {
    "error".into()
}

fn is_empty_object(v: &Value) -> bool {
    v.is_null() || v.as_object().is_some_and(Map::is_empty)
}

fn pattern_matches(pattern: &str, canonical: &str) -> bool {
    let pattern = pattern.trim();
    match pattern.strip_prefix("re:") {
        Some(rx) => regex::RegexBuilder::new(rx)
            .case_insensitive(true)
            .build()
            .is_ok_and(|r| r.is_match(canonical)),
        None => pattern.to_lowercase() == canonical.trim().to_lowercase(),
    }
}

/// A normalized action's tier and score: the first rubric entry with a matching pattern
/// (`re:` for a regular expression, else the action, ignoring case).
pub fn grade_action(canonical: &str, legal: bool, rubric: &Rubric) -> (String, f64) {
    if !legal {
        return ("illegal".into(), rubric.illegal_score);
    }
    for entry in &rubric.entries {
        if entry.patterns.iter().any(|p| pattern_matches(p, canonical)) {
            return (entry.tier.clone(), entry.score);
        }
    }
    ("other".into(), rubric.default_score)
}

pub fn round(x: f64, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    (x * scale).round() / scale
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaseSummary {
    pub case_id: String,
    pub title: String,
    pub samples: usize,
    pub mean_score: f64,
    pub best_rate: f64,
    pub blunder_rate: f64,
    pub legal_rate: f64,
    pub actions: Ordered<u64>,
    pub tiers: Ordered<u64>,
    pub avg_duration_s: f64,
}

pub fn summarize(case: &DecisionCase, trials: &[Trial]) -> CaseSummary {
    let n = trials.len();
    let rate = |count: usize| {
        if n == 0 {
            0.0
        } else {
            round(count as f64 / n as f64, 4)
        }
    };
    let mut actions: Ordered<u64> = Ordered::default();
    let mut tiers: Ordered<u64> = Ordered::default();
    for trial in trials {
        let action = if trial.canonical_action.is_empty() {
            "<error>"
        } else {
            &trial.canonical_action
        };
        actions.bump(action);
        tiers.bump(&trial.tier);
    }
    // Most common first; ties keep their first appearance (a stable sort).
    actions.0.sort_by_key(|a| std::cmp::Reverse(a.1));
    let tier = |name: &str| tiers.get(name).copied().unwrap_or(0) as usize;
    CaseSummary {
        case_id: case.meta.id.clone(),
        title: case.meta.title.clone(),
        samples: n,
        mean_score: if n == 0 {
            0.0
        } else {
            round(trials.iter().map(|t| t.score).sum::<f64>() / n as f64, 4)
        },
        best_rate: rate(tier("best")),
        blunder_rate: rate(tier("blunder")),
        legal_rate: rate(trials.iter().filter(|t| t.legal).count()),
        avg_duration_s: if n == 0 {
            0.0
        } else {
            round(
                trials.iter().map(|t| t.duration_s).sum::<f64>() / n as f64,
                3,
            )
        },
        actions,
        tiers,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaseEntry {
    pub summary: CaseSummary,
    pub trials: Vec<Trial>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Overall {
    pub cases: usize,
    pub trials: usize,
    pub mean_score: f64,
    pub best_rate: f64,
    pub blunder_rate: f64,
    pub legal_rate: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub schema: String,
    pub label: String,
    pub created_at: String,
    pub config: Value,
    pub overall: Overall,
    pub cases: Ordered<CaseEntry>,
}

pub fn build_report(
    label: &str,
    created_at: &str,
    config: Value,
    cases: &[(DecisionCase, Vec<Trial>)],
) -> Report {
    let all: Vec<&Trial> = cases.iter().flat_map(|(_, t)| t).collect();
    let n = all.len();
    let rate = |count: usize| {
        if n == 0 {
            0.0
        } else {
            round(count as f64 / n as f64, 4)
        }
    };
    Report {
        schema: REPORT_SCHEMA.into(),
        label: label.into(),
        created_at: created_at.into(),
        config,
        overall: Overall {
            cases: cases.len(),
            trials: n,
            mean_score: if n == 0 {
                0.0
            } else {
                round(all.iter().map(|t| t.score).sum::<f64>() / n as f64, 4)
            },
            best_rate: rate(all.iter().filter(|t| t.tier == "best").count()),
            blunder_rate: rate(all.iter().filter(|t| t.tier == "blunder").count()),
            legal_rate: rate(all.iter().filter(|t| t.legal).count()),
        },
        cases: Ordered(
            cases
                .iter()
                .map(|(case, trials)| {
                    (
                        case.meta.id.clone(),
                        CaseEntry {
                            summary: summarize(case, trials),
                            trials: trials.clone(),
                        },
                    )
                })
                .collect(),
        ),
    }
}

pub fn load_report(path: &std::path::Path) -> Result<Report, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn actions(a: &Ordered<u64>) -> String {
    a.0.iter()
        .map(|(name, n)| format!("{name} ({n})"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn pct(rate: f64) -> String {
    format!("{:.0}%", rate * 100.0)
}

pub fn report_markdown(report: &Report) -> String {
    let (ov, cfg) = (&report.overall, &report.config);
    let s = |k: &str| cfg[k].as_str().filter(|s| !s.is_empty());
    let mut head = format!(
        "- Backend: `{}` · Model: `{}`",
        s("backend").unwrap_or("None"),
        s("model").unwrap_or("default")
    );
    if let Some(effort) = s("effort") {
        head.push_str(&format!(" · Effort: `{effort}`"));
    }
    head.push_str(&format!(" · Mode: `{}`", s("mode").unwrap_or("None")));
    let mut lines = vec![
        format!("# Decision Benchmark: {}", report.label),
        String::new(),
        head,
    ];
    if let Some(playbook) = s("playbook") {
        lines.push(format!(
            "- Playbook: `{playbook}` (rev: `{}`)",
            s("playbook_rev").unwrap_or("working-tree")
        ));
    }
    if let Some(patches) = cfg["patches"].as_array().filter(|p| !p.is_empty()) {
        let names: Vec<&str> = patches.iter().filter_map(Value::as_str).collect();
        lines.push(format!("- Patches: {}", names.join(", ")));
    }
    lines.extend([
        format!(
            "- Overall: **{:.2}** mean score · **{}** best · **{}** blunder · **{}** legal ({} trials across {} cases)",
            ov.mean_score,
            pct(ov.best_rate),
            pct(ov.blunder_rate),
            pct(ov.legal_rate),
            ov.trials,
            ov.cases
        ),
        String::new(),
        "| Case | N | Score | Best | Blunder | Actions |".into(),
        "| --- | ---: | ---: | ---: | ---: | --- |".into(),
    ]);
    for (id, entry) in &report.cases.0 {
        let s = &entry.summary;
        lines.push(format!(
            "| `{id}` | {} | {:.2} | {} | {} | {} |",
            s.samples,
            s.mean_score,
            pct(s.best_rate),
            pct(s.blunder_rate),
            actions(&s.actions)
        ));
    }
    lines.join("\n")
}

/// Two runs side by side, `a` the baseline.
pub fn compare(a: &Report, b: &Report) -> String {
    let (la, lb) = (&a.label, &b.label);
    let (oa, ob) = (&a.overall, &b.overall);
    let mut lines = vec![
        format!("# A/B Comparison: `{la}` vs `{lb}`"),
        String::new(),
        format!(
            "- **Score:** {:.2} → {:.2} ({:+.2})",
            oa.mean_score,
            ob.mean_score,
            ob.mean_score - oa.mean_score
        ),
        format!(
            "- **Best rate:** {} → {} ({:+.0}pp)",
            pct(oa.best_rate),
            pct(ob.best_rate),
            (ob.best_rate - oa.best_rate) * 100.0
        ),
        format!(
            "- **Blunder rate:** {} → {} ({:+.0}pp)",
            pct(oa.blunder_rate),
            pct(ob.blunder_rate),
            (ob.blunder_rate - oa.blunder_rate) * 100.0
        ),
        String::new(),
        format!("| Case | {la} | {lb} | Δ Score | Actions ({la} → {lb}) |"),
        "| --- | ---: | ---: | ---: | --- |".into(),
    ];
    let mut ids: Vec<&String> = a
        .cases
        .0
        .iter()
        .chain(&b.cases.0)
        .map(|(id, _)| id)
        .collect();
    ids.sort();
    ids.dedup();
    for id in ids {
        let sa = a.cases.get(id).map(|e| &e.summary);
        let sb = b.cases.get(id).map(|e| &e.summary);
        lines.push(match (sa, sb) {
            (Some(sa), Some(sb)) => format!(
                "| `{id}` | {:.2} | {:.2} | {:+.2} | {} → {} |",
                sa.mean_score,
                sb.mean_score,
                sb.mean_score - sa.mean_score,
                actions(&sa.actions),
                actions(&sb.actions)
            ),
            (Some(sa), None) => format!(
                "| `{id}` | {:.2} | — | — | {} → — |",
                sa.mean_score,
                actions(&sa.actions)
            ),
            (None, Some(sb)) => format!(
                "| `{id}` | — | {:.2} | — | — → {} |",
                sb.mean_score,
                actions(&sb.actions)
            ),
            (None, None) => continue,
        });
    }
    lines.join("\n")
}
