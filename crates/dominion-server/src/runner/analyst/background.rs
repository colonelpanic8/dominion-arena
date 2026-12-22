use super::{Advice, Note, Review, analyze};
use crate::runner::provider::AnalysisModel;
use dominion_protocol::transcript::EvaluationStatus;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use tokio::sync::watch;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Position {
    pub turn: u64,
    seat: u64,
    #[serde(rename = "activePlayer")]
    active_player: Option<u64>,
    buys: Option<u64>,
    coins: Option<u64>,
    scores: BTreeMap<u64, Option<i64>>,
    piles: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    players: BTreeMap<u64, PublicPlayer>,
    #[serde(rename = "recentPublicBuys")]
    recent_buys: Vec<PublicBuy>,
}

/// Publicly visible state for one seat (no private hand or hidden draw-pile order).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicPlayer {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    owned: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    owned_unknown: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    in_play: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    other_zones: BTreeMap<String, BTreeMap<String, u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tokens: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    projects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    artifacts: Vec<String>,
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

fn read_card_counts(val: &Value) -> BTreeMap<String, u64> {
    val.as_object()
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| v.as_u64().filter(|n| *n > 0).map(|n| (k.clone(), n)))
                .collect()
        })
        .unwrap_or_default()
}

fn read_strings(val: &Value) -> Vec<String> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Persistent mat zones safe to include as public strategy state (excludes transient
/// `looking`, face-down `setAside`, and private `nativeVillage`).
const PUBLIC_OTHER_ZONES: [&str; 3] = ["exile", "island", "tavern"];

fn read_public_player(p: &Value) -> PublicPlayer {
    let owned = read_card_counts(&p["owned"]["known"]);
    let owned_unknown = p["owned"]["unknown"].as_u64().unwrap_or(0);
    let in_play = read_card_counts(&p["inPlay"]["known"]);
    let other_zones = p["otherZones"]
        .as_object()
        .map(|zones| {
            zones
                .iter()
                .filter(|(zone, _)| PUBLIC_OTHER_ZONES.contains(&zone.as_str()))
                .filter_map(|(zone, zval)| {
                    let counts = read_card_counts(&zval["known"]);
                    (!counts.is_empty()).then_some((zone.clone(), counts))
                })
                .collect()
        })
        .unwrap_or_default();
    let tokens = p
        .get("tokens")
        .filter(|t| t.as_object().is_some_and(|o| !o.is_empty()))
        .cloned();
    let projects = read_strings(&p["projects"]);
    let artifacts = read_strings(&p["artifacts"]);
    PublicPlayer {
        owned,
        owned_unknown,
        in_play,
        other_zones,
        tokens,
        projects,
        artifacts,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct PublicBuy {
    seat: u64,
    card: String,
}

impl Position {
    pub fn read(view: &Value) -> Option<Self> {
        let player_views: Vec<&Value> = std::iter::once(&view["you"])
            .chain(view["opponents"].as_array()?.iter())
            .collect();
        let scores = player_views
            .iter()
            .map(|p| Some((p["index"].as_u64()?, p["vp"].as_i64())))
            .collect::<Option<BTreeMap<_, _>>>()?;
        let players = player_views
            .iter()
            .filter_map(|p| {
                let idx = p["index"].as_u64()?;
                let pub_p = read_public_player(p);
                (pub_p != PublicPlayer::default()).then_some((idx, pub_p))
            })
            .collect();
        Some(Self {
            turn: view["turn"]["number"].as_u64()?,
            seat: view["seat"].as_u64()?,
            active_player: view["turn"]["player"].as_u64(),
            buys: view["turn"]["buys"].as_u64(),
            coins: view["turn"]["coins"].as_u64(),
            recent_buys: recent_buys(&view["sinceLastDecision"]),
            scores,
            piles: view["supply"]
                .as_array()?
                .iter()
                .map(|p| Some((p["card"].as_str()?.to_owned(), p["count"].as_u64()?)))
                .collect::<Option<_>>()?,
            players,
        })
    }
    fn endgame_changed(&self, current: &Self) -> bool {
        self.piles
            .iter()
            .any(|(card, count)| current.piles.get(card).map(|v| v.min(&2)) != Some(count.min(&2)))
    }
    pub fn same_scores(&self, current: &Self) -> bool {
        self.scores == current.scores
    }
    pub fn still_relevant(&self, current: &Self) -> bool {
        self.seat == current.seat
            && (self.turn..=self.turn.saturating_add(1)).contains(&current.turn)
            && !self.endgame_changed(current)
    }
    fn due(&self, previous: Option<&Self>) -> bool {
        self.turn >= 5
            && previous.is_none_or(|p| {
                self.turn >= p.turn.saturating_add(4)
                    || (self.turn > p.turn && p.endgame_changed(self))
            })
    }
}

pub(super) fn strategic_decision(view: &Value) -> bool {
    view["turn"]["yourTurn"] == true
        && view["decision"]["options"]
            .as_array()
            .is_some_and(|options| {
                options
                    .iter()
                    .any(|o| matches!(o["action"].as_str(), Some("play" | "buy")))
            })
}

fn recent_buys(log: &Value) -> Vec<PublicBuy> {
    let mut buys: Vec<_> = log
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .flat_map(|e| {
            let Some(kind) = e["type"].as_str() else {
                return Vec::new();
            };
            if !matches!(
                kind,
                "bought" | "bought-landscape" | "official-buy" | "official-buy-and-gain"
            ) {
                return Vec::new();
            }
            let Some(seat) = e["player"].as_u64() else {
                return Vec::new();
            };
            let text = e["text"].as_str().unwrap_or("");
            let mut items = Vec::new();
            for (card, count) in
                dominion_agent::turns::entry_cards(kind, e["card"].as_str(), text, None)
            {
                for _ in 0..count {
                    items.push(PublicBuy {
                        seat,
                        card: card.clone(),
                    });
                }
            }
            items.reverse();
            items
        })
        .take(24)
        .collect();
    buys.reverse();
    buys
}

const STRATEGY_BRIEF: &str = "Reassess the strategy for position.seat using this public position (including each seat's public owned cards, tokens, mats, and active in-play cards). Explicitly check the opponent's fastest winning or ending route — including alt-VP, Landmarks, non-Buy gainers, Events/Ways, and 3-pile threats — and challenge the current plan if the opponent's line outraces it or exploits a stronger route. Current turn coins exclude unplayed Treasures. Attribute recent public buys to their seats. The list can be partial. Buying a card does not prove it is in play. VP can be unknown. You cannot see hands or available moves. Briefly explain the position, the main alternative and what would change the plan for spectators. Finish with STRATEGY NOTE: followed by at most 60 words of conditional strategic advice. Return only NO CHANGE if no update is worth the player's attention.";

/// Bounded cadence tracker for background strategy analyses.
///
/// Prevents two failure modes:
/// 1. Same-turn retries (which would collide on the `…-turn-N` archive directory).
/// 2. Unbounded retry loops when an analyst is slow (repeated `Stale`) or failing (`Err`).
#[derive(Clone, Debug, Default)]
struct Cadence {
    previous: Option<Position>,
    last_attempted_turn: Option<u64>,
    consecutive_stale: u8,
}

/// Allow at most one follow-up retry on a strictly later turn after a `Stale` drop.
const MAX_STALE_RETRIES: u8 = 1;

impl Cadence {
    fn should_run(&self, position: &Position) -> bool {
        if self
            .last_attempted_turn
            .is_some_and(|last| position.turn <= last)
        {
            return false;
        }
        position.due(self.previous.as_ref())
    }

    fn record_outcome(&mut self, position: Position, outcome: Option<EvaluationStatus>) {
        self.last_attempted_turn = Some(position.turn);
        match outcome {
            Some(EvaluationStatus::NotSent | EvaluationStatus::NoChange) => {
                self.previous = Some(position);
                self.consecutive_stale = 0;
            }
            Some(EvaluationStatus::Stale) => {
                if self.consecutive_stale < MAX_STALE_RETRIES {
                    self.consecutive_stale += 1;
                } else {
                    self.previous = Some(position);
                    self.consecutive_stale = 0;
                }
            }
            _ => {
                // Errors / NoReply consume the cadence so a failing model isn't hammered.
                self.previous = Some(position);
                self.consecutive_stale = 0;
            }
        }
    }
}

pub(super) async fn run(
    mut updates: watch::Receiver<Option<Position>>,
    advice: &Advice,
    game: &str,
    setup: &Value,
    model: &AnalysisModel,
    dir: &Path,
) {
    let mut cadence = Cadence::default();
    let mut last_note = advice.note_for(game);
    while updates.changed().await.is_ok() {
        let Some(position) = updates.borrow_and_update().clone() else {
            continue;
        };
        if !cadence.should_run(&position) {
            continue;
        }
        let prompt = json!({"setup":setup,"position":position,"previousAdvice":last_note});

        let logdir = dir.with_file_name(format!(
            "{}-turn-{}",
            dir.file_name().unwrap_or_default().to_string_lossy(),
            position.turn
        ));
        let review = Review::start(advice, Some(&position));
        let outcome = match analyze(model, &logdir, prompt, STRATEGY_BRIEF).await {
            Ok(answer) => {
                let delivery = if answer
                    .note
                    .as_deref()
                    .is_some_and(|n| n.trim_end_matches(['.', '!']).trim() == "NO CHANGE")
                {
                    EvaluationStatus::NoChange
                } else if updates
                    .borrow()
                    .as_ref()
                    .is_some_and(|p| position.still_relevant(p))
                {
                    EvaluationStatus::NotSent
                } else {
                    EvaluationStatus::Stale
                };
                review.finish(delivery, &answer.full, answer.usage);
                if delivery == EvaluationStatus::NotSent
                    && let Some(text) = answer.note
                {
                    last_note = Some(text.clone());
                    advice.publish(Note {
                        game: game.into(),
                        text,
                        position: Some(position.clone()),
                    });
                }
                Some(delivery)
            }
            Err(e) => {
                drop(review);
                eprintln!("dominion agents: strategy update for {game}: {e}");
                None
            }
        };
        cadence.record_outcome(position, outcome);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reserve_strategy_notes_for_the_players_own_play_or_buy() {
        let mut view = json!({"turn":{"yourTurn":false},"decision":{"options":[{"action":"buy"}]}});
        assert!(!strategic_decision(&view));
        view["turn"]["yourTurn"] = json!(true);
        assert!(strategic_decision(&view));
        view["decision"]["options"][0]["action"] = json!("select");
        assert!(!strategic_decision(&view));
    }

    #[test]
    fn only_public_purchases_reach_the_strategy_worker() {
        let buys = recent_buys(&json!([
            {"type":"official-draw","player":1,"card":"Secret"},
            {"type":"official-buy-and-gain","player":0,"card":"Search","text":"unused"},
            {"type":"official-buy-and-gain","player":0,"text":"YoSniper buys and gains 2 Encampment."},
            {"type":"official-buy","player":1,"card":"Amass","text":"SolDominion buys 1 Amass."},
            {"type":"bought","player":1,"card":"Riverboat","text":"Ben buys Riverboat"},
            {"type":"bought-landscape","player":0,"card":"Seaway","text":"Ann buys Seaway"},
            {"type":"gained","player":1,"card":"Riverboat","text":"Ben gains Riverboat"}
        ]));
        assert_eq!(
            serde_json::to_value(buys).unwrap(),
            json!([
                {"seat":0,"card":"Search"},
                {"seat":0,"card":"Encampment"},
                {"seat":0,"card":"Encampment"},
                {"seat":1,"card":"Amass"},
                {"seat":1,"card":"Riverboat"},
                {"seat":0,"card":"Seaway"}
            ])
        );
    }

    #[test]
    fn cadence_and_staleness_follow_turns_scores_and_piles() {
        let p = Position {
            recent_buys: Vec::new(),
            turn: 5,
            seat: 0,
            active_player: Some(0),
            buys: Some(1),
            coins: Some(0),
            scores: BTreeMap::from([(0, Some(3))]),
            piles: BTreeMap::from([("Province".into(), 3)]),
            players: BTreeMap::new(),
        };
        let mut next = p.clone();
        assert!(p.due(None));
        assert!(!next.due(Some(&p)));
        next.turn = 6;
        assert!(p.still_relevant(&next));
        assert!(p.same_scores(&next));
        assert!(!next.due(Some(&p)));
        // Score changes during greening no longer drop the note; same_scores flags the shift.
        next.scores.insert(0, Some(9));
        assert!(p.still_relevant(&next));
        assert!(!p.same_scores(&next));
        next.piles.insert("Province".into(), 1);
        assert!(!p.still_relevant(&next));
        assert!(next.due(Some(&p)));
        next = p.clone();
        next.turn = 9;
        assert!(next.due(Some(&p)));
        assert!(!p.still_relevant(&next));
    }

    #[test]
    fn stale_retries_are_bounded_and_never_repeat_same_turn() {
        let pos = |turn: u64| Position {
            recent_buys: Vec::new(),
            turn,
            seat: 0,
            active_player: Some(0),
            buys: Some(1),
            coins: Some(0),
            scores: BTreeMap::from([(0, Some(3))]),
            piles: BTreeMap::from([("Province".into(), 6)]),
            players: BTreeMap::new(),
        };
        let mut cadence = Cadence::default();
        assert!(cadence.should_run(&pos(5)));
        // First Stale on turn 5: must NOT retry on turn 5 (avoids archive dir collision),
        // but DOES allow a single retry on turn 6.
        cadence.record_outcome(pos(5), Some(EvaluationStatus::Stale));
        assert!(!cadence.should_run(&pos(5)));
        assert!(cadence.should_run(&pos(6)));
        // Second consecutive Stale on turn 6 consumes the cadence (no retry until turn 10).
        cadence.record_outcome(pos(6), Some(EvaluationStatus::Stale));
        assert!(!cadence.should_run(&pos(7)));
        assert!(!cadence.should_run(&pos(9)));
        assert!(cadence.should_run(&pos(10)));
        // Errors (None) also consume the cadence so a failing model isn't hammered.
        cadence.record_outcome(pos(10), None);
        assert!(!cadence.should_run(&pos(10)));
        assert!(!cadence.should_run(&pos(11)));
        assert!(cadence.should_run(&pos(14)));
    }

    #[test]
    fn public_player_state_excludes_hand_and_private_or_transient_zones() {
        let view = json!({
            "seat": 0,
            "turn": {"number": 9, "player": 0, "buys": 1, "coins": 0},
            "you": {
                "index": 0, "vp": 12,
                "hand": {"count": 5, "known": {"Province": 2}},
                "owned": {"known": {"Province": 2, "Wharf": 3}, "unknown": 0},
                "inPlay": {"known": {"Wharf": 1}},
                "otherZones": {
                    "exile": {"known": {"Province": 1}},
                    "looking": {"known": {"Silver": 1}},
                    "setAside": {"known": {"Gold": 1}},
                    "nativeVillage": {"known": {"Copper": 1}}
                },
                "tokens": {"villagers": 2}
            },
            "opponents": [{
                "index": 1, "vp": 18,
                "owned": {"known": {"Fairgrounds": 2, "Displace": 3}, "unknown": 1},
                "inPlay": {"known": {}},
                "otherZones": {"exile": {"known": {"Fairgrounds": 2}}}
            }],
            "supply": [{"card": "Province", "count": 4}],
            "sinceLastDecision": []
        });
        let pos = Position::read(&view).unwrap();
        let serialized = serde_json::to_value(&pos).unwrap();
        assert_eq!(serialized["players"]["0"]["owned"]["Wharf"], 3);
        assert_eq!(serialized["players"]["0"]["inPlay"]["Wharf"], 1);
        assert_eq!(serialized["players"]["0"]["tokens"]["villagers"], 2);
        assert_eq!(
            serialized["players"]["0"]["otherZones"]["exile"]["Province"],
            1
        );
        assert!(
            serialized["players"]["0"]["otherZones"]
                .get("looking")
                .is_none()
        );
        assert!(
            serialized["players"]["0"]["otherZones"]
                .get("setAside")
                .is_none()
        );
        assert!(
            serialized["players"]["0"]["otherZones"]
                .get("nativeVillage")
                .is_none()
        );
        assert_eq!(serialized["players"]["1"]["owned"]["Displace"], 3);
        assert_eq!(serialized["players"]["1"]["ownedUnknown"], 1);
        assert_eq!(
            serialized["players"]["1"]["otherZones"]["exile"]["Fairgrounds"],
            2
        );
        assert!(serialized["players"]["0"].get("hand").is_none());
    }
}
