//! Which cards moved where between two boards, for the table to show them moving.
//!
//! Zones hold counts, not cards, so moves are inferred: the new log entries are played
//! over the old board (a play takes the card from the hand to play, a draw from the deck
//! to the hand, Clean-up discards what isn't kept in play, ...), cards the log doesn't
//! name are named by where they end up, and what the log leaves out (Clean-up, cards
//! put into a hand) is filled in from what still differs from the new board. When that
//! doesn't arrive exactly at the new board the inference gives up: no movement is
//! better than wrong movement.

use super::board::{Board, PileAt, PileEntry, PlayerEntry, Zone};
use super::entry::{self, Entry, GainTo, Moved, Place};
use dominion_protocol::LogEntry;
use std::collections::{BTreeMap, BTreeSet};

/// A place cards are in.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Loc {
    Hand(u8),
    Deck(u8),
    Discard(u8),
    InPlay(u8),
    /// A mat or set-aside cards, by the view's key (`tavern`, `setAside`, ...).
    Mat(u8, String),
    Trash,
    Pile(PileAt),
}

impl Loc {
    /// The table element standing for it (`data-anchor`).
    pub fn anchor(&self) -> String {
        match self {
            Loc::Hand(s) => format!("hand:{s}"),
            Loc::Deck(s) => format!("deck:{s}"),
            Loc::Discard(s) => format!("discard:{s}"),
            Loc::InPlay(s) => format!("inplay:{s}"),
            Loc::Mat(s, k) => format!("zone:{s}:{k}"),
            Loc::Trash => "trash".into(),
            Loc::Pile(PileAt::Supply(i)) => format!("pile:s{i}"),
            Loc::Pile(PileAt::NonSupply(i)) => format!("pile:n{i}"),
        }
    }

    pub fn owner(&self) -> Option<u8> {
        match self {
            Loc::Hand(s) | Loc::Deck(s) | Loc::Discard(s) | Loc::InPlay(s) | Loc::Mat(s, _) => {
                Some(*s)
            }
            Loc::Trash | Loc::Pile(_) => None,
        }
    }
}

/// One card going from one place to another. `card` is what the seat may see of it:
/// `None` for a card it can't tell, drawn as a back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Move {
    pub card: Option<String>,
    pub from: Loc,
    pub to: Loc,
    /// Part of a shuffle, which dominion.games doesn't show moving.
    pub shuffle: bool,
    /// Whose turn it was.
    pub turn: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inference {
    pub moves: Vec<Move>,
    /// Whether the moves take the old board exactly to the new one. When they don't,
    /// `moves` is empty.
    pub complete: bool,
}

/// What a zone holds as far as the seat knows: cards by name and how many unknown.
/// Piles are all `unknown`: any card may be taken from them by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Held {
    known: BTreeMap<String, u32>,
    unknown: u32,
}

impl Held {
    fn count(&self) -> u32 {
        self.known.values().sum::<u32>() + self.unknown
    }

    fn of(&self, c: &str) -> u32 {
        self.known.get(c).copied().unwrap_or(0)
    }

    fn from_zone(z: &Zone) -> Held {
        Held {
            known: z
                .known
                .iter()
                .filter(|s| s.count > 0)
                .map(|s| (s.card.clone(), s.count))
                .collect(),
            unknown: z.unknown,
        }
    }

    fn of_cards(cards: &[String]) -> Held {
        let mut h = Held::default();
        for c in cards {
            h.add(Some(c));
        }
        h
    }

    fn add(&mut self, c: Option<&str>) {
        match c {
            Some(c) => *self.known.entry(c.to_string()).or_default() += 1,
            None => self.unknown += 1,
        }
    }

    /// Takes a card named `c` (from the unknown ones if none is known as `c`), or an
    /// unknown one. Returns whether it was known by that name.
    fn take(&mut self, c: Option<&str>) -> Option<bool> {
        if let Some(c) = c
            && let Some(n) = self.known.get_mut(c)
            && *n > 0
        {
            *n -= 1;
            if *n == 0 {
                self.known.remove(c);
            }
            return Some(true);
        }
        if self.unknown > 0 {
            self.unknown -= 1;
            return Some(false);
        }
        None
    }

    /// Whether `self` and `other` can be the same cards, known differently: the same
    /// number, and no more of a name in one than the other's known and unknown allow.
    fn agrees(&self, other: &Held) -> bool {
        if self.count() != other.count() {
            return false;
        }
        let over = |a: &Held, b: &Held| -> u32 {
            a.known
                .iter()
                .map(|(c, &n)| n.saturating_sub(b.of(c)))
                .sum()
        };
        over(self, other) <= other.unknown && over(other, self) <= self.unknown
    }
}

type Zones = BTreeMap<Loc, Held>;

/// Where a player's cards taken off their deck to look at (or revealed) are held.
fn looking(p: u8) -> Loc {
    Loc::Mat(p, "looking".into())
}

fn player_zones(p: &PlayerEntry, out: &mut Zones) {
    let s = p.seat;
    out.insert(Loc::Hand(s), Held::from_zone(&p.hand));
    out.insert(Loc::Deck(s), Held::from_zone(&p.deck));
    out.insert(Loc::Discard(s), Held::from_zone(&p.discard));
    out.insert(Loc::InPlay(s), Held::from_zone(&p.in_play));
    for z in &p.zones {
        out.insert(Loc::Mat(s, z.key.clone()), Held::from_zone(&z.zone));
    }
}

fn piles(b: &Board) -> impl Iterator<Item = &PileEntry> {
    b.supply
        .basic
        .iter()
        .chain(b.supply.kingdom.iter().flatten())
        .chain(&b.non_supply)
}

fn zones(b: &Board) -> Zones {
    let mut out = Zones::new();
    for p in b.you.iter().chain(&b.opponents) {
        player_zones(p, &mut out);
    }
    out.insert(Loc::Trash, Held::from_zone(&b.trash));
    for p in piles(b) {
        out.insert(
            Loc::Pile(p.at),
            Held {
                known: BTreeMap::new(),
                unknown: p.count,
            },
        );
    }
    out
}

/// What the log says happened, for the cards it moved.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Play {
        player: u8,
        card: String,
        from: Option<Loc>,
    },
    Call(u8, String),
    Gain {
        card: String,
        to: Loc,
        bought: bool,
    },
    Trash {
        player: u8,
        card: String,
        from: Option<Loc>,
    },
    TrashFromPile(String),
    Discard(u8, String),
    /// A card back to its pile, and another from its pile to the discard pile.
    Exchange(u8, String, String),
    TopDeck(u8, Option<String>),
    SetAside(u8, String),
    Draw(u8, u32),
    /// All discards, or just the selected number (Annex).
    Shuffle(u8, Option<u32>),
    /// Cards taken off the deck to look at.
    Look(u8, u32),
    /// A card revealed: from the hand, or taken off the deck.
    Reveal(u8, String),
    /// A player's whole hand revealed.
    RevealHand(u8, Vec<String>),
    Moved(u8, Moved),
    /// Clean-up: what isn't kept in play and the hand go to the discard pile. When
    /// tentative (the new board is in the middle of Clean-up), only when the
    /// hand or play area still has a surplus.
    Cleanup(u8, bool),
    /// A turn begins: whose.
    TurnStart(Option<u8>),
}

/// Some plays leave the chosen card where it is. Check eligibility since
/// a play after a Command with no target can just be a play from hand.
fn played_in_place(old: &Board, effect: &str, card: &str) -> bool {
    let action = |p: &PileEntry| {
        p.types.iter().any(|t| t == "Action") && !p.types.iter().any(|t| t == "Duration")
    };
    let limit = match effect {
        "Necromancer" => {
            return old.trash.known.iter().any(|s| s.card == card)
                && piles(old).find(|p| p.card == card).is_none_or(action);
        }
        "Overlord" => 5,
        "Captain" => 4,
        "Band of Misfits" => {
            let Some(cost) = piles(old)
                .find(|p| p.card == effect)
                .and_then(|p| p.cost.as_ref())
            else {
                return false;
            };
            let Some(limit) = cost.coins.checked_sub(1) else {
                return false;
            };
            limit
        }
        _ => return false,
    };
    piles(old).any(|p| {
        matches!(p.at, PileAt::Supply(_))
            && !p.empty
            && p.card == card
            && action(p)
            && !p.types.iter().any(|t| t == "Command")
            && p.cost
                .as_ref()
                .is_some_and(|c| c.coins <= limit && c.potions == 0 && c.debt == 0)
    })
}

/// After looking at and discarding the top card, Vassal can play an
/// Action from there. Gamble can also play a Treasure.
fn plays_discard(old: &Board, prior: &[LogEntry], p: u8, card: &str) -> bool {
    let [before @ .., look, _] = prior else {
        return false;
    };
    if look.kind != "looked" || look.player != Some(p) {
        return false;
    }
    let effect = before.iter().rev().find(|e| {
        matches!(
            e.kind.as_str(),
            "played" | "bought-landscape" | "turn-start"
        )
    });
    match effect
        .filter(|e| e.player == Some(p))
        .and_then(|e| e.card.as_deref())
    {
        Some("Gamble") => true,
        Some("Vassal") => {
            piles(old).any(|pile| pile.card == card && pile.types.iter().any(|t| t == "Action"))
        }
        _ => false,
    }
}

fn gain_location(p: u8, to: GainTo) -> Loc {
    match to {
        GainTo::Hand => Loc::Hand(p),
        GainTo::Deck => Loc::Deck(p),
        GainTo::SetAside => Loc::Mat(p, "setAside".into()),
        GainTo::Discard => Loc::Discard(p),
    }
}

fn step(
    e: &LogEntry,
    names: &[String],
    previous: Option<&LogEntry>,
    prior: &[LogEntry],
    earlier: &[Step],
    old: &Board,
) -> Option<Step> {
    let p = e.player?;
    // A single choice can trash several cards in succession.
    let cause = prior
        .iter()
        .rev()
        .find(|last| e.kind != "trashed" || last.kind != "trashed")
        .or(previous)
        .filter(|e| e.player == Some(p))
        .map(|e| (e.kind.as_str(), e.card.as_deref()));
    Some(match entry::parse(e, names)? {
        Entry::Played(c) => {
            let from = match cause {
                // A set-aside card played in place, or one played again.
                Some(
                    ("used-way", Some("Way of the Mouse"))
                    | ("resolved", Some("Daimyo" | "Flagship")),
                ) => return None,
                Some(("played", Some(effect)) | ("resolved", Some(effect @ "Captain")))
                    if played_in_place(old, effect, &c) =>
                {
                    return None;
                }
                // A gain can trigger reactions and further gains before it is played.
                Some(("returned-to-action", _) | ("resolved", Some("Rush"))) => earlier
                    .iter()
                    .rev()
                    .take_while(|s| !matches!(s, Step::TurnStart(_)))
                    .find_map(|s| match s {
                        Step::Gain { card, to, .. } if to.owner() == Some(p) && *card == c => {
                            Some(to.clone())
                        }
                        _ => None,
                    })
                    .or_else(|| {
                        let e = previous.filter(|e| e.player == Some(p))?;
                        let Entry::Gained(name, to) = entry::parse(e, names)? else {
                            return None;
                        };
                        (name == c).then(|| gain_location(p, to))
                    }),
                Some(("looked", _)) => Some(looking(p)),
                Some(("discarded", Some(name)))
                    if name == c && plays_discard(old, prior, p, &c) =>
                {
                    Some(Loc::Discard(p))
                }
                Some(("bought-landscape", Some("March"))) => Some(Loc::Discard(p)),
                _ => None,
            };
            Step::Play {
                player: p,
                card: c,
                from,
            }
        }
        Entry::Called(c) => Step::Call(p, c),
        Entry::Gained(c, to) => {
            let to = gain_location(p, to);
            let bought = cause == Some(("bought", e.card.as_deref()));
            Step::Gain {
                card: c,
                to,
                bought,
            }
        }
        Entry::Trashed(card) => Step::Trash {
            player: p,
            // During Clean-up even the final discard pile can't distinguish
            // between identical cards in hand and in play.
            from: match cause {
                Some(("chosen", Some("Watchtower"))) => Some(Loc::Discard(p)),
                Some(("resolved", Some("Improve")) | ("bought-landscape", Some("Bonfire"))) => {
                    Some(Loc::InPlay(p))
                }
                Some(
                    ("resolved", Some("Ducat" | "Secluded Shrine"))
                    | ("bought", Some("Animal Fair"))
                    | ("bought-landscape", Some("Kintsugi"))
                    | ("played", Some("Sacrifice")),
                ) => Some(Loc::Hand(p)),
                Some(("played", Some("Monastery"))) if card != "Copper" => Some(Loc::Hand(p)),
                _ => None,
            },
            card,
        },
        Entry::TrashedFromSupply(c) | Entry::TrashedFromPile(c) => Step::TrashFromPile(c),
        Entry::Discarded(c) => Step::Discard(p, c),
        Entry::Exchanged { card, into } => Step::Exchange(p, card, into),
        Entry::TopDecked(c) => {
            // Progress puts the just-gained card onto the deck, even if
            // the gain was to hand and the topdeck line omits its name.
            let card = c.or_else(|| match (cause, earlier.last()) {
                (Some(("resolved", Some("Progress"))), Some(Step::Gain { card, to, .. }))
                    if *to == Loc::Hand(p) =>
                {
                    Some(card.clone())
                }
                _ => None,
            });
            Step::TopDeck(p, card)
        }
        Entry::SetAside(c) => Step::SetAside(p, c),
        Entry::Drew(n) => Step::Draw(p, n),
        Entry::Shuffled => Step::Shuffle(p, None),
        Entry::Looked(n) => Step::Look(p, n),
        Entry::Revealed(c) => Step::Reveal(p, c),
        Entry::RevealedHand(cards) => Step::RevealHand(p, cards),
        Entry::Moved(m) => Step::Moved(p, m),
        _ => return None,
    })
}

/// Clean-up precedes the draw of the next hand. A bonus draw can
/// follow the normal one, as can the return of set-aside cards.
fn insert_cleanup(out: &mut Vec<Step>, p: u8, tentative: bool, goal: &Zones) {
    let mut at = out.len();
    while at > 0 {
        let returned = match &out[at - 1] {
            Step::Moved(q, m) => {
                *q == p && m.from == Some(Place::Zone(p, "setAside")) && m.to == Place::Hand(p)
            }
            Step::TopDeck(q, Some(c)) if *q == p => out[..at - 1]
                .iter()
                .rev()
                .take_while(|s| !matches!(s, Step::TurnStart(_)))
                .any(|s| matches!(s, Step::SetAside(w, name) if *w == p && name == c)),
            _ => false,
        };
        if !returned {
            break;
        }
        at -= 1;
    }
    let hand = goal.get(&Loc::Hand(p)).map_or(0, Held::count);
    let mut drawn = 0;
    while at > 0 {
        match out[at - 1] {
            Step::Shuffle(q, None) if q == p => {}
            Step::Draw(q, n) if q == p && (drawn == 0 || drawn < hand) => drawn += n,
            _ => break,
        }
        at -= 1;
    }
    out.insert(at, Step::Cleanup(p, tentative));
}

/// Read the log, inserting the implicit Clean-up at each turn boundary.
fn steps(
    previous: Option<&LogEntry>,
    log: &[LogEntry],
    names: &[String],
    old: &Board,
    end: Option<bool>,
    goal: &Zones,
) -> Vec<Step> {
    let mut out: Vec<Step> = vec![];
    let mut cur = old.status.player.as_ref().map(|w| w.seat);
    for (i, e) in log.iter().enumerate() {
        if e.kind == "turn-start" {
            if let Some(p) = cur {
                insert_cleanup(&mut out, p, false, goal);
            }
            cur = e.player;
            out.push(Step::TurnStart(cur));
            continue;
        }
        if let Some(s) = step(e, names, previous, &log[..i], &out, old) {
            // When the log already moved a selection onto the deck, the
            // shuffle rearranges that deck and leaves the other discards.
            if let Step::Shuffle(p, _) = s
                && let Some(Step::Moved(q, m)) = out.last()
                && p == *q
                && m.from == Some(Place::Discard(p))
                && m.to == Place::Deck(p)
            {
                if m.cards.is_empty() {
                    let n = m.hidden;
                    out.pop();
                    out.push(Step::Shuffle(p, Some(n)));
                }
                continue;
            }
            out.push(s);
        }
    }
    if let (Some(tentative), Some(p)) = (end, cur) {
        insert_cleanup(&mut out, p, tentative, goal);
    }
    out
}

struct Sim<'a> {
    zones: Zones,
    goal: &'a Zones,
    /// What the steps still to come will add to (or take from) each zone's count.
    pending: BTreeMap<Loc, i64>,
    /// Cards drawn and discarded again within the log can't be named from the new
    /// board. Then only counts must agree. Cards named by the log or
    /// already face up in play can still be shown.
    loose: bool,
    /// The step being run names its card.
    naming: bool,
    /// How many times the steps still to come move each player's card of a name out of
    /// their play area.
    leaving_play: BTreeMap<(u8, String), u32>,
    /// What the Clean-up being run keeps in play.
    keep: Option<Held>,
    /// Players whose Clean-up is among the steps still to come.
    cleanup_ahead: BTreeSet<u8>,
    /// The step being run is a shuffle.
    shuffling: bool,
    /// Whose turn the step being run is in.
    turn: Option<u8>,
    /// The hand revealed right after the draw being run, which names what it draws.
    revealed_hand: Option<Held>,
    /// How many cards of each player's and name the steps still to come reveal.
    revealed_ahead: BTreeMap<(u8, String), u32>,
    /// What a draw, look or selective shuffle must supply, accounting for later moves.
    arrival_goal: Option<Held>,
    old: &'a Board,
    new: &'a Board,
    moves: Vec<Done>,
}

/// A move made, with what was taken from the source (known by name or not) so that it
/// can be undone.
#[derive(Clone, Debug)]
struct Done {
    face: Option<String>,
    from: Loc,
    to: Loc,
    taken: Option<String>,
    put: Option<String>,
    shuffle: bool,
    turn: Option<u8>,
}

impl Sim<'_> {
    fn held(&self, l: &Loc) -> Held {
        self.zones.get(l).cloned().unwrap_or_default()
    }

    fn goal(&self, l: &Loc) -> Held {
        self.goal.get(l).cloned().unwrap_or_default()
    }

    /// The zone holds more than it will, after the steps still to come.
    fn surplus(&self, l: &Loc) -> bool {
        let ahead = i64::from(self.held(l).count()) + self.pending.get(l).copied().unwrap_or(0);
        ahead > i64::from(self.goal(l).count())
    }

    /// Counts what the steps after the current one will move for certain: draws, plays,
    /// gains, Clean-up and shuffles.
    fn look_ahead(&mut self, current: &Step, rest: &[Step]) {
        let mut pending: BTreeMap<Loc, i64> = BTreeMap::new();
        let mut leaving: BTreeMap<(u8, String), u32> = BTreeMap::new();
        let mut revealed: BTreeMap<(u8, String), u32> = BTreeMap::new();
        self.cleanup_ahead.clear();
        let mut add = |l: Loc, n: i64| *pending.entry(l).or_default() += n;
        for (i, s) in rest.iter().enumerate() {
            match s {
                Step::Moved(p, m) => {
                    let n = i64::from(m.count());
                    let first = m.cards.first().map(String::as_str);
                    let from = match (&m.from, m.back) {
                        (Some(f), _) => self.source_loc(f, first),
                        (None, true) => Some(looking(*p)),
                        (None, false) => None,
                    };
                    if let Some(f) = from {
                        if let Loc::InPlay(q) = f {
                            for c in &m.cards {
                                *leaving.entry((q, c.clone())).or_default() += 1;
                            }
                        }
                        add(f, -n);
                    }
                    if let Some(to) = self.dest_loc(&m.to, first) {
                        add(to, n);
                    }
                }
                Step::Look(p, n) => {
                    add(Loc::Deck(*p), -i64::from(*n));
                    add(looking(*p), i64::from(*n));
                }
                Step::Reveal(p, c) => *revealed.entry((*p, c.clone())).or_default() += 1,
                Step::Call(p, _) => {
                    add(Loc::Mat(*p, "tavern".into()), -1);
                    add(Loc::InPlay(*p), 1);
                }
                Step::Draw(p, n) => {
                    add(Loc::Deck(*p), -i64::from(*n));
                    add(Loc::Hand(*p), i64::from(*n));
                }
                Step::Play {
                    player: p, from, ..
                } => {
                    add(from.clone().unwrap_or(Loc::Hand(*p)), -1);
                    add(Loc::InPlay(*p), 1);
                }
                Step::Gain { card: c, to, .. } => {
                    add(to.clone(), 1);
                    // Reserve a later named gain when an intervening card
                    // came from a split pile whose top has already changed.
                    if let [pile] = self.piles_of(c).as_slice() {
                        add(pile.clone(), -1);
                    }
                }
                Step::Shuffle(p, count) => {
                    let n =
                        i64::from(count.unwrap_or_else(|| self.held(&Loc::Discard(*p)).count()));
                    add(Loc::Discard(*p), -n);
                    add(Loc::Deck(*p), n);
                }
                Step::Cleanup(p, _) => {
                    self.cleanup_ahead.insert(*p);
                    let hand = i64::from(self.held(&Loc::Hand(*p)).count());
                    let play = i64::from(self.held(&Loc::InPlay(*p)).count())
                        - i64::from(self.kept(*p, &rest[i + 1..]).count());
                    add(Loc::Hand(*p), -hand);
                    add(Loc::InPlay(*p), -play.max(0));
                    add(Loc::Discard(*p), hand + play.max(0));
                }
                _ => {}
            }
        }
        // Leaving play may follow other effects, such as Engineer's gain
        // or Encampment's draw.
        if let Step::Play {
            player: p, card: c, ..
        } = current
            && !self.knows(&Loc::InPlay(*p), Some(c))
            && self.goal(&Loc::InPlay(*p)).of(c) == 0
            && rest
                .iter()
                .take_while(|s| !matches!(s, Step::Play { .. } | Step::Cleanup(..)))
                .any(|s| match s {
                    Step::Trash {
                        player,
                        card,
                        from: None | Some(Loc::InPlay(_)),
                    }
                    | Step::SetAside(player, card) => p == player && c == card,
                    _ => false,
                })
        {
            leaving.insert((*p, c.clone()), 1);
        }
        self.pending = pending;
        self.leaving_play = leaving;
        self.revealed_ahead = revealed;
        self.arrival_goal = match current {
            // When all the cards just looked at are discarded, the log
            // identifies exactly which ones came off the deck.
            Step::Look(p, n) => {
                let mut shown = Held::default();
                for s in rest.iter().take(*n as usize) {
                    match s {
                        Step::Discard(q, c) if p == q => shown.add(Some(c)),
                        _ => break,
                    }
                }
                (shown.count() == *n).then_some(shown)
            }
            Step::Moved(
                _,
                Moved {
                    to: Place::Discard(p),
                    hidden,
                    ..
                },
            ) if *hidden > 0 && !self.cleanup_ahead.contains(p) => {
                // Leave room for named discards that follow a hidden one.
                let mut goal = self.goal(&Loc::Discard(*p));
                for s in rest {
                    if let Step::Discard(q, c) = s
                        && p == q
                    {
                        goal.take(Some(c));
                    }
                }
                Some(goal)
            }
            Step::Draw(p, n) if !self.cleanup_ahead.contains(p) => {
                Some(self.draw_goal(*p, *n, rest))
            }
            Step::Shuffle(p, Some(_)) if self.cleanup_ahead.contains(p) => {
                // The new hand and what remains on deck came from the same shuffle.
                let mut deck = self.goal(&Loc::Deck(*p));
                for (card, n) in self.goal(&Loc::Hand(*p)).known {
                    *deck.known.entry(card).or_default() += n;
                }
                Some(deck)
            }
            _ => None,
        };
    }

    /// Undo later named hand changes in reverse order. A card gained or
    /// revealed into the hand after the draw wasn't part of the draw.
    fn draw_goal(&self, p: u8, n: u32, rest: &[Step]) -> Held {
        let hand = Loc::Hand(p);
        let mut goal = self.goal(&hand);
        let mut spare = i64::from(self.held(&hand).count())
            + i64::from(n)
            + self.pending.get(&hand).copied().unwrap_or(0)
            - i64::from(goal.count());
        for (i, step) in rest.iter().enumerate().rev() {
            match step {
                Step::Moved(_, m) if m.to == Place::Hand(p) => {
                    for c in &m.cards {
                        goal.take(Some(c));
                    }
                }
                Step::Gain { card, to, .. } if *to == hand => {
                    goal.take(Some(card));
                }
                Step::Play {
                    player: q,
                    card: c,
                    from,
                } if *q == p && from.as_ref().is_none_or(|l| *l == hand) => {
                    // Herald plays a card directly from the reveal.
                    if matches!(rest[..i].last(), Some(Step::Reveal(r, name)) if r == q && name == c)
                    {
                        continue;
                    }
                    // A Shadow can be played directly from the deck.
                    if spare < 0 && self.shadow(c) {
                        spare += 1;
                    } else {
                        goal.add(Some(c));
                    }
                }
                _ => {}
            }
        }
        goal
    }

    /// What a player's Clean-up keeps in play: what the new board has there, less what
    /// the steps after it play.
    fn kept(&self, p: u8, after: &[Step]) -> Held {
        let mut keep = self.goal(&Loc::InPlay(p));
        for s in after {
            if let Step::Play {
                player: q, card: c, ..
            }
            | Step::Call(q, c) = s
                && *q == p
            {
                keep.take(Some(c));
            }
        }
        keep
    }

    fn has(&self, l: &Loc, c: Option<&str>) -> bool {
        let h = self.held(l);
        h.unknown > 0 || c.is_some_and(|c| h.of(c) > 0) || (c.is_none() && h.count() > 0)
    }

    /// Whether the seat sees the cards of `l` (a pile's or the trash's, or its own).
    fn public(&self, l: &Loc) -> bool {
        match l {
            Loc::Trash | Loc::Pile(_) | Loc::InPlay(_) | Loc::Discard(_) => true,
            Loc::Hand(s) | Loc::Deck(s) | Loc::Mat(s, _) => {
                self.new.you.as_ref().is_some_and(|y| y.seat == *s)
            }
        }
    }

    /// Moves a card. `c` is its name when the log or the boards tell it.
    fn apply(&mut self, c: Option<&str>, from: &Loc, to: &Loc) -> bool {
        let Some(src) = self.zones.get_mut(from) else {
            return false;
        };
        let taken = match src.take(c) {
            Some(true) => c.map(str::to_string),
            Some(false) => None,
            None => return false,
        };
        let goal = self.goal(to);
        let dest = self.zones.entry(to.clone()).or_default();
        // A card arrives known when the seat knows it where it ends up.
        let put = c.filter(|c| goal.of(c) > dest.of(c) || goal.unknown == 0);
        dest.add(put);
        let face = c
            .filter(|_| {
                !self.loose || self.naming || (matches!(from, Loc::InPlay(_)) && taken.is_some())
            })
            .filter(|_| taken.is_some() || put.is_some() || self.public(to) || self.public(from))
            .map(str::to_string);
        self.moves.push(Done {
            face,
            from: from.clone(),
            to: to.clone(),
            taken,
            put: put.map(str::to_string),
            shuffle: self.shuffling,
            turn: self.turn,
        });
        true
    }

    /// Moves an unnamed card (a draw, a card put onto a deck), naming it after what the
    /// destination will hold that the source does.
    fn apply_unnamed(&mut self, from: &Loc, to: &Loc) -> bool {
        let src = self.held(from);
        let (dest, goal) = (self.held(to), self.goal(to));
        let goal_src = self.goal(from);
        // Cards set aside through Clean-up return alongside the draw. In
        // a fully known deck, its losses account for only the drawn cards.
        if let (Loc::Hand(p), Loc::Mat(_, k)) = (from, to)
            && k == "setAside"
            && self.cleanup_ahead.contains(p)
            && goal.count() == 0
        {
            let deck = Loc::Deck(*p);
            let (before, after) = (self.held(&deck), self.goal(&deck));
            if before.unknown == 0
                && after.unknown == 0
                && let Some(c) = src.known.keys().find(|c| {
                    goal_src.of(c) > before.of(c).saturating_sub(after.of(c)) + dest.of(c)
                })
            {
                return self.apply(Some(c), from, to);
            }
        }
        // A hand a Clean-up will empty before the new board isn't the new board's.
        let passing = matches!(to, Loc::Hand(p) if self.cleanup_ahead.contains(p));
        if let Some(wanted) = &self.arrival_goal
            && let Some((c, _)) = wanted
                .known
                .iter()
                .find(|&(c, &n)| n > goal.of(c) + dest.of(c) && src.of(c) > goal_src.of(c))
        {
            let c = c.clone();
            return self.apply(Some(&c), from, to);
        }
        let needed = self
            .arrival_goal
            .as_ref()
            .unwrap_or(&goal)
            .known
            .iter()
            .filter(|&(c, &n)| n > dest.of(c) && !passing)
            .map(|(c, _)| c.clone());
        let mut needed_here = None;
        let mut needed_any = None;
        for c in needed {
            // Prefer a card the source must lose when several are wanted.
            if src.of(&c) > goal_src.of(&c) {
                return self.apply(Some(&c), from, to);
            }
            if src.of(&c) > 0 && needed_here.is_none() {
                needed_here = Some(c.clone());
            }
            if needed_any.is_none() {
                needed_any = Some(c);
            }
        }
        if let Some(c) = needed_here.or(needed_any.filter(|_| src.unknown > 0)) {
            return self.apply(Some(&c), from, to);
        }
        if src.unknown > 0 {
            return self.apply(None, from, to);
        }
        // A card of a known mix leaving it unseen: take one the source must lose, and
        // let it arrive unknown.
        let leaving = src
            .known
            .iter()
            .find(|&(c, &n)| n > goal_src.of(c))
            .or_else(|| src.known.iter().next())
            .map(|(c, _)| c.clone());
        let Some(c) = leaving else { return false };
        let Some(z) = self.zones.get_mut(from) else {
            return false;
        };
        z.take(Some(&c));
        self.zones.entry(to.clone()).or_default().add(None);
        self.moves.push(Done {
            face: None,
            from: from.clone(),
            to: to.clone(),
            taken: Some(c),
            put: None,
            shuffle: self.shuffling,
            turn: self.turn,
        });
        true
    }

    /// Draws a card into a hand revealed right after it: one of the revealed cards the
    /// hand isn't known to hold yet, best one the deck must lose; face down when the seat
    /// can't see the hand.
    fn draw_revealed(&mut self, p: u8, shown: &Held) -> bool {
        let (deck, hand) = (Loc::Deck(p), Loc::Hand(p));
        let (held, src, goal) = (self.held(&hand), self.held(&deck), self.goal(&deck));
        let missing: Vec<&String> = shown
            .known
            .iter()
            .filter(|&(c, &k)| k > held.of(c))
            .map(|(c, _)| c)
            .collect();
        let ahead = |c: &str| {
            self.revealed_ahead
                .get(&(p, c.to_string()))
                .copied()
                .unwrap_or(0)
        };
        let losing = missing
            .iter()
            .find(|c| src.of(c) > goal.of(c) + ahead(c))
            .map(|c| c.to_string());
        let named = losing.or_else(|| {
            missing
                .iter()
                .find(|c| held.unknown == 0 && self.has(&deck, Some(c)))
                .map(|c| c.to_string())
        });
        let drawn = match named {
            Some(c) => self.apply(Some(&c), &deck, &hand),
            None if held.unknown > 0 && src.unknown > 0 => self.apply(None, &deck, &hand),
            None => self.apply_unnamed(&deck, &hand),
        };
        if drawn
            && !self.public(&hand)
            && let Some(m) = self.moves.last_mut()
        {
            m.face = None;
        }
        drawn
    }

    fn knows(&self, l: &Loc, c: Option<&str>) -> bool {
        c.is_some_and(|c| self.held(l).of(c) > 0)
    }

    /// Where a card comes from, of `from` in order of likelihood: a place that must
    /// lose cards and is known to hold it, then one that must lose cards and may hold
    /// it, then the first known to hold it, then the first that may.
    fn source(&self, c: Option<&str>, from: &[Loc]) -> Option<Loc> {
        from.iter()
            .find(|l| self.surplus(l) && self.knows(l, c))
            .or_else(|| from.iter().find(|l| self.surplus(l) && self.has(l, c)))
            .or_else(|| from.iter().find(|l| self.knows(l, c)))
            .or_else(|| from.iter().find(|l| self.has(l, c)))
            .cloned()
    }

    /// A player's places, cards they are looking at first: what an effect does next is
    /// most likely done to them.
    fn player_locs(&self, p: u8) -> Vec<Loc> {
        let look = looking(p);
        let mut out = vec![];
        if self.held(&look).count() > 0 {
            out.push(look.clone());
        }
        out.extend([Loc::Hand(p), Loc::InPlay(p), Loc::Deck(p), Loc::Discard(p)]);
        out.extend(
            self.zones
                .keys()
                .filter(|l| matches!(l, Loc::Mat(s, _) if *s == p) && **l != look)
                .cloned(),
        );
        out
    }

    /// Piles a card named `c` comes from or goes back to: by name or top card.
    fn piles_of(&self, c: &str) -> Vec<Loc> {
        let mut out: Vec<Loc> = vec![];
        for b in [self.old, self.new] {
            for p in piles(b) {
                let l = Loc::Pile(p.at);
                if (p.name == c || p.card == c) && !out.contains(&l) {
                    out.push(l);
                }
            }
        }
        out
    }

    fn loc(&self, place: &Place, pile: impl Fn(&[Loc]) -> Option<Loc>) -> Option<Loc> {
        Some(match place {
            Place::Hand(p) => Loc::Hand(*p),
            Place::Deck(p) => Loc::Deck(*p),
            Place::Discard(p) => Loc::Discard(*p),
            Place::InPlay(p) => Loc::InPlay(*p),
            Place::Zone(p, k) => Loc::Mat(*p, (*k).into()),
            Place::Trash => Loc::Trash,
            Place::Pile(name) => return pile(&self.piles_of(name)),
        })
    }

    /// Where cards named `card` (if the log names them) come from: a pile by that name
    /// that must lose cards, else one that has some.
    fn source_loc(&self, place: &Place, card: Option<&str>) -> Option<Loc> {
        self.loc(place, |piles| {
            let mut piles = piles.to_vec();
            if let Some(c) = card {
                piles.extend(self.piles_of(c));
            }
            piles
                .iter()
                .find(|l| self.surplus(l))
                .or_else(|| piles.iter().find(|l| self.has(l, None)))
                .cloned()
        })
    }

    /// Where cards go to: a pile by that name that must gain cards, else the first.
    fn dest_loc(&self, place: &Place, card: Option<&str>) -> Option<Loc> {
        self.loc(place, |piles| {
            let mut piles = piles.to_vec();
            if let Some(c) = card {
                piles.extend(self.piles_of(c));
            }
            let wanting = |l: &&Loc| self.held(l).count() < self.goal(l).count();
            piles.iter().find(wanting).or(piles.first()).cloned()
        })
    }

    /// Moves one card the log moved from `from` (if it says, and the card is there) or
    /// else from where it most likely was.
    fn move_one(&mut self, p: u8, c: Option<&str>, from: Option<&Loc>, to: &Loc) {
        let f = match from.filter(|f| self.has(f, c)) {
            Some(f) => f.clone(),
            None => {
                let mut from: Vec<Loc> = self
                    .player_locs(p)
                    .into_iter()
                    .filter(|l| l != to)
                    .collect();
                if let Some(c) = c {
                    from.push(Loc::Trash);
                    from.extend(self.piles_of(c).into_iter().filter(|l| l != to));
                }
                match self.source(c, &from) {
                    Some(f) => f,
                    None => return,
                }
            }
        };
        match c {
            Some(c) => self.apply(Some(c), &f, to),
            None => self.apply_unnamed(&f, to),
        };
    }

    fn just_gained(&self, p: u8, c: &str) -> bool {
        self.moves.last().is_some_and(|m| {
            m.to == Loc::Discard(p)
                && m.face.as_deref() == Some(c)
                && matches!(m.from, Loc::Pile(_))
        })
    }

    fn shadow(&self, c: &str) -> bool {
        piles(self.old).any(|s| s.card == c && s.types.iter().any(|t| t == "Shadow"))
    }

    fn play_source(&self, p: u8, c: &str) -> Option<Loc> {
        let hand = Loc::Hand(p);
        let discard = Loc::Discard(p);
        let can_play = self.has(&hand, Some(c));
        let cleanup = self.cleanup_ahead.contains(&p);
        let leaves_discard = self.held(&discard).of(c) > self.goal(&discard).of(c);
        // A gain can be played straight from the discard pile.
        if !cleanup
            && ((self.just_gained(p, c) && (leaves_discard || self.surplus(&discard)))
                || (leaves_discard
                    && (!can_play || (self.surplus(&discard) && !self.surplus(&hand)))))
        {
            return Some(discard);
        }
        let mut from = self.player_locs(p);
        from.retain(|l| *l != Loc::InPlay(p) && *l != hand);
        // A known card leaving a reveal window or a mat is stronger evidence
        // than a gap in a hidden hand, especially across Clean-up.
        if let Some(mat) = from
            .iter()
            .find(|l| matches!(l, Loc::Mat(..)) && self.surplus(l) && self.knows(l, Some(c)))
        {
            return Some(mat.clone());
        }
        if can_play
            && !self.shadow(c)
            && (cleanup || self.surplus(&hand) || self.revealed_ahead.keys().any(|(q, _)| *q == p))
        {
            return Some(hand);
        }
        from.insert(0, hand);
        self.source(Some(c), &from)
    }

    fn run(&mut self, s: &Step) {
        match s {
            Step::Play {
                player: p,
                card: c,
                from,
            } => {
                let to = Loc::InPlay(*p);
                if let Some(f) = from
                    && self.apply(Some(c), f, &to)
                {
                    return;
                }
                // A replay (Throne Room) is already in play. Clean-up can
                // also discard reactions played by the other players.
                let replay = if !self.cleanup_ahead.is_empty() {
                    let hand = self.held(&Loc::Hand(*p));
                    let in_play = self.held(&to).of(c);
                    in_play > 0
                        && in_play >= self.goal(&to).of(c)
                        && hand.of(c) == 0
                        && hand.unknown == 0
                } else {
                    let leaving = self.leaving_play.get(&(*p, c.clone())).copied();
                    self.held(&to).of(c) >= self.goal(&to).of(c) + leaving.unwrap_or(0)
                };
                if !replay && let Some(f) = self.play_source(*p, c) {
                    self.apply(Some(c), &f, &to);
                }
            }
            Step::Gain {
                card: c,
                to,
                bought,
            } => {
                let trash = Loc::Trash;
                let from = if !bought && self.held(&trash).of(c) > self.goal(&trash).of(c) {
                    Some(trash)
                } else {
                    let piles = self.piles_of(c);
                    piles
                        .iter()
                        .find(|l| self.surplus(l))
                        .or_else(|| piles.iter().find(|l| self.has(l, None)))
                        .cloned()
                        .or_else(|| {
                            self.zones
                                .keys()
                                .find(|l| matches!(l, Loc::Pile(_)) && self.surplus(l))
                                .cloned()
                        })
                };
                if let Some(f) = from {
                    self.apply(Some(c), &f, to);
                }
            }
            Step::Trash {
                player: p,
                card: c,
                from,
            } => {
                if let Some(f) = from
                    && self.apply(Some(c), f, &Loc::Trash)
                {
                    return;
                }
                // Clean-up will empty the hand and play row. A card trashed
                // first would otherwise appear to be an extra discard.
                let owner = self.player_locs(*p);
                let discard = Loc::Discard(*p);
                let source = if self.just_gained(*p, c)
                    && self.has(&discard, Some(c))
                    && self.surplus(&discard)
                {
                    Some(discard)
                } else if self.cleanup_ahead.contains(p) {
                    self.source(Some(c), &[looking(*p), Loc::Hand(*p), Loc::InPlay(*p)])
                } else {
                    None
                }
                .or_else(|| self.source(Some(c), &owner));
                if let Some(f) = source.or_else(|| self.source(Some(c), &self.piles_of(c))) {
                    self.apply(Some(c), &f, &Loc::Trash);
                }
            }
            Step::TrashFromPile(c) => {
                if let Some(f) = self.source(Some(c), &self.piles_of(c)) {
                    self.apply(Some(c), &f, &Loc::Trash);
                }
            }
            Step::Discard(p, c) | Step::SetAside(p, c) => {
                let to = match s {
                    Step::Discard(..) => Loc::Discard(*p),
                    _ => Loc::Mat(*p, "setAside".into()),
                };
                let from: Vec<Loc> = self
                    .player_locs(*p)
                    .into_iter()
                    .filter(|l| *l != to)
                    .collect();
                if let Some(f) = self.source(Some(c), &from) {
                    self.apply(Some(c), &f, &to);
                }
            }
            Step::TopDeck(p, c) => {
                let to = Loc::Deck(*p);
                let from: Vec<Loc> = self
                    .player_locs(*p)
                    .into_iter()
                    .filter(|l| *l != to)
                    .collect();
                if let Some(f) = self.source(c.as_deref(), &from) {
                    match c {
                        Some(c) => self.apply(Some(c), &f, &to),
                        None => self.apply_unnamed(&f, &to),
                    };
                }
            }
            Step::Exchange(p, card, into) => {
                // Travellers exchange on leaving play, even with another
                // copy in the hand about to be discarded.
                let from = self
                    .cleanup_ahead
                    .contains(p)
                    .then_some(Loc::InPlay(*p))
                    .into_iter()
                    .chain(self.player_locs(*p))
                    .find(|l| self.held(l).of(card) > self.goal(l).of(card));
                if let Some(pile) = self.dest_loc(&Place::Pile(card.clone()), Some(card)) {
                    self.move_one(*p, Some(card), from.as_ref(), &pile);
                }
                let into_pile = self.source_loc(&Place::Pile(into.clone()), Some(into));
                self.move_one(*p, Some(into), into_pile.as_ref(), &Loc::Discard(*p));
            }
            Step::Call(p, c) => {
                let tavern = Loc::Mat(*p, "tavern".into());
                self.move_one(*p, Some(c), Some(&tavern), &Loc::InPlay(*p));
            }
            Step::Look(p, n) => {
                for _ in 0..*n {
                    if !self.apply_unnamed(&Loc::Deck(*p), &looking(*p)) {
                        break;
                    }
                }
            }
            Step::Reveal(p, c) => {
                let look = looking(*p);
                let ahead = i64::from(self.held(&look).count())
                    + self.pending.get(&look).copied().unwrap_or(0);
                let deck = Loc::Deck(*p);
                // A subsequent shuffle can hide the loss of the revealed
                // cards from the deck before we see the next board.
                let sequence = self.cleanup_ahead.contains(p)
                    && (self.held(&look).count() > 0
                        || self.revealed_ahead.keys().any(|(q, _)| q == p));
                if ahead < i64::from(self.goal(&look).count())
                    || ((sequence || self.surplus(&deck)) && self.has(&deck, Some(c)))
                {
                    self.apply(Some(c), &deck, &look);
                }
            }
            Step::Draw(p, n) => {
                let (deck, hand) = (Loc::Deck(*p), Loc::Hand(*p));
                for _ in 0..*n {
                    let drawn = match self.revealed_hand.clone() {
                        Some(shown) => self.draw_revealed(*p, &shown),
                        None => self.apply_unnamed(&deck, &hand),
                    };
                    if !drawn {
                        break;
                    }
                }
            }
            Step::Shuffle(p, Some(n)) => {
                for _ in 0..*n {
                    if !self.apply_unnamed(&Loc::Discard(*p), &Loc::Deck(*p)) {
                        break;
                    }
                }
            }
            Step::Shuffle(p, None) => {
                let from = Loc::Discard(*p);
                let to = Loc::Deck(*p);
                let h = self.held(&from);
                for (c, n) in h.known {
                    for _ in 0..n {
                        self.apply(Some(&c), &from, &to);
                    }
                }
                for _ in 0..h.unknown {
                    self.apply(None, &from, &to);
                }
            }
            Step::Moved(p, m) => {
                let first = m.cards.first().map(String::as_str);
                let Some(to) = self.dest_loc(&m.to, first) else {
                    return;
                };
                let from = match (&m.from, m.back) {
                    (Some(f), _) => self.source_loc(f, first),
                    // Off the deck to look at, or the deck onto itself.
                    (None, true) if self.held(&looking(*p)).count() > 0 => Some(looking(*p)),
                    (None, true) => return,
                    (None, false) => None,
                };
                for c in &m.cards {
                    self.move_one(*p, Some(c), from.as_ref(), &to);
                }
                for _ in 0..m.hidden {
                    self.move_one(*p, None, from.as_ref(), &to);
                }
            }
            Step::RevealHand(p, cards) => {
                let shown = Held::of_cards(cards);
                let hand = Loc::Hand(*p);
                if shown.agrees(&self.held(&hand)) {
                    self.zones.insert(hand, shown);
                }
            }
            Step::TurnStart(_) => {}
            Step::Cleanup(p, tentative) => {
                let play = Loc::InPlay(*p);
                let discard = Loc::Discard(*p);
                let h = self.held(&play);
                let keep = self.keep.clone().unwrap_or_default();
                if *tentative && h.count() <= keep.count() && !self.surplus(&Loc::Hand(*p)) {
                    return;
                }
                for (c, n) in h.known {
                    for _ in keep.of(&c).min(n)..n {
                        self.apply(Some(&c), &play, &discard);
                    }
                }
                for _ in keep.unknown.min(h.unknown)..h.unknown {
                    self.apply(None, &play, &discard);
                }
                let hand = Loc::Hand(*p);
                let h = self.held(&hand);
                for (c, n) in h.known {
                    for _ in 0..n {
                        self.apply(Some(&c), &hand, &discard);
                    }
                }
                for _ in 0..h.unknown {
                    self.apply(None, &hand, &discard);
                }
            }
        }
    }

    /// Takes back moves that left their source short and their destination over.
    fn undo_overshoot(&mut self) {
        let mut i = self.moves.len();
        while i > 0 {
            i -= 1;
            let m = self.moves[i].clone();
            let mut held = self.held(&m.to).count();
            if held <= self.goal(&m.to).count()
                || self.held(&m.from).count() >= self.goal(&m.from).count()
            {
                continue;
            }
            // Don't undo an arrival if the destination emptied again.
            // A later departure would take a card that wasn't there.
            if self.moves[i + 1..].iter().rev().any(|later| {
                held += u32::from(later.from == m.to);
                held -= u32::from(later.to == m.to);
                held == 0
            }) {
                continue;
            }
            let Some(dest) = self.zones.get_mut(&m.to) else {
                continue;
            };
            if dest.take(m.put.as_deref()) != Some(m.put.is_some()) {
                continue;
            }
            self.zones
                .entry(m.from.clone())
                .or_default()
                .add(m.taken.as_deref());
            self.moves.remove(i);
        }
    }

    /// An official shuffle can arrive in the same view as the last discards
    /// of Clean-up. Only the discards should move on screen.
    fn finish_shuffle(&mut self, p: u8) {
        let (deck, discard) = (Loc::Deck(p), Loc::Discard(p));
        if self.goal(&deck).count() <= self.held(&deck).count() || self.goal(&discard).count() != 0
        {
            return;
        }
        if self.goal(&Loc::Hand(p)).count() == 0 {
            self.keep = Some(self.goal(&Loc::InPlay(p)));
            self.run(&Step::Cleanup(p, false));
        }
        self.shuffling = true;
        self.run(&Step::Shuffle(p, None));
        self.shuffling = false;
    }

    /// A single transfer needs no log entry. In particular, official log
    /// messages and the corresponding zone changes can arrive separately.
    fn fill_transfer(&mut self) {
        let mut from = self.zones.keys().filter(|l| self.surplus(l));
        let mut to = self
            .goal
            .iter()
            .filter(|(l, h)| self.held(l).count() < h.count());
        let (Some(a), Some((b, _))) = (from.next(), to.next()) else {
            return;
        };
        if from.next().is_some()
            || to.next().is_some()
            || matches!((a.owner(), b.owner()), (Some(s), Some(t)) if s != t)
            || matches!((a, b), (Loc::Pile(_), Loc::Pile(_)))
        {
            return;
        }
        let (a, b) = (a.clone(), b.clone());
        if let Loc::Pile(at) = a {
            // Only the top face of a split pile is known.
            let Some(pile) = piles(self.old).find(|p| p.at == at && !p.hidden) else {
                return;
            };
            self.apply(Some(&pile.card), &a, &b);
        }
        while self.surplus(&a) && self.held(&b).count() < self.goal(&b).count() {
            if !self.fill_one(&a, &b) {
                break;
            }
        }
    }

    /// Moves the log leaves out, between one player's zones, where one holds too many
    /// and another too few.
    fn fill_gaps(&mut self) {
        let seats: Vec<u8> = self
            .zones
            .keys()
            .filter_map(Loc::owner)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        for p in seats {
            let mats: Vec<Loc> = self
                .zones
                .keys()
                .filter(|l| matches!(l, Loc::Mat(s, _) if *s == p))
                .cloned()
                .collect();
            let (hand, deck, discard, play) =
                (Loc::Hand(p), Loc::Deck(p), Loc::Discard(p), Loc::InPlay(p));
            let mut pairs = vec![
                (play.clone(), discard.clone()),
                (hand.clone(), discard.clone()),
            ];
            pairs.extend(mats.iter().map(|m| (m.clone(), hand.clone())));
            pairs.extend([
                (deck.clone(), hand.clone()),
                (hand.clone(), deck.clone()),
                (discard.clone(), deck.clone()),
                (play.clone(), hand.clone()),
                (discard.clone(), hand.clone()),
            ]);
            pairs.extend(mats.iter().map(|m| (m.clone(), discard.clone())));
            pairs.extend(mats.iter().map(|m| (play.clone(), m.clone())));
            for (a, b) in pairs {
                while self.surplus(&a) && self.held(&b).count() < self.goal(&b).count() {
                    if !self.fill_one(&a, &b) {
                        break;
                    }
                }
            }
        }
    }

    fn fill_one(&mut self, a: &Loc, b: &Loc) -> bool {
        let (ha, ga, hb, gb) = (self.held(a), self.goal(a), self.held(b), self.goal(b));
        let extra = |h: &Held, g: &Held| -> Vec<String> {
            h.known
                .iter()
                .filter(|&(c, &n)| n > g.of(c))
                .map(|(c, _)| c.clone())
                .collect()
        };
        let a_extra = extra(&ha, &ga);
        let b_wants = extra(&gb, &hb);
        if let Some(c) = a_extra.iter().find(|c| b_wants.contains(c)) {
            return self.apply(Some(c), a, b);
        }
        if let Some(c) = a_extra.first().filter(|_| gb.unknown > hb.unknown) {
            return self.apply(Some(c), a, b);
        }
        if let Some(c) = b_wants.first().filter(|_| ha.unknown > ga.unknown) {
            return self.apply(Some(c), a, b);
        }
        if ha.unknown > ga.unknown && gb.unknown > hb.unknown {
            return self.apply(None, a, b);
        }
        false
    }

    fn agrees(&self) -> bool {
        let keys: std::collections::BTreeSet<&Loc> =
            self.zones.keys().chain(self.goal.keys()).collect();
        keys.into_iter().all(|l| match l {
            Loc::Pile(_) => self.held(l).count() == self.goal(l).count(),
            _ if self.loose => self.held(l).count() == self.goal(l).count(),
            _ => self.held(l).agrees(&self.goal(l)),
        })
    }
}

/// The moves taking `old` to `new`, given the log entries between them.
pub fn infer(old: &Board, new: &Board, log: &[LogEntry]) -> Inference {
    infer_after(old, new, None, log)
}

/// The previous decision can name the effect that is moving cards now.
/// Use it as context without replaying its own moves.
pub fn infer_after(
    old: &Board,
    new: &Board,
    previous: Option<&LogEntry>,
    log: &[LogEntry],
) -> Inference {
    let start = zones(old);
    let goal = zones(new);
    let mut names: Vec<String> = vec![];
    for p in old.you.iter().chain(&old.opponents) {
        let i = usize::from(p.seat);
        if names.len() <= i {
            names.resize_with(i + 1, String::new);
        }
        names[i] = p.name.clone();
    }
    for (i, n) in names.iter_mut().enumerate() {
        if n.is_empty() {
            *n = entry::seat_name(&[], i as u8);
        }
    }
    let first_turn = old.status.player.as_ref().map(|w| w.seat);
    let mut sim = Sim {
        zones: start,
        goal: &goal,
        old,
        new,
        moves: vec![],
        pending: BTreeMap::new(),
        leaving_play: BTreeMap::new(),
        cleanup_ahead: BTreeSet::new(),
        keep: None,
        shuffling: false,
        turn: first_turn,
        revealed_hand: None,
        revealed_ahead: BTreeMap::new(),
        arrival_goal: None,
        loose: false,
        naming: false,
    };
    let end = if old.result.is_none() && new.result.is_some() && new.ended.is_none() {
        Some(false)
    } else if new.status.phase.as_deref() == Some("cleanup") {
        Some(true)
    } else {
        None
    };
    let steps = steps(previous, log, &names, old, end, &goal);
    sim.loose = steps.iter().enumerate().any(|(i, s)| {
        matches!(s, Step::Draw(p, _)
            if steps[i + 1..].iter().any(|t| matches!(t, Step::Cleanup(q, _) if q == p)))
    });
    for (i, s) in steps.iter().enumerate() {
        sim.look_ahead(s, &steps[i + 1..]);
        sim.shuffling = matches!(s, Step::Shuffle(..));
        sim.keep = match s {
            Step::Cleanup(p, _) => Some(sim.kept(*p, &steps[i + 1..])),
            _ => None,
        };
        if let Step::TurnStart(p) = s {
            sim.turn = *p;
        }
        sim.revealed_hand = match (s, steps.get(i + 1)) {
            (Step::Draw(p, _), Some(Step::RevealHand(q, cards))) if p == q => {
                Some(Held::of_cards(cards))
            }
            _ => None,
        };
        sim.naming = matches!(
            s,
            Step::Play { .. }
                | Step::Gain { .. }
                | Step::Trash { .. }
                | Step::TrashFromPile(..)
                | Step::Discard(..)
                | Step::SetAside(..)
                | Step::Call(..)
                | Step::Exchange(..)
                | Step::Reveal(..)
                | Step::TopDeck(_, Some(_))
        ) || matches!(s, Step::Moved(_, m) if !m.cards.is_empty());
        sim.run(s);
    }
    sim.naming = false;
    sim.shuffling = false;
    sim.turn = new.status.player.as_ref().map(|w| w.seat);
    sim.pending.clear();
    sim.cleanup_ahead.clear();
    sim.undo_overshoot();
    let mut setup_shuffle = false;
    for e in log {
        if e.kind == "official-shuffles"
            && let Some(p) = e.player
        {
            sim.finish_shuffle(p);
            // The official setup gathers the starting hands before dealing.
            setup_shuffle = new.status.turn == Some(0);
        }
    }
    sim.fill_gaps();
    if steps
        .iter()
        .all(|s| matches!(s, Step::TurnStart(..) | Step::Cleanup(..)))
    {
        sim.fill_transfer();
    }
    if !sim.agrees() {
        return Inference::default();
    }
    Inference {
        moves: sim
            .moves
            .into_iter()
            .map(|d| Move {
                card: d.face,
                from: d.from,
                to: d.to,
                shuffle: d.shuffle || setup_shuffle,
                turn: d.turn,
            })
            .collect(),
        complete: true,
    }
}

/// One card (or a run of cards between the same two places) to draw moving.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ghost {
    pub card: Option<String>,
    pub from: Loc,
    pub to: Loc,
    /// How many cards it stands for.
    pub count: u32,
    pub turn: Option<u8>,
}

/// The ghosts to draw for `moves`, leaving out shuffles (dominion.games shows none): one
/// per move while there are at most `max`, else one per pair of places (in the order
/// first seen), at most `max` of them, so that a long run of moves is summarised rather
/// than replayed.
pub fn ghosts(moves: &[Move], max: usize) -> Vec<Ghost> {
    let moves: Vec<&Move> = moves.iter().filter(|m| !m.shuffle).collect();
    let ghost = |m: &Move| Ghost {
        card: m.card.clone(),
        from: m.from.clone(),
        to: m.to.clone(),
        count: 1,
        turn: m.turn,
    };
    if moves.len() <= max {
        return moves.into_iter().map(ghost).collect();
    }
    let mut out: Vec<Ghost> = vec![];
    for m in moves {
        match out
            .iter_mut()
            .find(|g| g.from == m.from && g.to == m.to && g.turn == m.turn)
        {
            Some(g) => {
                g.count += 1;
                if g.card != m.card {
                    g.card = None;
                }
            }
            None => out.push(ghost(m)),
        }
    }
    out.truncate(max);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(card: Option<&str>, from: Loc, to: Loc) -> Move {
        Move {
            card: card.map(String::from),
            from,
            to,
            shuffle: false,
            turn: Some(0),
        }
    }

    fn ghost(card: Option<&str>, from: Loc, to: Loc, count: u32) -> Ghost {
        Ghost {
            card: card.map(String::from),
            from,
            to,
            count,
            turn: Some(0),
        }
    }

    #[test]
    fn a_long_run_of_moves_is_summarised_by_where_they_go() {
        let mut moves = vec![mv(Some("Copper"), Loc::Hand(0), Loc::InPlay(0)); 3];
        moves.extend(vec![mv(None, Loc::Deck(0), Loc::Hand(0)); 12]);
        moves.push(mv(Some("Gold"), Loc::Hand(0), Loc::InPlay(0)));
        assert_eq!(ghosts(&moves[..3], 12).len(), 3);
        assert_eq!(
            ghosts(&moves, 12),
            [
                ghost(None, Loc::Hand(0), Loc::InPlay(0), 4),
                ghost(None, Loc::Deck(0), Loc::Hand(0), 12),
            ]
        );
    }

    #[test]
    fn shuffles_have_no_ghosts() {
        let mut moves = vec![
            Move {
                shuffle: true,
                ..mv(None, Loc::Discard(0), Loc::Deck(0))
            };
            20
        ];
        moves.push(mv(Some("Gold"), Loc::Deck(0), Loc::Hand(0)));
        assert_eq!(
            ghosts(&moves, 12),
            [ghost(Some("Gold"), Loc::Deck(0), Loc::Hand(0), 1)]
        );
    }
}
