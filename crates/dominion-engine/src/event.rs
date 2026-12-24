use crate::game::Token;
use crate::{Card, Note, PileId, PlayerId, Zone};
use serde::{Deserialize, Serialize};

/// Where a gained card goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dest {
    Discard,
    Hand,
    DeckTop,
    /// Set aside by the effect that gains it (Blockade, ...), which tracks it.
    SetAside,
}

/// Where a trashed card was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrashedFrom {
    /// A player's cards.
    Player,
    /// A Supply pile (Lurker, Salt the Earth).
    Supply,
    /// A pile outside the Supply (Gladiator's, set aside for Ferryman).
    Pile,
}

/// Whether `replayed` is the log `saved` was, where `saved` may come from a build that
/// kept less: a trash's source, and a turn's number and extra turn, are compared only
/// where they were saved.
pub fn logs_agree(saved: &[Event], replayed: &[Event]) -> bool {
    saved.len() == replayed.len()
        && saved.iter().zip(replayed).all(|(s, r)| match (s, r) {
            (
                Event::Trashed {
                    player,
                    card,
                    from: None,
                },
                Event::Trashed {
                    player: p, card: c, ..
                },
            ) => player == p && card == c,
            (
                Event::TurnStart {
                    player,
                    turn,
                    number: 0,
                    extra: None,
                },
                Event::TurnStart {
                    player: p, turn: t, ..
                },
            ) => player == p && turn == t,
            _ => s == r,
        })
}

/// Something that happened, in order. The log holds only public information; e.g.
/// [`Event::Drew`] records a count, not which cards.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    TurnStart {
        player: PlayerId,
        /// Which of the player's turns it is, every kind counted.
        turn: u32,
        /// The turn as dominion.games numbers it: the player's regular turns so far, so
        /// an extra or Fleet turn has the number of the turn before it. 0 in a log saved
        /// before it was kept.
        #[serde(default, skip_serializing_if = "is_zero")]
        number: u32,
        /// The card that gave it, for an extra turn or a turn of Fleet's round.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extra: Option<Card>,
    },
    /// `player` skipped the turn they would have taken next (Lich): the extra turn from
    /// `extra`, if it was one.
    TurnSkipped {
        player: PlayerId,
        extra: Option<Card>,
    },
    /// `player`'s extra turn from `source` doesn't happen: it would be a third turn in a
    /// row.
    ExtraTurnLost {
        player: PlayerId,
        source: Card,
    },
    Played {
        player: PlayerId,
        card: Card,
    },
    /// Used a Way instead of following the played card's instructions.
    UsedWay {
        player: PlayerId,
        card: Card,
        way: Card,
    },
    /// Named a card (Wishing Well, Contraband, ...), which everyone hears.
    Named {
        player: PlayerId,
        card: Card,
    },
    /// Public option labels chosen, or a public number with what it means.
    Chosen {
        player: PlayerId,
        source: Option<Card>,
        choices: Vec<String>,
    },
    /// Tokens on a card or landscape, or placed by one on a pile.
    CardCounter {
        player: Option<PlayerId>,
        card: Card,
        pile: Option<PileId>,
        delta: i32,
    },
    Bought {
        player: PlayerId,
        card: Card,
    },
    BoughtLandscape {
        player: PlayerId,
        card: Card,
    },
    Overpaid {
        player: PlayerId,
        amount: u32,
        potions: u32,
    },
    Gained {
        player: PlayerId,
        card: Card,
        to: Dest,
    },
    /// `player` trashed `card`, which was `from` a player's cards or a pile's (Lurker).
    Trashed {
        player: PlayerId,
        card: Card,
        /// None in a log saved before it was kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<TrashedFrom>,
    },
    Discarded {
        player: PlayerId,
        card: Card,
    },
    /// `player` exchanged `card` (returned to its pile) for `into` (to their discard pile).
    Exchanged {
        player: PlayerId,
        card: Card,
        into: Card,
    },
    /// A card went onto the deck: `card` if everyone knew which it was.
    TopDecked {
        player: PlayerId,
        #[serde(default)]
        card: Option<Card>,
    },
    SetAside {
        player: PlayerId,
        card: Card,
    },
    Revealed {
        player: PlayerId,
        card: Card,
    },
    RevealedHand {
        player: PlayerId,
        cards: Vec<Card>,
    },
    Drew {
        player: PlayerId,
        count: usize,
    },
    Shuffled {
        player: PlayerId,
    },
    /// Received a Boon, Hex, State or Artifact, or took a token.
    Received {
        player: PlayerId,
        card: Card,
    },
    /// A pile's top card and the copies of it right under it went to its bottom.
    Rotated {
        player: PlayerId,
        pile: crate::PileId,
    },
    /// Cards moved from one zone to another with no event of their own (onto a mat, into a
    /// hand from set aside, a deck into its discard pile, back to a pile, ...): `count` of
    /// them, of which `cards` are the ones everyone knew which they were. `player` is the
    /// owner of `from`, else of `to`, else the acting player. Logged by the game itself, for every card moved
    /// with no other event. (`from` is `None` only in logs saved before it was recorded.)
    Moved {
        player: PlayerId,
        #[serde(default)]
        from: Option<Zone>,
        to: Zone,
        #[serde(default)]
        cards: Vec<Card>,
        #[serde(default = "one")]
        count: usize,
        /// Under the cards already in `to`.
        #[serde(default)]
        bottom: bool,
        /// Under that many of the cards already in `to`, if not on top or at the bottom.
        #[serde(default)]
        under: usize,
    },
    /// `player` looked at the top `count` cards of their deck.
    Looked {
        player: PlayerId,
        count: usize,
    },
    /// A counter changed by `delta`: a player's (`player`), a pile's (`pile`) or the
    /// game's (neither).
    Counter {
        player: Option<PlayerId>,
        pile: Option<PileId>,
        counter: Counter,
        delta: i32,
    },
    /// `player`'s Adventures `token` went onto `pile`, or off its pile (`None`).
    TokenMoved {
        player: PlayerId,
        token: Token,
        pile: Option<PileId>,
    },
    /// `player` took (`on`) or lost a marker token.
    Marker {
        player: PlayerId,
        marker: Marker,
        on: bool,
    },
    /// `player` returned a State or removed their cube from a Project (Storage).
    Returned {
        player: PlayerId,
        card: Card,
    },
    /// An ability of `card` of `player`'s began to resolve (a Duration's, a Reaction's, a
    /// landscape's, ...): logged before the first thing it does.
    Resolved {
        player: PlayerId,
        card: Card,
    },
    /// An ability every player has in games using `card` (Shaman's "In games using
    /// this") began to resolve for `player`: logged like [`Event::Resolved`].
    ResolvedFor {
        player: PlayerId,
        card: Card,
    },
    /// +Actions, +Buys or +$ that `player` got other than from a card's own play (from a
    /// Duration's later part, a landscape, a Boon, ...), after what gave them.
    Bonus {
        player: PlayerId,
        actions: u32,
        buys: u32,
        coins: u32,
    },
    /// `player` is unaffected by `attack` because of `by`.
    Unaffected {
        player: PlayerId,
        attack: Card,
        by: Card,
    },
    /// `player` returned to their Action phase.
    ReturnedToAction {
        player: PlayerId,
    },
    /// `player` called `card` from their Tavern mat.
    Called {
        player: PlayerId,
        card: Card,
    },
    /// A pile joined the game during play (Divine Wind's, and those their setup adds):
    /// `count` cards, in the Supply or not.
    PileAdded {
        pile: PileId,
        count: usize,
        supply: bool,
    },
    /// A pile left the game (Divine Wind): it is no card's pile any more.
    PileRemoved {
        pile: PileId,
    },
    /// A landscape or Artifact joined the game during play, or setup put `card` into `to`
    /// (Necromancer's Zombies into the trash).
    Added {
        card: Card,
        #[serde(default)]
        to: Option<Zone>,
    },
    /// Public state that setup made during play (the Bane, Ferryman's pile, Druid's Boons,
    /// Riverboat's card, the Black Market deck's cards), as a [`View`](crate::View) note.
    Noted {
        note: Note,
    },
}

fn one() -> usize {
    1
}

/// A count of tokens [`Event::Counter`] reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Counter {
    Coffers,
    Villagers,
    Favors,
    Debt,
    VpTokens,
    /// Coin tokens on a Pirate Ship mat.
    PirateShip,
    /// Embargo's Curse tokens.
    Embargo,
    /// Trade Route's coin token on a pile, or coin tokens on the Trade Route mat.
    TradeRoute,
    /// Sun tokens on the Prophecy.
    Sun,
}

/// A token a player has or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Marker {
    MinusCard,
    MinusCoin,
    /// The Journey token; `on` is face up.
    Journey,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}
