//! The effect stack.
//!
//! Everything that can be interrupted by a decision or a triggered ability runs as a
//! [`Frame`]: a small hand-written coroutine whose `pc` records where to resume. A frame
//! returns a [`Flow`] to ask a player something, call a child frame, or finish with a
//! [`Value`] that is handed to its parent as [`Input::Return`]. Because frames are plain
//! data, a game can be cloned or serialized mid-effect.

use crate::cards::{self, CardFrame, Hook};
use crate::decision::{Decision, DecisionKind, Move, Opt, Purpose, Response};
use crate::event::{Dest, Event, TrashedFrom};
use crate::game::{
    EndReason, ExtraLimit, ExtraTurn, GainState, Instructions, Mark, Phase, PlayState, Pos,
    TrashState, Until, Zone,
};
use crate::journal::{EffectEnd, TurnKind};
use crate::trigger::{Occasion, Window};
use crate::{Card, CardId, Game, Kind, PileId, PlayerId, Types, Verb};
use serde::{Deserialize, Serialize};

pub(crate) enum Input {
    Start,
    Return(Value),
    Response(Response),
}

impl Input {
    /// Cards chosen in a response, or returned by a child frame.
    pub(crate) fn cards(self) -> Vec<CardId> {
        match self {
            Input::Response(Response::Cards(v)) | Input::Return(Value::Cards(v)) => v,
            _ => vec![],
        }
    }

    pub(crate) fn card(self) -> Option<CardId> {
        self.cards().first().copied()
    }

    pub(crate) fn pile(self) -> Option<PileId> {
        match self {
            Input::Response(Response::Pile(p)) => p,
            _ => None,
        }
    }

    pub(crate) fn options(self) -> Vec<Opt> {
        match self {
            Input::Response(Response::Options(v)) => v,
            _ => vec![],
        }
    }

    pub(crate) fn opt(self) -> Option<Opt> {
        self.options().first().copied()
    }

    pub(crate) fn is_yes(&self) -> bool {
        match self {
            Input::Response(Response::Options(v)) => v.first() == Some(&Opt::Yes),
            Input::Return(Value::Bool(b)) => *b,
            _ => false,
        }
    }

    pub(crate) fn number(&self) -> Option<i32> {
        match self {
            Input::Response(Response::Number(n)) => Some(*n),
            _ => None,
        }
    }

    pub(crate) fn name(&self) -> Option<Card> {
        match self {
            Input::Response(Response::Name(c)) => Some(*c),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) enum Value {
    #[default]
    None,
    Cards(Vec<CardId>),
    Bool(bool),
    /// A window's result: one flag per occasion.
    Flags(Vec<bool>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Flow {
    Done(Value),
    /// Resume this frame again immediately with [`Input::Start`].
    Continue,
    Call(Frame),
    Ask(Decision),
}

impl Flow {
    pub(crate) fn done() -> Flow {
        Flow::Done(Value::None)
    }

    /// Marks the decision asked as being about `cards` (see [`Decision::about`]).
    pub(crate) fn about(mut self, cards: Vec<CardId>) -> Flow {
        if let Flow::Ask(d) = &mut self {
            d.about = cards;
        }
        self
    }

    pub(crate) fn public_choice(mut self) -> Flow {
        if let Flow::Ask(d) = &mut self {
            d.public_choice = true;
        }
        self
    }

    /// Marks `option` of the decision asked as playing one of `cards`, which its player
    /// sees (asking which first if there are several), if one is an Action (see
    /// [`Decision::plays`]).
    pub(crate) fn plays(mut self, g: &Game, option: Opt, cards: &[CardId]) -> Flow {
        if let Flow::Ask(d) = &mut self
            && cards.iter().any(|&c| g.is(c, Types::ACTION))
        {
            d.plays.push(option);
        }
        self
    }

    /// Says in words what the decision asked asks (see [`Decision::question`]).
    pub(crate) fn question(mut self, text: impl Into<String>) -> Flow {
        if let Flow::Ask(d) = &mut self {
            d.question = Some(text.into());
        }
        self
    }
}

/// Where a gain takes its card from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum From {
    Pile(PileId),
    Card(CardId),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Frame {
    Game {
        next: PlayerId,
        pc: u8,
    },
    Turn {
        player: PlayerId,
        pc: u8,
    },
    Play(PlayFrame),
    Card(Box<CardFrame>),
    Window(Box<Window>),
    Draw {
        player: PlayerId,
        count: usize,
        /// Draw until the hand has this many cards instead of drawing `count`.
        #[serde(default)]
        to: Option<usize>,
        drawn: Vec<CardId>,
        started: bool,
        /// Whether it shuffled: once, before drawing, if the deck was short; a draw up to
        /// a hand size each time the deck ran out.
        shuffled: bool,
    },
    /// Shuffles a discard pile into (under) its deck, or a whole deck: the only way cards
    /// are shuffled.
    Shuffle {
        player: PlayerId,
        /// Shuffle the whole deck rather than the discard pile.
        deck: bool,
        count: usize,
        /// The shuffled cards put on the bottom (Shadow cards), for their owner to order.
        bottom: Vec<CardId>,
        pc: u8,
    },
    /// Takes the top cards of a deck into [`Zone::Looking`] (see [`Frame::look`]).
    TopCards {
        player: PlayerId,
        count: usize,
        reveal: bool,
        shuffled: bool,
    },
    Gain {
        player: PlayerId,
        from: From,
        to: Dest,
        bought: bool,
        /// For a bought card: which buy (see [`GainState::buy`]).
        #[serde(default)]
        buy: Option<usize>,
        card: Option<CardId>,
        /// Where `card` was when the gain began.
        #[serde(default)]
        at: Option<Zone>,
        pc: u8,
    },
    Buy {
        player: PlayerId,
        pile: Option<PileId>,
        landscape: Option<Card>,
        card: Option<CardId>,
        /// Which buy this is, once paid for (see [`GainState::buy`]).
        #[serde(default)]
        index: usize,
        pc: u8,
    },
    Trash {
        player: PlayerId,
        cards: Vec<CardId>,
        i: usize,
        /// When the cards were trashed.
        #[serde(default)]
        at: Mark,
    },
    Discard {
        player: PlayerId,
        cards: Vec<CardId>,
        cleanup: bool,
        i: usize,
        /// When the cards were discarded.
        #[serde(default)]
        at: Mark,
    },
    /// Discards cards from play other than in Clean-up: "when you discard this from
    /// play", then an ordinary discard of those still there.
    DiscardFromPlay {
        player: PlayerId,
        cards: Vec<CardId>,
        pc: u8,
    },
    /// Offer to overpay for `card`, just bought: $, then Potions; then its overpay ability.
    Overpay {
        player: PlayerId,
        card: CardId,
        /// Which buy (see [`GainState::buy`]).
        #[serde(default)]
        buy: usize,
        paid: crate::Cost,
        pc: u8,
    },
    /// Receive a Boon or Hex: resolve it, then discard it unless it was kept.
    Receive {
        player: PlayerId,
        card: Card,
        pc: u8,
    },
    /// "Return to your Action phase": ends `player`'s Buy phase, if it is on.
    ReturnToAction {
        player: PlayerId,
        pc: u8,
    },
}

impl Frame {
    pub(crate) fn draw(player: PlayerId, count: usize) -> Frame {
        Frame::Draw {
            player,
            count,
            to: None,
            drawn: vec![],
            started: false,
            shuffled: false,
        }
    }

    /// Draw until `player` has `size` cards in hand, or has no more cards to draw, one
    /// card at a time: it shuffles when the deck has run out and another card is needed.
    pub(crate) fn draw_to(player: PlayerId, size: usize) -> Frame {
        Frame::Draw {
            player,
            count: 0,
            to: Some(size),
            drawn: vec![],
            started: false,
            shuffled: false,
        }
    }

    /// Reveals the top `count` cards of a deck to everyone, like [`Frame::look`].
    pub(crate) fn reveal(player: PlayerId, count: usize) -> Frame {
        Frame::TopCards {
            player,
            count,
            reveal: true,
            shuffled: false,
        }
    }

    /// Takes the top `count` cards of a deck (top first, shuffling first if it has fewer)
    /// for their owner to look at: they are in [`Zone::Looking`], off the deck, until the
    /// frame that called this finishes; then those it didn't move go back on top of the
    /// deck in their order, over anything put there meanwhile.
    pub(crate) fn look(player: PlayerId, count: usize) -> Frame {
        Frame::TopCards {
            player,
            count,
            reveal: false,
            shuffled: false,
        }
    }

    /// Shuffle `player`'s discard pile and put it under their deck.
    pub(crate) fn shuffle(player: PlayerId) -> Frame {
        Frame::Shuffle {
            player,
            deck: false,
            count: 0,
            bottom: vec![],
            pc: 0,
        }
    }

    /// Shuffle `player`'s deck.
    pub(crate) fn shuffle_deck(player: PlayerId) -> Frame {
        Frame::Shuffle {
            player,
            deck: true,
            count: 0,
            bottom: vec![],
            pc: 0,
        }
    }

    /// Gain the top card of `pile`.
    pub(crate) fn gain(player: PlayerId, pile: PileId, to: Dest) -> Frame {
        Frame::Gain {
            player,
            from: From::Pile(pile),
            to,
            bought: false,
            buy: None,
            card: None,
            at: None,
            pc: 0,
        }
    }

    /// Gain a specific card from wherever it is (the trash, a non-Supply pile, ...).
    pub(crate) fn gain_card(player: PlayerId, card: CardId, to: Dest) -> Frame {
        Frame::Gain {
            player,
            from: From::Card(card),
            to,
            bought: false,
            buy: None,
            card: None,
            at: None,
            pc: 0,
        }
    }

    pub(crate) fn trash(player: PlayerId, cards: Vec<CardId>) -> Frame {
        Frame::Trash {
            player,
            cards,
            i: 0,
            at: Mark::default(),
        }
    }

    pub(crate) fn discard(player: PlayerId, cards: Vec<CardId>) -> Frame {
        Frame::Discard {
            player,
            cards,
            cleanup: false,
            i: 0,
            at: Mark::default(),
        }
    }

    pub(crate) fn discard_from_play(player: PlayerId, cards: Vec<CardId>) -> Frame {
        Frame::DiscardFromPlay {
            player,
            cards,
            pc: 0,
        }
    }

    pub(crate) fn overpay(player: PlayerId, card: CardId, buy: usize) -> Frame {
        Frame::Overpay {
            player,
            card,
            buy,
            paid: crate::Cost::ZERO,
            pc: 0,
        }
    }

    pub(crate) fn receive(player: PlayerId, card: Card) -> Frame {
        Frame::Receive {
            player,
            card,
            pc: 0,
        }
    }

    /// Return to the Action phase if it is `player`'s Buy phase, which ends first. The
    /// only way back there.
    pub(crate) fn return_to_action(player: PlayerId) -> Frame {
        Frame::ReturnToAction { player, pc: 0 }
    }

    /// Play `card`, moving it into play first if `move_to_play`. `chain` lists the cards
    /// that are playing it (Throne Room, ...), which stay in play as long as it does. A
    /// play from the hand that `SetRules::can_play` forbids does nothing.
    pub(crate) fn play(
        player: PlayerId,
        card: CardId,
        move_to_play: bool,
        chain: Vec<CardId>,
    ) -> Frame {
        Frame::Play(PlayFrame {
            player,
            card,
            move_to_play,
            chain,
            targets: vec![],
            remaining: vec![],
            again: 0,
            at: Mark::default(),
            pc: 0,
            spends_action: false,
        })
    }

    pub(crate) fn window(occ: Occasion) -> Frame {
        Window::open(occ)
    }

    pub(crate) fn resume(&mut self, g: &mut Game, input: Input) -> Flow {
        match self {
            Frame::Game { next, pc } => resume_game(g, next, pc, input),
            Frame::Turn { player, pc } => resume_turn(g, *player, pc, input),
            Frame::Play(f) => f.resume(g, input),
            Frame::Card(f) => cards::resume(g, f, input),
            Frame::Window(w) => w.resume(g, input),
            Frame::Draw {
                player,
                count,
                to,
                drawn,
                started,
                shuffled,
            } => {
                let (p, to) = (*player, *to);
                // Whether another card is to be drawn after `n` of `count`.
                let wants = |g: &Game, count: usize, n: usize| match to {
                    Some(size) => g.hand(p).len() < size,
                    None => n < count,
                };
                if !*started {
                    *started = true;
                    if g.players[p.index()].minus_card && wants(g, *count, 0) {
                        g.players[p.index()].minus_card = false;
                        // The token replaces one draw of a fixed number; a draw up to a
                        // hand size still goes on to that size.
                        *count = count.saturating_sub(1);
                    }
                    // Short of cards, the discard pile is shuffled under the deck first,
                    // and then they are all drawn; the token is one of them, so the
                    // deck needs one card fewer. A draw up to a hand size takes one card
                    // at a time.
                    let needed = match to {
                        Some(_) => 0,
                        None => *count,
                    };
                    let pl = &g.players[p.index()];
                    if pl.deck.len() < needed && !pl.discard.is_empty() {
                        *shuffled = true;
                        return Flow::Call(Frame::shuffle(p));
                    }
                }
                let had = drawn.len();
                let mut shuffle = false;
                while wants(g, *count, drawn.len()) {
                    let pl = &g.players[p.index()];
                    let Some(&top) = pl.deck.last() else {
                        // One card at a time: the deck has run out and another card is
                        // needed, even if an earlier shuffle left cards out.
                        shuffle = to.is_some() && !pl.discard.is_empty();
                        break;
                    };
                    g.move_as(Verb::Draw, top, Zone::Hand(p), Pos::Top);
                    drawn.push(top);
                }
                if drawn.len() > had {
                    g.emit(Event::Drew {
                        player: p,
                        count: drawn.len() - had,
                    });
                }
                if shuffle {
                    *shuffled = true;
                    return Flow::Call(Frame::shuffle(p));
                }
                Flow::Done(Value::Cards(std::mem::take(drawn)))
            }
            Frame::Shuffle {
                player,
                deck,
                count,
                bottom,
                pc,
            } => resume_shuffle(g, *player, *deck, count, bottom, pc, input),
            Frame::TopCards {
                player,
                count,
                reveal,
                shuffled,
            } => {
                let p = *player;
                let pl = &g.players[p.index()];
                if pl.deck.len() < *count && !pl.discard.is_empty() && !*shuffled {
                    *shuffled = true;
                    return Flow::Call(Frame::shuffle(p));
                }
                let cards: Vec<CardId> = pl.deck.iter().rev().take(*count).copied().collect();
                if !*reveal && !cards.is_empty() {
                    g.emit(Event::Looked {
                        player: p,
                        count: cards.len(),
                    });
                }
                for &c in &cards {
                    // Revealed while still on the deck, so everyone sees which card it is.
                    if *reveal {
                        g.reveal(p, c);
                    }
                    // The look or reveal is its own log line.
                    g.verb = Some(if *reveal { Verb::Reveal } else { Verb::Look });
                    g.move_unlogged(c, Zone::Looking(p));
                    g.verb = None;
                    if *reveal {
                        g.note_shown(c);
                        g.players[p.index()].face_up.push(c);
                        g.journal_face_up(c);
                    } else {
                        g.show_to(c, p);
                    }
                }
                if !cards.is_empty() {
                    g.holds.push(crate::game::Hold {
                        player: p,
                        cards: cards.clone(),
                        depth: g.stack.len(),
                        at: g.now(),
                    });
                }
                Flow::Done(Value::Cards(cards))
            }
            Frame::Gain {
                player,
                from,
                to,
                bought,
                buy,
                card,
                at,
                pc,
            } => resume_gain(g, *player, *from, *to, (*bought, *buy), (card, at), pc),
            Frame::Buy {
                player,
                pile,
                landscape,
                card,
                index,
                pc,
            } => resume_buy(g, *player, (*pile, *landscape), card, index, pc, input),
            Frame::Trash {
                player,
                cards,
                i,
                at,
            } => {
                // Cards trashed together are all trashed before any "when trashed" ability,
                // and their abilities share one window.
                if *i > 0 {
                    for c in cards.iter() {
                        if let Some(pos) = g.trashing.iter().rposition(|st| st.card == *c) {
                            g.trashing.remove(pos);
                        }
                    }
                    g.last_put = (cards.clone(), *at);
                    return Flow::Done(Value::Cards(std::mem::take(cards)));
                }
                *i = 1;
                let first = g.trashing.len();
                let mut occurred = vec![];
                for &c in cards.iter() {
                    let from = g.zone(c);
                    g.show(c);
                    g.move_as(Verb::Trash, c, Zone::Trash, Pos::Top);
                    occurred.push((g.journal_occurred(), c));
                    g.trashing.push(TrashState {
                        card: c,
                        from,
                        at: Mark::default(),
                    });
                    let card = g.card(c);
                    if *player == g.turn.player {
                        g.turn.trashed.push(card);
                    }
                    let source = match from {
                        Zone::Pile(pile) if g.piles[pile.index()].in_supply => TrashedFrom::Supply,
                        Zone::Pile(_) => TrashedFrom::Pile,
                        _ => TrashedFrom::Player,
                    };
                    g.emit(Event::Trashed {
                        player: *player,
                        card,
                        from: Some(source),
                    });
                }
                *at = g.now();
                for st in &mut g.trashing[first..] {
                    st.at = *at;
                }
                for (occ, c) in occurred {
                    g.journal_open(occ, Some(c));
                }
                let occs = cards
                    .iter()
                    .map(|&card| Occasion::Trash {
                        player: *player,
                        card,
                    })
                    .collect();
                Flow::Call(Window::open_all(occs))
            }
            Frame::Discard {
                player,
                cards,
                cleanup,
                i,
                at,
            } => {
                if *cleanup {
                    for &c in cards.iter() {
                        g.verb = Some(Verb::Discard);
                        g.move_unlogged(c, Zone::Discard(*player));
                    }
                    g.verb = None;
                    g.last_put = (vec![], Mark::default());
                    return Flow::Done(Value::Cards(std::mem::take(cards)));
                }
                // Cards discarded together are all discarded before any "when discarded"
                // ability, and their abilities share one window.
                if *i > 0 {
                    g.last_put = (cards.clone(), *at);
                    return Flow::Done(Value::Cards(std::mem::take(cards)));
                }
                *i = 1;
                let mut occurred = vec![];
                for &c in cards.iter() {
                    g.show(c);
                    g.move_as(Verb::Discard, c, Zone::Discard(*player), Pos::Top);
                    occurred.push((g.journal_occurred(), c));
                    g.emit(Event::Discarded {
                        player: *player,
                        card: g.card(c),
                    });
                }
                *at = g.now();
                for (occ, c) in occurred {
                    g.journal_open(occ, Some(c));
                }
                let occs = cards
                    .iter()
                    .map(|&card| Occasion::Discard {
                        player: *player,
                        card,
                    })
                    .collect();
                Flow::Call(Window::open_all(occs))
            }
            Frame::DiscardFromPlay { player, cards, pc } => match pc {
                0 => {
                    *pc = 1;
                    g.leaving.push(cards.clone());
                    Flow::Call(Frame::window(Occasion::DiscardFromPlay { player: *player }))
                }
                1 => {
                    *pc = 2;
                    g.leaving.pop();
                    cards.retain(|&c| g.zone(c) == Zone::InPlay(*player));
                    Flow::Call(Frame::discard(*player, std::mem::take(cards)))
                }
                _ => Flow::Done(Value::Cards(input.cards())),
            },
            Frame::Overpay {
                player,
                card,
                buy,
                paid,
                pc,
            } => resume_overpay(g, *player, (*card, *buy), paid, pc, input),
            Frame::Receive { player, card, pc } => match pc {
                0 => {
                    *pc = 1;
                    g.emit(Event::Received {
                        player: *player,
                        card: *card,
                    });
                    g.journal_opens(None);
                    g.begin_resolving(None);
                    Flow::Call(Frame::Card(Box::new(CardFrame::new(
                        *card,
                        Hook::Main,
                        *player,
                        None,
                    ))))
                }
                _ => {
                    g.end_resolving();
                    let kept = g.players[player.index()].boons_kept.contains(card);
                    if !kept {
                        g.discard_fate(*card);
                    }
                    Flow::done()
                }
            },
            Frame::ReturnToAction { player, pc } => {
                if *pc == 0 {
                    if *player != g.turn.player || g.turn.phase != Phase::Buy {
                        return Flow::done();
                    }
                    *pc = 1;
                    return Flow::Call(Frame::window(Occasion::EndBuyPhase { player: *player }));
                }
                g.set_phase(Phase::Action);
                let turn = &mut g.turn;
                turn.bought = false;
                turn.earlier_buy_phase_gains = turn.gained_in_buy_phase.len();
                g.emit(Event::ReturnedToAction { player: *player });
                Flow::done()
            }
        }
    }
}

fn resume_shuffle(
    g: &mut Game,
    p: PlayerId,
    whole_deck: bool,
    count: &mut usize,
    bottom: &mut Vec<CardId>,
    pc: &mut u8,
    input: Input,
) -> Flow {
    match pc {
        0 => {
            *pc = 1;
            Flow::Call(Frame::window(Occasion::WouldShuffle { player: p }))
        }
        1 => {
            let pl = &mut g.players[p.index()];
            let mut cards = std::mem::take(if whole_deck {
                &mut pl.deck
            } else {
                &mut pl.discard
            });
            if cards.is_empty() {
                return Flow::done();
            }
            g.shuffle_for(crate::chance::Site::Deck(p), &mut cards);
            // Shadow cards go to the bottom as part of the shuffle: its moves put them there.
            let (mut under, rest): (Vec<CardId>, Vec<CardId>) = cards
                .iter()
                .partition(|&&c| cards::bottom_when_shuffled(g, p, c));
            *bottom = under.clone();
            under.extend(rest);
            g.mixed(under.clone());
            let above = g.player(p).deck.len();
            g.verb = Some(Verb::Shuffle);
            for &c in &under {
                let from = g.zones[c.index()];
                g.zones[c.index()] = Zone::Deck(p);
                g.record(|| crate::Trace::Moved {
                    card: c,
                    from,
                    to: Zone::Deck(p),
                    top: false,
                    bottom: false,
                    under: above,
                });
            }
            g.verb = None;
            g.journal_opens(None);
            g.touch_shuffled(&under);
            *count = under.len();
            g.last_shuffle = under.clone();
            g.shuffle_placed.clear();
            let pl = &mut g.players[p.index()];
            under.append(&mut pl.deck);
            pl.deck = under;
            g.emit(Event::Shuffled { player: p });
            *pc = 3;
            if bottom.len() > 1 {
                *pc = 2;
                let n = bottom.len();
                return Flow::Ask(Decision {
                    plays: vec![],
                    public_choice: false,
                    player: p,
                    kind: DecisionKind::Cards {
                        candidates: bottom.iter().rev().copied().collect(),
                        min: n,
                        max: n,
                        ordered: true,
                    },
                    purpose: Purpose::Move,
                    source: None,
                    about: vec![],
                    question: Some("put on the bottom of your deck".into()),
                });
            }
            Flow::Continue
        }
        2 => {
            // Top first, so the last one is the bottom card of the deck.
            let order = input.cards();
            let deck = &mut g.players[p.index()].deck;
            for (i, &c) in order.iter().rev().enumerate() {
                deck[i] = c;
            }
            g.journal_within(Verb::Bottomdeck, Zone::Deck(p), &order, false, Pos::Bottom);
            *pc = 3;
            Flow::Continue
        }
        3 => {
            *pc = 4;
            Flow::Call(Frame::window(Occasion::Shuffled {
                player: p,
                count: *count,
            }))
        }
        _ => Flow::done(),
    }
}

/// Whether `extra` can't be the turn after the one that just ended.
fn fails(g: &Game, extra: &ExtraTurn) -> bool {
    match extra.limit {
        ExtraLimit::None => false,
        ExtraLimit::ThirdInARow => g.third_in_a_row(extra.player),
    }
}

/// Taking `p`'s extra turn from `source` next, and which of their other extra turns are then
/// lost: all that can't be a third turn in a row, if `p` took the turn that just ended.
fn extra_turn_label(g: &Game, p: PlayerId, source: Card, after_own: bool) -> String {
    let mut others: Vec<&ExtraTurn> = g.extra_turns.iter().filter(|e| e.player == p).collect();
    if let Some(i) = others.iter().position(|e| e.source == source) {
        others.remove(i);
    }
    others.retain(|e| after_own && e.limit == ExtraLimit::ThirdInARow);
    let take = format!("Take the extra turn from {source}");
    if others.is_empty() {
        return take;
    }
    let mut names: Vec<String> = vec![];
    for e in &others {
        let name = e.source.to_string();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let (turns, are) = if others.len() == 1 {
        ("turn", "is")
    } else {
        ("turns", "are")
    };
    format!(
        "{take} (the extra {turns} from {} {are} then lost: no third turn in a row)",
        names.join(" and ")
    )
}

/// Ends what kept a card in play for extra turn `e` (Outpost, Voyage), which is starting,
/// skipped or lost: the card is discarded in that turn's Clean-up, or the next one.
fn release(g: &mut Game, e: &ExtraTurn) {
    if let Some(id) = e.lasting {
        g.sync_journal();
        if g.remove_lasting(id).is_some() {
            g.journal_effect_end(id, EffectEnd::ExtraTurn);
        }
    }
}

fn resume_game(g: &mut Game, next: &mut PlayerId, pc: &mut u8, input: Input) -> Flow {
    match pc {
        0 | 2 => {
            let started = g.players.iter().any(|p| p.turns_taken > 0);
            let last = started.then_some(g.turn.player);
            let mut chosen = match input.opt() {
                Some(Opt::Card(source)) if *pc == 2 => Some(source),
                _ => None,
            };
            // Extra turns go in turn order from the player of the most recent regular turn;
            // each player chooses among their own.
            let from = if started {
                g.right_of(*next)
            } else {
                g.turn.player
            };
            while let Some(p) = g
                .players_from(from)
                .into_iter()
                .find(|&p| g.extra_turns.iter().any(|e| e.player == p))
            {
                // One that can't follow the turn that just ended is lost, but only once
                // it is up next: another player's extra turn may come first.
                let (lost, pending): (std::collections::VecDeque<_>, _) =
                    std::mem::take(&mut g.extra_turns)
                        .into_iter()
                        .partition(|e| e.player == p && fails(g, e));
                g.extra_turns = pending;
                if !lost.is_empty() {
                    for e in lost {
                        release(g, &e);
                        g.journal_skipped(e.player, TurnKind::extra(&e), true);
                        g.emit(Event::ExtraTurnLost {
                            player: e.player,
                            source: e.source,
                        });
                    }
                    continue;
                }
                let mut sources: Vec<Card> = vec![];
                for e in g.extra_turns.iter().filter(|e| e.player == p) {
                    if !sources.contains(&e.source) {
                        sources.push(e.source);
                    }
                }
                let source = match chosen.take() {
                    Some(source) => source,
                    None if sources.len() > 1 => {
                        *pc = 2;
                        let labels = sources
                            .iter()
                            .map(|&s| extra_turn_label(g, p, s, last == Some(p)))
                            .collect();
                        return Flow::Ask(Decision {
                            plays: vec![],
                            public_choice: true,
                            player: p,
                            kind: DecisionKind::Choose {
                                labels,
                                options: sources.into_iter().map(Opt::Card).collect(),
                                min: 1,
                                max: 1,
                            },
                            purpose: Purpose::Either,
                            source: None,
                            about: vec![],
                            question: Some(
                                "Between turns: which extra turn do you take next?".into(),
                            ),
                        });
                    }
                    None => sources[0],
                };
                let i = g
                    .extra_turns
                    .iter()
                    .position(|e| e.player == p && e.source == source)
                    .expect("the chosen extra turn is pending");
                let e = g.extra_turns.remove(i).expect("found above");
                release(g, &e);
                if g.skips_turn(p, true) {
                    g.journal_skipped(p, TurnKind::extra(&e), false);
                    g.emit(Event::TurnSkipped {
                        player: p,
                        extra: Some(source),
                    });
                    continue;
                }
                g.sync_journal();
                g.turn = g.new_turn(p);
                g.turn.previous = last;
                g.turn.extra = Some(source);
                g.journal_taking(e.id);
                g.record_turn();
                *pc = 1;
                return Flow::Call(Frame::Turn { player: p, pc: 0 });
            }
            if let Some(reason) = g.ending {
                // The round after the game's end: a turn Lich skips is one of these too.
                let mut turn = g.final_round.pop_front();
                while let Some(p) = turn
                    && g.skips_turn(p, true)
                {
                    g.journal_skipped(p, TurnKind::Final, false);
                    g.emit(Event::TurnSkipped {
                        player: p,
                        extra: None,
                    });
                    turn = g.final_round.pop_front();
                }
                let Some(p) = turn else {
                    g.finish(reason);
                    return Flow::done();
                };
                g.sync_journal();
                g.turn = g.new_turn(p);
                g.turn.previous = last;
                // Like extra turns, these don't count for the tiebreaker.
                g.players[p.index()].extra_turns_taken += 1;
            } else {
                while g.skips_turn(*next, false) {
                    g.journal_skipped(*next, TurnKind::Regular, false);
                    g.emit(Event::TurnSkipped {
                        player: *next,
                        extra: None,
                    });
                    *next = g.left_of(*next);
                }
                g.sync_journal();
                g.turn = g.new_turn(*next);
                g.turn.previous = last;
                *next = g.left_of(*next);
            }
            g.record_turn();
            *pc = 1;
            Flow::Call(Frame::Turn {
                player: g.turn.player,
                pc: 0,
            })
        }
        _ => {
            if g.ending.is_none()
                && let Some(reason) = g.game_over_reason()
            {
                g.ending = Some(reason);
                if !matches!(reason, EndReason::TurnLimit | EndReason::Stalled) {
                    let order = g.players_from(g.left_of(g.turn.player));
                    g.final_round = order
                        .into_iter()
                        .filter(|&p| cards::final_round(g, p))
                        .collect();
                }
                g.journal_game_ending();
            }
            if let Some(reason) = g.ending
                && g.final_round.is_empty()
            {
                g.finish(reason);
                return Flow::done();
            }
            *pc = 0;
            Flow::Continue
        }
    }
}

fn ask_moves(player: PlayerId, phase: Phase, moves: Vec<Move>) -> Flow {
    Flow::Ask(Decision {
        plays: vec![],
        public_choice: false,
        player,
        kind: DecisionKind::Turn { phase, moves },
        purpose: Purpose::Turn,
        source: None,
        about: vec![],
        question: None,
    })
}

/// Whether `p` may buy `card` (a card on top of a pile, an Event or a Project) now.
fn can_buy(g: &Game, p: PlayerId, card: Card, cost: crate::Cost) -> bool {
    let t = &g.turn;
    (t.buys > 0 || (t.actions > 0 && cards::actions_are_buys(g)))
        && g.players[p.index()].debt == 0
        && ((cost.coins as u32 <= t.coins && cost.potions as u32 <= t.potions)
            || cards::pays_otherwise(g, p, card))
        && cards::can_buy(g, p, card)
}

/// Adds spending Coffers and paying off Debt. Outside the Buy phase they are offered only
/// where they could matter: while an Action could be played (also after a Villager, or by
/// Market Towns at the start of the Buy phase), at Night while a Night card could,
/// spending Coffers before Mathematics doubles the $, and paying Debt at Night after what reads `$` at the end of the Buy phase (Wine Merchant).
fn push_token_moves(g: &Game, p: PlayerId, moves: &mut Vec<Move>) {
    let pl = &g.players[p.index()];
    let playable = match g.turn.phase {
        Phase::Action => !g.playable(p, Types::ACTION).is_empty(),
        Phase::Night => !g.playable(p, Types::NIGHT).is_empty(),
        _ => true,
    };
    if playable || (g.turn.phase == Phase::Action && cards::doubles_coins(g, p)) {
        moves.extend((1..=pl.coffers).map(Move::Coffers));
    }
    if playable || g.turn.phase == Phase::Night {
        let most = pl.debt.min(g.turn.coins);
        moves.extend((1..=most).map(Move::PayDebt));
    }
}

fn spend_coffers(g: &mut Game, p: PlayerId, n: u32) {
    g.players[p.index()].coffers -= n;
    g.add_coins(p, n);
}

fn pay_debt(g: &mut Game, p: PlayerId, n: u32) {
    g.players[p.index()].debt -= n;
    g.turn.coins -= n;
}

fn resume_turn(g: &mut Game, player: PlayerId, pc: &mut u8, input: Input) -> Flow {
    let p = player;
    match pc {
        0 => {
            g.set_phase(Phase::Start);
            g.quiet_turns += 1;
            let pl = &mut g.players[p.index()];
            pl.turns_taken += 1;
            if g.turn.extra.is_some() {
                pl.extra_turns_taken += 1;
            }
            let (turn, number) = (pl.turns_taken, pl.turns_taken - pl.extra_turns_taken);
            let extra = g.turn_given_by();
            // "Until your next turn" ends the instant it starts, before anything at its start.
            g.sync_journal();
            for l in std::mem::take(&mut g.lasting) {
                if l.until == Until::StartOfTurn(p) {
                    g.journal_effect_end(l.id, EffectEnd::Expired);
                } else {
                    g.lasting.push(l);
                }
            }
            g.emit(Event::TurnStart {
                player: p,
                turn,
                number,
                extra,
            });
            *pc = 1;
            Flow::Call(Frame::window(Occasion::StartTurn { player: p }))
        }
        1 => {
            g.set_phase(Phase::Action);
            *pc = 2;
            Flow::Continue
        }
        2 => {
            match input {
                Input::Response(Response::Move(Move::Play(c))) => {
                    let mut play = Frame::play(p, c, true, vec![]);
                    if let Frame::Play(f) = &mut play {
                        f.spends_action = true;
                    }
                    return Flow::Call(play);
                }
                Input::Response(Response::Move(Move::Villager)) => {
                    g.players[p.index()].villagers -= 1;
                    if !g.turn.ignore_plus_actions {
                        g.turn.actions += 1;
                    }
                }
                Input::Response(Response::Move(Move::Coffers(n))) => spend_coffers(g, p, n),
                Input::Response(Response::Move(Move::PayDebt(n))) => pay_debt(g, p, n),
                Input::Response(Response::Move(Move::EndPhase)) => {
                    g.set_phase(Phase::Buy);
                    *pc = 3;
                    return Flow::Call(Frame::window(Occasion::StartBuyPhase { player: p }));
                }
                _ => {}
            }
            let mut moves: Vec<Move> = if g.turn.actions > 0 {
                g.playable(p, Types::ACTION)
                    .into_iter()
                    .map(Move::Play)
                    .collect()
            } else {
                vec![]
            };
            if g.players[p.index()].villagers > 0 {
                moves.push(Move::Villager);
            }
            push_token_moves(g, p, &mut moves);
            moves.push(Move::EndPhase);
            ask_moves(p, Phase::Action, moves)
        }
        3 => {
            // An effect returned to the Action phase (`Frame::return_to_action`).
            if g.turn.phase == Phase::Action {
                *pc = 2;
                return Flow::Continue;
            }
            if let Input::Response(Response::Move(m)) = input {
                match m {
                    Move::Play(c) => return Flow::Call(Frame::play(p, c, true, vec![])),
                    Move::Buy(pile) => {
                        return Flow::Call(Frame::Buy {
                            player: p,
                            pile: Some(pile),
                            landscape: None,
                            card: None,
                            index: 0,
                            pc: 0,
                        });
                    }
                    Move::BuyLandscape(card) => {
                        return Flow::Call(Frame::Buy {
                            player: p,
                            pile: None,
                            landscape: Some(card),
                            card: None,
                            index: 0,
                            pc: 0,
                        });
                    }
                    Move::Coffers(n) => spend_coffers(g, p, n),
                    Move::PayDebt(n) => pay_debt(g, p, n),
                    Move::EndPhase => {
                        *pc = 4;
                        return Flow::Call(Frame::window(Occasion::EndBuyPhase { player: p }));
                    }
                    Move::Villager => {}
                }
            }
            let mut moves = vec![];
            if !g.turn.bought {
                moves.extend(g.playable(p, Types::TREASURE).into_iter().map(Move::Play));
            }
            for (i, pile) in g.piles.iter().enumerate() {
                if let Some(&top) = pile.cards.last()
                    && pile.in_supply
                    && can_buy(g, p, g.card(top), g.cost_of(top))
                {
                    moves.push(Move::Buy(PileId(i as u8)));
                }
            }
            for &l in &g.landscapes {
                if matches!(l.kind(), Kind::Event | Kind::Project) && can_buy(g, p, l, g.cost(l)) {
                    moves.push(Move::BuyLandscape(l));
                }
            }
            push_token_moves(g, p, &mut moves);
            moves.push(Move::EndPhase);
            ask_moves(p, Phase::Buy, moves)
        }
        4 => {
            g.set_phase(Phase::Night);
            *pc = 5;
            Flow::Call(Frame::window(Occasion::StartNight { player: p }))
        }
        5 => {
            match input {
                Input::Response(Response::Move(Move::Play(c))) => {
                    return Flow::Call(Frame::play(p, c, true, vec![]));
                }
                Input::Response(Response::Move(Move::Coffers(n))) => spend_coffers(g, p, n),
                Input::Response(Response::Move(Move::PayDebt(n))) => pay_debt(g, p, n),
                Input::Response(Response::Move(Move::EndPhase)) => {
                    g.set_phase(Phase::Cleanup);
                    *pc = 6;
                    return Flow::Call(Frame::window(Occasion::StartCleanup { player: p }));
                }
                _ => {}
            }
            let mut moves: Vec<Move> = g
                .playable(p, Types::NIGHT)
                .into_iter()
                .map(Move::Play)
                .collect();
            push_token_moves(g, p, &mut moves);
            moves.push(Move::EndPhase);
            ask_moves(p, Phase::Night, moves)
        }
        6 => {
            *pc = 7;
            // Cards other players played this turn (Guard Dog, ...) are discarded too.
            let occs = g
                .players_from(p)
                .into_iter()
                .filter(|&q| q == p || !g.leaving_play(q).is_empty())
                .map(|player| Occasion::DiscardFromPlay { player })
                .collect();
            Flow::Call(Window::open_all(occs))
        }
        7 => {
            for other in g.others(p) {
                for c in g.leaving_play(other) {
                    g.verb = Some(Verb::Discard);
                    g.move_unlogged(c, Zone::Discard(other));
                }
                g.verb = None;
            }
            let mut cards = g.leaving_play(p);
            cards.extend(&g.players[p.index()].hand);
            *pc = 8;
            Flow::Call(Frame::Discard {
                player: p,
                cards,
                cleanup: true,
                i: 0,
                at: Mark::default(),
            })
        }
        8 => {
            *pc = 9;
            Flow::Call(Frame::draw(p, g.turn.cleanup_draw))
        }
        9 => {
            *pc = 10;
            Flow::Call(Frame::window(Occasion::EndTurn { player: p }))
        }
        _ => {
            g.turn_over();
            for l in std::mem::take(&mut g.lasting) {
                if l.until != Until::EndOfTurn && !l.ending {
                    g.lasting.push(l);
                    continue;
                }
                let why = match l.ending {
                    true => EffectEnd::LeftPlay,
                    false => EffectEnd::Expired,
                };
                g.journal_effect_end(l.id, why);
                if let Some(i) = g.extra_turns.iter().position(|t| t.lasting == Some(l.id)) {
                    // The extra turn a Duration stayed in play for (Outpost, Voyage) is
                    // one of the things it no longer does.
                    let e = g.extra_turns.remove(i).expect("found above");
                    g.journal_extra_turn_removed(e.id);
                }
            }
            for i in 0..g.players.len() {
                for boon in std::mem::take(&mut g.players[i].boons_kept) {
                    g.discard_fate(boon);
                }
            }
            Flow::done()
        }
    }
}

fn resume_gain(
    g: &mut Game,
    player: PlayerId,
    from: From,
    to: Dest,
    (bought, buy): (bool, Option<usize>),
    (card, at): (&mut Option<CardId>, &mut Option<Zone>),
    pc: &mut u8,
) -> Flow {
    match pc {
        0 => {
            let id = match from {
                From::Pile(pile) => g.pile_top(pile),
                From::Card(c) => Some(c),
            };
            let Some(id) = id else {
                return Flow::Done(Value::Cards(vec![]));
            };
            *card = Some(id);
            *at = Some(g.zone(id));
            g.gains.push(GainState {
                player,
                card: id,
                to,
                bought,
                buy,
                cancelled: false,
                since: g.log.len(),
                cost: g.cost_of(id),
                phase: g.turn.phase,
                at: Mark::default(),
                turn_index: None,
                buy_index: None,
            });
            *pc = 1;
            Flow::Call(Frame::window(Occasion::WouldGain { player, card: id }))
        }
        1 => {
            let expected = g.gains.last().expect("gain in progress").card;
            let now = moving(g, from, expected, *at);
            if g.gains.last().expect("gain in progress").cancelled || now.is_none() {
                g.gains.pop();
                *card = None;
                return Flow::Done(Value::Cards(vec![]));
            }
            let id = now.expect("checked above");
            *card = Some(id);
            g.gains.last_mut().expect("gain in progress").card = id;
            let st = g.gains.last().expect("gain in progress").clone();
            let zone = match st.to {
                Dest::Discard => Zone::Discard(st.player),
                Dest::Hand => Zone::Hand(st.player),
                Dest::DeckTop => Zone::Deck(st.player),
                Dest::SetAside => Zone::SetAside(st.player),
            };
            let cost = g.cost_of(st.card);
            let gain = g.gains.last_mut().expect("gain in progress");
            gain.cost = cost;
            gain.phase = g.turn.phase;
            let home = g.home_pile(g.printed(st.card));
            g.show(st.card);
            g.move_as(Verb::Gain, st.card, zone, Pos::Top);
            // Its face goes with the move, before the gain is marked an occurrence.
            if let Zone::SetAside(p) = zone {
                g.players[p.index()].face_up.push(st.card);
                g.journal_face_up(st.card);
            }
            g.journal_opens(Some(st.card));
            g.gains.last_mut().expect("gain in progress").at = g.now();
            let kind = g.card(st.card);
            if st.player == g.turn.player {
                let types = g.types(st.card);
                let gain = g.gains.last_mut().expect("gain in progress");
                gain.turn_index = Some(g.turn.gained.len());
                g.turn.gained.push(kind);
                g.turn.gained_types.push(types);
                if g.turn.phase == Phase::Buy {
                    gain.buy_index = Some(g.turn.gained_this_buy_phase().len());
                    g.turn.gained_in_buy_phase.push(kind);
                    g.turn.gained_in_buy_phase_types.push(types);
                }
            }
            g.emit(Event::Gained {
                player: st.player,
                card: kind,
                to: st.to,
            });
            if let Some(pile) = home
                && g.piles[pile.index()].trade_route
            {
                g.piles[pile.index()].trade_route = false;
                g.trade_route_mat += 1;
                // Logged after the gain that moved it.
                g.sync_log(None);
            }
            *pc = 2;
            Flow::Call(Frame::window(Occasion::Gain {
                player: st.player,
                card: st.card,
                bought: st.bought,
            }))
        }
        _ => {
            g.last_gain = g.gains.pop();
            Flow::Done(Value::Cards(card.iter().copied().collect()))
        }
    }
}

/// The card a gain moves once its "would gain" window has closed. The card it began with,
/// if that is still where it was; otherwise, for a gain from a pile, the pile's top card
/// if it is a card of the same name (or any card of a pile named after a randomizer: "gain
/// a Loot" is its top card, whatever it is). Nothing if the pile has emptied or a specific
/// card has moved.
fn moving(g: &Game, from: From, expected: CardId, at: Option<Zone>) -> Option<CardId> {
    if Some(g.zone(expected)) == at {
        return Some(expected);
    }
    let From::Pile(pile) = from else {
        return None;
    };
    let top = g.pile_top(pile)?;
    let any = g.pile(pile).card.kind() == Kind::Randomizer;
    (any || g.printed(top) == g.printed(expected)).then_some(top)
}

pub(crate) use crate::cards::{OVERPAY, PAY_OTHERWISE};

fn resume_buy(
    g: &mut Game,
    p: PlayerId,
    (pile, landscape): (Option<PileId>, Option<Card>),
    card: &mut Option<CardId>,
    index: &mut usize,
    pc: &mut u8,
    input: Input,
) -> Flow {
    if let Some(l) = landscape {
        return match pc {
            0 => {
                let cost = g.cost(l);
                g.emit(Event::BoughtLandscape { player: p, card: l });
                g.journal_opens(None);
                pay(g, p, cost);
                if l.kind() == Kind::Project {
                    g.players[p.index()].projects.push(l);
                }
                *pc = 1;
                Flow::Call(Frame::window(Occasion::BuyLandscape { player: p, card: l }))
            }
            1 => {
                *pc = 2;
                g.begin_resolving(None);
                Flow::Call(Frame::Card(Box::new(CardFrame::new(
                    l,
                    Hook::Main,
                    p,
                    None,
                ))))
            }
            _ => {
                g.end_resolving();
                Flow::done()
            }
        };
    }
    let pile = pile.expect("a buy is of a pile or a landscape");
    match pc {
        0 => {
            let Some(top) = g.pile_top(pile) else {
                return Flow::done();
            };
            *card = Some(top);
            *pc = 5;
            let kind = g.card(top);
            g.emit(Event::Bought {
                player: p,
                card: kind,
            });
            *index = g.log.len();
            g.turn.bought_cards.push(kind);
            g.journal_opens(Some(top));
            spend_buy(g);
            // Paying some other way is part of buying it.
            if cards::pays_otherwise(g, p, kind) {
                return Flow::Call(Frame::Card(Box::new(CardFrame::new(
                    kind,
                    Hook::Ability(PAY_OTHERWISE),
                    p,
                    Some(top),
                ))));
            }
            Flow::Continue
        }
        5 => {
            let top = card.expect("set in step 0");
            let paid_otherwise = matches!(input, Input::Return(Value::Bool(true)));
            let cost = if paid_otherwise {
                crate::Cost::ZERO
            } else {
                g.cost_of(top)
            };
            let kind = g.card(top);
            pay_cost(g, p, cost);
            *pc = 2;
            if kind.def().overpay {
                return Flow::Call(Frame::overpay(p, top, *index));
            }
            Flow::Continue
        }
        2 => {
            *pc = 3;
            let card = card.expect("set in step 0");
            Flow::Call(Frame::window(Occasion::Buy {
                player: p,
                card,
                cost: g.cost_of(card),
            }))
        }
        3 => {
            *pc = 4;
            // What was bought is a card of that name from the pile, not one physical copy:
            // an on-buy ability may have gained the copy that was on top.
            let bought = g.printed(card.expect("set in step 0"));
            let top = g
                .pile_top(pile)
                .filter(|&c| !g.pile(pile).removed && g.card(c) == bought);
            if top.is_none() {
                return Flow::done();
            }
            Flow::Call(Frame::Gain {
                player: p,
                from: From::Pile(pile),
                to: Dest::Discard,
                bought: true,
                buy: Some(*index),
                card: None,
                at: None,
                pc: 0,
            })
        }
        _ => Flow::done(),
    }
}

fn resume_overpay(
    g: &mut Game,
    p: PlayerId,
    (card, buy): (CardId, usize),
    paid: &mut crate::Cost,
    pc: &mut u8,
    input: Input,
) -> Flow {
    let (coins, potions) = g.funds(p);
    let ask = |max: u32| {
        Flow::Ask(Decision {
            plays: vec![],
            public_choice: false,
            player: p,
            kind: DecisionKind::Number {
                min: 0,
                max: max as i32,
            },
            purpose: Purpose::Overpay,
            source: Some(g.card(card)),
            about: vec![],
            question: None,
        })
    };
    match pc {
        0 => {
            *pc = 1;
            if coins > 0 {
                return ask(coins);
            }
            Flow::Continue
        }
        1 => {
            paid.coins = input.number().unwrap_or(0).max(0) as u8;
            *pc = 2;
            if potions > 0 {
                return ask(potions);
            }
            Flow::Continue
        }
        2 => {
            paid.potions = input.number().unwrap_or(0).max(0) as u8;
            *pc = 3;
            if *paid == crate::Cost::ZERO {
                return Flow::done();
            }
            g.turn.coins -= paid.coins as u32;
            g.turn.potions -= paid.potions as u32;
            g.emit(Event::Overpaid {
                player: p,
                amount: paid.coins as u32,
                potions: paid.potions as u32,
            });
            let mut f = CardFrame::new(g.card(card), Hook::Ability(OVERPAY), p, Some(card));
            f.data = paid.coins as i32;
            f.s.cost = *paid;
            f.s.i = buy;
            Flow::Call(Frame::Card(Box::new(f)))
        }
        _ => Flow::done(),
    }
}

fn pay(g: &mut Game, p: PlayerId, cost: crate::Cost) {
    spend_buy(g);
    pay_cost(g, p, cost);
}

/// A buy uses a Buy (an Action, where Actions are Buys) and ends the playing of Treasures.
fn spend_buy(g: &mut Game) {
    let turn = &mut g.turn;
    if turn.buys > 0 {
        turn.buys -= 1;
    } else {
        turn.actions -= 1;
    }
    turn.bought = true;
}

fn pay_cost(g: &mut Game, p: PlayerId, cost: crate::Cost) {
    let turn = &mut g.turn;
    turn.coins -= cost.coins as u32;
    turn.potions -= cost.potions as u32;
    g.add_debt(p, cost.debt as u32);
    // The price is its own change, apart from what the buy goes on to give.
    g.sync_journal();
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PlayFrame {
    player: PlayerId,
    card: CardId,
    move_to_play: bool,
    chain: Vec<CardId>,
    targets: Vec<PlayerId>,
    remaining: Vec<PlayerId>,
    /// How many more times to follow the card's own instructions.
    again: u32,
    /// When this play put the card into play, if it did.
    #[serde(default)]
    at: Mark,
    pc: u8,
    /// A play from the turn's own move, which costs an Action.
    #[serde(default)]
    spends_action: bool,
}

impl PlayFrame {
    fn resume(&mut self, g: &mut Game, input: Input) -> Flow {
        let (p, id) = (self.player, self.card);
        match self.pc {
            0 => {
                if self.move_to_play && g.zone(id) == Zone::Hand(p) {
                    if !cards::can_play(g, p, id) {
                        g.last_put = (vec![], Mark::default());
                        return Flow::done();
                    }
                    if p == g.turn.player {
                        g.turn.hand_plays += 1;
                    }
                }
                let enters = self.move_to_play && g.zone(id) != Zone::InPlay(p);
                if enters {
                    g.move_as(Verb::Play, id, Zone::InPlay(p), Pos::Top);
                    self.at = g.now();
                }
                let card = g.card(id);
                let since = g.log.len();
                g.journal_played(p, id);
                if self.spends_action {
                    g.turn.actions -= 1;
                    // Apart from what the play goes on to give.
                    g.sync_journal();
                }
                g.emit(Event::Played { player: p, card });
                let index = g.turn.played.len();
                g.turn.played.push(card);
                g.turn.played_by.push(p);
                g.turn.played_types.push(g.types(id));
                g.turn.played_ids.push(id);
                let in_play = g.zone(id) == Zone::InPlay(p);
                g.turn
                    .played_at
                    .push(if in_play { g.now() } else { Mark::default() });
                let behavior = cards::behavior(g, id).unwrap_or(card);
                g.plays.push(PlayState {
                    player: p,
                    card: id,
                    behavior,
                    way: None,
                    instructions: Instructions::Original,
                    since,
                    gave_coins: false,
                    run_since: since,
                    tracker: self.chain.last().copied().filter(|_| !enters),
                    index,
                });
                self.pc = 1;
                Flow::Call(Frame::window(Occasion::Play {
                    player: p,
                    card: id,
                }))
            }
            1 => {
                // Reactions to an Attack (Moat, ...) come before its player picks a Way, and
                // answer the card being played, whatever it ends up doing.
                self.pc = 2;
                if g.is(id, Types::ATTACK) {
                    self.remaining = g.others_in_turn_order(p);
                    self.pc = 3;
                }
                Flow::Continue
            }
            2 => {
                self.pc = 6;
                let ways: Vec<Card> = g
                    .landscapes
                    .iter()
                    .copied()
                    .filter(|&l| l.kind() == Kind::Way && cards::can_use_way(g, id, l))
                    .collect();
                // A Way can be used instead of a replaced or blocked effect (Enchantress,
                // Enlightenment, Highwayman).
                if ways.is_empty() || !g.is(id, Types::ACTION) {
                    return Flow::Continue;
                }
                let mut options = vec![Opt::No];
                let mut labels = vec![format!("Play {}", g.card(id))];
                for w in ways {
                    options.push(Opt::Card(w));
                    labels.push(w.to_string());
                }
                Flow::Ask(Decision {
                    plays: vec![],
                    public_choice: false,
                    player: p,
                    kind: DecisionKind::Choose {
                        options,
                        labels,
                        min: 1,
                        max: 1,
                    },
                    purpose: Purpose::Way,
                    source: Some(g.card(id)),
                    about: vec![],
                    question: Some("play it as itself, or use a Way instead".into()),
                })
            }
            3 => {
                // One window for all the players attacked: a Reaction one of them uses
                // gives the others another chance to react.
                if let Input::Return(Value::Flags(unaffected)) = input {
                    let asked = unaffected.len().max(1).min(self.remaining.len());
                    let asked = self.remaining.drain(..asked).zip(unaffected);
                    self.targets
                        .extend(asked.filter(|(_, safe)| !safe).map(|(t, _)| t));
                }
                if self.remaining.is_empty() {
                    self.pc = 2;
                    return Flow::Continue;
                }
                let occs = self.remaining.iter().map(|&target| Occasion::Attack {
                    attacker: p,
                    card: id,
                    target,
                });
                Flow::Call(Window::open_all(occs.collect()))
            }
            6 => {
                if let Some(Opt::Card(way)) = input.opt() {
                    g.plays.last_mut().expect("play in progress").way = Some(way);
                    g.emit(Event::UsedWay {
                        player: p,
                        card: g.card(id),
                        way,
                    });
                }
                self.again = InstructionMode::Play.extra_runs(g);
                self.pc = 4;
                Flow::Continue
            }
            4 | 10 | 5 | 9 => {
                use InstructionStep::*;
                let step = match self.pc {
                    4 => Prelude,
                    10 => Bonuses,
                    5 => Main,
                    _ => Repeat,
                };
                let (next, flow) = InstructionMode::Play.resume(
                    g,
                    step,
                    &mut self.again,
                    &self.targets,
                    &self.chain,
                );
                self.pc = match next {
                    Prelude => 4,
                    Bonuses => 10,
                    Main => 5,
                    Repeat => 9,
                    Done => 7,
                };
                flow
            }
            7 => {
                self.pc = 8;
                Flow::Call(Frame::window(Occasion::AfterPlay {
                    player: p,
                    card: id,
                }))
            }
            _ => {
                g.plays.pop();
                g.last_put = (vec![id], self.at);
                Flow::done()
            }
        }
    }
}

/// Only PlayFrame moves cards, opens reaction windows and records a play.
/// An effect can follow the instructions again within the same play.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstructionMode {
    Play,
    Exchange,
}

pub(crate) enum InstructionStep {
    Prelude,
    Bonuses,
    Main,
    Repeat,
    Done,
}

impl InstructionMode {
    fn way(self, play: &PlayState) -> Option<Card> {
        match self {
            Self::Play => play.way,
            Self::Exchange => None,
        }
    }

    pub(crate) fn extra_runs(self, g: &Game) -> u32 {
        let play = g.plays.last().expect("play in progress");
        if self.way(play).is_none() && play.instructions == Instructions::Original {
            cards::extra_runs(g, play.player, play.card)
        } else {
            0
        }
    }

    pub(crate) fn resume(
        self,
        g: &mut Game,
        step: InstructionStep,
        again: &mut u32,
        targets: &[PlayerId],
        chain: &[CardId],
    ) -> (InstructionStep, Flow) {
        use InstructionStep::*;
        let play = g.plays.last_mut().expect("play in progress");
        let (p, id) = (play.player, play.card);
        let way = self.way(play);
        let source = way.unwrap_or(play.behavior);
        match step {
            Prelude => {
                play.run_since = g.log.len();
                if way.is_none() {
                    match play.instructions {
                        Instructions::Suppressed => return (Done, Flow::Continue),
                        Instructions::Replacement { source, plus } => {
                            if self == Self::Play
                                && let Some(by) = source
                            {
                                g.turn.replaced.push((play.index, by));
                            }
                            g.add_actions(p, plus.actions as u32);
                            g.add_buys(p, plus.buys as u32);
                            g.add_coins(p, plus.coins as u32);
                            return (Done, Flow::Call(Frame::draw(p, plus.cards as usize)));
                        }
                        Instructions::Original => {}
                    }
                    if let Some(first) = cards::prelude(source, p, id) {
                        return (Bonuses, Flow::Call(first));
                    }
                }
                (Bonuses, Flow::Continue)
            }
            Bonuses => {
                let def = source.def();
                let mut bonus = cards::Bonus {
                    plus: def.plus,
                    coins: def.coins as u32,
                    potions: def.potions as u32,
                };
                if way.is_none() {
                    cards::modify_bonus(g, p, id, &mut bonus);
                }
                let plus = bonus.plus;
                let pl = &mut g.players[p.index()];
                pl.villagers += plus.villagers as u32;
                pl.coffers += plus.coffers as u32;
                pl.favors += plus.favors as u32;
                g.add_actions(p, plus.actions as u32);
                g.add_buys(p, plus.buys as u32);
                if p == g.turn.player {
                    g.turn.potions += bonus.potions;
                }
                let mut coins = plus.coins as u32 + bonus.coins;
                let mut draws = plus.cards as u32;
                if self == Self::Exchange {
                    std::mem::swap(&mut coins, &mut draws);
                }
                let had = g.player(p).coins_got;
                g.add_coins(p, coins);
                g.plays.last_mut().expect("play in progress").gave_coins |=
                    g.player(p).coins_got > had;
                (Main, Flow::Call(Frame::draw(p, draws as usize)))
            }
            Main => {
                let mut child = CardFrame::new(source, Hook::Main, p, Some(id));
                child.targets = targets.to_vec();
                child.chain = chain.to_vec();
                child.exchange = self == Self::Exchange;
                (Repeat, Flow::Call(Frame::Card(Box::new(child))))
            }
            Repeat if *again > 0 => {
                *again -= 1;
                (Prelude, Flow::Continue)
            }
            Repeat => (Done, Flow::Continue),
            Done => (Done, Flow::done()),
        }
    }
}
