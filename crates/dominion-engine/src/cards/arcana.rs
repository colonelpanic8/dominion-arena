//! Arcana: the cards previewed so far. The set's other entries are names and types only.

use super::{
    CardFrame, Hook, ReconstructedLasting, SetRules, due_durations, duration_trigger, mode_mask,
    names, take_mode, turn_durations,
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
    /// Turn::gained covers the turn player. Scribe and Potter also count off-turn gains.
    #[serde(default)]
    off_turn_gains: Vec<(PlayerId, Mark)>,
    /// The turn's player has doubled their $ and Buys this turn (Mathematics).
    #[serde(default)]
    doubled: bool,
}

pub(crate) struct Rules;

const SURVEY_GAIN: u8 = 0;
const LAB_RATS_PLAY: u8 = 0;
const POTTER_BOOK: u8 = 0;
const TRINKETS_CART: u8 = 0;
const ART_OF_MEMORY_SET_ASIDE: u8 = 0;
const ART_OF_MEMORY_RETURN: u8 = 1;
const FRONTIER_SET_ASIDE: u8 = 0;
const FRONTIER_RETURN: u8 = 1;
const GALLERY_SET_ASIDE: u8 = 0;
const RETRIEVER_PLAY: u8 = 0;
const EFFECT: u8 = 0;

impl SetRules for Rules {
    fn plain_effect(l: &mut Lasting, _p: PlayerId) {
        // Multiple Art of Memory returns, or multiple Frontier returns, resolve in any order.
        if matches!(l.card, Card::ArtOfMemory | Card::Frontier) {
            l.data.cards.clear();
        }
    }

    fn lasting_ends(_g: &Game, l: &Lasting) -> Option<Until> {
        matches!(l.card, Card::Quadrangle | Card::Gallery).then_some(Until::Removed)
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
            Card::ArtOfMemory | Card::Frontier | Card::Quadrangle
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
            Card::Gallery if spec.until != Some(Until::EndOfTurn) => {
                let data = Scratch {
                    cards: set_aside.to_vec(),
                    ..Scratch::default()
                };
                Some(ReconstructedLasting {
                    until: Until::Removed,
                    keeps_source: true,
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
            (Card::ArtOfMemory, Hook::Ability(ART_OF_MEMORY_RETURN)) => return_set_aside(g, f),
            (Card::Frontier, Hook::Ability(FRONTIER_SET_ASIDE)) => frontier_set_aside(g, f),
            (Card::Frontier, Hook::Ability(FRONTIER_RETURN)) => return_set_aside(g, f),
            (Card::Gallery, Hook::Ability(GALLERY_SET_ASIDE)) => gallery_set_aside(g, f, input),
            (Card::Cairn | Card::Expertise | Card::Hunting, Hook::Ability(EFFECT)) => draw_once(f),
            (Card::Coinage, Hook::Ability(EFFECT)) => {
                g.add_buys(f.player, 1);
                Flow::done()
            }
            (Card::Storage, Hook::Ability(EFFECT)) => storage(g, f),
            (Card::Quadrangle, Hook::Ability(EFFECT)) => quadrangle(g, f, input),
            (Card::Geology, Hook::Ability(EFFECT)) => geology(g, f),
            (Card::Transportation, Hook::Ability(EFFECT)) => gain_cart(g, f),
            (Card::Chemistry, Hook::Ability(EFFECT)) => chemistry(g, f, input),
            (Card::Trinkets, Hook::Ability(TRINKETS_CART)) => gain_cart(g, f),
            (Card::Banking, Hook::Ability(EFFECT)) => {
                super::prosperity::counting_house(g, f, input)
            }
            (Card::LectureHall, Hook::Ability(EFFECT)) => lecture_hall(g, f, input),
            (Card::Mathematics, Hook::Ability(EFFECT)) => mathematics(g, f, input),
            (Card::Retriever, Hook::Ability(RETRIEVER_PLAY)) => {
                super::menagerie::play_from(g, f, Zone::Hand(f.player))
            }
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
                if gains_count(g, f.player) > 0 {
                    draw_once(f)
                } else {
                    Flow::done()
                }
            }
            (Card::WitchsApprentice, _) => witchs_apprentice(g, f),
            (Card::WitchsTower, _) => witchs_tower(g, f, input),
            (Card::Footman, _) => footman(g, f, input),
            (Card::Archivist, _) => archivist(g, f, input),
            (Card::Potter, _) => potter(g, f, input),
            (Card::Bourg, _) => bourg(g, f, input),
            (Card::CarriageHouse, _) => carriage_house(g, f, input),
            (Card::Retriever, _) => retriever(g, f, input),
            (Card::Piper, _) => piper(g, f, input),
            (Card::Gambler, _) => gambler(g, f),
            (Card::Gallery, _) => {
                f.add_duration(g, Scratch::default());
                Flow::done()
            }
            _ => return None,
        })
    }

    fn triggers(g: &Game, occ: &Occasion, out: &mut Vec<Trigger>) {
        for l in due_durations(g, occ) {
            match l.card {
                Card::ArtOfMemory => out.push(duration_trigger(l, ART_OF_MEMORY_RETURN)),
                Card::Frontier => out.push(duration_trigger(l, FRONTIER_RETURN)),
                _ => {}
            }
        }
        for l in turn_durations(g, occ) {
            if l.card == Card::Gallery && !g.hand(l.owner).is_empty() {
                out.push(duration_trigger(l, GALLERY_SET_ASIDE));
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
                if has(g, player, Card::Chemistry)
                    && !g.cards_in_hand_where(player, Types::TREASURE).is_empty()
                {
                    out.push(
                        Trigger::new(player, Card::Chemistry, EFFECT)
                            .optional("trash a Treasure from your hand for +1 Card"),
                    );
                }
                if has(g, player, Card::Banking) && !g.player(player).discard.is_empty() {
                    out.push(Trigger::new(player, Card::Banking, EFFECT));
                }
                if has(g, player, Card::LectureHall) && g.hand(player).len() > 1 {
                    out.push(
                        Trigger::new(player, Card::LectureHall, EFFECT)
                            .optional("discard down to one card in hand, to gain an Action card"),
                    );
                }
            }
            Occasion::StartBuyPhase { player } => {
                if has(g, player, Card::Storage) {
                    out.push(
                        Trigger::new(player, Card::Storage, EFFECT)
                            .optional("remove your cube from Storage for +1 Buy and +$3"),
                    );
                }
                if has(g, player, Card::Mathematics) && !doubled(g) {
                    out.push(Trigger::new(player, Card::Mathematics, EFFECT));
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
                if g.card(card) == Card::Trinkets {
                    out.push(Trigger::new(player, Card::Trinkets, TRINKETS_CART).on(card));
                }
                if g.card(card) == Card::Frontier && g.still_where_trashed(card) {
                    out.push(Trigger::new(player, Card::Frontier, FRONTIER_SET_ASIDE).on(card));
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
                if g.card(card) == Card::Trinkets {
                    out.push(Trigger::new(player, Card::Trinkets, TRINKETS_CART).on(card));
                }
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
                for &c in g.hand(player) {
                    if g.card(c) == Card::Retriever && super::can_play(g, player, c) {
                        out.push(
                            Trigger::new(player, Card::Retriever, RETRIEVER_PLAY)
                                .on(c)
                                .data(card.0 as i32)
                                .plays(g, c)
                                .reaction("play it from your hand"),
                        );
                    }
                }
                if has(g, player, Card::Geology) && first_treasure(g, player, card) {
                    out.push(Trigger::new(player, Card::Geology, EFFECT));
                }
                if has(g, player, Card::Transportation)
                    && g.gain_cost(card).unwrap_or_else(|| g.cost_of(card)).coins >= 5
                {
                    out.push(Trigger::new(player, Card::Transportation, EFFECT));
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
        match card {
            Card::HerbGarden => {
                let money = g
                    .player(p)
                    .owned()
                    .any(|c| matches!(g.card(c), Card::Silver | Card::Gold));
                Some(if money { 0 } else { 5 })
            }
            Card::StatueGarden => {
                let count = g
                    .player(p)
                    .owned()
                    .filter(|&c| g.cost_of(c) == Cost::coins(4))
                    .count();
                Some((count / 4) as i32)
            }
            Card::Frontier => {
                let types = g
                    .player(p)
                    .owned()
                    .fold(Types::empty(), |t, c| t | g.types(c));
                Some((types.bits().count_ones() / 2) as i32)
            }
            Card::Gallery => Some(0),
            _ => None,
        }
    }

    fn bonus_vp(g: &Game, p: PlayerId, out: &mut Vec<(Card, i32)>) {
        let mut gallery_vp = 0;
        for c in g.player(p).owned() {
            if g.card(c) == Card::Gallery && g.zone(c) == Zone::InPlay(p) {
                let types = gallery_aside(g, p, c)
                    .into_iter()
                    .fold(Types::empty(), |t, card| t | g.types(card));
                gallery_vp += types.bits().count_ones() as i32;
            }
        }
        if gallery_vp > 0 {
            out.push((Card::Gallery, gallery_vp));
        }
        if has(g, p, Card::Forestry) {
            let victory = g
                .player(p)
                .owned()
                .filter(|&c| g.is(c, Types::VICTORY))
                .count() as i32;
            if victory > 0 {
                out.push((Card::Forestry, victory));
            }
        }
    }

    fn ensure(g: &mut Game, _s: &mut Setup) {
        if setup::in_game(g, |c| c.uses_pile(Card::Cart)) && g.pile_of(Card::Cart).is_none() {
            setup::add_pile(g, Card::Cart, 40, false);
        }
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
                g.ext.arcana.off_turn_gains.clear();
                g.ext.arcana.doubled = false;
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
                if player != g.turn.player {
                    g.ext.arcana.off_turn_gains.push((player, at));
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

/// Whether Mathematics has doubled the turn player's $ this turn.
pub(super) fn doubled(g: &Game) -> bool {
    g.ext.arcana.doubled
}

fn mathematics(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    if f.pc == 0 {
        f.pc = 1;
        // Coffers can be spent at any time in the player's turn, and an earlier ability at
        // the start of this Buy phase may have given some.
        let coffers = g.player(p).coffers;
        if coffers > 0 {
            return f
                .ask_number(0, coffers as i32, Purpose::Other)
                .question("spend how many Coffers first?");
        }
    } else {
        let n = input.number().unwrap_or(0).max(0) as u32;
        g.players[p.index()].coffers -= n;
        g.get_coins(p, n);
    }
    g.ext.arcana.doubled = true;
    g.get_coins(p, g.turn.coins);
    g.add_buys(p, g.turn.buys);
    Flow::done()
}

fn can_learn(g: &Game, p: PlayerId, study: Card) -> bool {
    g.has_landscape(study) && g.player(p).can_place_cube(study)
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

fn off_turn_gains(g: &Game, p: PlayerId) -> impl Iterator<Item = Mark> + '_ {
    g.ext
        .arcana
        .off_turn_gains
        .iter()
        .filter_map(move |&(q, at)| (q == p).then_some(at))
}

fn gains_count(g: &Game, p: PlayerId) -> usize {
    if p == g.turn.player {
        g.turn.gained.len()
    } else {
        off_turn_gains(g, p).count()
    }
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
    if p == g.turn.player {
        gain.turn_index == Some(2)
    } else {
        off_turn_gains(g, p).nth(2) == Some(gain.at)
    }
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
    // Each discard can return separately, interleaved with other start-of-turn effects.
    let data = Scratch {
        cards: vec![card],
        ..Scratch::default()
    };
    g.add_lasting(Card::ArtOfMemory, p, None, vec![], Until::Removed, data);
    Flow::done()
}

fn return_set_aside(g: &mut Game, f: &mut CardFrame) -> Flow {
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

fn frontier_set_aside(g: &mut Game, f: &mut CardFrame) -> Flow {
    let Some(Occasion::Trash { card, .. }) = f.occ else {
        return Flow::done();
    };
    let p = f.player;
    if f.pc > 0 || !g.still_where_trashed(card) {
        return Flow::done();
    }
    f.pc = 1;
    g.set_aside(card, p);
    let data = Scratch {
        cards: vec![card],
        ..Scratch::default()
    };
    g.add_lasting(Card::Frontier, p, None, vec![], Until::Removed, data);
    Flow::done()
}

fn gallery_aside(g: &Game, p: PlayerId, gallery: CardId) -> Vec<CardId> {
    let mut cards = vec![];
    for l in g.lasting() {
        if l.card == Card::Gallery
            && l.owner == p
            && l.until == Until::Removed
            && !l.ending
            && l.source == Some(gallery)
        {
            for &c in &l.data.cards {
                if g.zone(c) == Zone::SetAside(p) && !cards.contains(&c) {
                    cards.push(c);
                }
            }
        }
    }
    cards
}

fn gallery_set_aside(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            let hand = g.hand(p).to_vec();
            if hand.is_empty() {
                return Flow::done();
            }
            let already = f.this.map(|c| gallery_aside(g, p, c)).unwrap_or_default();
            let question = if already.is_empty() {
                "set aside face up on Gallery".to_string()
            } else {
                format!(
                    "set aside face up on Gallery (already set aside: {})",
                    names(g, &already)
                )
            };
            f.pc = 1;
            f.ask_cards(hand, 0, 1, Purpose::SetAside)
                .question(question)
        }
        1 => {
            if let Some(c) = input.card()
                && g.zone(c) == Zone::Hand(p)
                && let Some(id) = f.lasting
            {
                g.set_aside(c, p);
                if let Some(l) = g.lasting_mut(id) {
                    l.data.cards.push(c);
                }
                g.hold(id, c);
            }
            Flow::done()
        }
        _ => Flow::done(),
    }
}

fn storage(g: &mut Game, f: &mut CardFrame) -> Flow {
    let p = f.player;
    let projects = &mut g.players[p.index()].projects;
    if let Some(i) = projects.iter().position(|&c| c == Card::Storage) {
        projects.remove(i);
        g.emit(Event::Returned {
            player: p,
            card: Card::Storage,
        });
        g.add_buys(p, 1);
        g.add_coins(p, 3);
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

fn gain_cart(g: &mut Game, f: &mut CardFrame) -> Flow {
    if f.pc > 0 {
        return Flow::done();
    }
    let Some(cart) = g.pile_of(Card::Cart) else {
        return Flow::done();
    };
    f.pc = 1;
    Flow::Call(Frame::gain(f.player, cart, Dest::Discard))
}

fn bourg(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            f.pc = 1;
            f.ask_modes(&["+2 Actions", "Gain a Cart"], 1, 1)
        }
        1 => {
            f.s.m = mode_mask(input);
            f.pc = 2;
            Flow::Continue
        }
        2 => match take_mode(f) {
            Some(0) => {
                g.add_actions(p, 2);
                Flow::Continue
            }
            Some(_) => {
                if let Some(cart) = g.pile_of(Card::Cart) {
                    Flow::Call(Frame::gain(p, cart, Dest::Discard))
                } else {
                    Flow::Continue
                }
            }
            None => Flow::done(),
        },
        _ => Flow::done(),
    }
}

fn carriage_house(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            let hand = g.hand(p).to_vec();
            if hand.is_empty() {
                f.pc = 2;
                return Flow::Continue;
            }
            f.pc = 1;
            f.ask_cards(hand, 1, 1, Purpose::Trash)
        }
        1 => {
            let cards = input.cards();
            f.s.pick = cards.first().copied();
            f.pc = 2;
            Flow::Call(Frame::trash(p, cards))
        }
        2 => {
            f.pc = 3;
            if f.s.pick.is_some_and(|c| g.card(c) == Card::Cart) {
                Flow::Call(Frame::draw(p, 4))
            } else if let Some(cart) = g.pile_of(Card::Cart) {
                Flow::Call(Frame::gain(p, cart, Dest::Discard))
            } else {
                Flow::done()
            }
        }
        _ => Flow::done(),
    }
}

fn chemistry(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            let treasures = g.cards_in_hand_where(p, Types::TREASURE);
            if treasures.is_empty() {
                return Flow::done();
            }
            f.pc = 1;
            f.ask_cards(treasures, 1, 1, Purpose::Trash)
        }
        1 => {
            let chosen = input.cards();
            if chosen.is_empty() {
                return Flow::done();
            }
            f.pc = 2;
            Flow::Call(Frame::trash(p, chosen))
        }
        2 => {
            f.pc = 3;
            Flow::Call(Frame::draw(p, 1))
        }
        _ => Flow::done(),
    }
}

fn retriever(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            g.look_through_discard(p);
            let discard = g.player(p).discard.clone();
            let cards: Vec<CardId> = discard
                .iter()
                .copied()
                .filter(|&c| g.is(c, Types::ACTION | Types::TREASURE))
                .collect();
            if cards.is_empty() {
                return Flow::done();
            }
            f.pc = 1;
            f.ask_cards(cards, 0, 1, Purpose::Play).about(discard)
        }
        1 => {
            f.pc = 2;
            match input.card() {
                Some(c) if g.zone(c) == Zone::Discard(p) => {
                    Flow::Call(Frame::play(p, c, true, vec![]))
                }
                _ => Flow::done(),
            }
        }
        _ => Flow::done(),
    }
}

fn piper(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    if f.pc == 1 {
        match input.card() {
            Some(c) => {
                g.reveal(p, c);
                if g.cost_of(c) != Cost::coins(4) {
                    return Flow::done();
                }
            }
            // The -1 Card token replaces one draw, and the drawing goes on.
            None if g.player(p).deck.is_empty() && g.player(p).discard.is_empty() => {
                return Flow::done();
            }
            None => {}
        }
    }
    f.pc = 1;
    Flow::Call(Frame::draw(p, 1))
}

fn gambler(g: &mut Game, f: &mut CardFrame) -> Flow {
    if f.pc > 0 {
        return Flow::done();
    }
    match g.hand(f.player).len() {
        0 => {
            learn(g, f.player, Card::Mathematics);
            Flow::done()
        }
        1 | 2 => gain_cart(g, f),
        _ => Flow::done(),
    }
}

fn lecture_hall(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
    let p = f.player;
    match f.pc {
        0 => {
            let hand = g.hand(p).to_vec();
            if hand.len() < 2 {
                return Flow::done();
            }
            let n = hand.len() - 1;
            f.pc = 1;
            f.ask_cards(hand, n, n, Purpose::Discard)
        }
        1 => {
            f.pc = 2;
            Flow::Call(Frame::discard(p, input.cards()))
        }
        2 => {
            let piles = g.supply_piles_where(|t, _| t.contains(Types::ACTION));
            if piles.is_empty() {
                return Flow::done();
            }
            f.pc = 3;
            f.ask_pile(piles, false, Purpose::Gain)
        }
        3 => {
            f.pc = 4;
            match input.pile() {
                Some(pile) => Flow::Call(Frame::gain(p, pile, Dest::Discard)),
                None => Flow::done(),
            }
        }
        _ => Flow::done(),
    }
}
