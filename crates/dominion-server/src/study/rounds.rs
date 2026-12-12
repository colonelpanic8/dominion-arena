use super::{
    Study,
    deliberation::{Rule, Selection},
    games::Pair,
    remote::Remote,
    research::{self, text},
};
use rand::{Rng, SeedableRng, seq::SliceRandom};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub brief: String,
    pub prediction: String,
    #[serde(default)]
    pub assumption: String,
    #[serde(default)]
    pub response: String,
    pub parent: Option<String>,
}
type Pool = BTreeMap<String, Candidate>;

const PLAN: &str = "Write a stand-alone player brief with 4/3 and 5/2 openings, target quantities, priorities and a concrete finishing turn. In response, specify one observable opponent signal, what to change, and when it is too late to pivot. The player sees only brief and response. No author, plan IDs or hidden opponent information in either. Name one load-bearing assumption and predict an observable milestone that would disprove it if missed. Set parent to the previous plan ID for a revision, otherwise null.";

impl Candidate {
    pub fn instructions(&self) -> String {
        if self.response.is_empty() {
            return self.brief.trim().into();
        }
        format!(
            "{}\nOpponent response — {}",
            self.brief.trim(),
            self.response.trim()
        )
    }

    pub(super) fn valid(value: &Value, known: &Pool) -> bool {
        text(&value["brief"])
            && text(&value["prediction"])
            && text(&value["assumption"])
            && text(&value["response"])
            && (value["demo"].is_null()
                || serde_json::from_value::<super::verify::Demo>(value["demo"].clone()).is_ok())
            && value
                .get("parent")
                .filter(|v| !v.is_null())
                .is_none_or(|v| v.as_str().is_some_and(|id| known.contains_key(id)))
    }
}

fn distinct(pool: &Pool, brief: &str, response: &str) -> bool {
    let normalize = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let normalized = normalize(brief);
    pool.values()
        .all(|p| normalize(&p.brief) != normalized || normalize(&p.response) != normalize(response))
}

fn insert(pool: &mut Pool, value: Value, rng: &mut ChaCha8Rng) -> Result<(), String> {
    let entry: Candidate = serde_json::from_value(value).map_err(|e| e.to_string())?;
    if distinct(pool, &entry.brief, &entry.response) {
        loop {
            let label = format!("P{:08x}", rng.random::<u32>());
            if let std::collections::btree_map::Entry::Vacant(slot) = pool.entry(label) {
                slot.insert(entry);
                break;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Outcome {
    pub plans: [String; 2],
    pub pairs: Vec<Pair>,
    pub leader: String,
    pub tied: bool,
    pub reviews: Vec<Value>,
}

impl<R: Remote> Study<'_, R> {
    async fn proposals(
        &mut self,
        round: usize,
        mut pool: Pool,
        context: &str,
    ) -> Result<Pool, String> {
        let key = format!("pool-{round}");
        if self.log.has(&key) {
            return self.log.get(&key);
        }
        let mut rng = ChaCha8Rng::seed_from_u64(self.plan.deliberation_seed);
        rng.set_stream(round as u64);
        let verify = self.plan.spec.verification_seeds.is_some();
        let demo = if verify { super::verify::PROMPT } else { "" };
        let mut proposals = vec![];
        let prompt = format!(
            "{context}\nIndependently propose your strongest strategy. After a result, try to beat the leader by attacking an assumption that the games left open. {PLAN} {demo}"
        );
        for id in &self.plan.spec.participants.propose {
            let v = self
                .ask(
                    &format!("proposal-{round}"),
                    id,
                    &prompt,
                    research::proposal(verify),
                    |v| Candidate::valid(v, &pool),
                )
                .await?
                .ok_or_else(|| format!("missing proposal from {id}, resume to retry"))?;
            proposals.push(v);
        }
        for v in proposals {
            insert(&mut pool, v, &mut rng)?;
        }
        let mut objections = vec![];
        let focus = self.plan.spec.critique_focus.as_deref().unwrap_or_default();
        let prompt = format!(
            "{context}\nAnonymized candidates {}. Find a shared assumption that could make every candidate wrong. Work backwards from a faster winning turn, checking the card counts and legal sequence. Submit a genuinely different counterplan attacking that assumption, or null only if none is credible. {focus} {PLAN} {demo}",
            json!(pool)
        );
        for id in &self.plan.spec.participants.critique {
            let v = self
                .ask(
                    &format!("critique-{round}"),
                    id,
                    &prompt,
                    research::critique(verify),
                    |v| {
                        text(&v["objection"])
                            && v.get("alternative")
                                .filter(|a| !a.is_null())
                                .is_none_or(|a| Candidate::valid(a, &pool))
                    },
                )
                .await?
                .ok_or_else(|| format!("missing critique from {id}, resume to retry"))?;
            objections.push(v);
        }
        for v in &objections {
            if let Some(alt) = v.get("alternative").filter(|a| !a.is_null()) {
                insert(&mut pool, alt.clone(), &mut rng)?;
            }
        }
        if pool.len() < 2 {
            let id = &self.plan.spec.participants.propose[0];
            let prompt = format!(
                "The group converged on {}. Provide a distinct opposing strategy with a full brief and prediction. {PLAN} {demo}",
                json!(pool)
            );
            if let Some(v) = self
                .ask(
                    &format!("counter-{round}"),
                    id,
                    &prompt,
                    research::proposal(verify),
                    |v| {
                        Candidate::valid(v, &pool)
                            && distinct(
                                &pool,
                                v["brief"].as_str().unwrap(),
                                v["response"].as_str().unwrap(),
                            )
                    },
                )
                .await?
            {
                insert(&mut pool, v, &mut rng)?;
            }
            if pool.len() < 2 {
                return Err("no distinct counterplan, resume for another attempt".into());
            }
        }
        self.log.put(&key, &pool)?;
        Ok(pool)
    }

    async fn choose(
        &mut self,
        round: usize,
        pool: &Pool,
        past: &[Outcome],
        validation: bool,
        context: &str,
    ) -> Result<Selection, String> {
        let key = format!("selection-{round}");
        if self.log.has(&key) {
            return self.log.get(&key);
        }
        let rule = &self.plan.spec.decision;
        let leader = past.last().map(|o| &o.leader);
        let tested: BTreeSet<_> = past.iter().flat_map(|o| o.plans.iter()).collect();
        let eligible: BTreeMap<_, _> = pool
            .iter()
            .filter(|(id, _)| Some(*id) != leader && (!validation || tested.contains(id)))
            .collect();
        let ids: Vec<_> = eligible.keys().copied().cloned().collect();
        let needed = if leader.is_some() { 1 } else { 2 };
        let seed = self.plan.deliberation_seed.wrapping_add(round as u64);
        let mut ballots = BTreeMap::new();
        if ids.len() > 1 {
            let (count, task) = match rule {
                Rule::Dictator { .. } => (
                    needed,
                    format!("Choose exactly {needed} distinct eligible IDs in priority order."),
                ),
                Rule::Voting { .. } => (
                    ids.len(),
                    "Privately rank ALL eligible IDs best first, including any of your own.".into(),
                ),
            };
            let objective = if validation {
                "Choose the most dangerous previously tested rival for held-out validation."
            } else {
                "Prefer the strongest plan and a credible challenge that could disprove its key assumption. Favor testing an overlooked idea over two variants of the same bet."
            };
            let mut objections: Vec<_> = self
                .log
                .records
                .iter()
                .filter(|(k, _)| k.starts_with(&format!("answer-critique-{round}-")))
                .map(|(_, v)| v["objection"].clone())
                .collect();
            objections.shuffle(&mut ChaCha8Rng::seed_from_u64(seed));
            let prompt = format!(
                "{context}\n{objective} {task} Explain why and address the strongest objection. Eligible plans {}. Objections {}.",
                json!(eligible),
                json!(objections)
            );
            for id in rule.panel() {
                let answer = self
                    .ask(
                        &format!("vote-{round}"),
                        id,
                        &prompt,
                        research::ballot(&ids, count),
                        |v| {
                            text(&v["reason"])
                                && serde_json::from_value::<Vec<String>>(v["ranking"].clone())
                                    .is_ok_and(|ranking| rule.valid(&ids, needed, &ranking))
                        },
                    )
                    .await?;
                if let Some(v) = answer {
                    ballots.insert(
                        id.clone(),
                        serde_json::from_value(v["ranking"].clone()).map_err(|e| e.to_string())?,
                    );
                }
            }
        }
        let mut selection = rule
            .select(&ids, needed, &ballots, seed)
            .map_err(|e| format!("{e}, resume to retry"))?;
        if let Some(id) = leader {
            selection.chosen.insert(0, id.clone());
        }
        self.log.put(&key, &selection)?;
        Ok(selection)
    }

    pub async fn execute(&mut self) -> Result<(), String> {
        let spec = &self.plan.spec;
        let mut past: Vec<Outcome> = vec![];
        let mut pool = Pool::new();
        for round in 1..=spec.budget.rounds + 1 {
            let validation = round > spec.budget.rounds;
            let key = format!("outcome-{round}");
            if self.log.has(&key) {
                past.push(self.log.get(&key)?);
                if !validation {
                    pool = self.log.get(&format!("pool-{round}"))?;
                }
                continue;
            }
            let history: Vec<_> = past
                .iter()
                .map(|o| {
                    let points: usize =
                        o.pairs.iter().flat_map(|p| p.points).map(usize::from).sum();
                    json!({"plans": o.plans, "leader": o.leader, "tied": o.tied,
                    "first_plan_half_points": points, "games": o.pairs.len() * 2})
                })
                .collect();
            let feedback = past.last().map(|outcome| {
                if outcome.reviews.is_empty() {
                    self.digest(&outcome.pairs)
                } else {
                    json!(outcome.reviews)
                }
            });
            let context = format!(
                "Round {round}. Results {}. Latest evidence {}. Known plans {}.",
                json!(history),
                json!(feedback),
                json!(pool)
            );
            if !validation {
                pool = self.proposals(round, pool, &context).await?;
            }
            let checks = self.verify_candidates(&pool)?;
            let selection = self
                .choose(
                    round,
                    &pool,
                    &past,
                    validation,
                    &format!("{context} {checks}"),
                )
                .await?;
            let plans: [String; 2] = selection
                .chosen
                .try_into()
                .map_err(|_| "expected two plans")?;
            let instructions = plans.each_ref().map(|id| pool[id].instructions());
            let briefs = instructions.each_ref().map(String::as_str);
            if spec.pause_before_play && !self.log.has(&format!("pause-{round}")) {
                self.log.put(&format!("pause-{round}"), &true)?;
                println!("Paused before batch {round}. Inspect the report and resume to play.");
                return Ok(());
            }
            if !self.log.has(&format!("play-{round}")) {
                self.log.put(&format!("play-{round}"), &true)?;
            }
            let b = &spec.budget;
            let p = &spec.participants;
            let (players, per, seeds) = if validation {
                (
                    &p.validate,
                    b.validation_pairs_per_player,
                    &self.plan.validation[..],
                )
            } else {
                let n = p.play.len() * b.pairs_per_player_per_round;
                (
                    &p.play,
                    b.pairs_per_player_per_round,
                    &self.plan.exploration[(round - 1) * n..round * n],
                )
            };
            let mut pairs: Vec<Pair> = vec![];
            for (i, &seed) in seeds.iter().enumerate() {
                let record = format!("pair-{seed}");
                let pair = if self.log.has(&record) {
                    self.log.get(&record)?
                } else {
                    let pair = self
                        .pair(seed, &players[i / per], briefs, validation)
                        .await?;
                    self.log.put(&record, &pair)?;
                    pair
                };
                pairs.push(pair);
            }
            let score: usize = pairs.iter().flat_map(|p| p.points).map(usize::from).sum();
            let even = pairs.len() * 2;
            let leader = plans[usize::from(score < even)].clone();
            let mut reviews = vec![];
            let prompt = format!(
                "Review the completed batch. Plans in order {}. Game evidence {}. Use the finding to mark each prediction supported, contradicted or untested. Cite game and turn, distinguishing a triggered pivot, missed execution and a flawed assumption. Give one next test that could beat the leader. Seat numbers start at 0. Distinguish a tie or reversal from confirmation.",
                json!(plans.each_ref().map(|id| (id, &pool[id]))),
                self.digest(&pairs)
            );
            for id in &p.critique {
                let v = self
                    .ask(
                        &format!("review-{round}"),
                        id,
                        &prompt,
                        research::review(),
                        |v| text(&v["finding"]) && text(&v["next"]),
                    )
                    .await?
                    .ok_or_else(|| format!("missing review by {id}, resume to retry"))?;
                reviews.push(v);
            }
            let outcome = Outcome {
                plans,
                pairs,
                leader,
                tied: score == even,
                reviews,
            };
            self.log.put(&key, &outcome)?;
            past.push(outcome);
        }
        Ok(())
    }
}
