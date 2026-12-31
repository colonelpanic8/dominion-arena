//! Card behavior, one module per set.
//!
//! Each set module defines `pub(crate) struct Rules` implementing [`SetRules`] (every
//! method has a no-op default) and `pub(crate) struct State`, its own serializable game
//! state, reachable as `g.ext.<module>`.
//!
//! A card ability runs as a [`CardFrame`]: a function `(game, frame, input) -> Flow` that
//! matches on `frame.pc`. Each arm does some work, sets `pc` to the next step, and either
//! asks a decision, calls a child frame, or finishes. A played card's vanilla bonuses
//! ([`crate::CardDef::plus`], a Treasure's `coins`) are applied before its `Hook::Main`
//! runs, and after its [`prelude`].

use crate::decision::{Decision, DecisionKind, Opt, Purpose};
use crate::event::Event;
use crate::frame::{Flow, Frame, Input};
use crate::game::{Lasting, Pos, Scratch, Until, Zone};
use crate::setup::Setup;
use crate::trigger::{Occasion, Trigger};
use crate::{Card, CardId, Cost, Game, PileId, PlayerId, Plus, Set, Types};
use serde::{Deserialize, Serialize};

/// What a card's rules can do. Every method defaults to doing nothing.
#[allow(unused_variables)]
pub(crate) trait SetRules {
    /// Runs one of a card's abilities: `f.hook` says which. `Hook::Main` is what the
    /// card does when played; for a landscape it is its effect when bought (Events,
    /// Projects), used (Ways) or received (Boons, Hexes).
    fn run(g: &mut Game, f: &mut CardFrame, input: Input) -> Option<Flow> {
        None
    }

    /// Adds this set's triggered abilities that respond to `occ`.
    fn triggers(g: &Game, occ: &Occasion, out: &mut Vec<Trigger>) {}

    /// Coin discounts stack. The engine floors the sum against the printed cost once.
    fn discount(g: &Game, card: Card, id: Option<CardId>) -> usize {
        0
    }

    /// A cost `card` has instead of its printed cost and every modifier (Wayfarer).
    fn fixed_cost(g: &Game, card: Card, id: Option<CardId>) -> Option<Cost> {
        None
    }

    /// Whether `p` may pay for buying `card` some other way than its cost (Animal Fair).
    /// The card's `Hook::Ability(frame::PAY_OTHERWISE)` then offers it.
    fn pays_otherwise(g: &Game, p: PlayerId, card: Card) -> bool {
        false
    }

    /// Whether the play of `id` may use `way` (Way of the Mouse's own card cannot).
    fn can_use_way(g: &Game, id: CardId, way: Card) -> bool {
        true
    }

    /// Called before each step of ability `f` (Way of the Chameleon).
    fn before_step(g: &mut Game, f: &CardFrame) {}

    /// Called after each step of ability `f`, with the game as it was before the step;
    /// may adjust what the step did and the flow it returned (Way of the Chameleon).
    /// [`CardFrame::hold`] defers the step's flow until after a frame it calls instead.
    fn after_step(g: &mut Game, f: &mut CardFrame, before: &Step, flow: &mut Flow) {}

    /// Grant types from the previous round's types. Grants must be monotone:
    /// a type becoming present cannot invalidate another grant.
    fn grant_types(g: &Game, card: Card, types: Types) -> Types {
        Types::empty()
    }

    fn extra_coins(g: &Game, p: PlayerId, card: Card) -> u32 {
        0
    }

    /// A replacement for the Treasure's value (Envious).
    fn coin_value(g: &Game, p: PlayerId, card: Card) -> Option<u32> {
        None
    }

    /// How many more times a play of `id` by `p` follows its instructions (Reckless).
    fn extra_runs(g: &Game, p: PlayerId, id: CardId) -> u32 {
        0
    }

    /// The card whose abilities `id` uses when played, if not its own (Inheritance).
    fn behavior(g: &Game, id: CardId) -> Option<Card> {
        None
    }

    /// The VP `card` is worth to `p`, if it isn't its printed VP.
    fn vp(g: &Game, p: PlayerId, card: Card) -> Option<i32> {
        None
    }

    /// VP `p` scores beyond their cards' own worth, each with what scores it: a Landmark,
    /// a State, an Ally, or a card scoring for where it lies (Distant Lands).
    fn bonus_vp(g: &Game, p: PlayerId, out: &mut Vec<(Card, i32)>) {}

    /// Adds the public state this set keeps outside the generic structures (Young Witch's
    /// Bane pile, Druid's Boons, ...), for agents.
    fn notes(g: &Game, out: &mut Vec<crate::Note>) {}

    /// Changes a decision a card ability asks (Elder: one more pick from a "choose").
    fn modify_decision(g: &Game, f: &CardFrame, d: &mut Decision) {}

    /// Removes from `l`, a copy of a lasting effect, what makes no difference to what its
    /// abilities do for `p`: a stamp of when it began, the players an Attack reaches, and
    /// for those players whose Attack it is (make `p` its owner). Two effects left equal
    /// are the same effect to the trigger window.
    fn plain_effect(l: &mut Lasting, p: PlayerId) {}

    /// When `l`, an `Until::Removed` effect of this set's card, ends in its players'
    /// terms, if not at the start of its owner's next turn (a Duration's): at the end of
    /// this turn, or `Until::Removed` for one that waits for something to happen.
    fn lasting_ends(g: &Game, l: &Lasting) -> Option<Until> {
        None
    }

    /// The tokens on the card whose effect `l` (of this set's card) is, if it keeps any
    /// (Garrison's): the players see them, and the log tallies them.
    fn lasting_tokens(l: &Lasting) -> Option<u32> {
        None
    }

    /// Reconstructs a lasting effect observed in an external view (`spec`), given an
    /// unclaimed `source` copy of `spec.card` in `spec.owner`'s `in_play` and unclaimed
    /// `set_aside` cards matching `spec.cards`. Returns `None` if unsupported.
    fn reconstruct_lasting(
        g: &Game,
        spec: &crate::position::LastingSpec,
        source: Option<CardId>,
        set_aside: &[CardId],
    ) -> Option<ReconstructedLasting> {
        None
    }

    /// Infers a simple `Until::EndOfTurn` lasting effect from an `in_play` copy of `card`
    /// on the active player's turn when a view producer omits EndOfTurn lastings.
    fn infer_turn_lasting(
        g: &Game,
        card: Card,
        owner: PlayerId,
        source: CardId,
    ) -> Option<ReconstructedLasting> {
        None
    }

    /// Whether `p` may play `id` from their hand now.
    fn can_play(g: &Game, p: PlayerId, id: CardId) -> bool {
        true
    }

    /// Whether `p` may buy `card` (a card, Event or Project) when they can afford it.
    fn can_buy(g: &Game, p: PlayerId, card: Card) -> bool {
        true
    }

    /// Builds the Kingdom pile named `card` if it isn't 10 (or 8/12) plain copies.
    /// Returns whether it did.
    fn build_kingdom_pile(g: &mut Game, card: Card) -> bool {
        false
    }

    /// Adds what the cards and landscapes in the game need: piles, decks, set-aside cards,
    /// an Ally, ... Look at the whole game (`setup::in_game`), not at who added what, and
    /// add only what is missing: this runs until nothing changes, at the start and again
    /// whenever cards join mid-game (Divine Wind).
    fn ensure(g: &mut Game, s: &mut Setup) {}

    /// One-shot setup for the cards and landscapes that joined (`s.joined`), once `ensure`
    /// has settled: tokens on piles, starting resources, choices among the piles, ...
    fn setup(g: &mut Game, s: &mut Setup) {}

    /// Whether `id`, being shuffled into `p`'s deck, goes on the bottom of the shuffled
    /// cards (Shadow cards). The player orders the cards that do.
    fn bottom_when_shuffled(g: &Game, p: PlayerId, id: CardId) -> bool {
        false
    }

    /// Adds the cards `p` may play as if they were in their hand (Shadow cards in the deck).
    fn playable_as_if_in_hand(g: &Game, p: PlayerId, out: &mut Vec<CardId>) {}

    /// Whether unused Action plays can be used as Buys.
    fn actions_are_buys(g: &Game) -> bool {
        false
    }

    /// Changes a player's starting deck (Heirlooms, ...).
    fn modify_starting_deck(g: &Game, p: PlayerId, deck: &mut Vec<Card>) {}

    /// Reacts to `event` as it is logged, for effects that only change counters and
    /// never move cards or ask anything (Patron's +1 Coffers when revealed).
    fn on_event(g: &mut Game, event: &Event) {}

    /// Whether `p` takes a turn in an extra round after the game ends (Fleet).
    fn final_round(g: &Game, p: PlayerId) -> bool {
        false
    }
}

/// The game as it was before a step of an ability ran (see [`SetRules::after_step`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Step {
    /// The step's player's [`Player::coins_got`](crate::game::Player::coins_got).
    pub coins: u32,
    pub actions: u32,
    /// [`Game::next_lasting`]: the lasting effects from this id on are the step's.
    pub lastings: u32,
}

/// The bonuses a play gives before the card's script runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Bonus {
    pub plus: Plus,
    pub coins: u32,
    pub potions: u32,
}

/// A lasting effect reconstructed from an external view by its set's [`SetRules`].
#[derive(Clone, Debug)]
pub(crate) struct ReconstructedLasting {
    pub until: Until,
    /// Keep the claimed `source` copy of `card` in `owner`'s `in_play` (Duration card).
    pub keeps_source: bool,
    /// Cards held in `owner`'s `set_aside` for this effect (`Lasting::holds`).
    pub holds: Vec<CardId>,
    /// Whether `holds` are face-up (publicly visible in `set_aside`, e.g. Blockade, Cargo Ship).
    pub face_up_holds: bool,
    pub data: Scratch,
}

impl ReconstructedLasting {
    pub(crate) fn duration(data: Scratch) -> Self {
        Self {
            until: Until::Removed,
            keeps_source: true,
            holds: vec![],
            face_up_holds: false,
            data,
        }
    }

    pub(crate) fn duration_pick(card: CardId, mut data: Scratch) -> Self {
        data.pick = Some(card);
        Self {
            until: Until::Removed,
            keeps_source: true,
            holds: vec![card],
            face_up_holds: false,
            data,
        }
    }

    pub(crate) fn duration_pick_face_up(card: CardId, mut data: Scratch) -> Self {
        data.pick = Some(card);
        Self {
            until: Until::Removed,
            keeps_source: true,
            holds: vec![card],
            face_up_holds: true,
            data,
        }
    }

    pub(crate) fn duration_cards(cards: Vec<CardId>, mut data: Scratch) -> Self {
        data.cards = cards.clone();
        Self {
            until: Until::Removed,
            keeps_source: true,
            holds: cards,
            face_up_holds: false,
            data,
        }
    }

    pub(crate) fn end_of_turn(data: Scratch) -> Self {
        Self {
            until: Until::EndOfTurn,
            keeps_source: false,
            holds: vec![],
            face_up_holds: false,
            data,
        }
    }
}

/// Bitmask of all seats other than `owner`, for attack Duration target masks.
pub(crate) fn others_mask(g: &Game, owner: PlayerId) -> i32 {
    (0..g.num_players())
        .filter(|&i| i != owner.index())
        .fold(0, |m, i| m | (1 << i))
}

macro_rules! sets {
    ($($set:ident => $module:ident,)*) => {
        $(pub(crate) mod $module;)*

        /// Each set's own game state.
        #[derive(Clone, Debug, Default, Serialize, Deserialize)]
        pub(crate) struct Ext {
            $(pub $module: $module::State,)*
        }

        pub(crate) fn resume(g: &mut Game, f: &mut CardFrame, input: Input) -> Flow {
            if let Some(held) = f.held.take() {
                return *held;
            }
            let before = Step {
                coins: g.player(f.player).coins_got,
                actions: g.turn.actions,
                lastings: g.next_lasting,
            };
            $(<$module::Rules as SetRules>::before_step(g, f);)*
            // The Exile rule applies to cards of every set.
            let set = match f.hook {
                Hook::Ability(EXILE_DISCARD) => Set::Menagerie,
                _ => f.card.set(),
            };
            let mut flow = match set {
                $(Set::$set => <$module::Rules as SetRules>::run(g, f, input),)*
            }
            .unwrap_or_else(Flow::done);
            if g.turn.ignore_plus_actions && g.turn.actions > before.actions {
                g.turn.actions = before.actions;
            }
            $(<$module::Rules as SetRules>::after_step(g, f, &before, &mut flow);)*
            flow
        }

        pub(crate) fn triggers(g: &Game, occ: &Occasion, out: &mut Vec<Trigger>) {
            $(<$module::Rules as SetRules>::triggers(g, occ, out);)*
        }

        pub(crate) fn discount(g: &Game, card: Card, id: Option<CardId>) -> u8 {
            let total = 0 $(+ <$module::Rules as SetRules>::discount(g, card, id))*;
            total.min(u8::MAX as usize) as u8
        }

        pub(crate) fn fixed_cost(g: &Game, card: Card, id: Option<CardId>) -> Option<Cost> {
            None$(.or_else(|| <$module::Rules as SetRules>::fixed_cost(g, card, id)))*
        }

        pub(crate) fn pays_otherwise(g: &Game, p: PlayerId, card: Card) -> bool {
            false $(|| <$module::Rules as SetRules>::pays_otherwise(g, p, card))*
        }

        pub(crate) fn can_use_way(g: &Game, id: CardId, way: Card) -> bool {
            true $(&& <$module::Rules as SetRules>::can_use_way(g, id, way))*
        }

        pub(crate) fn card_types(g: &Game, card: Card) -> Types {
            let mut types = card.types();
            loop {
                // All sets see the same input. Charlatan can make a Curse a Treasure,
                // which then qualifies for Enlightenment regardless of set order.
                let next = types $(| <$module::Rules as SetRules>::grant_types(g, card, types))*;
                if next == types {
                    return types;
                }
                types = next;
            }
        }

        pub(crate) fn modify_bonus(g: &Game, p: PlayerId, id: CardId, bonus: &mut Bonus) {
            let card = g.card(id);
            bonus.coins = None$(.or_else(|| <$module::Rules as SetRules>::coin_value(g, p, card)))*
                .unwrap_or_else(|| bonus.coins $(+ <$module::Rules as SetRules>::extra_coins(g, p, card))*);
        }

        pub(crate) fn extra_runs(g: &Game, p: PlayerId, id: CardId) -> u32 {
            0 $(+ <$module::Rules as SetRules>::extra_runs(g, p, id))*
        }

        pub(crate) fn behavior(g: &Game, id: CardId) -> Option<Card> {
            None$(.or_else(|| <$module::Rules as SetRules>::behavior(g, id)))*
        }

        pub(crate) fn vp(g: &Game, p: PlayerId, card: Card) -> Option<i32> {
            match card.set() {
                $(Set::$set => <$module::Rules as SetRules>::vp(g, p, card),)*
            }
        }

        pub(crate) fn bonus_vp(g: &Game, p: PlayerId) -> Vec<(Card, i32)> {
            let mut out = vec![];
            $(<$module::Rules as SetRules>::bonus_vp(g, p, &mut out);)*
            out
        }

        pub(crate) fn notes(g: &Game) -> Vec<crate::Note> {
            let mut out = vec![];
            $(<$module::Rules as SetRules>::notes(g, &mut out);)*
            out
        }

        pub(crate) fn modify_decision(g: &Game, f: &CardFrame, d: &mut Decision) {
            $(<$module::Rules as SetRules>::modify_decision(g, f, d);)*
        }

        pub(crate) fn plain_effect(l: &mut Lasting, p: PlayerId) {
            $(<$module::Rules as SetRules>::plain_effect(l, p);)*
        }

        /// When `l` ends, in its players' terms (see [`SetRules::lasting_ends`]).
        pub(crate) fn lasting_ends(g: &Game, l: &Lasting) -> Until {
            if l.ending {
                return Until::EndOfTurn;
            }
            if l.until != Until::Removed {
                return l.until;
            }
            match l.card.set() {
                $(Set::$set => <$module::Rules as SetRules>::lasting_ends(g, l),)*
            }
            .unwrap_or(Until::StartOfTurn(l.owner))
        }

        pub(crate) fn lasting_tokens(l: &Lasting) -> Option<u32> {
            match l.card.set() {
                $(Set::$set => <$module::Rules as SetRules>::lasting_tokens(l),)*
            }
        }

        pub(crate) fn reconstruct_lasting(
            g: &Game,
            spec: &crate::position::LastingSpec,
            source: Option<CardId>,
            set_aside: &[CardId],
        ) -> Option<ReconstructedLasting> {
            match spec.card.set() {
                $(Set::$set => <$module::Rules as SetRules>::reconstruct_lasting(g, spec, source, set_aside),)*
            }
        }

        pub(crate) fn infer_turn_lasting(
            g: &Game,
            card: Card,
            owner: PlayerId,
            source: CardId,
        ) -> Option<ReconstructedLasting> {
            match card.set() {
                $(Set::$set => <$module::Rules as SetRules>::infer_turn_lasting(g, card, owner, source),)*
            }
        }

        pub(crate) fn can_play(g: &Game, p: PlayerId, id: CardId) -> bool {
            true $(&& <$module::Rules as SetRules>::can_play(g, p, id))*
        }

        pub(crate) fn can_buy(g: &Game, p: PlayerId, card: Card) -> bool {
            true $(&& <$module::Rules as SetRules>::can_buy(g, p, card))*
        }

        pub(crate) fn build_kingdom_pile(g: &mut Game, card: Card) -> bool {
            match card.set() {
                $(Set::$set => <$module::Rules as SetRules>::build_kingdom_pile(g, card),)*
            }
        }

        pub(crate) fn ensure(g: &mut Game, s: &mut Setup) {
            $(<$module::Rules as SetRules>::ensure(g, s);)*
        }

        pub(crate) fn setup(g: &mut Game, s: &mut Setup) {
            $(<$module::Rules as SetRules>::setup(g, s);)*
        }

        pub(crate) fn bottom_when_shuffled(g: &Game, p: PlayerId, id: CardId) -> bool {
            false $(|| <$module::Rules as SetRules>::bottom_when_shuffled(g, p, id))*
        }

        pub(crate) fn playable_as_if_in_hand(g: &Game, p: PlayerId, out: &mut Vec<CardId>) {
            $(<$module::Rules as SetRules>::playable_as_if_in_hand(g, p, out);)*
        }

        pub(crate) fn actions_are_buys(g: &Game) -> bool {
            false $(|| <$module::Rules as SetRules>::actions_are_buys(g))*
        }

        pub(crate) fn modify_starting_deck(g: &Game, p: PlayerId, deck: &mut Vec<Card>) {
            $(<$module::Rules as SetRules>::modify_starting_deck(g, p, deck);)*
        }

        pub(crate) fn on_event(g: &mut Game, event: &Event) {
            $(<$module::Rules as SetRules>::on_event(g, event);)*
        }

        pub(crate) fn final_round(g: &Game, p: PlayerId) -> bool {
            false $(|| <$module::Rules as SetRules>::final_round(g, p))*
        }
    };
}

sets! {
    Base => base,
    Intrigue => intrigue,
    Seaside => seaside,
    Alchemy => alchemy,
    Prosperity => prosperity,
    CornucopiaGuilds => cornucopia_guilds,
    Hinterlands => hinterlands,
    DarkAges => dark_ages,
    Adventures => adventures,
    Empires => empires,
    Nocturne => nocturne,
    Renaissance => renaissance,
    Menagerie => menagerie,
    Allies => allies,
    Plunder => plunder,
    RisingSun => rising_sun,
    Arcana => arcana,
    Promos => promos,
}

/// How many cards a hand is ([`Game::hand_size`]).
pub(crate) fn hand_size(g: &Game) -> usize {
    arcana::hand_size(g)
}

/// The turn player's Duration effects (from [`CardFrame::add_duration`]), if `occ` is a
/// `StartTurn`: what happens "at the start of each of your turns" (Hireling) does so on
/// every one, the turn it is played at the start of included.
pub(crate) fn turn_durations<'a>(g: &'a Game, occ: &Occasion) -> impl Iterator<Item = &'a Lasting> {
    let player = match *occ {
        Occasion::StartTurn { player } => Some(player),
        _ => None,
    };
    g.lasting()
        .iter()
        .filter(move |l| Some(l.owner) == player && l.until == Until::Removed)
}

/// The Duration effects due "at the start of your next turn", if `occ` is a `StartTurn`:
/// the turn player's, made on an earlier turn of theirs (one played during this start of
/// turn waits for the next).
pub(crate) fn due_durations<'a>(g: &'a Game, occ: &Occasion) -> impl Iterator<Item = &'a Lasting> {
    turn_durations(g, occ).filter(|l| l.turn < g.player(l.owner).turns_taken)
}

/// The start-of-turn trigger that resolves Duration effect `l` as its card's `ability`.
/// The ability calls [`CardFrame::end_lasting`].
pub(crate) fn duration_trigger(l: &Lasting, ability: u8) -> Trigger {
    let t = Trigger::new(l.owner, l.card, ability).via_lasting(l.id);
    match l.source {
        Some(c) => t.on(c),
        None => t,
    }
}

/// Ability numbers any card can be run with, above every card's own. One enum, so that the
/// compiler rejects two that collide or one past 255.
#[repr(u8)]
enum Reserved {
    Sun = 252,
    ExileDiscard,
    PayOtherwise,
    Overpay,
}

/// An Omen's "+1 Sun" is resolved as the card's ability with this number.
pub(crate) const SUN: u8 = Reserved::Sun as u8;
/// The Exile rule ("when you gain a card, you may discard its copies from Exile"), as an
/// ability of the gained card, whatever its set: [`resume`] sends it to Menagerie.
pub(crate) const EXILE_DISCARD: u8 = Reserved::ExileDiscard as u8;
/// Paying for a card another way than with its cost (Animal Fair) is offered as the card's
/// ability with this number, which finishes with `Value::Bool(true)` if it was paid that way.
pub(crate) const PAY_OTHERWISE: u8 = Reserved::PayOtherwise as u8;
/// Overpay is resolved as the bought card's ability with this number.
pub(crate) const OVERPAY: u8 = Reserved::Overpay as u8;

/// What following `card`'s instructions does before anything else, its vanilla bonuses
/// included: an Omen's "+1 Sun".
pub(crate) fn prelude(card: Card, player: PlayerId, id: CardId) -> Option<Frame> {
    card.is(Types::OMEN).then(|| {
        let f = CardFrame::new(card, Hook::Ability(SUN), player, Some(id));
        Frame::Card(Box::new(f))
    })
}

/// "your" or "P2's", for a label shown to `me` about `owner`'s cards.
pub(crate) fn whose(me: PlayerId, owner: PlayerId) -> String {
    if me == owner {
        "your".into()
    } else {
        format!("{owner}'s")
    }
}

/// The names of `cards`, for a label: "Copper, Estate".
pub(crate) fn names(g: &Game, cards: &[CardId]) -> String {
    cards
        .iter()
        .map(|&c| g.card(c).name())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Those of `cards` still taken off `p`'s deck by a look or reveal ([`Game::held`]): the
/// stop-moving rule lets the effect move only those.
pub(crate) fn looking(g: &Game, p: PlayerId, cards: &[CardId]) -> Vec<CardId> {
    cards.iter().copied().filter(|&c| g.held(p, c)).collect()
}

/// The window of `card` having left a Supply pile other than by a gain or trash: call it
/// right after such a move, so that what answers it (Search on a pile it emptied) does so
/// at once.
pub(crate) fn left_supply(player: PlayerId, card: CardId) -> Flow {
    Flow::Call(Frame::window(Occasion::LeaveSupply { player, card }))
}

/// Puts back on `p`'s deck those of `cards` (top first) still taken off it by a look or
/// reveal.
pub(crate) fn put_back(g: &mut Game, p: PlayerId, cards: &[CardId]) {
    for &c in cards.iter().rev() {
        if g.held(p, c) {
            g.move_card(c, Zone::Deck(p), Pos::Top);
        }
    }
}

/// The chosen `Opt::Mode`s as a bit mask, to resolve in printed order with [`take_mode`].
pub(crate) fn mode_mask(input: Input) -> i32 {
    input.options().iter().fold(0, |m, o| match o {
        Opt::Mode(i) => m | 1 << i,
        _ => m,
    })
}

/// Takes the first mode left in `f.s.m`, in printed order.
pub(crate) fn take_mode(f: &mut CardFrame) -> Option<u8> {
    if f.s.m == 0 {
        return None;
    }
    let i = f.s.m.trailing_zeros() as u8;
    f.s.m &= !(1 << i);
    Some(i)
}

/// Which ability of a card is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Hook {
    /// Played (cards), bought (Events, Projects), used (Ways), received (Boons, Hexes).
    Main,
    /// A triggered or other numbered ability, numbered by the card's set module.
    Ability(u8),
}

/// The suspended state of one card ability.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CardFrame {
    pub card: Card,
    pub hook: Hook,
    /// Whose ability it is.
    pub player: PlayerId,
    /// The physical card the ability is on (for a Way: the card played), if any.
    pub this: Option<CardId>,
    /// For Attacks: the other players affected, in turn order.
    pub targets: Vec<PlayerId>,
    /// The cards playing this one (Throne Room, ...), innermost last.
    pub chain: Vec<CardId>,
    /// For a triggered ability: what triggered it.
    pub occ: Option<Occasion>,
    /// For a triggered ability: the lasting effect it comes from.
    pub lasting: Option<u32>,
    /// For a triggered ability: its `Trigger::data`; for overpay: the amount.
    pub data: i32,
    #[serde(default)]
    pub choice_cost: Option<Cost>,
    #[serde(default)]
    pub choice_subject: Option<PlayerId>,
    pub pc: u8,
    /// Free for the script's use between steps.
    pub s: Scratch,
    /// A step's flow, deferred until the frame called in its place returns.
    pub held: Option<Box<Flow>>,
    /// The +Cards this ability gives its player are +$ instead, and its +$ are +Cards:
    /// the card's own instructions, followed for a play using Way of the Chameleon.
    #[serde(default)]
    pub exchange: bool,
}

impl CardFrame {
    pub(crate) fn new(card: Card, hook: Hook, player: PlayerId, this: Option<CardId>) -> CardFrame {
        CardFrame {
            choice_cost: None,
            choice_subject: None,
            card,
            hook,
            player,
            this,
            targets: vec![],
            chain: vec![],
            occ: None,
            lasting: None,
            data: 0,
            pc: 0,
            s: Scratch::default(),
            held: None,
            exchange: false,
        }
    }

    /// Defers `flow` until this frame is next resumed (after the frame called instead).
    pub(crate) fn hold(&mut self, flow: Flow) {
        self.held = Some(Box::new(flow));
    }

    /// The card this ability is on. Panics for abilities that have none.
    pub(crate) fn this(&self) -> CardId {
        self.this.expect("ability has a physical card")
    }

    /// The cards that stay in play while a Duration effect of this play lasts, innermost
    /// first: this card, the card that played it, and further up the chain only while the
    /// card played is a Duration (a Throne Room that plays a Throne Room that plays a
    /// Duration doesn't stay; one that plays a Mastermind that plays a Duration does). A
    /// Command card doesn't stay for the Throne Room it played from where it was.
    pub(crate) fn keeps(&self, g: &Game) -> Vec<CardId> {
        let mut keeps: Vec<CardId> = self.this.into_iter().collect();
        for &c in self.chain.iter().rev() {
            if keeps
                .last()
                .is_some_and(|&inner| !g.is(inner, Types::DURATION))
            {
                break;
            }
            keeps.push(c);
        }
        keeps
    }

    /// Schedules this play's Duration effect: a [`crate::Lasting`] that keeps this card
    /// (and whatever played it) in play until removed.
    pub(crate) fn add_duration(&self, g: &mut Game, data: Scratch) -> u32 {
        let keeps = self.keeps(g);
        g.add_lasting(
            self.card,
            self.player,
            self.this,
            keeps,
            Until::Removed,
            data,
        )
    }

    /// Ends the lasting effect this triggered ability comes from, returning it.
    pub(crate) fn end_lasting(&self, g: &mut Game) -> Option<Lasting> {
        self.lasting.and_then(|id| g.remove_lasting(id))
    }

    /// The chain to pass when this card plays another card.
    pub(crate) fn chain_for_child(&self) -> Vec<CardId> {
        self.chain.iter().copied().chain(self.this).collect()
    }

    fn ask(&self, player: PlayerId, kind: DecisionKind, purpose: Purpose) -> Flow {
        Flow::Ask(Decision {
            plays: vec![],
            public_choice: matches!(purpose, Purpose::Mode | Purpose::Either),
            player,
            kind,
            purpose,
            source: Some(self.card),
            about: vec![],
            question: None,
        })
    }

    pub(crate) fn ask_cards(
        &self,
        candidates: Vec<CardId>,
        min: usize,
        max: usize,
        purpose: Purpose,
    ) -> Flow {
        self.ask_cards_for(self.player, candidates, min, max, purpose)
    }

    /// Ask `player` to choose `min..=max` of `candidates` (clamped to how many there are).
    pub(crate) fn ask_cards_for(
        &self,
        player: PlayerId,
        candidates: Vec<CardId>,
        min: usize,
        max: usize,
        purpose: Purpose,
    ) -> Flow {
        let max = max.min(candidates.len());
        let min = min.min(max);
        self.ask(
            player,
            DecisionKind::Cards {
                candidates,
                min,
                max,
                ordered: false,
            },
            purpose,
        )
    }

    /// Ask for all of `cards` in an order, top first.
    pub(crate) fn ask_order(&self, cards: Vec<CardId>, purpose: Purpose) -> Flow {
        let n = cards.len();
        self.ask(
            self.player,
            DecisionKind::Cards {
                candidates: cards,
                min: n,
                max: n,
                ordered: true,
            },
            purpose,
        )
    }

    pub(crate) fn ask_pile(&self, piles: Vec<PileId>, optional: bool, purpose: Purpose) -> Flow {
        self.ask_pile_for(self.player, piles, optional, purpose)
    }

    pub(crate) fn ask_pile_for(
        &self,
        player: PlayerId,
        piles: Vec<PileId>,
        optional: bool,
        purpose: Purpose,
    ) -> Flow {
        self.ask(player, DecisionKind::Pile { piles, optional }, purpose)
    }

    /// Ask whether to do `yes` ("Trash Engineer to gain a card costing up to $4"), what
    /// answering `Opt::Yes` does, in the card's words.
    pub(crate) fn ask_yes_no(&self, purpose: Purpose, yes: impl Into<String>) -> Flow {
        self.ask_yes_no_for(self.player, purpose, yes)
    }

    pub(crate) fn ask_yes_no_for(
        &self,
        player: PlayerId,
        purpose: Purpose,
        yes: impl Into<String>,
    ) -> Flow {
        self.ask_yes_or_for(player, purpose, yes, "No")
    }

    /// [`CardFrame::ask_yes_no`] where answering `Opt::No` does something too ("Put it
    /// back").
    pub(crate) fn ask_yes_or(
        &self,
        purpose: Purpose,
        yes: impl Into<String>,
        no: impl Into<String>,
    ) -> Flow {
        self.ask_yes_or_for(self.player, purpose, yes, no)
    }

    pub(crate) fn ask_yes_or_for(
        &self,
        player: PlayerId,
        purpose: Purpose,
        yes: impl Into<String>,
        no: impl Into<String>,
    ) -> Flow {
        self.ask_choose_for(
            player,
            vec![Opt::Yes, Opt::No],
            vec![yes.into(), no.into()],
            1,
            1,
            purpose,
        )
    }

    /// Ask to pick `min..=max` of the card's numbered choices; answers are `Opt::Mode(i)`.
    pub(crate) fn ask_modes(&self, labels: &[impl AsRef<str>], min: usize, max: usize) -> Flow {
        self.ask_numbered(self.player, labels, min, max, Purpose::Mode)
    }

    /// Ask to pick one of alternatives that aren't a "choose" (`Purpose::Either`); answers
    /// are `Opt::Mode(i)`.
    pub(crate) fn ask_either(&self, labels: &[impl AsRef<str>]) -> Flow {
        self.ask_numbered(self.player, labels, 1, 1, Purpose::Either)
    }

    pub(crate) fn ask_numbered(
        &self,
        player: PlayerId,
        labels: &[impl AsRef<str>],
        min: usize,
        max: usize,
        purpose: Purpose,
    ) -> Flow {
        let options = (0..labels.len()).map(|i| Opt::Mode(i as u8)).collect();
        let labels = labels.iter().map(|s| s.as_ref().to_string()).collect();
        self.ask_choose_for(player, options, labels, min, max, purpose)
    }

    pub(crate) fn ask_choose_for(
        &self,
        player: PlayerId,
        options: Vec<Opt>,
        labels: Vec<String>,
        min: usize,
        max: usize,
        purpose: Purpose,
    ) -> Flow {
        let max = max.min(options.len());
        let min = min.min(max);
        self.ask(
            player,
            DecisionKind::Choose {
                options,
                labels,
                min,
                max,
            },
            purpose,
        )
    }

    pub(crate) fn ask_name(&self) -> Flow {
        self.ask_name_for(self.player)
    }

    pub(crate) fn ask_name_for(&self, player: PlayerId) -> Flow {
        self.ask(player, DecisionKind::NameCard, Purpose::Name)
    }

    pub(crate) fn ask_number(&self, min: i32, max: i32, purpose: Purpose) -> Flow {
        self.ask(self.player, DecisionKind::Number { min, max }, purpose)
    }

    /// Asks how much Debt to pay off before losing `loss` $. Debt can be paid off at any time
    /// in the player's turn, but it is only asked where paying after the loss would pay less.
    pub(crate) fn ask_debt_before_loss(&self, g: &Game, loss: u32) -> Option<Flow> {
        let (debt, coins) = (g.player(self.player).debt, g.funds(self.player).0);
        (coins > 0 && loss > 0 && debt > coins.saturating_sub(loss)).then(|| {
            self.ask_number(0, debt.min(coins) as i32, Purpose::Other)
                .question("pay off how much Debt first?")
        })
    }
}
