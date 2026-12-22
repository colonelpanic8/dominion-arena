//! The moves inferred between successive views of real games: they take each board to
//! the next exactly, never name a card neither board holds, and give exactly the moves
//! a person would see in a dozen hand-checked steps.

mod common;

use common::card_db;
use dominion_agent::Table;
use dominion_engine::{Card, GameConfig, PlayerId, Set};
use dominion_protocol::{AgentView, LogEntry};
use dominion_web::cards::CardDb;
use dominion_web::game::board::{Board, PileAt, board};
use dominion_web::game::interaction::interaction;
use dominion_web::game::moves::{Inference, Loc, Move, infer, infer_after};
use dominion_web::game::state::Selection;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use rand::{Rng, SeedableRng};
use std::collections::{BTreeMap, BTreeSet};

/// How many cards each place holds, read off the board independently of the inference.
fn counts(b: &Board) -> BTreeMap<Loc, i64> {
    let mut out = BTreeMap::new();
    for p in b.you.iter().chain(&b.opponents) {
        let s = p.seat;
        out.insert(Loc::Hand(s), i64::from(p.hand.count));
        out.insert(Loc::Deck(s), i64::from(p.deck.count));
        out.insert(Loc::Discard(s), i64::from(p.discard.count));
        out.insert(Loc::InPlay(s), i64::from(p.in_play.count));
        for z in &p.zones {
            out.insert(Loc::Mat(s, z.key.clone()), i64::from(z.zone.count));
        }
    }
    out.insert(Loc::Trash, i64::from(b.trash.count));
    for p in b
        .supply
        .basic
        .iter()
        .chain(b.supply.kingdom.iter().flatten())
        .chain(&b.non_supply)
    {
        out.insert(Loc::Pile(p.at), i64::from(p.count));
    }
    out
}

/// Every card name a board holds anywhere: in its zones, among a player's cards whose
/// place it can't tell, or on top of (or naming) a pile.
fn names(b: &Board) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for p in b.you.iter().chain(&b.opponents) {
        for z in [&p.hand, &p.deck, &p.discard, &p.in_play]
            .into_iter()
            .chain(p.zones.iter().map(|z| &z.zone))
        {
            out.extend(z.known.iter().map(|s| s.card.clone()));
        }
        let unplaced = p.uncertain.iter().flat_map(|u| &u.candidates);
        out.extend(unplaced.chain(&p.unlocated).map(|s| s.card.clone()));
    }
    out.extend(b.trash.known.iter().map(|s| s.card.clone()));
    for p in b
        .supply
        .basic
        .iter()
        .chain(b.supply.kingdom.iter().flatten())
        .chain(&b.non_supply)
    {
        out.insert(p.name.clone());
        out.insert(p.card.clone());
    }
    out
}

/// Checks an inference between two boards; true if it was complete.
fn check(old: &Board, new: &Board, log: &[LogEntry], inf: &Inference) -> bool {
    let mut c = counts(old);
    let mut held: BTreeSet<String> = names(old).union(&names(new)).cloned().collect();
    held.extend(log.iter().filter_map(|e| e.card.clone()));
    for m in &inf.moves {
        let from = c.entry(m.from.clone()).or_default();
        *from -= 1;
        assert!(*from >= 0, "{m:?} takes from an empty place: {log:#?}");
        *c.entry(m.to.clone()).or_default() += 1;
        if let Some(card) = &m.card {
            assert!(held.contains(card), "{m:?} invents {card}");
        }
    }
    if inf.complete {
        let want = counts(new);
        let keys: BTreeSet<&Loc> = c.keys().chain(want.keys()).collect();
        for k in keys {
            assert_eq!(
                c.get(k).copied().unwrap_or(0),
                want.get(k).copied().unwrap_or(0),
                "{k:?} after {:#?}\nlog {log:#?}",
                inf.moves
            );
        }
    } else {
        assert!(inf.moves.is_empty());
    }
    inf.complete
}

/// A throwaway responder: a random legal selection, made by clicking targets.
fn random_answer(view: &AgentView, cards: &CardDb, rng: &mut StdRng) -> dominion_protocol::Answer {
    let d = view.decision.as_ref().unwrap();
    let inter = interaction(view, d, cards);
    let mut sel = Selection::default();
    if inter.min == 1 && inter.max == 1 {
        let going: Vec<_> = inter
            .targets
            .iter()
            .filter(|t| t.action != "end-phase")
            .collect();
        let t = if d.kind == "turn" && !going.is_empty() && rng.random_bool(0.85) {
            going.choose(rng).unwrap()
        } else {
            inter.targets.choose(rng).unwrap()
        };
        sel.click(d, &t.options);
    } else {
        let total = d.options.len() as u32;
        let k = rng.random_range(inter.min..=inter.max.min(total)) as usize;
        let mut tries = 0;
        while sel.picks().len() < k && tries < 10_000 {
            tries += 1;
            let t = inter.targets.choose(rng).unwrap();
            sel.click(d, &t.options);
        }
    }
    sel.answer(d).expect("a legal selection")
}

fn seat_board(table: &Table, seat: u8, cards: &CardDb) -> (Board, usize) {
    let v = table.view_from(PlayerId(seat), 0);
    let len = v.since_last_decision.len();
    let deciding = table.deciding().map(|p| p.0);
    (
        board(&v, deciding, &table.extras(PlayerId(seat)), cards),
        len,
    )
}

/// The board of someone watching, and the length of the log they see.
fn watched_board(table: &Table, cards: &CardDb) -> (Board, usize) {
    let v = table.watch_view(0).unwrap();
    let len = v.since_last_decision.len();
    let deciding = table.deciding().map(|p| p.0);
    (
        board(&v, deciding, &table.watch_extras().unwrap(), cards),
        len,
    )
}

fn log_from(table: &Table, seat: u8, from: usize) -> Vec<LogEntry> {
    table.view_from(PlayerId(seat), from).since_last_decision
}

#[derive(Default)]
struct Stats {
    steps: usize,
    complete: usize,
    batches: usize,
    batches_complete: usize,
    /// Runs of steps whose cards played from a hand are the single steps' ones.
    batches_playing_alike: usize,
    moves: usize,
    watched: usize,
    watched_complete: usize,
}

/// How many cards go from a hand into play.
fn plays(inf: &Inference) -> usize {
    inf.moves
        .iter()
        .filter(|m| matches!((&m.from, &m.to), (Loc::Hand(a), Loc::InPlay(b)) if a == b))
        .count()
}

/// Plays a game at random, checking every seat's inference at every step, and for seat
/// 0 also over runs of steps (what a slow browser sees arrive at once).
fn play(table: &mut Table, players: u8, rng: &mut StdRng, cards: &CardDb, stats: &mut Stats) {
    let mut batch_start = seat_board(table, 0, cards);
    let mut batch_len = 0;
    let mut batch_plays = 0;
    for _ in 0..700 {
        let Some(seat) = table.deciding() else { break };
        let before: Vec<(Board, usize)> =
            (0..players).map(|s| seat_board(table, s, cards)).collect();
        let watched = watched_board(table, cards);
        let view = table.view(seat);
        let a = random_answer(&view, cards, rng);
        table.answer(seat, &a).unwrap();
        let (new, _) = watched_board(table, cards);
        let log = table.watch_view(watched.1).unwrap().since_last_decision;
        let inf = infer(&watched.0, &new, &log);
        stats.watched += 1;
        stats.watched_complete += usize::from(check(&watched.0, &new, &log, &inf));
        for s in 0..players {
            let (old, len) = &before[usize::from(s)];
            let (new, _) = seat_board(table, s, cards);
            let log = log_from(table, s, *len);
            let inf = infer(old, &new, &log);
            stats.steps += 1;
            stats.moves += inf.moves.len();
            if s == 0 {
                batch_plays += plays(&inf);
            }
            if check(old, &new, &log, &inf) {
                stats.complete += 1;
            } else if std::env::var("MOVES_DEBUG").is_ok() {
                println!("incomplete for seat {s}: {log:?}");
            }
        }
        batch_len += 1;
        if batch_len >= rng.random_range(2..12) {
            let (new, len) = seat_board(table, 0, cards);
            let log = log_from(table, 0, batch_start.1);
            let inf = infer(&batch_start.0, &new, &log);
            stats.batches += 1;
            if check(&batch_start.0, &new, &log, &inf) {
                stats.batches_complete += 1;
                if plays(&inf) == batch_plays {
                    stats.batches_playing_alike += 1;
                } else if std::env::var("MOVES_DEBUG").is_ok() {
                    println!("plays {} not {batch_plays}: {log:?}", plays(&inf));
                }
            } else if std::env::var("MOVES_DEBUG").is_ok() {
                println!("incomplete run: {log:?}");
            }
            batch_start = (new, len);
            batch_len = 0;
            batch_plays = 0;
        }
    }
}

#[test]
fn moves_take_each_board_to_the_next() {
    let cards = card_db();
    let mut stats = Stats::default();
    let games = 120;
    for seed in 0..games {
        let players = 2 + (seed % 3) as u8;
        let mut c = GameConfig::random(players, Set::ALL, seed);
        c.turn_limit = Some(16);
        let mut rng = StdRng::seed_from_u64(seed);
        let mut table = Table::new(format!("g{seed}"), c, vec![]).unwrap();
        play(&mut table, players, &mut rng, &cards, &mut stats);
    }
    println!(
        "{games} games: {} of {} single steps and {} of {} runs of steps inferred \
         completely ({} playing the single steps' cards), {} moves",
        stats.complete,
        stats.steps,
        stats.batches_complete,
        stats.batches,
        stats.batches_playing_alike,
        stats.moves
    );
    // What remains is mostly setup (Heirlooms replacing Coppers, opening hands), which
    // the log doesn't tell and the table never animates.
    assert!(stats.complete * 1000 >= stats.steps * 995);
    assert!(stats.batches_complete * 100 >= stats.batches * 98);
    assert!(stats.batches_playing_alike * 100 >= stats.batches_complete * 98);
    println!(
        "watching: {} of {} steps",
        stats.watched_complete, stats.watched
    );
    assert!(stats.watched_complete * 1000 >= stats.watched * 995);
}

// Hand-checked steps.

fn config(kingdom: &[&str], players: u8, seed: u64) -> GameConfig {
    let (kingdom, landscapes) = kingdom
        .iter()
        .map(|n| Card::from_name(n).unwrap_or_else(|| panic!("{n}")))
        .partition(|c| c.def().kingdom);
    let mut c = GameConfig::new(players, kingdom, seed);
    c.landscapes = landscapes;
    c.turn_limit = Some(40);
    c
}

fn mv(card: Option<&str>, from: Loc, to: Loc) -> Move {
    Move {
        card: card.map(String::from),
        from,
        to,
        shuffle: false,
        turn: None,
    }
}

/// A step seen by `seat`: the boards before and after and the log between them.
struct Seen {
    old: Board,
    new: Board,
    previous: Option<LogEntry>,
    log: Vec<LogEntry>,
}

impl Seen {
    fn kinds(&self) -> Vec<(&str, Option<u8>, Option<&str>)> {
        self.log
            .iter()
            .map(|e| (e.kind.as_str(), e.player, e.card.as_deref()))
            .collect()
    }

    fn moves(&self) -> Vec<Move> {
        let inf = infer_after(&self.old, &self.new, self.previous.as_ref(), &self.log);
        assert!(inf.complete, "incomplete: {:#?}", self.log);
        inf.moves
            .into_iter()
            .map(|m| Move {
                shuffle: false,
                turn: None,
                ..m
            })
            .collect()
    }

    fn pile(&self, card: &str) -> Loc {
        let p = self
            .old
            .supply
            .basic
            .iter()
            .chain(self.old.supply.kingdom.iter().flatten())
            .chain(&self.old.non_supply)
            .find(|p| p.name == card)
            .unwrap();
        Loc::Pile(p.at)
    }

    fn hand(&self, b: &Board) -> Vec<(String, u32)> {
        b.you
            .as_ref()
            .unwrap()
            .hand
            .known
            .iter()
            .map(|s| (s.card.clone(), s.count))
            .collect()
    }
}

/// Plays seeded games of `kingdom` with a random responder (steered by `steer` where
/// it says so) until `want` accepts what `seat` saw over the last one to four steps.
fn find(
    kingdom: &[&str],
    seat: u8,
    steer: impl Fn(&AgentView) -> Option<dominion_protocol::Answer>,
    want: impl Fn(&Seen) -> bool,
) -> Seen {
    let cards = card_db();
    for seed in 0..60 {
        let mut table = Table::new("g", config(kingdom, 2, seed), vec![]).unwrap();
        let mut rng = StdRng::seed_from_u64(seed);
        let mut recent: Vec<(Board, usize)> = vec![];
        for _ in 0..600 {
            let Some(who) = table.deciding() else { break };
            recent.push(seat_board(&table, seat, &cards));
            if recent.len() > 4 {
                recent.remove(0);
            }
            let view = table.view(who);
            let a = steer(&view).unwrap_or_else(|| random_answer(&view, &cards, &mut rng));
            table.answer(who, &a).unwrap();
            let (new, _) = seat_board(&table, seat, &cards);
            for (old, len) in recent.iter().rev() {
                let mut entries = log_from(&table, seat, len.saturating_sub(1)).into_iter();
                let seen = Seen {
                    old: old.clone(),
                    new: new.clone(),
                    previous: if *len == 0 { None } else { entries.next() },
                    log: entries.collect(),
                };
                if want(&seen) {
                    return seen;
                }
            }
        }
    }
    panic!("no such step");
}

fn no_steer(_: &AgentView) -> Option<dominion_protocol::Answer> {
    None
}

/// Answers with the option doing `action` with `card`, when there is one.
fn choose(view: &AgentView, action: &str, card: Option<&str>) -> Option<dominion_protocol::Answer> {
    let d = view.decision.as_ref()?;
    let o = d
        .options
        .iter()
        .find(|o| o.action == action && (card.is_none() || o.card.as_deref() == card))?;
    Some(dominion_protocol::Answer::indices(
        d.id.clone(),
        vec![o.index],
    ))
}

const BASE: [&str; 10] = [
    "Cellar",
    "Moat",
    "Village",
    "Workshop",
    "Militia",
    "Smithy",
    "Festival",
    "Laboratory",
    "Market",
    "Chapel",
];

#[test]
fn playing_a_treasure_moves_it_from_the_hand_to_play() {
    let s = find(&BASE, 0, no_steer, |s| {
        s.kinds() == [("played", Some(0), Some("Copper"))]
    });
    assert_eq!(
        s.moves(),
        [mv(Some("Copper"), Loc::Hand(0), Loc::InPlay(0))]
    );
}

#[test]
fn a_buy_moves_the_card_from_its_pile_to_the_discard_pile() {
    let s = find(&BASE, 0, no_steer, |s| {
        s.kinds().starts_with(&[
            ("bought", Some(0), Some("Silver")),
            ("gained", Some(0), Some("Silver")),
        ])
    });
    let silver = s.pile("Silver");
    assert_eq!(s.moves()[0], mv(Some("Silver"), silver, Loc::Discard(0)));
}

#[test]
fn an_opponents_buy_is_seen_from_their_pile_to_their_discard_pile() {
    let s = find(&BASE, 0, no_steer, |s| {
        s.kinds().starts_with(&[
            ("bought", Some(1), Some("Silver")),
            ("gained", Some(1), Some("Silver")),
        ])
    });
    let silver = s.pile("Silver");
    let got = s.moves();
    assert_eq!(got[0], mv(Some("Silver"), silver, Loc::Discard(1)));
    // Then their Clean-up: their hand (unseen) and what they played to their discard pile.
    let old = s.old.opponents.iter().find(|o| o.seat == 1).unwrap();
    let to_discard = got[1..].iter().filter(|m| m.to == Loc::Discard(1)).count() as u32;
    assert_eq!(to_discard, old.hand.count + old.in_play.count);
    assert!(
        got[1..]
            .iter()
            .filter(|m| m.from == Loc::Hand(1))
            .all(|m| m.card.is_none())
    );
}

#[test]
fn clean_up_discards_play_and_hand_then_draws_five() {
    let s = find(&BASE, 0, no_steer, |s| {
        let k = s.kinds();
        k.first().is_some_and(|e| e.0 == "drew" && e.1 == Some(0))
            && k.iter().any(|e| e.0 == "turn-start" && e.1 == Some(1))
            && k.len() == 2
            && s.old.you.as_ref().unwrap().in_play.count >= 2
            && s.old.you.as_ref().unwrap().hand.count >= 1
    });
    let old = s.old.you.as_ref().unwrap();
    let mut want: Vec<Move> = vec![];
    for st in &old.in_play.known {
        for _ in 0..st.count {
            want.push(mv(Some(&st.card), Loc::InPlay(0), Loc::Discard(0)));
        }
    }
    for st in &old.hand.known {
        for _ in 0..st.count {
            want.push(mv(Some(&st.card), Loc::Hand(0), Loc::Discard(0)));
        }
    }
    let got = s.moves();
    let n = want.len();
    assert_eq!(got[..n], want[..], "{got:#?}");
    let mut faces: BTreeMap<String, u32> = BTreeMap::new();
    for m in &got[n..] {
        assert_eq!((&m.from, &m.to), (&Loc::Deck(0), &Loc::Hand(0)));
        *faces.entry(m.card.clone().unwrap()).or_default() += 1;
    }
    assert_eq!(got.len() - n, 5);
    let mut hand = s.hand(&s.new);
    hand.sort();
    assert_eq!(faces.into_iter().collect::<Vec<_>>(), hand);
}

#[test]
fn cellar_discards_then_draws_as_many() {
    let s = find(
        &["Cellar"],
        0,
        |v| choose(v, "play", Some("Cellar")),
        |s| {
            let k = s.kinds();
            k.iter().filter(|e| e.0 == "discarded").count() == 2
                && k.contains(&("drew", Some(0), None))
                && !k.iter().any(|e| e.0 == "shuffled")
        },
    );
    let got = s.moves();
    let discarded: Vec<&str> = s
        .log
        .iter()
        .filter(|e| e.kind == "discarded")
        .map(|e| e.card.as_deref().unwrap())
        .collect();
    assert_eq!(
        got[..2],
        [
            mv(Some(discarded[0]), Loc::Hand(0), Loc::Discard(0)),
            mv(Some(discarded[1]), Loc::Hand(0), Loc::Discard(0)),
        ]
    );
    assert_eq!(got.len(), 4);
    assert!(
        got[2..]
            .iter()
            .all(|m| m.from == Loc::Deck(0) && m.to == Loc::Hand(0) && m.card.is_some())
    );
}

#[test]
fn a_reaction_played_on_another_turn_leaves_play_at_cleanup() {
    let card = "Black Cat";
    let s = find(
        &[card],
        0,
        |v| {
            let buy = if v.you.as_ref()?.index == 0 {
                card
            } else {
                "Estate"
            };
            choose(v, "trigger", Some(card))
                .or_else(|| choose(v, "play", Some("Copper")))
                .or_else(|| choose(v, "buy", Some(buy)))
        },
        |s| {
            let k = s.kinds();
            k.contains(&("played", Some(0), Some(card)))
                && k.contains(&("turn-start", Some(0), None))
                && !k.iter().any(|e| e.0 == "played" && e.2 != Some(card))
        },
    );
    let moved: Vec<_> = s
        .moves()
        .into_iter()
        .filter(|m| m.card.as_deref() == Some(card))
        .collect();
    assert_eq!(
        moved,
        [
            mv(Some(card), Loc::Hand(0), Loc::InPlay(0)),
            mv(Some(card), Loc::InPlay(0), Loc::Discard(0)),
        ]
    );
}

#[test]
fn continue_plays_the_gain_from_where_it_landed() {
    for (card, from) in [("Village", Loc::Discard(0)), ("Nomad Camp", Loc::Deck(0))] {
        let s = find(
            &[card, "Continue"],
            0,
            |v| {
                choose(v, "buy-landscape", Some("Continue"))
                    .or_else(|| choose(v, "end-phase", None))
            },
            |s| {
                let k = s.kinds();
                k.contains(&("gained", Some(0), Some(card)))
                    && k.contains(&("played", Some(0), Some(card)))
            },
        );
        let moves = s.moves();
        assert_eq!(moves[0], mv(Some(card), s.pile(card), from.clone()));
        assert_eq!(moves[1], mv(Some(card), from, Loc::InPlay(0)));
    }
}

#[test]
fn overlord_leaves_the_chosen_action_in_the_supply_through_cleanup() {
    let s = find(
        &["Overlord", "Festival"],
        0,
        |v| {
            choose(v, "play", Some("Overlord"))
                .or_else(|| choose(v, "buy", Some("Overlord")))
                .or_else(|| choose(v, "end-phase", None))
        },
        |s| {
            let k = s.kinds();
            k.starts_with(&[
                ("played", Some(1), Some("Overlord")),
                ("played", Some(1), Some("Festival")),
            ]) && k.contains(&("turn-start", Some(0), None))
        },
    );
    let moves = s.moves();
    assert!(moves.contains(&mv(Some("Overlord"), Loc::InPlay(1), Loc::Discard(1))));
    assert!(!moves.iter().any(|m| m.card.as_deref() == Some("Festival")));
}

#[test]
fn a_command_with_no_eligible_card_does_not_hide_the_next_play() {
    let s = find(
        &["Overlord"],
        0,
        |v| {
            choose(v, "play", Some("Overlord"))
                .or_else(|| choose(v, "play", Some("Copper")))
                .or_else(|| choose(v, "buy", Some("Overlord")))
        },
        |s| {
            s.kinds()
                == [
                    ("played", Some(1), Some("Overlord")),
                    ("played", Some(1), Some("Copper")),
                ]
        },
    );
    assert_eq!(
        s.moves(),
        [
            mv(Some("Overlord"), Loc::Hand(1), Loc::InPlay(1)),
            mv(Some("Copper"), Loc::Hand(1), Loc::InPlay(1))
        ]
    );
}

#[test]
fn necromancer_does_not_move_a_zombie_from_the_opponents_hand() {
    let s = find(
        &["Necromancer"],
        0,
        |v| {
            if v.you.as_ref()?.in_play.known.contains_key("Necromancer") {
                return choose(v, "play", Some("Zombie Spy"))
                    .or_else(|| choose(v, "end-phase", None));
            }
            choose(v, "play", Some("Necromancer"))
                .or_else(|| choose(v, "play", Some("Copper")))
                .or_else(|| choose(v, "buy", Some("Necromancer")))
        },
        |s| {
            let k = s.kinds();
            s.previous.as_ref().and_then(|e| e.card.as_deref()) == Some("Necromancer")
                && k.first() == Some(&("played", Some(1), Some("Zombie Spy")))
                && k.contains(&("turn-start", Some(0), None))
        },
    );
    let moves = s.moves();
    assert!(moves.contains(&mv(Some("Necromancer"), Loc::InPlay(1), Loc::Discard(1))));
    assert!(
        moves
            .iter()
            .filter(|m| m.to == Loc::Hand(1))
            .all(|m| m.card.is_none())
    );
    assert!(
        !moves
            .iter()
            .any(|m| m.card.as_deref() == Some("Zombie Spy"))
    );
}

#[test]
fn playing_a_copper_after_discarding_one_depends_on_the_effect() {
    for (effect, from) in [("Gamble", Loc::Discard(1)), ("Vassal", Loc::Hand(1))] {
        let s = find(
            &["Vassal", "Gamble"],
            0,
            |v| {
                let played = &v.you.as_ref()?.in_play.known;
                if played.get("Copper").copied().unwrap_or(0) >= 3
                    || (played.contains_key("Vassal") && played.contains_key("Copper"))
                {
                    return choose(v, "buy", Some(effect)).or_else(|| choose(v, "end-phase", None));
                }
                choose(v, "yes", None)
                    .or_else(|| choose(v, "play", Some(effect)))
                    .or_else(|| choose(v, "buy-landscape", Some(effect)))
                    .or_else(|| choose(v, "play", Some("Copper")))
                    .or_else(|| choose(v, "buy", Some(effect)))
            },
            |s| {
                let k = s.kinds();
                k.first().is_some_and(|e| e.2 == Some(effect))
                    && k.windows(2).any(|w| {
                        w == [
                            ("discarded", Some(1), Some("Copper")),
                            ("played", Some(1), Some("Copper")),
                        ]
                    })
                    && k.contains(&("turn-start", Some(0), None))
            },
        );
        let moves = s.moves();
        assert!(
            moves.contains(&mv(
                Some("Copper"),
                Loc::Mat(1, "looking".into()),
                Loc::Discard(1)
            )),
            "{effect}: {moves:?}"
        );
        assert!(
            moves.contains(&mv(Some("Copper"), from, Loc::InPlay(1))),
            "{effect}: {moves:?}"
        );
    }
}

#[test]
fn rush_plays_the_gain_from_discard_even_when_cleanup_is_in_the_same_update() {
    let s = find(
        &["Rush", "Daimyo"],
        0,
        |v| {
            choose(v, "buy-landscape", Some("Rush"))
                .or_else(|| choose(v, "play", Some("Copper")))
                .or_else(|| choose(v, "buy", Some("Daimyo")))
                .or_else(|| choose(v, "end-phase", None))
        },
        |s| {
            let k = s.kinds();
            k.contains(&("resolved", Some(1), Some("Rush")))
                && k.contains(&("played", Some(1), Some("Daimyo")))
                && k.contains(&("turn-start", Some(0), None))
        },
    );
    assert!(
        s.moves()
            .contains(&mv(Some("Daimyo"), Loc::Discard(1), Loc::InPlay(1)))
    );
}

#[test]
fn progress_topdecks_the_gained_guardian_before_drawing_the_next_hand() {
    let s = find(
        &["Guardian", "Mountain Shrine", "Progress"],
        0,
        |v| {
            let active = v
                .landscapes
                .iter()
                .any(|l| l.card == "Progress" && l.active == Some(true));
            choose(v, "play", Some("Mountain Shrine"))
                .or_else(|| choose(v, "play", Some("Copper")))
                .or_else(|| {
                    choose(
                        v,
                        "buy",
                        Some(if active {
                            "Guardian"
                        } else {
                            "Mountain Shrine"
                        }),
                    )
                })
        },
        |s| {
            let k = s.kinds();
            k.first() == Some(&("bought", Some(0), Some("Guardian")))
                && k.contains(&("resolved", Some(0), Some("Progress")))
                && k.contains(&("turn-start", Some(1), None))
                && !k.iter().any(|e| e.0 == "shuffled")
        },
    );
    let moves = s.moves();
    assert_eq!(
        moves[0],
        mv(Some("Guardian"), s.pile("Guardian"), Loc::Hand(0))
    );
    assert_eq!(moves[1], mv(Some("Guardian"), Loc::Hand(0), Loc::Deck(0)));
    assert!(moves.contains(&mv(Some("Guardian"), Loc::Deck(0), Loc::Hand(0))));
}

#[test]
fn herald_can_reveal_and_play_a_second_herald() {
    let c = "Herald";
    let s = find(
        &[c],
        0,
        |v| {
            choose(v, "play", Some(c))
                .or_else(|| choose(v, "play", Some("Copper")))
                .or_else(|| choose(v, "buy", Some(c)))
        },
        |s| {
            s.kinds().starts_with(&[
                ("played", Some(0), Some(c)),
                ("drew", Some(0), None),
                ("revealed", Some(0), Some(c)),
                ("played", Some(0), Some(c)),
            ])
        },
    );
    let moves = s.moves();
    assert_eq!(moves[0], mv(Some(c), Loc::Hand(0), Loc::InPlay(0)));
    assert_eq!(
        moves[3],
        mv(Some(c), Loc::Mat(0, "looking".into()), Loc::InPlay(0))
    );
}

#[test]
fn a_card_that_trashes_itself_passes_through_play() {
    let card = "Acting Troupe";
    let s = find(
        &[card],
        0,
        |v| choose(v, "play", Some(card)).or_else(|| choose(v, "buy", Some(card))),
        |s| {
            s.kinds().first() == Some(&("played", Some(0), Some(card)))
                && s.kinds().contains(&("trashed", Some(0), Some(card)))
        },
    );
    assert_eq!(
        s.moves(),
        [
            mv(Some(card), Loc::Hand(0), Loc::InPlay(0)),
            mv(Some(card), Loc::InPlay(0), Loc::Trash),
        ]
    );
}

#[test]
fn a_card_set_aside_after_drawing_still_passes_through_play() {
    let card = "Encampment";
    let s = find(
        &[card],
        0,
        |v| choose(v, "play", Some(card)).or_else(|| choose(v, "buy", Some(card))),
        |s| {
            let k = s.kinds();
            k.first() == Some(&("played", Some(0), Some(card)))
                && k.last() == Some(&("set-aside", Some(0), Some(card)))
        },
    );
    let moves = s.moves();
    assert_eq!(moves[0], mv(Some(card), Loc::Hand(0), Loc::InPlay(0)));
    assert!(
        moves[1..]
            .iter()
            .any(|m| m.from == Loc::Deck(0) && m.to == Loc::Hand(0))
    );
    assert_eq!(
        moves.last().unwrap(),
        &mv(Some(card), Loc::InPlay(0), Loc::Mat(0, "setAside".into()))
    );
}

#[test]
fn bonfire_trashes_from_play_even_when_the_purchase_was_a_step_earlier() {
    let s = find(
        &["Village", "Bonfire"],
        0,
        |v| {
            choose(v, "buy-landscape", Some("Bonfire"))
                .or_else(|| choose(v, "play", Some("Copper")))
        },
        |s| {
            s.previous.as_ref().and_then(|e| e.card.as_deref()) == Some("Bonfire")
                && s.kinds()
                    .starts_with(&[("trashed", Some(0), Some("Copper")); 2])
                && s.kinds().iter().any(|e| e.0 == "turn-start")
                && s.hand(&s.old).iter().any(|(c, _)| c == "Copper")
        },
    );
    let trashed = mv(Some("Copper"), Loc::InPlay(0), Loc::Trash);
    assert_eq!(s.moves()[..2], [trashed.clone(), trashed]);
}

#[test]
fn trashing_a_copper_before_cleanup_uses_the_right_copy() {
    for (effect, from) in [
        ("Secluded Shrine", Loc::Hand(0)),
        ("Watchtower", Loc::Discard(0)),
    ] {
        let s = find(
            &[effect],
            0,
            |v| {
                let you = v.you.as_ref()?;
                if you.in_play.known.contains_key("Secluded Shrine")
                    || you.hand.known.contains_key("Watchtower")
                {
                    choose(v, "buy", Some("Copper")).or_else(|| choose(v, "trash", Some("Copper")))
                } else {
                    choose(v, "play", Some(effect)).or_else(|| choose(v, "buy", Some(effect)))
                }
            },
            |s| {
                let k = s.kinds();
                k.contains(&("trashed", Some(0), Some("Copper")))
                    && k.iter().any(|e| e.0 == "turn-start")
                    && !k.iter().any(|e| e.0 == "gained" || e.0 == "shuffled")
                    && s.old.you.as_ref().unwrap().discard_top.as_deref() == Some("Copper")
                    && s.hand(&s.old).iter().any(|(c, _)| c == "Copper")
            },
        );
        assert!(
            s.moves().contains(&mv(Some("Copper"), from, Loc::Trash)),
            "{effect}"
        );
    }
}

#[test]
fn chapel_trashes_from_the_hand() {
    let s = find(
        &["Chapel"],
        0,
        |v| choose(v, "play", Some("Chapel")),
        |s| s.kinds().iter().filter(|e| e.0 == "trashed").count() >= 2,
    );
    let trashed: Vec<Move> = s
        .log
        .iter()
        .filter(|e| e.kind == "trashed")
        .map(|e| mv(e.card.as_deref(), Loc::Hand(0), Loc::Trash))
        .collect();
    assert_eq!(s.moves(), trashed);
}

#[test]
fn a_shuffle_moves_the_discard_pile_into_the_deck_before_the_draw() {
    let s = find(&BASE, 0, no_steer, |s| {
        let k = s.kinds();
        k.contains(&("shuffled", Some(0), None)) && k.iter().any(|e| e.0 == "turn-start")
    });
    let got = s.moves();
    let old = s.old.you.as_ref().unwrap();
    let new = s.new.you.as_ref().unwrap();
    let shuffled = got
        .iter()
        .filter(|m| m.from == Loc::Discard(0) && m.to == Loc::Deck(0))
        .count() as u32;
    // Everything discarded before the shuffle went in: the discard pile, what was gained
    // to it and Clean-up's discards.
    let gained = s
        .log
        .iter()
        .filter(|e| e.kind == "gained" && e.player == Some(0))
        .count() as u32;
    let discarded = old.discard.count + gained + old.hand.count + old.in_play.count;
    assert_eq!(shuffled, discarded - new.discard.count);
    let drawn = got
        .iter()
        .filter(|m| m.from == Loc::Deck(0) && m.to == Loc::Hand(0));
    assert_eq!(drawn.count() as u32, new.hand.count);
    let first_shuffle = got.iter().position(|m| m.to == Loc::Deck(0)).unwrap();
    let last_cleanup = got.iter().rposition(|m| m.to == Loc::Discard(0)).unwrap();
    assert!(last_cleanup < first_shuffle);
}

#[test]
fn an_official_shuffle_shows_the_last_discards_but_not_the_shuffle() {
    let played = find(&BASE, 0, no_steer, |s| {
        s.kinds() == [("played", Some(0), Some("Copper"))]
    })
    .new;
    // An official replay can add the gain to the log before the pile changes.
    let mut gained = played.clone();
    let pile = gained
        .supply
        .basic
        .iter_mut()
        .find(|p| p.card == "Silver")
        .unwrap();
    pile.count -= 1;
    let silver = Loc::Pile(pile.at);
    let player = gained.you.as_mut().unwrap();
    player.discard.count += 1;
    player.discard.unknown += 1;
    let gain = infer(&played, &gained, &[]);
    assert!(gain.complete);
    assert_eq!(gain.moves.len(), 1);
    assert_eq!(gain.moves[0].from, silver);
    assert_eq!(gain.moves[0].to, Loc::Discard(0));
    assert_eq!(gain.moves[0].card.as_deref(), Some("Silver"));

    let mut shuffled = gained.clone();
    let player = shuffled.you.as_mut().unwrap();
    let cleaned = player.hand.count + player.in_play.count;
    let shuffled_count = cleaned + player.discard.count;
    player.deck.count += shuffled_count;
    player.deck.unknown += shuffled_count;
    player.hand = Default::default();
    player.in_play = Default::default();
    player.discard = Default::default();
    let shuffle = LogEntry {
        seq: 1,
        kind: "official-shuffles".into(),
        player: Some(0),
        card: None,
        text: format!("{} shuffles their deck.", player.name),
    };
    let inf = infer(&gained, &shuffled, &[shuffle]);
    assert!(inf.complete);
    let (hidden, shown): (Vec<_>, Vec<_>) = inf.moves.iter().partition(|m| m.shuffle);
    assert_eq!(hidden.len(), shuffled_count as usize);
    assert!(
        hidden
            .iter()
            .all(|m| m.from == Loc::Discard(0) && m.to == Loc::Deck(0))
    );
    assert_eq!(shown.len(), cleaned as usize);
    assert!(shown.iter().all(|m| m.to == Loc::Discard(0)));
}

#[test]
fn harbinger_puts_a_card_from_the_discard_pile_onto_the_deck() {
    let s = find(
        &["Harbinger"],
        0,
        |v| choose(v, "play", Some("Harbinger")),
        |s| {
            let k = s.kinds();
            k.first() == Some(&("played", Some(0), Some("Harbinger")))
                && k.iter().any(|e| e.0 == "top-decked")
                && !k.iter().any(|e| e.0 == "shuffled")
        },
    );
    let got = s.moves();
    // Harbinger to play, its card drawn, then a card from the discard pile to the deck.
    assert_eq!(got[0], mv(Some("Harbinger"), Loc::Hand(0), Loc::InPlay(0)));
    assert_eq!(
        (got[1].from.clone(), got[1].to.clone()),
        (Loc::Deck(0), Loc::Hand(0))
    );
    let last = got.last().unwrap();
    assert_eq!(
        (last.from.clone(), last.to.clone()),
        (Loc::Discard(0), Loc::Deck(0))
    );
    assert!(last.card.is_some());
}

#[test]
fn mine_trashes_a_treasure_and_gains_one_to_the_hand() {
    let steer = |v: &AgentView| {
        choose(v, "play", Some("Mine"))
            .or_else(|| choose(v, "play", Some("Silver")))
            .or_else(|| choose(v, "play", Some("Copper")))
            .or_else(|| choose(v, "buy", Some("Mine")))
            .or_else(|| choose(v, "buy", Some("Silver")))
    };
    let s = find(&["Mine"], 0, steer, |s| {
        s.kinds()
            == [
                ("played", Some(0), Some("Mine")),
                ("trashed", Some(0), Some("Copper")),
                ("gained", Some(0), Some("Silver")),
            ]
    });
    assert_eq!(
        s.moves(),
        [
            mv(Some("Mine"), Loc::Hand(0), Loc::InPlay(0)),
            mv(Some("Copper"), Loc::Hand(0), Loc::Trash),
            mv(Some("Silver"), s.pile("Silver"), Loc::Hand(0)),
        ]
    );
}

#[test]
fn a_duration_stays_in_play_through_clean_up() {
    let s = find(
        &["Caravan"],
        0,
        |v| choose(v, "play", Some("Caravan")),
        |s| {
            let k = s.kinds();
            k.iter().any(|e| e.0 == "turn-start" && e.1 == Some(1))
                && s.old
                    .you
                    .as_ref()
                    .unwrap()
                    .in_play
                    .known
                    .iter()
                    .any(|st| st.card == "Caravan")
                && !k.iter().any(|e| e.0 == "shuffled")
        },
    );
    let got = s.moves();
    assert!(
        !got.iter().any(|m| m.card.as_deref() == Some("Caravan")),
        "{got:#?}"
    );
    assert!(
        s.new
            .you
            .as_ref()
            .unwrap()
            .in_play
            .known
            .iter()
            .any(|st| st.card == "Caravan")
    );
}

#[test]
fn island_goes_to_its_mat_with_the_card_it_sets_aside() {
    let s = find(
        &["Island"],
        0,
        |v| choose(v, "play", Some("Island")),
        |s| {
            let k = s.kinds();
            k.first() == Some(&("played", Some(0), Some("Island")))
                && k.iter()
                    .filter(|e| e.0 == "moved" && e.1 == Some(0))
                    .count()
                    == 2
        },
    );
    // The log says Island goes to its mat from play: it is played first.
    let mat = Loc::Mat(0, "island".into());
    let aside = s.log.last().unwrap().card.clone().unwrap();
    assert_eq!(
        s.moves(),
        [
            mv(Some("Island"), Loc::Hand(0), Loc::InPlay(0)),
            mv(Some("Island"), Loc::InPlay(0), mat.clone()),
            mv(Some(&aside), Loc::Hand(0), mat),
        ]
    );
}

#[test]
fn a_returned_card_goes_back_to_its_pile() {
    let s = find(
        &["Ambassador"],
        0,
        |v| choose(v, "play", Some("Ambassador")),
        |s| s.kinds().iter().any(|e| e.0 == "moved" && e.1 == Some(0)),
    );
    let back = s
        .log
        .iter()
        .find(|e| e.kind == "moved")
        .unwrap()
        .card
        .clone()
        .unwrap();
    let pile = s.pile(&back);
    let got = s.moves();
    assert!(
        got.contains(&mv(Some(&back), Loc::Hand(0), pile)),
        "{got:#?}"
    );
}

#[test]
fn an_exchange_returns_the_card_and_takes_the_other_from_its_pile() {
    let steer = |v: &AgentView| {
        choose(v, "play", Some("Page"))
            .or_else(|| choose(v, "trigger", Some("Page")))
            .or_else(|| choose(v, "buy", Some("Page")))
    };
    let s = find(&["Page"], 0, steer, |s| {
        let k = s.kinds();
        k.iter().find(|e| e.0 != "resolved") == Some(&("exchanged", Some(0), Some("Page")))
    });
    let got = s.moves();
    assert_eq!(
        got[..2],
        [
            mv(Some("Page"), Loc::InPlay(0), s.pile("Page")),
            mv(
                Some("Treasure Hunter"),
                s.pile("Treasure Hunter"),
                Loc::Discard(0)
            ),
        ],
        "{got:#?}"
    );
}

#[test]
fn piles_are_where_the_view_says() {
    // A sanity check of the helpers above.
    let s = find(&BASE, 0, no_steer, |s| !s.log.is_empty());
    assert!(matches!(s.pile("Copper"), Loc::Pile(PileAt::Supply(_))));
}

#[test]
fn hunting_party_reveals_off_the_deck_whatever_the_hand_holds() {
    let mut kingdom = BASE;
    kingdom[1] = "Hunting Party";
    let steer = |v: &AgentView| {
        choose(v, "play", Some("Hunting Party"))
            .or_else(|| choose(v, "buy", Some("Hunting Party")))
            .or_else(|| choose(v, "play", Some("Silver")))
            .or_else(|| choose(v, "play", Some("Copper")))
    };
    for seat in 0..2 {
        let s = find(&kingdom, seat, steer, |s| {
            let k = s.kinds();
            k.first() == Some(&("played", Some(1 - seat), Some("Hunting Party")))
                && k.iter().filter(|e| e.0 == "played").count() == 1
                && k.iter().any(|e| e.0 == "discarded")
        });
        let p = 1 - seat;
        let moves = s.moves();
        let looked = Loc::Mat(p, "looking".into());
        for e in &s.log {
            let card = e.card.as_deref();
            match e.kind.as_str() {
                "revealed" => assert!(moves.contains(&mv(card, Loc::Deck(p), looked.clone()))),
                "discarded" => assert!(moves.contains(&mv(card, looked.clone(), Loc::Discard(p)))),
                "moved" => assert!(moves.contains(&mv(card, looked.clone(), Loc::Hand(p)))),
                _ => {}
            }
        }
    }
}
