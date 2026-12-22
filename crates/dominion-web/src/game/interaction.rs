//! Where on the table each option of a decision is answered: the hand, the play area,
//! a pile, a landscape, the choice tray or a button. Every option lands in exactly one
//! [`Target`]; whatever the board can't place falls back to the tray or a button.

use super::board::PileAt;
use crate::cards::CardDb;
use dominion_protocol::{AgentDecision, AgentOption, AgentView, Answer, DecisionGroup};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Interaction {
    pub min: u32,
    pub max: u32,
    pub ordered: bool,
    pub name_any: bool,
    /// Every option index is in exactly one target, in the order of their first option.
    pub targets: Vec<Target>,
    /// The `play` options of Treasures in a Buy phase `turn` decision, which "Play
    /// Treasures" answers with one at a time.
    pub treasures: Vec<u32>,
    /// The Ways in the game, when answering may play an Action card: a target that
    /// [`takes_way`](Target::takes_way) is played with one of them or as itself, and the
    /// Way question isn't asked after.
    pub ways: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub place: Place,
    /// Interchangeable options: the copies of one card in one zone, or a single option.
    pub options: Vec<u32>,
    pub label: String,
    pub action: String,
    pub card: Option<String>,
    pub zone: Option<String>,
    /// For [`Place::Supply`], the pile.
    pub pile: Option<PileAt>,
    /// Answering plays this Action card, which may use a Way.
    pub takes_way: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// A stack in the hand shown at the bottom.
    Hand,
    /// A stack in the deciding seat's play area.
    InPlay,
    /// A Supply or non-Supply pile on the board.
    Supply,
    /// A landscape or public setup card beside the kingdom.
    Landscape,
    /// A card (or card back) in the choice tray above the hand.
    Tray,
    /// A labelled button in the row above the status bar.
    Button,
    /// A triggered ability of a card, as a button in the column at the right.
    Ability,
}

impl Interaction {
    /// The target holding option `index`.
    pub fn target_of(&self, index: u32) -> Option<&Target> {
        self.targets.iter().find(|t| t.options.contains(&index))
    }

    pub fn at(&self, place: Place) -> impl Iterator<Item = &Target> {
        self.targets.iter().filter(move |t| t.place == place)
    }
}

/// The two engine answers behind Torturer's hand selection and Curse button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TorturerChoice {
    pub discard: Answer,
    pub curse: Answer,
}

pub(crate) fn torturer_choice(
    view: &AgentView,
    decision: &AgentDecision,
) -> Option<(AgentDecision, TorturerChoice)> {
    let hand = &view.you.as_ref()?.hand;
    let [discard, curse] = decision.options.as_slice() else {
        return None;
    };
    if decision.source.as_deref() != Some("Torturer")
        || decision.purpose != "either"
        || view.seat != decision.player
        || hand.unknown != 0
        || discard.action != "mode"
        || discard.value != Some(0)
        || curse.action != "mode"
        || curse.value != Some(1)
    {
        return None;
    }
    let count = hand.count.min(2);
    let prompt = super::wording::torturer_prompt(count);
    let options = hand
        .known
        .iter()
        .flat_map(|(card, &copies)| std::iter::repeat_n(card, copies as usize))
        .enumerate()
        .map(|(index, card)| AgentOption {
            index: index as u32,
            group: 0,
            action: "select".into(),
            label: card.clone(),
            card: Some(card.clone()),
            zone: Some("hand".into()),
            cost: None,
            value: None,
            player: None,
        })
        .collect();
    Some((
        AgentDecision {
            prompt: prompt.clone(),
            kind: "cards".into(),
            purpose: "discard".into(),
            min: Some(count),
            max: Some(count),
            groups: vec![DecisionGroup {
                group: 0,
                kind: "cards".into(),
                prompt,
                min: count,
                max: count,
            }],
            alternatives: vec![],
            options,
            ..decision.clone()
        },
        TorturerChoice {
            discard: Answer::indices(&decision.id, vec![discard.index]),
            curse: Answer::indices(&decision.id, vec![curse.index]),
        },
    ))
}

/// The visible pile whose top card is `card`.
fn pile_of(view: &AgentView, card: &str) -> Option<PileAt> {
    PileAt::all(view)
        .find(|(_, p)| !p.hidden && p.top.as_deref().unwrap_or(&p.card) == card)
        .map(|(at, _)| at)
}

fn is_action(cards: &CardDb, card: &str) -> bool {
    cards
        .get(card)
        .is_some_and(|c| c.types.iter().any(|t| t == "Action"))
}

fn is_treasure(cards: &CardDb, card: &str) -> bool {
    cards
        .get(card)
        .is_some_and(|c| c.types.iter().any(|t| t == "Treasure"))
}

/// What options share to be interchangeable: place, action, card, zone and, in the
/// tray, label.
type JoinKey = (Place, String, Option<String>, Option<String>, String);

pub(super) fn hand_deck_order(d: &AgentDecision) -> bool {
    d.ordered
        && d.purpose == "top-deck"
        && d.min == Some(d.options.len() as u32)
        && d.options.iter().all(|o| o.zone.as_deref() == Some("hand"))
}

pub fn interaction(view: &AgentView, d: &AgentDecision, cards: &CardDb) -> Interaction {
    let you = view.you.as_ref();
    let hand_deck_order = hand_deck_order(d);
    let held = |zone: &str, card: &str| -> u32 {
        let z = match zone {
            "hand" => you.map(|y| &y.hand),
            "inPlay" => you.map(|y| &y.in_play),
            _ => None,
        };
        z.and_then(|z| z.known.get(card)).copied().unwrap_or(0)
    };
    let zoned = |o: &AgentOption, zone: &str| -> Option<String> {
        let ok = match zone {
            "hand" => matches!(o.action.as_str(), "play" | "select"),
            _ => o.action == "select",
        };
        (ok && o.zone.as_deref() == Some(zone))
            .then(|| o.card.clone())
            .flatten()
    };
    let mut wanted: BTreeMap<(&str, String, &str), u32> = BTreeMap::new();
    for o in &d.options {
        for zone in ["hand", "inPlay"] {
            if let Some(card) = zoned(o, zone) {
                *wanted.entry((o.action.as_str(), card, zone)).or_default() += 1;
            }
        }
    }
    let naming = |card: &str| {
        d.options
            .iter()
            .filter(|o| o.card.as_deref() == Some(card))
            .count()
    };
    let beside_kingdom = |o: &AgentOption, card: &str| {
        if view.landscapes.iter().any(|l| l.card == card) {
            return o.action == "buy-landscape"
                || (matches!(o.action.as_str(), "select" | "trigger") && naming(card) == 1);
        }
        o.action == "select"
            && naming(card) == 1
            && super::board::setup_set_asides(view).any(|(source, set_aside)| {
                set_aside == card
                    && (d.source.as_deref() == Some(source)
                        || (d.source.is_none() && o.zone.as_deref() == Some("pile")))
            })
    };

    let ways: Vec<String> = if super::wording::may_ask_way(d) {
        view.landscapes
            .iter()
            .filter(|l| l.kind == "way")
            .map(|l| l.card.clone())
            .collect()
    } else {
        vec![]
    };
    let takes_way = |o: &AgentOption| {
        !ways.is_empty()
            && (o.action == "play" || (o.action == "select" && d.purpose == "play"))
            && o.card.as_deref().is_some_and(|c| is_action(cards, c))
    };

    // The card a yes-or-no question's Yes is answered on, where it is.
    let on_card = super::wording::yes_on_card(d).and_then(|(card, _)| {
        if held("hand", card) > 0 {
            Some((card, Place::Hand, Some("hand"), None))
        } else if held("inPlay", card) > 0 {
            Some((card, Place::InPlay, Some("inPlay"), None))
        } else {
            pile_of(view, card).map(|p| (card, Place::Supply, None, Some(p)))
        }
    });

    let mut targets: Vec<Target> = vec![];
    // Targets that more options may join, by what they share.
    let mut joinable: BTreeMap<JoinKey, usize> = BTreeMap::new();
    for o in &d.options {
        if o.action == "yes"
            && let Some((card, place, zone, pile)) = on_card
        {
            targets.push(Target {
                place,
                options: vec![o.index],
                label: o.label.clone(),
                action: o.action.clone(),
                card: Some(card.into()),
                zone: zone.map(Into::into),
                pile,
                takes_way: false,
            });
            continue;
        }
        let mut place = Place::Button;
        let mut pile = None;
        let mut join = false;
        let placed_in_zone = ["hand", "inPlay"].into_iter().find_map(|zone| {
            let card = zoned(o, zone)?;
            let n = wanted[&(o.action.as_str(), card.clone(), zone)];
            (held(zone, &card) >= n).then_some(zone)
        });
        if hand_deck_order {
            place = Place::Tray;
        } else if let Some(zone) = placed_in_zone {
            place = if zone == "hand" {
                Place::Hand
            } else {
                Place::InPlay
            };
            join = true;
        } else if let (Some(card), "buy" | "pile" | "name") = (&o.card, o.action.as_str())
            && let Some(p) = pile_of(view, card)
        {
            place = Place::Supply;
            pile = Some(p);
        } else if let Some(card) = &o.card
            && beside_kingdom(o, card)
        {
            place = Place::Landscape;
        } else if o.action == "trigger" && o.card.is_some() {
            place = Place::Ability;
        } else if o.card.is_some() {
            place = Place::Tray;
            join = true;
        } else if o.zone.is_some() {
            place = Place::Tray;
        }
        let key = (
            place,
            o.action.clone(),
            o.card.clone(),
            o.zone.clone(),
            if place == Place::Tray {
                o.label.clone()
            } else {
                String::new()
            },
        );
        if join && let Some(&t) = joinable.get(&key) {
            targets[t].options.push(o.index);
            continue;
        }
        if join {
            joinable.insert(key, targets.len());
        }
        targets.push(Target {
            place,
            options: vec![o.index],
            label: super::wording::option_label(d, o, &view.notes),
            action: o.action.clone(),
            card: o.card.clone(),
            zone: o.zone.clone(),
            pile,
            takes_way: takes_way(o),
        });
    }

    let treasures = if d.kind == "turn" && d.phase.as_deref() == Some("buy") {
        d.options
            .iter()
            .filter(|o| {
                o.action == "play" && o.card.as_deref().is_some_and(|c| is_treasure(cards, c))
            })
            .map(|o| o.index)
            .collect()
    } else {
        vec![]
    };
    Interaction {
        min: d.min.unwrap_or(1),
        max: d.max.unwrap_or(1),
        ordered: d.ordered,
        name_any: d.name_any,
        targets,
        treasures,
        ways,
    }
}

/// "Autoplay Treasures" (or the "All" chip on a hand stack): a run of answers, each
/// playing one Treasure (or one copy of the card), for as long as the seat that started
/// it is asked for a move in the same phase with one left. It plays only what was
/// offered when it started: not the cards a Figurine draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreasureRun {
    seat: u8,
    phase: String,
    card: Option<String>,
    /// How many copies of each card it may still play.
    left: Vec<(String, u32)>,
}

impl TreasureRun {
    /// A run from this view, if its decision offers Treasures to play.
    pub fn start(view: &AgentView, cards: &CardDb) -> Option<TreasureRun> {
        TreasureRun::begin(view, cards, None)
    }

    /// A run playing every copy of `card` in the hand.
    pub fn start_card(view: &AgentView, cards: &CardDb, card: &str) -> Option<TreasureRun> {
        TreasureRun::begin(view, cards, Some(card.to_string()))
    }

    fn begin(view: &AgentView, cards: &CardDb, card: Option<String>) -> Option<TreasureRun> {
        let mut run = TreasureRun {
            seat: view.seat?,
            phase: view.decision.as_ref()?.phase.clone()?,
            card,
            left: vec![],
        };
        for o in run.offered(view, cards) {
            let name = o.card.clone()?;
            match run.left.iter_mut().find(|(n, _)| *n == name) {
                Some((_, n)) => *n += 1,
                None => run.left.push((name, 1)),
            }
        }
        (!run.left.is_empty()).then_some(run)
    }

    /// The options of the view's decision the run would play, ignoring what it has left:
    /// none when the view is another seat's or its decision isn't a move in the run's
    /// phase (a card asked something, or the phase ended).
    fn offered<'a>(&self, view: &'a AgentView, cards: &CardDb) -> Vec<&'a AgentOption> {
        let Some(d) = view.decision.as_ref() else {
            return vec![];
        };
        if view.seat != Some(self.seat)
            || d.kind != "turn"
            || d.phase.as_deref() != Some(self.phase.as_str())
        {
            return vec![];
        }
        match &self.card {
            None => interaction(view, d, cards)
                .treasures
                .iter()
                .filter_map(|&i| d.options.iter().find(|o| o.index == i))
                .collect(),
            Some(card) => d
                .options
                .iter()
                .filter(|o| {
                    o.action == "play"
                        && o.zone.as_deref() == Some("hand")
                        && o.card.as_deref() == Some(card)
                })
                .collect(),
        }
    }

    fn pick<'a>(&self, view: &'a AgentView, cards: &CardDb) -> Option<&'a AgentOption> {
        self.offered(view, cards).into_iter().find(|o| {
            self.left
                .iter()
                .any(|(n, k)| *k > 0 && o.card.as_deref() == Some(n))
        })
    }

    /// The answer to send next, or none when the run is over.
    pub fn next(&self, view: &AgentView, cards: &CardDb) -> Option<Answer> {
        self.clone().take(view, cards)
    }

    /// [`TreasureRun::next`], counting the card it plays as played.
    pub fn take(&mut self, view: &AgentView, cards: &CardDb) -> Option<Answer> {
        let o = self.pick(view, cards)?;
        if let Some((_, k)) = self
            .left
            .iter_mut()
            .find(|(n, _)| o.card.as_deref() == Some(n))
        {
            *k -= 1;
        }
        Some(Answer::indices(
            view.decision.as_ref()?.id.clone(),
            vec![o.index],
        ))
    }
}

/// What clicking a target does, as dominion.games colours a card's border for it: `play`,
/// `buy`, `trash`, `discard`, `name`, `reveal`, `pass`, `react` or `exile`.
pub fn tone(d: &AgentDecision, t: &Target) -> &'static str {
    match t.action.as_str() {
        "play" => return "play",
        "buy" | "buy-landscape" => return "buy",
        _ => {}
    }
    if d.ordered {
        // Cards to put in order: dominion.games marks only their places.
        return "";
    }
    match d.purpose.as_str() {
        "trash" => "trash",
        "exile" => "exile",
        "reveal" => "reveal",
        "reaction" | "trigger" => "react",
        "pass" => "pass",
        "name" => "name",
        "play" | "gain" | "turn" => "play",
        // A pile for a token: dominion.games marks it only with its plus.
        "other" if t.place == Place::Supply => "",
        _ => "discard",
    }
}

/// The image marking a picked card, by its [`tone`].
pub fn cross(tone: &str) -> Option<&'static str> {
    Some(match tone {
        "play" => "green-cross",
        "trash" => "red-cross",
        "discard" | "name" => "yellow-cross",
        "reveal" => "blue-cross",
        "pass" => "light-blue-cross",
        "exile" => "dark-red-cross",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Selection;
    use dominion_agent::Table;
    use dominion_engine::{Card, GameConfig, PlayerId};

    #[test]
    fn torturer_selection_allows_both_copies_and_handles_short_hands() {
        let table = Table::new(
            "torturer",
            GameConfig::new(2, vec![Card::Torturer], 1),
            vec![],
        )
        .unwrap();
        let mut view = table.view(PlayerId(0));
        let mut decision = view.decision.clone().unwrap();
        decision.kind = "choose".into();
        decision.purpose = "either".into();
        decision.source = Some("Torturer".into());
        decision.options.truncate(2);
        for (o, value) in decision.options.iter_mut().zip([0, 1]) {
            o.action = "mode".into();
            o.value = Some(value);
        }
        let discards = decision.options[0].index;
        let curse = decision.options[1].index;
        for copies in 0..=3 {
            let hand = &mut view.you.as_mut().unwrap().hand;
            hand.count = copies;
            hand.known.clear();
            if copies > 0 {
                hand.known.insert("Copper".into(), copies);
            }
            let (shown, choice) = torturer_choice(&view, &decision).unwrap();
            assert_eq!(
                choice.discard,
                Answer::indices(&decision.id, vec![discards])
            );
            assert_eq!(choice.curse, Answer::indices(&decision.id, vec![curse]));
            let inter = interaction(&view, &shown, &CardDb::default());
            let count = copies.min(2) as usize;
            let mut picks = Selection::default();
            if copies > 0 {
                let target = inter.at(Place::Hand).next().unwrap();
                for _ in 0..count {
                    assert!(!picks.is_legal(&shown));
                    assert!(picks.click(&shown, &target.options));
                }
            }
            assert!(picks.is_legal(&shown));
        }
    }
}
