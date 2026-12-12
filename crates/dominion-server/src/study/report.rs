//! A private, offline snapshot. Only render allowlisted journal fields.
use super::{Candidate, Journal, Outcome, Selection, Study, games, verify::Check};
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write, io::Write as _, path::Path};

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn text(v: &Value) -> String {
    escape(v.as_str().unwrap_or_default())
}
fn fold(out: &mut String, title: &str, body: &str) {
    if !body.is_empty() {
        write!(
            out,
            "<details><summary>{}</summary><pre>{}</pre></details>",
            escape(title),
            escape(body)
        )
        .unwrap();
    }
}
fn fields(out: &mut String, plan: &Value) {
    for (k, label) in [
        ("assumption", "Assumption"),
        ("prediction", "Prediction"),
        ("response", "Opponent response"),
        ("parent", "Revises"),
    ] {
        if let Some(t) = plan[k].as_str() {
            write!(out, "<p><b>{label}</b> {}</p>", escape(t)).unwrap();
        }
    }
    fold(
        out,
        "Player brief",
        plan["brief"].as_str().unwrap_or_default(),
    );
}

fn replay(out: &mut String, check: Check) -> Result<(), String> {
    write!(
        out,
        "<section id='{}-{}'><h3>Solo check · {} · {}</h3><p>{}</p>",
        escape(&check.source),
        escape(&check.plan),
        escape(&check.plan),
        if check.source == "manual" {
            "Manually supplied script"
        } else {
            "Model script"
        },
        escape(&check.summary())
    )
    .unwrap();
    fold(out, "Reproduce this check · TOML", &check.file()?);
    for result in check.runs {
        let class = if result.status == "met" {
            "pass"
        } else {
            "stop"
        };
        write!(out,"<details><summary>Seed {} · <strong class='{class}'>{}</strong> · Turn {} · {} VP</summary><p>{}</p>",result.seed,escape(&result.status),result.turn,result.vp,escape(&result.reason)).unwrap();
        let mut turns = Vec::<Vec<String>>::new();
        for line in result.log {
            if turns.is_empty() || line.starts_with("Solo starts turn ") {
                turns.push(vec![]);
            }
            turns.last_mut().unwrap().push(line);
        }
        for lines in turns {
            fold(
                out,
                &format!(
                    "{} · {} {}",
                    lines[0],
                    lines.len(),
                    if lines.len() == 1 { "entry" } else { "entries" }
                ),
                &lines.join("\n"),
            );
        }
        fold(out, "Board at stop", &result.state);
        out.push_str("</details>");
    }
    out.push_str("</section>");
    Ok(())
}

fn exchange(out: &mut String, log: &Journal, slot: &str) {
    for attempt in 0.. {
        let key = format!("{slot}.{attempt}");
        let Some(req) = log.records.get(&format!("request-{key}")) else {
            break;
        };
        let native = log.records.get(&format!("native-{key}"));
        let failed = log.records.get(&format!("failed-{key}"));
        let invalid = log.records.get(&format!("invalid-{key}"));
        let status = if failed.is_some() {
            "failed"
        } else if invalid.is_some() {
            "invalid or interrupted"
        } else if log.has(&format!("answer-{slot}")) {
            "answered"
        } else {
            "pending or interrupted"
        };
        write!(out, "<details><summary>Attempt {} · {status}", attempt + 1).unwrap();
        if let Some(effort) = req["effort"].as_str() {
            write!(out, " · {} effort", escape(effort)).unwrap();
        }
        if let Some(run) = native {
            if let Some(ms) = run["duration_ms"].as_u64() {
                write!(out, " · {:.1}s", ms as f64 / 1000.).unwrap();
            }
            if let Some(tokens) = run["usage"]["output_tokens"].as_u64() {
                write!(out, " · {tokens} output tokens").unwrap();
            }
        }
        out.push_str("</summary>");
        fold(
            out,
            "System instructions",
            req["system"].as_str().unwrap_or_default(),
        );
        fold(out, "Prompt", req["message"].as_str().unwrap_or_default());
        fold(out, "Response format", &pretty(&req["outputSchema"]));
        if let Some(value) = failed
            .or(invalid)
            .or_else(|| log.records.get(&format!("answer-{slot}")))
        {
            fold(out, "Recorded response", &pretty(value));
        }
        out.push_str("</details>");
    }
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap()
}

impl<R> Study<'_, R> {
    fn research_phase(
        &self,
        out: &mut String,
        round: usize,
        phase: &str,
        title: &str,
        pool: &BTreeMap<String, Candidate>,
        original: Option<&Journal>,
    ) {
        let spec = &self.plan.spec;
        let participants = &spec.participants;
        let ids = match phase {
            "proposal" => &participants.propose[..],
            "counter" => &participants.propose[..1],
            "critique" | "review" => &participants.critique,
            "vote" => spec.decision.panel(),
            _ => unreachable!(),
        };
        let mut first = true;
        for id in ids {
            let r = &spec.researchers[id];
            let slot = format!("{phase}-{round}-{id}");
            let key = format!("answer-{slot}");
            let reply = self.log.records.get(&key);
            if reply.is_none() && !self.log.has(&format!("request-{slot}.0")) {
                continue;
            }
            if first {
                write!(out, "<h3>{title}</h3>").unwrap();
                first = false;
            }
            write!(
                out,
                "<article><small>{} · {}</small>",
                escape(id),
                escape(&r.model)
            )
            .unwrap();
            if let Some(v) = reply {
                for (field, label) in [
                    ("objection", "Objection"),
                    ("reason", "Reason"),
                    ("finding", "Finding"),
                    ("next", "Next test"),
                ] {
                    if v[field].is_string() {
                        write!(out, "<p><b>{label}</b> {}</p>", text(&v[field])).unwrap();
                    }
                }
                if let Some(rank) = v["ranking"].as_array() {
                    write!(
                        out,
                        "<p>Ranked {}</p>",
                        rank.iter().map(text).collect::<Vec<_>>().join(" → ")
                    )
                    .unwrap();
                }
                let plan = if phase == "critique" {
                    &v["alternative"]
                } else {
                    v
                };
                if plan["brief"].is_string() {
                    if let Some((plan_id, _)) = pool.iter().find(|(_, p)| {
                        p.brief == plan["brief"]
                            && p.response == plan["response"].as_str().unwrap_or_default()
                    }) {
                        write!(
                            out,
                            "<h4>{} · {}</h4>",
                            if phase == "proposal" {
                                "Proposal"
                            } else {
                                "Counterplan"
                            },
                            escape(plan_id)
                        )
                        .unwrap();
                    }
                    fields(out, plan);
                }
            }
            if round == 1
                && phase == "proposal"
                && let Some(source) = &self.plan.spec.reuse_proposals
            {
                write!(out, "<p class='muted'>Reused from {}</p>", escape(source)).unwrap();
                if let Some(journal) = original
                    .filter(|j| j.records.get(&key) == reply && j.has(&format!("request-{slot}.0")))
                {
                    exchange(out, journal, &slot);
                } else if let Some(v) = reply {
                    fold(
                        out,
                        "Reused response · original prompt unavailable",
                        &pretty(v),
                    );
                }
            } else {
                exchange(out, &self.log, &slot);
            }
            out.push_str("</article>");
        }
    }

    fn game_logs(&self, out: &mut String) {
        if self.log.count("created-") == 0 {
            return;
        }
        out.push_str("<h2 id='games'>Game logs</h2>");
        let paired: std::collections::BTreeSet<_> = self
            .log
            .records
            .iter()
            .filter(|(k, _)| k.starts_with("pair-"))
            .filter_map(|(_, p)| p["seed"].as_u64())
            .collect();
        for (key, id) in &self.log.records {
            let Some(slot) = key.strip_prefix("created-") else {
                continue;
            };
            let report = self.log.records.get(&format!("report-{slot}"));
            let state = match report {
                None => "pending",
                Some(r) if games::points(r, 0).is_none() => "unscored",
                Some(r)
                    if !r["setup"]["seed"]
                        .as_u64()
                        .is_some_and(|s| paired.contains(&s)) =>
                {
                    "outside a complete pair"
                }
                _ => "paired",
            };
            write!(
                out,
                "<article id='game-{}'><h3>Game {} · {state}</h3>",
                text(id),
                text(id)
            )
            .unwrap();
            if let Some(r) = report {
                write!(
                    out,
                    "<p>Seed {} · {}</p>",
                    r["setup"]["seed"].as_u64().unwrap_or_default(),
                    text(&r["reason"])
                )
                .unwrap();
                for (i, s) in r["seats"].as_array().into_iter().flatten().enumerate() {
                    write!(
                        out,
                        "<h4>Seat {} · {} · {} VP</h4>",
                        i,
                        text(&s["name"]),
                        s["result"]["vp"].as_i64().unwrap_or_default()
                    )
                    .unwrap();
                    fold(
                        out,
                        "Private brief",
                        s["brief"].as_str().unwrap_or_default(),
                    );
                    fold(
                        out,
                        "Debrief",
                        s["debrief"].as_str().unwrap_or("No debrief received"),
                    );
                    fold(out, "Final deck", &pretty(&s["deck"]));
                }
                for t in r["turns"].as_array().into_iter().flatten() {
                    let summary = t["summary"].as_str().unwrap_or_default();
                    if let Some(entries) = t["entries"].as_array() {
                        fold(
                            out,
                            summary,
                            &entries
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join("\n"),
                        );
                    } else {
                        write!(out, "<p>{}</p>", escape(summary)).unwrap();
                    }
                }
            }
            out.push_str("</article>");
        }
    }

    pub(super) fn html(&self, original: Option<&Journal>) -> Result<String, String> {
        let spec = &self.plan.spec;
        let n = spec.budget.rounds;
        let mut out = format!(
            r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'"><title>{} · Kingdom study</title><style>{}
{}</style><main><header><small>Dominion Arena · Private study</small><h1>{}</h1>
<p>Research calls in this study · {} &nbsp; Solo checks · {} &nbsp; Arena games · {} &nbsp; Completed batches · {}</p>
<p>{}</p></header>"#,
            escape(self.name),
            include_str!("../../../dominion-web/assets/tokens.css"),
            include_str!("report.css"),
            escape(self.name),
            self.log.count("request-"),
            self.log.count("verify-"),
            self.log.count("created-"),
            self.log.count("outcome-"),
            escape(
                &self
                    .plan
                    .game
                    .kingdom
                    .iter()
                    .chain(&self.plan.game.landscapes)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" · ")
            )
        );
        if let Some(source) = &spec.reuse_proposals {
            write!(out,"<p>Reused {} independent proposals from {}. Their original calls are excluded from this study’s budget.</p>",spec.participants.propose.len(),escape(source)).unwrap();
        }
        fold(&mut out, "Resolved board and card text", &self.plan.brief);
        if spec
            .budget
            .max_research_calls
            .is_some_and(|cap| self.log.count("request-") >= cap)
        {
            out.push_str("<p>Research call cap reached. No further model calls available.</p>");
        }
        if self.log.count("verify-") > 0 {
            out.push_str("<h2>Solo evidence</h2><p>A fixed script plays against an idle opponent. A blocked step can reflect the draw or the script. These checks have no score in the matchup.</p>");
            for key in self.log.records.keys().filter(|k| k.starts_with("verify-")) {
                let check: Check = self.log.get(key)?;
                write!(
                    out,
                    "<p><a href='#{}-{}'>{} · {}</a></p>",
                    escape(&check.source),
                    escape(&check.plan),
                    escape(&check.plan),
                    escape(&check.summary())
                )
                .unwrap();
            }
        }
        if self.log.count("created-") > 0 {
            out.push_str("<p><a href='#games'>Jump to game logs and debriefs</a></p>");
        }
        let mut pool = BTreeMap::<String, Candidate>::new();
        for i in 1..=n + 1 {
            if i > 1 && !self.log.has(&format!("outcome-{}", i - 1)) {
                break;
            }
            let previous = pool;
            pool = if self.log.has(&format!("pool-{i}")) {
                self.log.get(&format!("pool-{i}"))?
            } else {
                previous.clone()
            };
            let heading = if i > n {
                "Validation".into()
            } else {
                format!("Round {i}")
            };
            write!(out, "<h2>{heading}</h2>").unwrap();
            for (phase, title) in [
                ("proposal", "Independent proposals"),
                ("critique", "Critique"),
                ("counter", "Additional counterplan"),
            ] {
                self.research_phase(&mut out, i, phase, title, &pool, original);
            }
            for id in pool.keys().filter(|id| !previous.contains_key(*id)) {
                for source in ["model", "manual"] {
                    let key = format!("verify-{source}-{id}");
                    if self.log.has(&key) {
                        replay(&mut out, self.log.get(&key)?)?;
                    }
                }
            }
            self.research_phase(&mut out, i, "vote", "Ballots", &pool, None);
            let key = format!("selection-{i}");
            if !self.log.has(&key) {
                out.push_str("<p class='muted'>No matchup selected.</p>");
                break;
            }
            let selection: Selection = self.log.get(&key)?;
            write!(
                out,
                "<h3>Matchup · {}</h3>",
                escape(&selection.chosen.join(" vs "))
            )
            .unwrap();
            for tie in selection.ties {
                write!(
                    out,
                    "<p>Seeded tie-break eliminated the last of {}</p>",
                    escape(&tie.join(", "))
                )
                .unwrap();
            }
            if self.log.has(&format!("outcome-{i}")) {
                let result: Outcome = self.log.get(&format!("outcome-{i}"))?;
                for pair in result.pairs {
                    write!(
                        out,
                        "<p>{} · {} scored {} in <a href='#game-{g0}'>{g0}</a> (seat 0) and {} in <a href='#game-{g1}'>{g1}</a> (seat 1)</p>",
                        escape(&pair.player),
                        escape(&result.plans[0]),
                        pair.points[0] as f32 / 2.,
                        pair.points[1] as f32 / 2.,
                        g0=escape(&pair.games[0]),g1=escape(&pair.games[1])
                    )
                    .unwrap();
                }
                if result.tied {
                    out.push_str("<p>Batch tied.</p>")
                } else {
                    write!(out, "<p>Batch winner · {}</p>", escape(&result.leader)).unwrap();
                }
            } else if !self.log.has(&format!("play-{i}")) {
                out.push_str("<p>Play has not started.</p>");
            }
            self.research_phase(&mut out, i, "review", "Game reviews", &pool, None);
        }
        self.game_logs(&mut out);
        out.push_str("</main></html>");
        Ok(out)
    }

    pub(super) fn export(&self, path: &Path, dir: &Path) -> Result<(), String> {
        let original = self.plan.spec.reuse_proposals.as_ref().and_then(|source| {
            super::check_name(source).ok()?;
            Journal::open(&dir.with_file_name(source), false).ok()
        });
        let html = self.html(original.as_ref())?;
        let mut options = std::fs::OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .write(true)
            .create_new(true)
            .open(path)
            .and_then(|mut f| f.write_all(html.as_bytes()))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        println!("Private study report saved to {}", path.display());
        Ok(())
    }
}
