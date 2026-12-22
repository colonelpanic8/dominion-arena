//! Arcana: the cards previewed so far. The set's other entries are names and types only.

use super::{
    CardFrame, Hook, ReconstructedLasting, SetRules, due_durations, duration_trigger, mode_mask,
    names, take_mode,
};
use crate::decision::{Opt, Purpose};
use crate::event::{Dest, Event};
use crate::frame::{Flow, Frame, Input};
use crate::game::{Lasting, Mark, Phase, Scratch, Until, Zone};
use crate::setup::{self, Setup};
use crate::trigger::{Occasion, Trigger};
use crate::{Card, CardId, Cost, Game, Kind, PlayerId, Types};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct State {
    /// A Province has been gained this game (Settlement).
    #[serde(default)]
    province_gained: bool,
    /// Each player's first gain of a Treasure this turn, by when it was gained (Geology).
    #[serde(default)]
    first_treasure: Vec<(PlayerId, Mark)>,
    /// Each player's gains this turn: count so far and the mark of their third gain (Potter).
    #[serde(default)]
    gains_this_turn: Vec<(PlayerId, u32, Option<Mark>)>,
}

pub(crate) struct Rules;

const SURVEY_GAIN: u8 = 0;
const LAB_RATS_PLAY: u8 = 0;
const POTTER_BOOK: u8 = 0;
const ART_OF_MEMORY_SET_ASIDE: u8 = 0;
const ART_OF_MEMORY_RETURN: u8 = 1;
const EFFECT: u8 = 0;

impl SetRules for Rules {
    fn lasting_ends(_g: &Game, l: &Lasting) -> Option<Until> {
        (l.card == Card::Quadrangle).then_some(Until::Removed)
    }

    fn reconstruct_lasting(
        _g: &Game,
        spec: &crate::position::LastingSpec,
        _source: Option<CardId>,
        set_aside: &[CardId],
    ) -> Option<ReconstructedLasting> {
        if spec.count.is_some() {
            return None;
        }
        match spec.card {
            Card::Potter if set_aside.is_empty() && spec.until == Some(Until::EndOfTurn) => {
                Some(ReconstructedLasting::end_of_turn(Scratch::default()))
            }
            Card::ArtOfMemory | Card::Quadrangle
                if !set_aside.is_empty() && spec.until != Some(Until::EndOfTurn) =>
            {
                let data = Scratch {
                    cards: set_aside.to_vec(),
                    ..Scratch::default()
                };
                Some(ReconstructedLasting {
                    until: Until::Removed,
                    keeps_source: false,
                    holds: set_aside.to_vec(),
                    face_up_holds: true,
                    data,
                })
            }
            _ => None,
        }
    }

    fn run(g: &mut Game, f: &mut CardFrame, input: Input) -> Option<Flow> {
        Some(match (f.card, f.hook) {
            (Card::Survey, Hook::Ability(SURVEY_GAIN)) => survey_gain(g, f),
            (Card::LabRats, Hook::Ability(LAB_RATS_PLAY)) => lab_rats_play(g, f),
            (Card::Potter, Hook::Ability(POTTER_BOOK)) => {
                f.end_lasting(g);
                learn(g, f.player, Card::Pottery);
                Flow::done()
            }
            (Card::ArtOfMemory, Hook::Ability(ART_OF_MEMORY_SET_ASIDE)) => {
                art_of_memory_set_aside(g, f)
            }
            (Card::ArtOfMemory, Hook::Ability(ART_OF_MEMORY_RETURN)) => art_of_memory_return(g, f),
            (Card::Cairn | Card::Expertise | Card::Hunting, Hook::Ability(EFFECT)) => draw_once(f),
            (Card::Coinage, Hook::Ability(EFFECT)) => {
                g.add_buys(f.player, 1);
                Flow::done()
            }
            (Card::Quadrangle, Hook::Ability(EFFECT)) => quadrangle(g, f, input),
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
            (Card::Footman, _) => footman(g, f, input),
            (Card::Archivist, _) => archivist(g, f, input),
            (Card::Potter, _) => potter(g, f, input),
            _ => return None,
        })
    }

    fn triggers(g: &Game, occ: &Occasion, out: &mut Vec<Trigger>) {
        for l in due_durations(g, occ) {
            if l.card == Card::ArtOfMemory {
                out.push(duration_trigger(l, ART_OF_MEMORY_RETURN));
            }
        }
        match *occ {
            Occasion::StartTurn { player } => {
                if has(g, player, Card::Quadrangle)
                    && (!g
                        .cards_in_hand_where(player, Types::ACTION | Types::TREASURE)
                        .is_empty()
                        || !quadrangle_aside(g, player).is_empty())
                {
                    out.push(Trigger::new(player, Card::Quadrangle, EFFECT));
                }
            }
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
            Occasion::Discard { player, card } => {
                if has(g, player, Card::ArtOfMemory)
                    && g.turn_player() == Some(player)
                    && g.in_action_phase()
                    && g.still_where_discarded(card)
                {
                    out.push(Trigger::new(
                        player,
                        Card::ArtOfMemory,
                        ART_OF_MEMORY_SET_ASIDE,
                    ));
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
                if can_learn(g, player, Card::Pottery) && is_third_gain(g, player, card) {
                    for l in g.lasting() {
                        if l.card == Card::Potter
                            && l.owner == player
                            && l.until == Until::EndOfTurn
                        {
                            out.push(
                                Trigger::new(player, Card::Potter, POTTER_BOOK).via_lasting(l.id),
                            );
                        }
                    }
                }
            }
            Occasion::Play { player, card } => {
                if has(g, player, Card::Expertise)
                    && g.is(card, Types::ACTION)
                    && g.home_pile(g.card(card))
                        .is_some_and(|pile| g.pile(pile).cards.is_empty())
                {
                    out.push(Trigger::new(player, Card::Expertise, EFFECT));
                }
                if has(g, player, Card::Hunting)
                    && g.is(card, Types::ACTION)
                    && g.cost_of(card).at_most(Cost::coins(2))
                {
                    out.push(Trigger::new(player, Card::Hunting, EFFECT));
                }
                if has(g, player, Card::Coinage) && g.card(card) == Card::Silver {
                    out.push(Trigger::new(player, Card::Coinage, EFFECT).quiet());
                }
            }
            _ => {}
        }
    }

    fn discount(g: &Game, card: Card, _id: Option<CardId>) -> usize {
        if card.kind() == Kind::Card
            && g.in_action_phase()
            && g.turn_player().is_some_and(|p| has(g, p, Card::Pottery))
        {
            2
        } else {
            0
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

    fn ensure(g: &mut Game, _s: &mut Setup) {
        for &source in Card::ALL.iter().filter(|c| c.related().study.is_some()) {
            if let Some(study) = source.related().study
                && setup::in_game(g, |c| c == source)
                && !g.landscapes.contains(&study)
            {
                g.landscapes.push(study);
            }
        }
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
            Event::TurnStart { .. } => {
                g.ext.arcana.first_treasure.clear();
                g.ext.arcana.gains_this_turn.clear();
            }
            Event::Gained { player, card, .. } => {
                if card == Card::Province {
                    g.ext.arcana.province_gained = true;
                }
                let Some(gain) = g.gains.last() else {
                    return;
                };
                if gain.player != player {
                    return;
                }
                let at = gain.at;
                let is_treasure = g.is(gain.card, Types::TREASURE);
                let first = !g
                    .ext
                    .arcana
                    .first_treasure
                    .iter()
                    .any(|&(p, _)| p == player);
                if first && is_treasure {
                    g.ext.arcana.first_treasure.push((player, at));
                }
                if let Some((_, count, third)) = g
                    .ext
                    .arcana
                    .gains_this_turn
                    .iter_mut()
                    .find(|(p, _, _)| *p == player)
                {
                    *count += 1;
                    if *count == 3 {
                        *third = Some(at);
                    }
                } else {
                    g.ext.arcana.gains_this_turn.push((player, 1, None));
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

/// Whether `p` has a cube on Project or Study `landscape`.
fn has(g: &Game, p: PlayerId, landscape: Card) -> bool {
    g.player(p).projects.contains(&landscape)
}

/// Whether `p` can place a cube on `study`: it is in the game, `p` doesn't have a cube on
/// it yet, and `p` has fewer than 2 cubes placed across Projects and Studies.
fn can_learn(g: &Game, p: PlayerId, study: Card) -> bool {
    g.landscapes.contains(&study) && !has(g, p, study) && g.player(p).projects.len() < 2
}

/// Places one of `p`'s Project cubes on `study`, if possible (booking).
fn learn(g: &mut Game, p: PlayerId, study: Card) {
    if can_learn(g, p, study) {
        g.players[p.index()].projects.push(study);
        g.emit(Event::Received {
            player: p,
            card: study,
        });
    }
}

fn gains_count(g: &Game, p: PlayerId) -> u32 {
    g.ext
        .arcana
        .gains_this_turn
        .iter()
        .find(|&&(q, _, _)| q == p)
        .map_or(0, |&(_, n, _)| n)
}

/// Whether `card`, whose gain by `p` is in progress, is `p`'s third card gained this turn.
fn is_third_gain(g: &Game, p: PlayerId, card: CardId) -> bool {
    let Some(gain) = g
        .gains
        .iter()
        .rev()
        .find(|st| st.card == card && st.player == p)
    else {
        return false;
    };
    g.ext
        .arcana
        .gains_this_turn
        .iter()
        .any(|&(q, _, third)| q == p && third == Some(gain.at))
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

fn quadrangle_lasting(g: &Game, p: PlayerId) -> Option<&Lasting> {
    g.lasting()
        .iter()
        .find(|l| l.card == Card::Quadrangle && l.owner == p && l.until == Until::Removed)
}

fn quadrangle_aside(g: &Game, p: PlayerId) -> Vec<CardId> {
    quadrangle_lasting(g, p)
        .map(|l| {
            l.data
                .cards
                .iter()
                .copied()
                .filter(|&c| g.zone(c) == Zone::SetAside(p))
                .collect()
        })
        .unwrap_or_default()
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

fn footman(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            f.pc = 1;
            f.ask_modes(
                &["+1 Buy", "Trash a card from your hand", "Gain a Silver"],
                1,
                1,
            )
        }
        1 => {
            f.s.m = mode_mask(input);
            f.pc = 2;
            Flow::Continue
        }
        2 => match take_mode(f) {
            Some(0) => {
                g.add_buys(p, 1);
                Flow::Continue
            }
            Some(1) => {
                let hand = g.hand(p).to_vec();
                if hand.is_empty() {
                    return Flow::Continue;
                }
                f.pc = 3;
                f.ask_cards(hand, 1, 1, Purpose::Trash)
            }
            Some(_) => {
                if let Some(silver) = g.pile_of(Card::Silver) {
                    Flow::Call(Frame::gain(p, silver, Dest::Discard))
                } else {
                    Flow::Continue
                }
            }
            None => {
                if g.in_play(p).len() >= 5 {
                    learn(g, p, Card::Hunting);
                }
                f.pc = 4;
                Flow::done()
            }
        },
        3 => {
            f.pc = 2;
            Flow::Call(Frame::trash(p, input.cards()))
        }
        _ => Flow::done(),
    }
}

fn archivist(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            let hand = g.hand(p).to_vec();
            if hand.is_empty() {
                f.pc = 2;
                return Flow::Continue;
            }
            f.pc = 1;
            f.ask_cards(hand, 1, 1, Purpose::Discard)
        }
        1 => {
            let cards = input.cards();
            f.s.pick = cards.first().copied();
            f.pc = 2;
            Flow::Call(Frame::discard(p, cards))
        }
        2 => {
            f.pc = 3;
            Flow::Call(Frame::draw(p, 2))
        }
        3 => {
            if f.s.pick.is_some_and(|c| g.card(c) == Card::Gold) {
                learn(g, p, Card::ArtOfMemory);
            }
            f.pc = 4;
            Flow::done()
        }
        _ => Flow::done(),
    }
}

fn art_of_memory_set_aside(g: &mut Game, f: &mut CardFrame) -> Flow {
    let Some(Occasion::Discard { card, .. }) = f.occ else {
        return Flow::done();
    };
    let p = f.player;
    if f.pc > 0 || !g.still_where_discarded(card) {
        return Flow::done();
    }
    f.pc = 1;
    g.set_aside(card, p);
    let turn = g.player(p).turns_taken;
    if let Some(id) = g
        .lasting()
        .iter()
        .find(|l| {
            l.card == Card::ArtOfMemory
                && l.owner == p
                && l.turn == turn
                && l.until == Until::Removed
        })
        .map(|l| l.id)
    {
        if let Some(l) = g.lasting_mut(id) {
            l.data.cards.push(card);
        }
        g.hold(id, card);
    } else {
        let data = Scratch {
            cards: vec![card],
            ..Scratch::default()
        };
        g.add_lasting(Card::ArtOfMemory, p, None, vec![], Until::Removed, data);
    }
    Flow::done()
}

fn art_of_memory_return(g: &mut Game, f: &mut CardFrame) -> Flow {
    if f.pc > 0 {
        return Flow::done();
    }
    f.pc = 1;
    if let Some(l) = f.end_lasting(g) {
        for c in l.data.cards {
            if g.zone(c) == Zone::SetAside(f.player) {
                g.put_in_hand(c, f.player);
            }
        }
    }
    Flow::done()
}

fn potter(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            let piles = g.piles_costing_up_to(Cost::coins(4));
            if piles.is_empty() {
                f.pc = 2;
                return Flow::Continue;
            }
            f.pc = 1;
            f.choice_cost = Some(Cost::coins(4));
            f.ask_pile(piles, false, Purpose::Gain)
        }
        1 => {
            f.pc = 2;
            match input.pile() {
                Some(pile) => Flow::Call(Frame::gain(p, pile, Dest::Discard)),
                None => Flow::Continue,
            }
        }
        2 => {
            if gains_count(g, p) >= 3 {
                learn(g, p, Card::Pottery);
            } else if can_learn(g, p, Card::Pottery) {
                g.add_lasting(
                    Card::Potter,
                    p,
                    f.this,
                    vec![],
                    Until::EndOfTurn,
                    Scratch::default(),
                );
            }
            f.pc = 3;
            Flow::done()
        }
        _ => Flow::done(),
    }
}

fn quadrangle(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            let hand = g.cards_in_hand_where(p, Types::ACTION | Types::TREASURE);
            let aside = quadrangle_aside(g, p);
            if hand.is_empty() && aside.is_empty() {
                return Flow::done();
            }
            let play_label = if aside.is_empty() {
                "Play the set-aside cards (none)".to_string()
            } else {
                format!("Play the set-aside cards ({})", names(g, &aside))
            };
            f.pc = 1;
            let flow = f.ask_either(&[
                "Set aside an Action or Treasure from your hand",
                &play_label,
            ]);
            if aside.is_empty() {
                flow
            } else {
                flow.plays(g, Opt::Mode(1), &aside)
            }
        }
        1 => {
            if input.opt() == Some(Opt::Mode(0)) {
                let hand = g.cards_in_hand_where(p, Types::ACTION | Types::TREASURE);
                if hand.is_empty() {
                    return Flow::done();
                }
                f.pc = 2;
                f.ask_cards(hand, 1, 1, Purpose::SetAside)
                    .question("set aside face up on Quadrangle")
            } else {
                let aside = quadrangle_aside(g, p);
                if aside.is_empty() {
                    return Flow::done();
                }
                f.s.cards = aside;
                f.pc = 3;
                Flow::Continue
            }
        }
        2 => {
            if let Some(c) = input.card()
                && g.zone(c) == Zone::Hand(p)
            {
                g.set_aside(c, p);
                if let Some(id) = quadrangle_lasting(g, p).map(|l| l.id) {
                    if let Some(l) = g.lasting_mut(id) {
                        l.data.cards.push(c);
                    }
                    g.hold(id, c);
                } else {
                    let data = Scratch {
                        cards: vec![c],
                        ..Scratch::default()
                    };
                    g.add_lasting(Card::Quadrangle, p, None, vec![], Until::Removed, data);
                }
            }
            Flow::done()
        }
        3 => {
            let left: Vec<CardId> =
                f.s.cards
                    .iter()
                    .copied()
                    .filter(|&c| g.zone(c) == Zone::SetAside(p))
                    .collect();
            if left.is_empty() {
                if let Some(id) = quadrangle_lasting(g, p).map(|l| l.id) {
                    g.remove_lasting(id);
                }
                return Flow::done();
            }
            f.pc = 4;
            f.ask_cards(left, 1, 1, Purpose::Play)
        }
        4 => {
            f.pc = 3;
            match input.card() {
                Some(c) if g.zone(c) == Zone::SetAside(p) => {
                    f.s.cards.retain(|&x| x != c);
                    if let Some(id) = quadrangle_lasting(g, p).map(|l| l.id) {
                        let empty = if let Some(l) = g.lasting_mut(id) {
                            l.data.cards.retain(|&x| x != c);
                            l.data.cards.is_empty()
                        } else {
                            false
                        };
                        if empty {
                            g.remove_lasting(id);
                        }
                    }
                    Flow::Call(Frame::play(p, c, true, vec![]))
                }
                _ => Flow::Continue,
            }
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
