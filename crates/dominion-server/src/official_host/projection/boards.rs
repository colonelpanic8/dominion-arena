//! One game drawn from both producers' views: the engine's own, and the dominion.games
//! reducer's view of the same game as this server's transport projects it. Wherever the
//! table draws them differently, one producer keeps a convention the client doesn't know.
use super::survey::{Rng, project_seat};
use super::*;
use dominion_agent::Table;
use dominion_engine::{GameConfig, Set};
use dominion_online::{
    reducer::Reducer,
    server::{AttachedReceiver, ServerEncoder},
    transport::{Decoder, Message},
};
use dominion_protocol::{AgentView, Answer};
use dominion_web::cards::CardDb;
use dominion_web::game::board::{Board, PileEntry, board};
use std::collections::{BTreeMap, BTreeSet};

fn catalog() -> &'static WireCatalog {
    static C: std::sync::OnceLock<WireCatalog> = std::sync::OnceLock::new();
    C.get_or_init(super::tests::catalog)
}

fn card_db() -> CardDb {
    let online = Default::default();
    CardDb::new(
        Card::ALL
            .iter()
            .map(|&c| crate::http::card_info(c, &online))
            .collect(),
    )
}

/// `seat`'s view of `table`'s game as the reducer makes it from this server's transport.
fn reduced(table: &Table, seat: u8, index: i32) -> Result<AgentView, String> {
    let known = table.knowledge().known(table.game(), PlayerId(seat));
    let update = project_seat(table.game(), &known, seat, index)?;
    let mut messages = vec![
        Message::TableDetails(update.table.clone()),
        Message::Snapshot(update.snapshot.clone()),
    ];
    if let Some(q) = &update.question {
        messages.push(Message::Question(q.wire.clone()));
    }
    let bytes = ServerEncoder::new()
        .encode_batch(&messages)
        .map_err(|e| e.to_string())?;
    let me = update.table.players[usize::from(seat)].id;
    let mut receiver = AttachedReceiver::new(Reducer::new(catalog().catalog.clone(), me));
    receiver
        .apply_batch(Decoder::new().decode(&bytes).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    receiver.reducer.view().map_err(|e| e.to_string())
}

/// What the table draws of each pile and landscape, a named part at a time.
fn drawn(b: &Board, cards: &CardDb) -> BTreeMap<(String, &'static str), String> {
    // Each producer spells a card its own way ("Sack Of Loot"); the table looks both up.
    let named = |name: &str| cards.get(name).map_or(name, |c| &c.name).to_string();
    let mut out = BTreeMap::new();
    let supply = b
        .supply
        .basic
        .iter()
        .chain(b.supply.kingdom.iter().flatten());
    for p in supply.chain(&b.non_supply) {
        let PileEntry {
            at: _,
            name,
            card,
            count,
            cost,
            printed,
            empty,
            kingdom,
            hidden,
            types,
            badges,
            markers,
            attached,
            shadowed,
        } = p;
        // The engine names a face-down deck after its card (the Black Market deck).
        let name = match hidden {
            true => format!("{} (face down)", named(name)),
            false => named(name),
        };
        let mut part = |what, said: String| out.insert((name.clone(), what), said);
        part("card", named(card));
        part("count", format!("{count} {empty}"));
        part("cost", format!("{cost:?} {printed:?}"));
        part("kingdom", format!("{kingdom}"));
        // Read as a set: their order is the producer's.
        part(
            "types",
            format!("{:?}", types.iter().collect::<BTreeSet<_>>()),
        );
        part("badges", format!("{badges:?}"));
        part("markers", format!("{markers:?}"));
        part("trait", format!("{attached:?}"));
        part("shadow", format!("{shadowed}"));
    }
    for l in &b.landscapes {
        let mut part = |what, said: String| out.insert((named(&l.card), what), said);
        part("kind", format!("{} {:?} {:?}", l.kind, l.cost, l.types));
        part("badges", format!("{:?}", l.badges));
        part("owners", format!("{:?}", l.owners));
        part(
            "pile",
            format!("{:?}", l.pile.as_ref().map(|p| named(&p.name))),
        );
    }
    out
}

/// A throwaway responder: any answer the table takes.
fn answer(table: &mut Table, rng: &mut Rng) {
    let seat = table.deciding().unwrap();
    let view = table.view(seat);
    let d = view.decision.as_ref().unwrap();
    for _ in 0..200 {
        let (lo, hi) = match d.kind.as_str() {
            "turn" => (1, 1),
            _ => (
                d.min.unwrap_or(0) as usize,
                (d.max.unwrap_or(1) as usize).min(d.options.len()),
            ),
        };
        let n = lo.min(hi) + rng.below(hi.saturating_sub(lo) + 1);
        let mut pool: Vec<u32> = d.options.iter().map(|o| o.index).collect();
        let picked = (0..n.min(pool.len()))
            .map(|_| pool.remove(rng.below(pool.len())))
            .collect();
        if table.answer(seat, &Answer::indices(&d.id, picked)).is_ok() {
            return;
        }
    }
    panic!("no answer taken: {d:?}");
}

/// A way the two boards are known to differ: work to do, in the reducer or the table.
struct Known {
    why: &'static str,
    /// Whether it is this difference: the pile or landscape, the part, and what the
    /// engine's view and the reducer's each draw there (nothing: `""`).
    is: fn(&str, &str, &str, &str) -> bool,
}

/// Piles of different cards the server marks neither split nor mixed.
const UNMARKED: [&str; 7] = [
    "Castles",
    "Augurs",
    "Clashes",
    "Forts",
    "Odysseys",
    "Townsfolk",
    "Wizards",
];

const KNOWN: &[Known] = &[
    Known {
        why: "no card back under Castles or an Allies pile: the reducer gives a recipe \
              only for a pile the server marks split",
        is: |name, part, _, _| part == "shadow" && UNMARKED.contains(&name),
    },
    Known {
        why: "the Boons, the Hexes and the Black Market deck come as piles named for no \
              card, where the engine's view has `boons`, `hexes` and a face-down pile",
        is: |name, _, _, _| name.ends_with(" Drawpile") || name.starts_with("Black Market "),
    },
    Known {
        why: "Family of Inventors' Favor tokens are on no pile",
        is: |_, part, engine, _| part == "badges" && engine.contains("Family of Inventors"),
    },
    Known {
        why: "Plan's token is a `trash` token, drawn as none the table knows",
        is: |_, part, engine, _| part == "badges" && engine.contains("trashing token"),
    },
    Known {
        why: "Ferryman's pile counts one Ferryman on it",
        is: |_, part, engine, _| part == "badges" && engine.contains("Ferryman (0)"),
    },
    Known {
        why: "a pile out of the Supply is called a Kingdom pile where its card is one \
              (Ferryman's pile, the Ruins)",
        is: |_, part, engine, reducer| part == "kingdom" && engine == "false" && reducer == "true",
    },
    Known {
        why: "a pile named for no card (the Ruins, the Loot) is given a cost",
        is: |_, part, engine, _| part == "cost" && engine.starts_with("None"),
    },
    Known {
        why: "the Loot pile is not said to be face down",
        is: |name, _, _, _| name == "Loot" || name == "Loot (face down)",
    },
];

/// A difference: the pile or landscape, the part, what each view draws.
type Difference = (String, &'static str, String, String);

/// Every way `seat`'s two boards of `table`'s game differ.
fn differences(
    table: &Table,
    seat: u8,
    index: i32,
    cards: &CardDb,
    out: &mut BTreeSet<Difference>,
) {
    // A game the transport doesn't carry has no second view: the survey counts those.
    let Ok(reduced) = reduced(table, seat, index) else {
        return;
    };
    let ours = board(
        &table.view(PlayerId(seat)),
        None,
        &Default::default(),
        cards,
    );
    let theirs = board(&reduced, None, &Default::default(), cards);
    let (a, b) = (drawn(&ours, cards), drawn(&theirs, cards));
    let keys: BTreeSet<_> = a.keys().chain(b.keys()).collect();
    for key in keys {
        let said = |of: &BTreeMap<_, String>| of.get(key).cloned().unwrap_or_default();
        if a.get(key) != b.get(key) {
            out.insert((key.0.clone(), key.1, said(&a), said(&b)));
        }
    }
}

fn play(config: GameConfig, steps: i32, cards: &CardDb, out: &mut BTreeSet<Difference>) {
    let names = vec!["Seat1".to_string(), "Seat2".to_string()];
    let mut rng = Rng(config.seed * 7919 + 17);
    let Ok(mut table) = Table::new("g", config, names) else {
        return;
    };
    for step in 0..steps {
        if table.deciding().is_none() {
            break;
        }
        for seat in 0..2 {
            differences(&table, seat, step + 1, cards, out);
        }
        answer(&mut table, &mut rng);
    }
}

/// `BOARD_SEEDS` plays more games than the ones the known differences are held to.
#[test]
fn both_producers_piles_and_landscapes_are_drawn_alike() {
    const SEEDS: u64 = 60;
    let cards = card_db();
    let mut differ = BTreeSet::new();
    let seeds = std::env::var("BOARD_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok());
    for seed in 0..seeds.unwrap_or(SEEDS) {
        play(
            GameConfig::random(2, Set::ALL, seed),
            150,
            &cards,
            &mut differ,
        );
    }
    let known =
        |k: &Known, (name, part, engine, reducer): &Difference| (k.is)(name, part, engine, reducer);
    let new: Vec<_> = (differ.iter())
        .filter(|d| !KNOWN.iter().any(|k| known(k, d)))
        .map(|(name, part, engine, reducer)| {
            format!(
                "{name}'s {part}: the engine's view draws {engine:?}, the reducer's {reducer:?}"
            )
        })
        .collect();
    assert!(new.is_empty(), "{new:#?}");
    if seeds.is_none() {
        let gone: Vec<_> = (KNOWN.iter())
            .filter(|k| !differ.iter().any(|d| known(k, d)))
            .map(|k| k.why)
            .collect();
        assert!(
            gone.is_empty(),
            "no longer a difference, take it off the list: {gone:#?}"
        );
    }
}
