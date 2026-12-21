//! Arcana: the cards previewed so far. The rest of the set's entries are names and types
//! only, and none of them is a Kingdom card yet.

use super::{CardFrame, Hook, SetRules};
use crate::decision::Purpose;
use crate::event::{Dest, Event};
use crate::frame::{Flow, Frame, Input};
use crate::game::{Mark, Phase, Zone};
use crate::setup;
use crate::trigger::{Occasion, Trigger};
use crate::{Card, CardId, Game, PlayerId, Types};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct State {
    /// A Province has been gained this game (Settlement).
    #[serde(default)]
    province_gained: bool,
    /// Each player's first gain of a Treasure this turn, by when it was gained (Geology).
    #[serde(default)]
    first_treasure: Vec<(PlayerId, Mark)>,
}

pub(crate) struct Rules;

const SURVEY_GAIN: u8 = 0;
const LAB_RATS_PLAY: u8 = 0;
const EFFECT: u8 = 0;

impl SetRules for Rules {
    fn run(g: &mut Game, f: &mut CardFrame, input: Input) -> Option<Flow> {
        Some(match (f.card, f.hook) {
            (Card::Survey, Hook::Ability(SURVEY_GAIN)) => survey_gain(g, f),
            (Card::LabRats, Hook::Ability(LAB_RATS_PLAY)) => lab_rats_play(g, f),
            (Card::Cairn | Card::Expertise, Hook::Ability(EFFECT)) => draw_once(f),
            (Card::Geology, Hook::Ability(EFFECT)) => geology(g, f),
            (_, Hook::Ability(_)) => return None,
            (Card::Settlement, _) => {
                if g.ext.arcana.province_gained {
                    g.add_actions(f.player, 1);
                }
                Flow::done()
            }
            (Card::Survey, _) => survey(g, f),
            (Card::LabRats, _) => lab_rats(g, f, input),
            (Card::Scribe, _) => {
                let gained = f.player == g.turn.player && !g.turn.gained.is_empty();
                if gained { draw_once(f) } else { Flow::done() }
            }
            (Card::WitchsApprentice, _) => witchs_apprentice(g, f),
            (Card::WitchsTower, _) => witchs_tower(g, f, input),
            _ => return None,
        })
    }

    fn triggers(g: &Game, occ: &Occasion, out: &mut Vec<Trigger>) {
        match *occ {
            Occasion::Trash { player, card } => {
                if g.card(card) == Card::LabRats
                    && g.turn.phase != Phase::Cleanup
                    && g.still_where_trashed(card)
                {
                    out.push(
                        Trigger::new(player, Card::LabRats, LAB_RATS_PLAY)
                            .on(card)
                            .plays(g, card),
                    );
                }
                if has(g, player, Card::Cairn) {
                    out.push(Trigger::new(player, Card::Cairn, EFFECT));
                }
            }
            Occasion::Gain { player, card, .. } => {
                if g.is(card, Types::VICTORY)
                    && survey_in_trash(g).is_some()
                    && setup::in_game(g, |c| c == Card::Survey)
                {
                    out.push(
                        Trigger::new(player, Card::Survey, SURVEY_GAIN)
                            .game_wide()
                            .optional("gain a Survey from the trash"),
                    );
                }
                if has(g, player, Card::Geology) && first_treasure(g, player, card) {
                    out.push(Trigger::new(player, Card::Geology, EFFECT));
                }
            }
            Occasion::Play { player, card }
                if has(g, player, Card::Expertise)
                    && g.is(card, Types::ACTION)
                    && g.home_pile(g.card(card))
                        .is_some_and(|pile| g.pile(pile).cards.is_empty()) =>
            {
                out.push(Trigger::new(player, Card::Expertise, EFFECT));
            }
            _ => {}
        }
    }

    fn vp(g: &Game, p: PlayerId, card: Card) -> Option<i32> {
        (card == Card::HerbGarden).then(|| {
            let money = g
                .player(p)
                .owned()
                .any(|c| matches!(g.card(c), Card::Silver | Card::Gold));
            if money { 0 } else { 5 }
        })
    }

    fn modify_starting_deck(g: &Game, _p: PlayerId, deck: &mut Vec<Card>) {
        for &source in Card::ALL
            .iter()
            .filter(|c| !c.related().starting.is_empty())
        {
            if setup::in_game(g, |c| c == source) {
                deck.extend(source.related().starting);
            }
        }
    }

    fn on_event(g: &mut Game, event: &Event) {
        match *event {
            Event::TurnStart { .. } => g.ext.arcana.first_treasure.clear(),
            Event::Gained { player, card, .. } => {
                if card == Card::Province {
                    g.ext.arcana.province_gained = true;
                }
                let Some(gain) = g.gains.last() else {
                    return;
                };
                let first = !g
                    .ext
                    .arcana
                    .first_treasure
                    .iter()
                    .any(|&(p, _)| p == player);
                if first && gain.player == player && g.is(gain.card, Types::TREASURE) {
                    let at = gain.at;
                    g.ext.arcana.first_treasure.push((player, at));
                }
            }
            _ => {}
        }
    }
}

/// How many cards a hand is: 6 in games using Witch's Apprentice, else 5.
pub(crate) fn hand_size(g: &Game) -> usize {
    if setup::in_game(g, |c| c == Card::WitchsApprentice) {
        6
    } else {
        5
    }
}

fn has(g: &Game, p: PlayerId, project: Card) -> bool {
    g.player(p).projects.contains(&project)
}

fn survey_in_trash(g: &Game) -> Option<CardId> {
    g.trash()
        .iter()
        .copied()
        .find(|&c| g.card(c) == Card::Survey)
}

/// Whether `card`, whose gain by `p` is in progress, is `p`'s first Treasure gained this
/// turn.
fn first_treasure(g: &Game, p: PlayerId, card: CardId) -> bool {
    let Some(gain) = g.gains.iter().rev().find(|st| st.card == card) else {
        return false;
    };
    g.ext.arcana.first_treasure.contains(&(p, gain.at))
}

fn draw_once(f: &mut CardFrame) -> Flow {
    if f.pc > 0 {
        return Flow::done();
    }
    f.pc = 1;
    Flow::Call(Frame::draw(f.player, 1))
}

fn survey(g: &mut Game, f: &mut CardFrame) -> Flow {
    let this = f.this();
    if f.pc > 0 || g.zone(this) != Zone::InPlay(f.player) {
        return Flow::done();
    }
    f.pc = 1;
    Flow::Call(Frame::trash(f.player, vec![this]))
}

fn survey_gain(g: &mut Game, f: &mut CardFrame) -> Flow {
    if f.pc > 0 {
        return Flow::done();
    }
    let Some(survey) = survey_in_trash(g) else {
        return Flow::done();
    };
    f.pc = 1;
    Flow::Call(Frame::gain_card(f.player, survey, Dest::Discard))
}

fn lab_rats(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    match f.pc {
        0 => {
            let hand = g.hand(f.player).to_vec();
            if hand.is_empty() {
                return Flow::done();
            }
            f.pc = 1;
            f.ask_cards(hand, 1, 1, Purpose::Trash)
        }
        1 => {
            f.pc = 2;
            Flow::Call(Frame::trash(f.player, input.cards()))
        }
        _ => Flow::done(),
    }
}

fn lab_rats_play(g: &mut Game, f: &mut CardFrame) -> Flow {
    let Some(Occasion::Trash { card, .. }) = f.occ else {
        return Flow::done();
    };
    if f.pc > 0 || !g.still_where_trashed(card) {
        return Flow::done();
    }
    f.pc = 1;
    Flow::Call(Frame::play(f.player, card, true, vec![]))
}

fn witchs_apprentice(g: &mut Game, f: &mut CardFrame) -> Flow {
    if f.pc == 0 {
        if g.in_play(f.player).len() < 4 {
            return Flow::done();
        }
        f.pc = 1;
    }
    super::prosperity::each_target_gains(g, f, Card::Curse)
}

fn witchs_tower(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            if !g.in_play(p).iter().any(|&c| g.is(c, Types::ATTACK)) {
                return Flow::done();
            }
            f.pc = 1;
            Flow::Call(Frame::draw(p, 2))
        }
        1 => {
            let hand = g.hand(p).to_vec();
            if hand.is_empty() {
                return Flow::done();
            }
            f.pc = 2;
            f.ask_cards(hand, 1, 1, Purpose::Discard)
        }
        2 => {
            f.pc = 3;
            Flow::Call(Frame::discard(p, input.cards()))
        }
        _ => Flow::done(),
    }
}

fn geology(g: &mut Game, f: &mut CardFrame) -> Flow {
    if f.pc > 0 {
        return Flow::done();
    }
    let Some(gold) = g.pile_of(Card::Gold) else {
        return Flow::done();
    };
    f.pc = 1;
    Flow::Call(Frame::gain(f.player, gold, Dest::Discard))
}
