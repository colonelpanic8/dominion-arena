//! Test one fixed line against an idle seat. Only deal-independent summaries
//! go to the panel. Full logs stay with the experiment.
use super::{Candidate, Study};
use crate::{hub::NewGame, solo::Solo};
use dominion_engine::PlayerId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub const PROMPT: &str = "For a concrete solo finish include demo, otherwise set it to null. Specify by_turn, min_vp (final total, including starting points) and blocks of literal Dominion solo steps against an idle seat from turn 1. Each block has repeat (1–32) and steps separated by semicolons, e.g. treasures; buy Silver; next. Use play CARD, treasures, buy CARD, end (phase), next (turn), pick CARD or pick INDEX (zero-based) to answer prompts. No variables, shell or x-counts. Repeat blocks for loops. A blocked step ends that replay. Maximum 512 steps. The game must end by your deadline.";

pub fn schema() -> Value {
    json!({"anyOf":[{"type":"null"},{"type":"object","additionalProperties":false,
    "required":["by_turn","min_vp","blocks"],"properties":{
        "by_turn":{"type":"integer","minimum":1,"maximum":50},
        "min_vp":{"type":"integer"},
        "blocks":{"type":"array","minItems":1,"maxItems":64,"items":{
            "type":"object","additionalProperties":false,"required":["steps","repeat"],
            "properties":{"steps":{"type":"string","minLength":1,"maxLength":1000},
                "repeat":{"type":"integer","minimum":1,"maximum":32}}
        }}
    }}]})
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Block {
    steps: String,
    repeat: u8,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Demo {
    by_turn: u32,
    min_vp: i32,
    blocks: Vec<Block>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File<T = Demo> {
    seeds: Vec<u64>,
    demo: T,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Run {
    pub seed: u64,
    pub turn: u32,
    pub vp: i32,
    pub status: String,
    pub reason: String,
    pub log: Vec<String>,
    pub state: String,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Check {
    pub plan: String,
    pub source: String,
    pub demo: Demo,
    pub runs: Vec<Run>,
}

pub fn validate_seeds(seeds: &[u64]) -> Result<(), String> {
    if !(1..=16).contains(&seeds.len())
        || seeds.iter().collect::<BTreeSet<_>>().len() != seeds.len()
    {
        return Err("use 1–16 distinct solo verification seeds".into());
    }
    Ok(())
}

impl Demo {
    // Bound expansion before passing any model-supplied counts to the steps parser.
    fn script(&self) -> Result<String, String> {
        if !(1..=50).contains(&self.by_turn) || !(1..=64).contains(&self.blocks.len()) {
            return Err("expected 1–64 blocks and a deadline of 1–50 turns".into());
        }
        let mut script = String::new();
        for block in &self.blocks {
            if !(1..=32).contains(&block.repeat)
                || block.steps.len() > 1000
                || block.steps.contains(" x")
                || block.steps.trim().is_empty()
            {
                return Err(
                    "use 1–32 repetitions of nonempty steps up to 1000 bytes, without x-counts"
                        .into(),
                );
            }
            for _ in 0..block.repeat {
                script.push_str(&block.steps);
                script.push(';');
                if script.len() > 16384 {
                    return Err("expanded script exceeds 16 KiB".into());
                }
            }
        }
        if !(1..=512).contains(&crate::steps::parse(&script)?.len()) {
            return Err("expected 1–512 expanded steps".into());
        }
        Ok(script)
    }

    fn replay(&self, game: &NewGame, seed: u64) -> Result<Run, String> {
        let mut solo = Solo::new(
            "verify",
            &NewGame {
                seed: Some(seed),
                ..game.clone()
            },
        )?;
        let result = self.script().and_then(|s| solo.run(&s));
        let view = solo.table().view(PlayerId(0));
        let vp = solo.table().game().score(PlayerId(0));
        let finish = view
            .game
            .result
            .as_ref()
            .and_then(|r| r.players.iter().find(|p| p.index == 0));
        let turn = finish
            .map(|p| p.turns)
            .or(view.turn.number)
            .unwrap_or_default();
        let (status, reason) = match result {
            Err(e) => ("invalid", e),
            Ok(crate::solo::Outcome {
                stopped: Some((step, why)),
                ..
            }) => ("blocked", format!("{step} — {why}")),
            _ if finish.is_none() => (
                "unfinished",
                "Script ended while the game was still running".into(),
            ),
            _ if !matches!(
                view.game.result.as_ref().and_then(|r| r.reason.as_deref()),
                Some("piles-empty" | "provinces-gone" | "colonies-gone")
            ) =>
            {
                ("unfinished", "Game stopped without a natural finish".into())
            }
            _ if turn > self.by_turn || vp < self.min_vp => (
                "missed",
                format!(
                    "Expected at least {} VP by turn {}",
                    self.min_vp, self.by_turn
                ),
            ),
            _ => (
                "met",
                "Game ended within the claimed turn and score bounds".into(),
            ),
        };
        Ok(Run {
            seed,
            turn,
            vp,
            status: status.into(),
            reason,
            log: solo.log().to_vec(),
            state: solo.text(false),
        })
    }
}

impl Check {
    pub fn file(&self) -> Result<String, String> {
        toml::to_string_pretty(&File {
            seeds: self.runs.iter().map(|r| r.seed).collect(),
            demo: &self.demo,
        })
        .map_err(|e| e.to_string())
    }
    fn target(&self) -> String {
        format!(
            "Finish by turn {} with at least {} VP",
            self.demo.by_turn, self.demo.min_vp
        )
    }
    pub fn summary(&self) -> String {
        let mut counts = BTreeMap::new();
        for run in &self.runs {
            *counts.entry(run.status.as_str()).or_insert(0) += 1;
        }
        let met = counts.remove("met").unwrap_or_default();
        let mut summary = format!(
            "{} · {met} of {} deals met the target",
            self.target(),
            self.runs.len()
        );
        for (status, n) in counts {
            summary.push_str(&format!(" · {n} {status}"));
        }
        summary
    }
}

impl<R> Study<'_, R> {
    fn record(
        &mut self,
        id: &str,
        source: &str,
        demo: Demo,
        seeds: &[u64],
    ) -> Result<Check, String> {
        validate_seeds(seeds)?;
        let key = format!("verify-{source}-{id}");
        if self.log.has(&key) {
            let check: Check = self.log.get(&key)?;
            if check.demo != demo || !check.runs.iter().map(|r| r.seed).eq(seeds.iter().copied()) {
                return Err("a different replay is already recorded for this plan".into());
            }
            return Ok(check);
        }
        let runs = seeds
            .iter()
            .map(|&seed| demo.replay(&self.plan.game, seed))
            .collect::<Result<_, _>>()?;
        let check = Check {
            plan: id.into(),
            source: source.into(),
            demo,
            runs,
        };
        self.log.put(&key, &check)?;
        Ok(check)
    }

    pub fn manual(&mut self, id: &str, path: &Path) -> Result<(), String> {
        if !self
            .log
            .records
            .iter()
            .any(|(k, p)| k.starts_with("pool-") && p.get(id).is_some())
        {
            return Err(format!("unknown plan {id}, see study report {}", self.name));
        }
        let file: File = toml::from_str(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        if self
            .plan
            .exploration
            .iter()
            .chain(&self.plan.validation)
            .chain(&self.plan.replacements)
            .any(|seed| file.seeds.contains(seed))
        {
            return Err("solo seeds must be separate from scheduled Arena deals".into());
        }
        let check = self.record(id, "manual", file.demo, &file.seeds)?;
        println!("{id} — {}", check.summary());
        for r in check.runs {
            println!(
                "Seed {} · {} · turn {} · {} VP — {}",
                r.seed, r.status, r.turn, r.vp, r.reason
            );
        }
        Ok(())
    }

    pub fn verify_candidates(
        &mut self,
        pool: &BTreeMap<String, Candidate>,
    ) -> Result<String, String> {
        let Some(seeds) = &self.plan.spec.verification_seeds else {
            return Ok(String::new());
        };
        let mut evidence = BTreeMap::new();
        for (id, candidate) in pool {
            if let Some((_, answer)) = self.origin(candidate)
                && !answer["demo"].is_null()
            {
                let demo: Demo =
                    serde_json::from_value(answer["demo"].clone()).map_err(|e| e.to_string())?;
                let check = self.record(id, "model", demo, seeds)?;
                evidence.insert(id, check.summary());
            }
        }
        Ok(format!(
            "Solo checks of fixed scripts against idle opponents. Blocked draws are inconclusive. Missing scripts are untested. These are feasibility checks only. {}",
            json!(evidence)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_finished_game_meeting_both_bounds_verifies_the_claim() {
        let game = NewGame {
            players: 2,
            kingdom: vec!["Poor House".into()],
            colonies: Some(false),
            shelters: Some(false),
            ..Default::default()
        };
        let mut demo = Demo {
            by_turn: 44,
            min_vp: 1,
            blocks: [
                (16, "buy Copper; next"),
                (8, "treasures; buy Estate; next"),
                (10, "treasures; buy Poor House; next"),
                (9, "buy Curse; next"),
            ]
            .into_iter()
            .map(|(repeat, s)| Block {
                steps: s.into(),
                repeat,
            })
            .collect(),
        };
        assert_eq!(demo.replay(&game, 1).unwrap().status, "unfinished");
        demo.blocks.push(Block {
            repeat: 1,
            steps: "buy Curse".into(),
        });
        let run = demo.replay(&game, 1).unwrap();
        assert_eq!((run.status.as_str(), run.turn, run.vp), ("met", 44, 1));
        demo.by_turn -= 1;
        assert_eq!(demo.replay(&game, 1).unwrap().status, "missed");
        demo.by_turn += 1;
        demo.min_vp += 1;
        assert_eq!(demo.replay(&game, 1).unwrap().status, "missed");
    }

    #[test]
    fn rejects_unbounded_scripts_and_duplicate_deals() {
        assert!(validate_seeds(&[1, 1]).is_err());
        assert!(validate_seeds(&[]).is_err());
        for steps in [
            "buy Copper x999999999".into(),
            "next;".repeat(17),
            ";;;".into(),
        ] {
            let demo = Demo {
                by_turn: 1,
                min_vp: 0,
                blocks: vec![Block { repeat: 32, steps }],
            };
            assert!(demo.script().is_err());
        }
    }
}
