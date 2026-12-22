//! Selecting alternatives from complete, private rankings.
use rand::{SeedableRng, seq::SliceRandom};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rule {
    Dictator { decider: String },
    Voting { voters: Vec<String>, quorum: usize },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Selection {
    pub chosen: Vec<String>,
    pub ties: Vec<Vec<String>>,
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum Failure {
    #[error("not enough distinct candidates")]
    Converged,
    #[error("only {received} valid responses, need {required}")]
    Quorum { received: usize, required: usize },
    #[error("invalid ballot from {0}")]
    Invalid(String),
}

impl Rule {
    pub fn panel(&self) -> &[String] {
        match self {
            Self::Dictator { decider } => std::slice::from_ref(decider),
            Self::Voting { voters, .. } => voters,
        }
    }

    pub fn quorum(&self) -> usize {
        match self {
            Self::Dictator { .. } => 1,
            Self::Voting { quorum, .. } => *quorum,
        }
    }

    pub fn valid(&self, ids: &[String], needed: usize, ranking: &[String]) -> bool {
        let count = match self {
            Self::Dictator { .. } => needed,
            Self::Voting { .. } => ids.len(),
        };
        ranking.len() == count
            && ranking.iter().collect::<BTreeSet<_>>().len() == count
            && ranking.iter().all(|id| ids.contains(id))
    }

    pub fn select(
        &self,
        ids: &[String],
        needed: usize,
        ballots: &BTreeMap<String, Vec<String>>,
        seed: u64,
    ) -> Result<Selection, Failure> {
        if ids.len() < needed || ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
            return Err(Failure::Converged);
        }
        let mut result = Selection {
            chosen: vec![],
            ties: vec![],
        };
        if ids.len() == 1 && needed == 1 {
            result.chosen = ids.to_vec();
            return Ok(result);
        }
        for (who, ranking) in ballots {
            if !self.panel().contains(who) || !self.valid(ids, needed, ranking) {
                return Err(Failure::Invalid(who.clone()));
            }
        }
        if ballots.len() < self.quorum() || ballots.is_empty() {
            return Err(Failure::Quorum {
                received: ballots.len(),
                required: self.quorum(),
            });
        }
        if let Self::Dictator { decider } = self {
            result.chosen = ballots[decider].clone();
            return Ok(result);
        }
        let mut order = ids.to_vec();
        order.shuffle(&mut ChaCha8Rng::seed_from_u64(seed));
        for _ in 0..needed {
            let mut live = order.clone();
            loop {
                let mut votes = vec![0; live.len()];
                for ballot in ballots.values() {
                    let index = ballot
                        .iter()
                        .find_map(|id| live.iter().position(|c| c == id))
                        .unwrap();
                    votes[index] += 1;
                }
                if let Some(index) = votes.iter().position(|n| 2 * n > ballots.len()) {
                    let winner = live.remove(index);
                    order.retain(|id| *id != winner);
                    result.chosen.push(winner);
                    break;
                }
                let low = votes.iter().min().unwrap();
                let tied: Vec<_> = live
                    .iter()
                    .zip(&votes)
                    .filter(|(_, n)| *n == low)
                    .map(|(id, _)| id.clone())
                    .collect();
                // Eliminate the last tied candidate in the seeded order.
                live.retain(|id| Some(id) != tied.last());
                if tied.len() > 1 {
                    result.ties.push(tied);
                }
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ids(s: &str) -> Vec<String> {
        s.chars().map(|c| c.to_string()).collect()
    }

    #[test]
    fn transfers_votes_then_runs_again_without_the_winner() {
        let rule = Rule::Voting {
            voters: ids("12345"),
            quorum: 3,
        };
        let votes = ["ABC", "ABC", "BAC", "BCA", "CBA"]
            .into_iter()
            .enumerate()
            .map(|(i, s)| ((i + 1).to_string(), ids(s)))
            .collect();
        let pick = |n| rule.select(&ids("ABC"), n, &votes, 1).unwrap();
        assert_eq!(pick(1).chosen, ids("B"));
        assert_eq!(pick(2).chosen, ids("BA"));
    }

    #[test]
    fn incomplete_duplicate_and_foreign_rankings_cannot_count_toward_quorum() {
        let rule = Rule::Voting {
            voters: ids("12"),
            quorum: 2,
        };
        for bad in ["A", "AA", "AC"] {
            assert!(!rule.valid(&ids("AB"), 1, &ids(bad)));
        }
        let mut votes = BTreeMap::from([("1".into(), ids("AB"))]);
        assert!(matches!(
            rule.select(&ids("AB"), 1, &votes, 0),
            Err(Failure::Quorum { .. })
        ));
        votes.insert("2".into(), ids("BA"));
        let pick = rule.select(&ids("AB"), 1, &votes, 4).unwrap();
        assert_eq!(pick.ties.len(), 1);
        assert_eq!(pick, rule.select(&ids("AB"), 1, &votes, 4).unwrap());
    }

    #[test]
    fn decider_must_name_enough_distinct_choices() {
        let rule = Rule::Dictator {
            decider: "chair".into(),
        };
        let votes = BTreeMap::from([("chair".into(), ids("CA"))]);
        assert_eq!(
            rule.select(&ids("ABC"), 2, &votes, 0).unwrap().chosen,
            ids("CA")
        );
        assert_eq!(
            rule.select(&ids("A"), 2, &votes, 0),
            Err(Failure::Converged)
        );
        assert_eq!(
            rule.select(&ids("A"), 1, &BTreeMap::new(), 0)
                .unwrap()
                .chosen,
            ids("A")
        );
    }
}
