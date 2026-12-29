//! The table's models against real games: where each option of every decision is
//! answered, what the board shows of each view, and the log's lines.

mod common;

use common::card_db;
use dominion_agent::{Table, WayChoice};
use dominion_engine::{Card, GameConfig, PlayerId, Set};
use dominion_protocol::api::SeatView;
use dominion_protocol::lobby::{GameMeta, SeatAgent, UserKind, UserRef};
use dominion_protocol::{AgentDecision, AgentView, PileMarker, PlayerView, SetupRole, Tokens};
use dominion_web::card::LiveTypes;
use dominion_web::cards::CardDb;
use dominion_web::game::board::{
    Board, LandscapeEntry, PileAt, PileEntry, PlayerEntry, Zone, board,
};
use dominion_web::game::interaction::{Interaction, Place, Target, TreasureRun, interaction};
use dominion_web::game::logfmt::{Span, initials, log_lines, log_turns, shown_names};
use dominion_web::game::state::{GameState, Selection};
use dominion_web::game::table::model::{Spot, spots};
use dominion_web::game::{entry, score, wording};
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use rand::{Rng, SeedableRng};
use std::collections::{BTreeMap, BTreeSet};

fn option_card(d: &AgentDecision, i: u32) -> &dominion_protocol::AgentOption {
    d.options.iter().find(|o| o.index == i).unwrap()
}

fn check_placement(view: &AgentView, d: &AgentDecision, inter: &Interaction) {
    let mut seen = BTreeSet::new();
    for t in &inter.targets {
        assert!(!t.options.is_empty());
        for &i in &t.options {
            assert!(seen.insert(i), "option {i} in two targets: {inter:?}");
            let o = option_card(d, i);
            assert_eq!(
                (&o.card, &o.zone, &o.action),
                (&t.card, &t.zone, &t.action),
                "{t:?}"
            );
        }
        let card = t.card.as_deref();
        let n = t.options.len() as u32;
        let you = view.you.as_ref();
        match t.place {
            Place::Hand | Place::InPlay => {
                let z = you.map(|y| {
                    if t.place == Place::Hand {
                        &y.hand
                    } else {
                        &y.in_play
                    }
                });
                let held = z
                    .and_then(|z| z.known.get(card.unwrap()))
                    .copied()
                    .unwrap_or(0);
                assert!(held >= n, "{t:?} but {held} held");
            }
            Place::Supply => {
                let p = t.pile.unwrap().pile(view).unwrap();
                assert_eq!(p.top.as_deref().unwrap_or(&p.card), card.unwrap(), "{t:?}");
            }
            Place::Landscape => {
                assert!(
                    view.landscapes
                        .iter()
                        .any(|l| Some(l.card.as_str()) == card)
                        || view.notes.iter().any(|n| {
                            n.setup == Some(SetupRole::SetAside) && n.card.as_deref() == card
                        })
                );
            }
            Place::Tray => assert!(t.card.is_some() || t.zone.is_some(), "{t:?}"),
            Place::Button => assert!(t.card.is_none() && t.options.len() == 1, "{t:?}"),
            Place::Ability => assert!(t.card.is_some() && t.action == "trigger", "{t:?}"),
        }
    }
    let all: BTreeSet<u32> = d.options.iter().map(|o| o.index).collect();
    assert_eq!(seen, all);
}

/// A selection built the way a player builds one: clicking targets (and now and then
/// unclicking one) until it has a legal number of picks.
fn click_until_legal(d: &AgentDecision, inter: &Interaction, rng: &mut StdRng) -> Selection {
    let mut sel = Selection::default();
    if inter.min == 1 && inter.max == 1 {
        let going_on: Vec<&Target> = inter
            .targets
            .iter()
            .filter(|t| t.action != "end-phase")
            .collect();
        let t = if d.kind == "turn" && !going_on.is_empty() && rng.random_bool(0.9) {
            going_on.choose(rng).unwrap()
        } else {
            inter.targets.choose(rng).unwrap()
        };
        sel.click(d, &t.options);
        return sel;
    }
    let total = d.options.len() as u32;
    let k = rng.random_range(inter.min..=inter.max.min(total)) as usize;
    let mut steps = 0;
    while sel.picks().len() < k {
        steps += 1;
        assert!(steps < 10_000, "clicking never reached {k}: {inter:?}");
        let t = inter.targets.choose(rng).unwrap();
        let before = sel.count(&t.options);
        let clicked = sel.click(d, &t.options);
        assert_eq!(sel.count(&t.options), before + usize::from(clicked));
        if clicked && rng.random_bool(0.2) {
            assert!(sel.unclick(&t.options));
            assert_eq!(sel.count(&t.options), before);
        }
    }
    let counted: usize = inter.targets.iter().map(|t| sel.count(&t.options)).sum();
    assert_eq!(counted, sel.picks().len());
    let mut positions: Vec<usize> = inter
        .targets
        .iter()
        .flat_map(|t| sel.positions(&t.options))
        .collect();
    positions.sort();
    assert_eq!(positions, (0..sel.picks().len()).collect::<Vec<_>>());
    sel
}

/// Every target has one spot on the table, no two share one, and each is drawn where
/// its place says.
fn check_spots(b: &Board, inter: &Interaction) {
    let spots = spots(b, inter);
    assert_eq!(spots.len(), inter.targets.len());
    let mut seen = BTreeSet::new();
    for (t, s) in inter.targets.iter().zip(&spots) {
        if !matches!(s, Spot::Tray | Spot::Button | Spot::Ability) {
            assert!(seen.insert(format!("{s:?}")), "{s:?} twice: {inter:?}");
        }
        let card = t.card.clone().unwrap_or_default();
        match s {
            Spot::Hand(c) => assert!(t.place == Place::Hand && *c == card),
            Spot::InPlay(c) => assert!(t.place == Place::InPlay && *c == card),
            Spot::Pile(at) => assert_eq!(Some(*at), t.pile),
            Spot::Landscape(c) => assert!(t.place == Place::Landscape && *c == card),
            Spot::Button => assert_eq!(t.place, Place::Button),
            Spot::Ability => assert_eq!(t.place, Place::Ability),
            Spot::Discard => assert!(
                t.place == Place::Tray
                    && t.zone.as_deref() == Some("discard")
                    && b.you.as_ref().and_then(|y| y.discard_top.as_ref()) == t.card.as_ref()
            ),
            Spot::Tray => assert!(!matches!(t.place, Place::Button | Place::Ability)),
        }
    }
}

fn zone_sum(z: &Zone) -> u32 {
    z.known.iter().map(|s| s.count).sum()
}

fn same_zone(z: &Zone, count: u32, known: &BTreeMap<String, u32>, unknown: u32) {
    assert_eq!(z.count, count);
    assert_eq!(z.unknown, unknown);
    let mine: BTreeMap<String, u32> = z.known.iter().map(|s| (s.card.clone(), s.count)).collect();
    let theirs: BTreeMap<String, u32> = known
        .iter()
        .filter(|(_, n)| **n > 0)
        .map(|(c, n)| (c.clone(), *n))
        .collect();
    assert_eq!(mine, theirs);
}

fn token_count(t: &Tokens) -> usize {
    [
        t.coffers != 0,
        t.villagers != 0,
        t.favors != 0,
        t.debt != 0,
        t.vp_tokens != 0,
        t.pirate_ship != 0,
        t.minus_card,
        t.minus_coin,
        t.journey_face_up.is_some(),
    ]
    .iter()
    .filter(|&&b| b)
    .count()
}

fn check_player(e: &PlayerEntry, p: &PlayerView) {
    assert_eq!(
        (e.seat, &e.name, e.vp, e.turns),
        (p.index, &p.name, p.vp, p.turns_taken)
    );
    same_zone(&e.hand, p.hand.count, &p.hand.known, p.hand.unknown);
    assert_eq!(zone_sum(&e.hand) + e.hand.unknown, p.hand.count);
    same_zone(
        &e.in_play,
        p.in_play.count,
        &p.in_play.known,
        p.in_play.unknown,
    );
    same_zone(&e.deck, p.deck.count, &p.deck.known, p.deck.unknown);
    assert_eq!(e.deck_order_known, p.deck.order_known);
    same_zone(
        &e.discard,
        p.discard.count,
        &p.discard.known,
        p.discard.unknown,
    );
    assert_eq!(e.zones.len(), p.other_zones.len());
    for z in &e.zones {
        let v = &p.other_zones[&z.key];
        same_zone(&z.zone, v.count, &v.known, v.unknown);
    }
    assert_eq!(e.badges.len(), token_count(&p.tokens));
    assert_eq!(
        (&e.projects, &e.states, &e.boons, &e.artifacts),
        (&p.projects, &p.states, &p.boons, &p.artifacts)
    );
    assert_eq!(zone_sum(&e.owned), p.owned.known.values().sum::<u32>());
    assert_eq!(e.owned.unknown, p.owned.unknown);
    assert_eq!(
        e.unlocated.iter().map(|s| s.count).sum::<u32>(),
        p.unlocated.values().sum::<u32>()
    );
    assert_eq!(e.uncertain.len(), p.uncertain.len());
    assert_eq!(e.counters.len(), p.counters.len());
}

/// The VP window's lines come to the VP on the bar: the server's, and the ones worked
/// out here for a producer that sends none.
fn check_score(p: &PlayerEntry, cards: &CardDb, landscapes: &[LandscapeEntry]) {
    let total = p.vp.expect("the engine's views say every player's VP");
    let unsent = PlayerEntry {
        score: None,
        ..p.clone()
    };
    for (p, exact) in [(p, true), (&unsent, false)] {
        let s = score::breakdown(p, total, cards, landscapes);
        assert_eq!(s.exact, exact);
        let sum: i32 = s.lines.iter().map(|l| l.vp).sum();
        assert_eq!(sum, total, "{}: {:?}", p.name, s.lines);
    }
}

#[test]
fn score_estimate_identifies_a_single_scoring_landmark() {
    use score::Source;

    let cards = card_db();
    for (landmark, bonus) in [(Card::Tower, 2), (Card::Palace, 3)] {
        let mut cfg = config(&["Village", "Gardens"], 2, 42);
        cfg.landscapes = vec![landmark, Card::Battlefield];
        let table = Table::new("score-estimate", cfg, vec![]).unwrap();
        let mut view = table.view(PlayerId(0));
        let village = view
            .supply
            .iter_mut()
            .find(|p| p.card == "Village")
            .unwrap();
        village.count = 0;
        village.top = None;
        village.cost = None;
        let you = view.you.as_mut().unwrap();
        you.owned.known = BTreeMap::from([
            ("Copper".into(), 7),
            ("Estate".into(), 3),
            ("Gold".into(), 1),
            ("Silver".into(), 1),
            ("Village".into(), 2),
        ]);
        you.owned.unknown = 0;
        you.tokens.vp_tokens = 1;
        let b = board(&view, None, &Default::default(), &cards);
        let mut p = b.you.unwrap();
        let total = 4 + bonus;
        let source = Source::Card(landmark.name().into());

        let breakdown = score::breakdown(&p, total, &cards, &b.landscapes);
        let line = breakdown.line(&source).unwrap();
        assert_eq!((line.count, line.vp), (0, bonus));
        assert_eq!(breakdown.line(&Source::Tokens).unwrap().vp, 1);

        p.owned.unknown = 1;
        let breakdown = score::breakdown(&p, total, &cards, &b.landscapes);
        assert!(breakdown.line(&source).is_none());
        assert_eq!(breakdown.line(&Source::Unattributed).unwrap().vp, bonus);

        p.owned.unknown = 0;
        p.owned.known.push(dominion_web::game::board::Stack {
            card: "Gardens".into(),
            count: 1,
            enchanted: false,
        });
        let breakdown = score::breakdown(&p, total + 1, &cards, &b.landscapes);
        assert!(breakdown.line(&source).is_none());
        assert!(breakdown.line(&Source::Card("Gardens".into())).is_none());
        assert_eq!(breakdown.line(&Source::Unattributed).unwrap().vp, bonus + 1);
    }
}

#[test]
fn score_estimate_identifies_forestry_only_for_players_with_its_cube() {
    use score::Source;

    let cards = card_db();
    let mut cfg = config(&["Village"], 2, 1);
    cfg.landscapes = vec![Card::Forestry];
    let table = Table::new("forestry-estimate", cfg, vec![]).unwrap();
    let mut view = table.view(PlayerId(0));
    let you = view.you.as_mut().unwrap();
    you.projects = vec!["Forestry".into()];
    you.owned.known = BTreeMap::from([("Copper".into(), 7), ("Estate".into(), 3)]);
    you.owned.unknown = 0;

    let b = board(&view, None, &Default::default(), &cards);
    let mut p0 = b.you.unwrap();
    p0.score = None;
    let forestry = Source::Card("Forestry".into());
    // P0 has Forestry: 3 Estates + 3 from Forestry = 6 VP, attributed to Forestry.
    let breakdown0 = score::breakdown(&p0, 6, &cards, &b.landscapes);
    let line = breakdown0.line(&forestry).unwrap();
    assert_eq!((line.count, line.vp), (0, 3));

    // Without a Forestry cube: no Forestry line, and any unexplained VP is Unattributed.
    let mut without = p0.clone();
    without.projects.clear();
    let breakdown1 = score::breakdown(&without, 5, &cards, &b.landscapes);
    assert!(breakdown1.line(&forestry).is_none());
    assert_eq!(breakdown1.line(&Source::Unattributed).unwrap().vp, 2);
}

fn check_board(b: &Board, view: &AgentView, deciding: Option<u8>) {
    let shown: Vec<&PileEntry> = b
        .supply
        .basic
        .iter()
        .chain(b.supply.kingdom.iter().flatten())
        .chain(&b.non_supply)
        .collect();
    let mut at: Vec<PileAt> = shown.iter().map(|e| e.at).collect();
    at.sort();
    assert_eq!(at, PileAt::all(view).map(|(a, _)| a).collect::<Vec<_>>());
    assert!(
        b.supply
            .kingdom
            .iter()
            .all(|r| !r.is_empty() && r.len() <= 5)
    );
    let basic = |p: &PileEntry| Card::from_name(&p.name).is_some_and(|c| c.def().basic);
    assert!(b.supply.kingdom.iter().flatten().all(|p| !basic(p)));
    assert!(b.supply.basic.iter().all(basic));
    assert!(
        b.non_supply
            .iter()
            .all(|e| matches!(e.at, PileAt::NonSupply(_)))
    );
    for e in shown {
        let p = e.at.pile(view).unwrap();
        assert_eq!((&e.name, e.count), (&p.card, p.count));
        assert_eq!(e.empty, p.count == 0);
        let t = &p.tokens;
        let tokens = usize::from(t.embargo > 0)
            + usize::from(t.trade_route)
            + usize::from(t.vp != 0)
            + usize::from(t.debt != 0)
            + t.players.len();
        assert_eq!(e.attached.as_ref(), p.traits.first());
        // The Bane and Obelisk's pile are told by their pile's marker. A note naming a
        // pile is on that pile, a face-down one only when no pile shown has its name.
        let namesake = p.hidden && PileAt::all(view).any(|(_, q)| q.card == p.card && !q.hidden);
        let notes = view
            .notes
            .iter()
            .filter(|n| n.player.is_none() && n.pile.as_ref() != Some(&n.source))
            .filter(|n| n.setup != Some(SetupRole::SetAside))
            .filter(|n| n.setup != Some(SetupRole::Bane) && n.source != "Obelisk")
            .filter(|n| {
                !namesake
                    && match (&n.pile, &n.card) {
                        (Some(pile), None) => *pile == e.name,
                        (None, Some(_)) => n.source == e.name,
                        _ => false,
                    }
            })
            .count();
        assert_eq!(e.badges.len(), tokens + notes);
    }
    let lands: Vec<&str> = b.landscapes.iter().map(|l| l.card.as_str()).collect();
    let want: Vec<&str> = view.landscapes.iter().map(|l| l.card.as_str()).collect();
    assert_eq!(lands, want);

    assert_eq!(b.you.is_some(), view.you.is_some());
    assert_eq!(b.watching, view.seat.is_none());
    // Every player is drawn once: one where a seat's own is, the rest as opponents.
    let drawn: Vec<u8> = (b.front().into_iter().chain(b.others()))
        .map(|p| p.seat)
        .collect();
    let all: Vec<u8> = (view.you.iter().chain(&view.opponents))
        .map(|p| p.index)
        .collect();
    assert_eq!(drawn, all);
    assert_eq!(b.players().count(), all.len());
    if let (Some(e), Some(p)) = (&b.you, &view.you) {
        check_player(e, p);
    }
    assert_eq!(b.opponents.len(), view.opponents.len());
    for (e, p) in b.opponents.iter().zip(&view.opponents) {
        check_player(e, p);
    }
    assert_eq!(
        b.play_area.player.as_ref().map(|w| w.seat),
        view.turn.player
    );
    if let Some(p) = view
        .you
        .iter()
        .chain(&view.opponents)
        .find(|p| Some(p.index) == view.turn.player)
    {
        same_zone(
            &b.play_area.cards,
            p.in_play.count,
            &p.in_play.known,
            p.in_play.unknown,
        );
    }
    same_zone(
        &b.trash,
        view.trash.count,
        &view.trash.known,
        view.trash.unknown,
    );
    assert_eq!(b.boons.is_some(), view.boons.is_some());
    assert_eq!(b.hexes.is_some(), view.hexes.is_some());
    let set_asides: Vec<_> = view
        .notes
        .iter()
        .filter(|n| n.setup == Some(SetupRole::SetAside))
        .filter_map(|n| Some((n.source.as_str(), n.card.as_deref()?)))
        .collect();
    let shown: Vec<_> = b
        .set_asides
        .iter()
        .map(|s| (s.source.as_str(), s.card.as_str()))
        .collect();
    assert_eq!(shown, set_asides);
    assert_eq!(b.artifacts.len(), view.artifacts.len());
    assert_eq!(b.lasting.len(), view.lasting.len());
    assert_eq!(b.extra_turns.len(), view.extra_turns.len());
    assert_eq!(b.counters.len(), view.counters.len());
    assert_eq!(b.uncertain.len(), view.uncertain.len());
    let s = &b.status;
    assert_eq!(s.deciding.as_ref().map(|w| w.seat), deciding);
    assert_eq!(s.player.as_ref().map(|w| w.seat), view.turn.player);
    assert_eq!(
        (
            s.phase.as_ref(),
            s.actions,
            s.buys,
            s.coins,
            s.potions,
            s.debt,
            s.turn
        ),
        (
            view.turn.phase.as_ref(),
            view.turn.actions,
            view.turn.buys,
            view.turn.coins,
            view.turn.potions,
            view.turn.debt,
            view.turn.number
        )
    );
}

/// What a board says the zones it can't see into hold together is there.
fn check_rest(b: &Board, truth: &Board) {
    for p in b.players() {
        let Some(rest) = p.rest() else { continue };
        assert_eq!(zone_sum(&rest.zone), rest.zone.count);
        let hidden: BTreeSet<String> = p
            .composition()
            .into_iter()
            .skip(1)
            .filter(|z| z.zone.unknown > 0)
            .map(|z| z.key)
            .collect();
        let real = truth.players().find(|t| t.seat == p.seat).unwrap();
        let mut there: BTreeMap<String, u32> = BTreeMap::new();
        for z in real.composition().into_iter().skip(1) {
            for s in z.zone.known.iter().filter(|_| hidden.contains(&z.key)) {
                *there.entry(s.card.clone()).or_default() += s.count;
            }
        }
        assert_eq!(there.values().sum::<u32>(), rest.zone.count);
        for s in &rest.zone.known {
            assert!(
                there.get(&s.card).copied().unwrap_or(0) >= s.count,
                "{} has {} {} in {}, not {there:?}",
                p.name,
                s.count,
                s.card,
                rest.label
            );
        }
    }
}

/// The board of someone watching: every player's, nothing to answer, the first player
/// where a seat's own would be.
fn check_watched(table: &Table, deciding: PlayerId, cards: &CardDb) -> Board {
    let view = table.watch_view(0).expect("a new table can be watched");
    assert!(view.seat.is_none() && view.you.is_none() && view.decision.is_none());
    let extras = table.watch_extras().expect("extras for someone watching");
    let b = board(&view, Some(deciding.0), &extras, cards);
    check_board(&b, &view, Some(deciding.0));
    let watched = b.clone();
    assert!(!b.status.you_decide && !b.status.your_turn);
    let seats: Vec<u8> = (0..table.names().len() as u8).collect();
    assert_eq!(b.front().map(|p| p.seat), Some(0));
    assert_eq!(
        b.others().iter().map(|p| p.seat).collect::<Vec<_>>(),
        seats[1..]
    );
    assert_eq!(b.front_turn(), view.turn.player == Some(0));
    assert_eq!(dominion_web::game::logfmt::names(&view), table.names());
    let mut state = GameState::default();
    state.apply(SeatView {
        view,
        version: 1,
        deciding: Some(deciding.0),
        table: extras,
        undos: 0,
        can_undo: false,
        undo: Default::default(),
        meta: Default::default(),
        replay: None,
    });
    assert!(state.watching() && state.decision().is_none());
    watched
}

#[derive(Default)]
struct Stats {
    decisions: BTreeMap<String, usize>,
    /// Decisions of a kind with at least one option in a place.
    placed: BTreeMap<(String, Place), usize>,
    /// Decisions of a kind with nothing on the board: only the tray and buttons.
    off_board: BTreeMap<String, usize>,
    treasure_runs: usize,
    treasure_plays: usize,
}

impl Stats {
    fn record(&mut self, d: &AgentDecision, inter: &Interaction) {
        *self.decisions.entry(d.kind.clone()).or_default() += 1;
        let places: BTreeSet<Place> = inter.targets.iter().map(|t| t.place).collect();
        if places
            .iter()
            .all(|p| matches!(p, Place::Tray | Place::Button | Place::Ability))
        {
            *self.off_board.entry(d.kind.clone()).or_default() += 1;
        }
        for p in places {
            *self.placed.entry((d.kind.clone(), p)).or_default() += 1;
        }
    }

    fn table(&self) -> String {
        let places = [
            Place::Hand,
            Place::InPlay,
            Place::Supply,
            Place::Landscape,
            Place::Tray,
            Place::Button,
            Place::Ability,
        ];
        let mut s = String::from("| kind | decisions |");
        for p in places {
            s.push_str(&format!(" {p:?} |"));
        }
        s.push_str(" tray/buttons only |\n|---|---:|");
        s.push_str(&"---:|".repeat(places.len() + 1));
        for (kind, n) in &self.decisions {
            s.push_str(&format!("\n| {kind} | {n} |"));
            for p in places {
                let k = self.placed.get(&(kind.clone(), p)).copied().unwrap_or(0);
                s.push_str(&format!(" {k} |"));
            }
            let off = self.off_board.get(kind).copied().unwrap_or(0);
            s.push_str(&format!(" {off} |"));
        }
        s
    }
}

/// Plays a game with answers made by clicking targets, checking every decision's
/// placement and every view's board.
fn play_checked(table: &mut Table, rng: &mut StdRng, cards: &CardDb, stats: &mut Stats) {
    for _ in 0..400 {
        let Some(seat) = table.deciding() else { return };
        let view = table.view(seat);
        let d = view.decision.clone().expect("the deciding seat decides");
        let inter = interaction(&view, &d, cards);
        check_placement(&view, &d, &inter);
        stats.record(&d, &inter);
        let b = board(&view, Some(seat.0), &table.extras(seat), cards);
        check_board(&b, &view, Some(seat.0));
        b.players()
            .for_each(|p| check_score(p, cards, &b.landscapes));
        check_spots(&b, &inter);
        if rng.random_bool(0.25) {
            let other = PlayerId(((seat.index() + 1) % table.names().len()) as u8);
            let theirs = table.view(other);
            let their_board = board(&theirs, Some(seat.0), &table.extras(other), cards);
            check_board(&their_board, &theirs, Some(seat.0));
            let truth = check_watched(table, seat, cards);
            check_rest(&b, &truth);
            check_rest(&their_board, &truth);
        }

        if let Some(mut run) = TreasureRun::start(&view, cards)
            && rng.random_bool(0.5)
        {
            stats.treasure_runs += 1;
            let mut v = view;
            while let Some(a) = run.take(&v, cards) {
                table.resolve(seat, &a).unwrap();
                table.answer(seat, &a).unwrap();
                stats.treasure_plays += 1;
                v = table.view(seat);
            }
            continue;
        }

        let mut sel = click_until_legal(&d, &inter, rng);
        let answer = sel
            .answer(&d)
            .unwrap_or_else(|| panic!("clicked an illegal selection {sel:?} for {d:?}"));
        table
            .resolve(seat, &answer)
            .unwrap_or_else(|e| panic!("{e}: {answer:?} for {d:?}"));
        if d.ordered && sel.picks().len() > 1 {
            let n = sel.picks().len();
            sel.reorder(rng.random_range(0..n), rng.random_range(0..n));
        }
        table.answer(seat, &sel.answer(&d).unwrap()).unwrap();
    }
}

#[test]
fn every_option_has_one_place_and_every_view_a_whole_board() {
    let cards = card_db();
    let mut stats = Stats::default();
    let games = 300;
    for seed in 0..games {
        let mut c = GameConfig::random(2 + (seed % 3) as u8, Set::ALL, seed);
        c.turn_limit = Some(14);
        let mut rng = StdRng::seed_from_u64(seed);
        let mut table = Table::new(format!("g{seed}"), c, vec![]).unwrap();
        play_checked(&mut table, &mut rng, &cards, &mut stats);
        let names = table.names().to_vec();
        let log = table.view_from(PlayerId(0), 0).since_last_decision;
        let lines = log_lines(&log, &names, &cards);
        assert_eq!(
            lines.iter().map(|l| l.count as usize).sum::<usize>(),
            log.len()
        );
        let watched = table.watch_view(0).unwrap().since_last_decision;
        let lines = log_lines(&watched, &names, &cards);
        assert_eq!(
            lines.iter().map(|l| l.count as usize).sum::<usize>(),
            watched.len()
        );
    }
    println!(
        "{games} games; options per place (decisions with an option there):\n{}\n\
         treasure runs: {}, Treasures played by them: {}",
        stats.table(),
        stats.treasure_runs,
        stats.treasure_plays
    );
    assert!(stats.treasure_plays > stats.treasure_runs);
}

fn config(kingdom: &[&str], players: u8, seed: u64) -> GameConfig {
    let kingdom = kingdom
        .iter()
        .map(|n| Card::from_name(n).unwrap_or_else(|| panic!("{n}")))
        .collect();
    let mut c = GameConfig::new(players, kingdom, seed);
    c.turn_limit = Some(60);
    c
}

/// A throwaway responder that steers a game somewhere: in a turn it plays or buys a
/// `wanted` card when it can, else plays a Treasure, else buys the dearest card offered,
/// else clicks at random.
fn steer(view: &AgentView, cards: &CardDb, wanted: &[&str], rng: &mut StdRng) -> Selection {
    let d = view.decision.as_ref().unwrap();
    let inter = interaction(view, d, cards);
    if d.kind == "turn" {
        let dearest = d
            .options
            .iter()
            .filter(|o| o.action == "buy")
            .max_by_key(|o| o.cost.as_ref().map(|c| (c.potions, c.coins)));
        let wanted_first = wanted.iter().find_map(|w| {
            d.options
                .iter()
                .find(|o| o.card.as_deref() == Some(*w) && o.action != "select")
        });
        let treasure = inter.treasures.first().map(|&i| option_card(d, i));
        if let Some(o) = wanted_first.or(treasure).or(dearest) {
            return Selection::new(vec![o.index]);
        }
    }
    click_until_legal(d, &inter, rng)
}

#[test]
fn play_treasures_stops_at_a_question_and_when_none_are_left() {
    let cards = card_db();
    let (mut asked, mut none_left) = (0, 0);
    let mut start_view = None;
    for seed in 0..20 {
        let c = config(&["Crown", "Village", "Market", "Moat"], 2, seed);
        let mut table = Table::new("g", c, vec![]).unwrap();
        let mut rng = StdRng::seed_from_u64(seed);
        while let Some(seat) = table.deciding() {
            let view = table.view(seat);
            if let Some(mut run) = TreasureRun::start(&view, &cards) {
                start_view.get_or_insert_with(|| view.clone());
                let mut v = view;
                while let Some(a) = run.take(&v, &cards) {
                    table.answer(seat, &a).unwrap();
                    v = table.view(seat);
                }
                let d = v.decision.as_ref().unwrap();
                if d.kind == "turn" {
                    assert_eq!(d.phase.as_deref(), Some("buy"));
                    assert!(interaction(&v, d, &cards).treasures.is_empty());
                    none_left += 1;
                } else {
                    assert_eq!(d.source.as_deref(), Some("Crown"), "{d:?}");
                    asked += 1;
                }
                continue;
            }
            let sel = steer(&view, &cards, &["Crown"], &mut rng);
            let d = view.decision.as_ref().unwrap();
            table.answer(seat, &sel.answer(d).unwrap()).unwrap();
        }
    }
    assert!(
        asked > 0 && none_left > 0,
        "asked {asked}, none left {none_left}"
    );

    let view = start_view.unwrap();
    let run = TreasureRun::start(&view, &cards).unwrap();
    let mut night = view.clone();
    night.decision.as_mut().unwrap().phase = Some("night".into());
    assert_eq!(run.next(&night, &cards), None, "the phase changed");
    let mut other = view.clone();
    other.seat = Some(1 - view.seat.unwrap());
    assert_eq!(run.next(&other, &cards), None, "another seat's view");
    let mut waiting = view.clone();
    waiting.decision = None;
    assert_eq!(run.next(&waiting, &cards), None, "no decision");
    let d = view.decision.as_ref().unwrap();
    let first = run.next(&view, &cards).unwrap();
    let o = option_card(d, first.indices.unwrap()[0]);
    assert_eq!(o.action, "play");
    assert!(
        cards
            .get(o.card.as_deref().unwrap())
            .unwrap()
            .types
            .contains(&"Treasure".into())
    );
}

#[test]
fn play_treasures_leaves_the_treasures_a_figurine_draws() {
    let cards = card_db();
    let (mut runs, mut drawn_left) = (0, 0);
    for seed in 0..10 {
        let c = config(&["Figurine", "Village"], 2, seed);
        let mut table = Table::new("g", c, vec![]).unwrap();
        let mut rng = StdRng::seed_from_u64(seed);
        while let Some(seat) = table.deciding() {
            let view = table.view(seat);
            let treasures = |v: &AgentView| -> Vec<String> {
                let Some(d) = v.decision.as_ref().filter(|d| d.kind == "turn") else {
                    return vec![];
                };
                let mut names: Vec<String> = (interaction(v, d, &cards).treasures.iter())
                    .map(|&i| option_card(d, i).card.clone().unwrap())
                    .collect();
                names.sort();
                names
            };
            if let Some(mut run) = TreasureRun::start(&view, &cards) {
                runs += 1;
                let mut offered = treasures(&view);
                let mut v = view;
                while let Some(a) = run.take(&v, &cards) {
                    let d = v.decision.as_ref().unwrap();
                    let name = option_card(d, a.indices.clone().unwrap()[0]).card.clone();
                    let i = offered.iter().position(|n| Some(n) == name.as_ref());
                    offered.remove(i.expect("plays only what was offered"));
                    table.answer(seat, &a).unwrap();
                    v = table.view(seat);
                }
                if v.decision.as_ref().is_some_and(|d| d.kind == "turn") {
                    assert!(offered.is_empty(), "{offered:?} not played");
                    drawn_left += treasures(&v).len();
                }
                continue;
            }
            let sel = steer(&view, &cards, &["Figurine"], &mut rng);
            let d = view.decision.as_ref().unwrap();
            table.answer(seat, &sel.answer(d).unwrap()).unwrap();
        }
    }
    assert!(
        runs > 0 && drawn_left > 0,
        "runs {runs}, drawn left {drawn_left}"
    );
}

#[test]
fn an_ordered_selection_keeps_the_order_clicked() {
    let cards = card_db();
    for seed in 0..20 {
        let c = config(&["Sentry", "Village"], 2, seed);
        let mut table = Table::new("g", c, vec![]).unwrap();
        let mut rng = StdRng::seed_from_u64(seed);
        while let Some(seat) = table.deciding() {
            let view = table.view(seat);
            let d = view.decision.clone().unwrap();
            if d.ordered && d.options.len() >= 2 && d.min == d.max {
                let inter = interaction(&view, &d, &cards);
                let mut sel = Selection::default();
                let order: Vec<&Target> = inter.targets.iter().rev().collect();
                for t in &order {
                    while sel.click(&d, &t.options) {}
                }
                assert_eq!(sel.picks().len(), d.options.len());
                let first = order[0];
                assert_eq!(sel.positions(&first.options)[0], 0);
                assert!(sel.unclick(&first.options));
                assert_eq!(sel.count(&first.options), first.options.len() - 1);
                assert!(sel.answer(&d).is_none());
                assert!(sel.click(&d, &first.options));
                assert_eq!(
                    sel.positions(&first.options).last(),
                    Some(&(d.options.len() - 1))
                );
                assert!(first.options.contains(sel.picks().last().unwrap()));
                let forward = table.resolve(seat, &sel.answer(&d).unwrap()).unwrap();
                let n = sel.picks().len();
                for i in 0..n {
                    sel.reorder(n - 1, i);
                }
                let back = table.resolve(seat, &sel.answer(&d).unwrap()).unwrap();
                match (forward, back) {
                    (dominion_engine::Response::Cards(a), dominion_engine::Response::Cards(b)) => {
                        assert_eq!(a.into_iter().rev().collect::<Vec<_>>(), b);
                    }
                    other => panic!("{other:?}"),
                }
                return;
            }
            let sel = steer(&view, &cards, &["Sentry"], &mut rng);
            table.answer(seat, &sel.answer(&d).unwrap()).unwrap();
        }
    }
    panic!("no ordered decision met");
}

#[test]
fn haunted_woods_orders_each_hand_card_in_the_tray() {
    let cards = card_db();
    let mut table = Table::new("g", config(&["Haunted Woods"], 2, 1), vec![]).unwrap();
    let mut rng = StdRng::seed_from_u64(1);
    for _ in 0..160 {
        let seat = table.deciding().unwrap();
        let view = table.view(seat);
        let d = view.decision.as_ref().unwrap();
        if d.source.as_deref() == Some("Haunted Woods") && d.ordered {
            let inter = interaction(&view, d, &cards);
            let board = board(&view, Some(seat.0), &table.extras(seat), &cards);
            assert_eq!(spots(&board, &inter), vec![Spot::Tray; d.options.len()]);
            for (target, option) in inter.targets.iter().zip(&d.options) {
                assert_eq!(target.options, [option.index]);
            }
            let order = inter.targets.iter().rev().map(|t| t.options[0]).collect();
            let answer = Selection::new(order).answer(d).unwrap();
            table.answer(seat, &answer).unwrap();
            return;
        }
        let copper = d.options.iter().find(|o| {
            seat == PlayerId(0) && o.action == "buy" && o.card.as_deref() == Some("Copper")
        });
        let sel = match copper {
            Some(o) => Selection::new(vec![o.index]),
            None => steer(&view, &cards, &["Haunted Woods"], &mut rng),
        };
        table.answer(seat, &sel.answer(d).unwrap()).unwrap();
    }
    panic!("no Haunted Woods ordering decision met");
}

#[test]
fn log_lines_follow_a_real_game() {
    let cards = card_db();
    let c = config(&["Smithy", "Militia", "Moat", "Village", "Chapel"], 2, 4);
    let mut table = Table::new("g", c, vec!["Ann".into(), "Bo".into()]).unwrap();
    let mut rng = StdRng::seed_from_u64(4);
    while let Some(seat) = table.deciding() {
        let view = table.view(seat);
        let d = view.decision.clone().unwrap();
        let sel = steer(&view, &cards, &["Smithy", "Militia"], &mut rng);
        table.answer(seat, &sel.answer(&d).unwrap()).unwrap();
    }
    let view = table.view_from(PlayerId(0), 0);
    let names = dominion_web::game::logfmt::names(&view);
    assert_eq!(names, ["Ann", "Bo"]);
    let short = dominion_web::game::logfmt::initials(&names);
    assert_eq!(short, ["A", "B"]);
    let log = &view.since_last_decision;
    let lines = log_lines(log, &names, &cards);
    assert_eq!(
        lines.iter().map(|l| l.count as usize).sum::<usize>(),
        log.len()
    );

    let mut turns: BTreeMap<u8, u32> = BTreeMap::new();
    let (mut treasures, mut buys, mut under_smithy, mut cleanup) = (0, 0, 0, 0);
    for (k, l) in lines.iter().enumerate() {
        let e = log.iter().find(|e| e.seq == l.seq).unwrap();
        let text = l.text(&short);
        assert_eq!(l.is_turn(), e.kind == "turn-start");
        if l.is_turn() {
            let p = l.player.unwrap();
            let t = l.turn.unwrap();
            assert_eq!(text, format!("Turn {t} - {}", names[usize::from(p)]));
            assert!(turns.get(&p).is_none_or(|&last| t == last + 1));
            turns.insert(p, t);
            assert_eq!(l.depth, 0);
            continue;
        }
        if let Some(p) = e.player {
            assert_eq!(l.spans.first(), Some(&Span::Player(p)));
        }
        assert!(text.ends_with('.') || text.ends_with(')'), "{text}");
        if l.kind == "played" && text.contains("Copper") {
            assert!(text.ends_with(')'), "{text}");
            treasures += 1;
        }
        if l.kind == "bought" {
            assert!(text.contains(" buys and gains "), "{text}");
            buys += 1;
        }
        let prev = k.checked_sub(1).map(|i| &lines[i]);
        if l.kind == "drew"
            && prev.is_some_and(|p| p.kind == "played" && p.text(&short).contains("Smithy"))
        {
            assert_eq!(l.depth, 1);
            under_smithy += 1;
        }
        if l.kind == "drew" && lines.get(k + 1).is_some_and(|n| n.is_turn()) {
            assert_eq!(l.depth, 0);
            cleanup += 1;
        }
    }
    assert!(turns.values().all(|&t| t > 5));
    let grouped = log_turns(log, &names, &cards);
    assert_eq!(
        grouped.iter().filter(|t| t.head.is_some()).count(),
        log.iter().filter(|e| e.kind == "turn-start").count()
    );
    let gained: u32 = grouped
        .iter()
        .flat_map(|t| &t.gains)
        .flat_map(|(_, items)| items)
        .map(|(_, n)| n)
        .sum();
    assert_eq!(
        gained as usize,
        log.iter().filter(|e| e.kind == "gained").count()
    );
    let trashed: u32 = grouped
        .iter()
        .flat_map(|t| &t.trashes)
        .flat_map(|(_, items)| items)
        .map(|(_, n)| n)
        .sum();
    assert!(trashed > 0);
    assert_eq!(
        trashed as usize,
        log.iter()
            .filter(|e| {
                e.kind == "trashed"
                    && !e.text.ends_with(" from the Supply")
                    && !e.text.ends_with(" from its pile")
            })
            .count()
    );
    assert!(
        treasures > 0 && buys > 0 && under_smithy > 0 && cleanup > 0,
        "{treasures} {buys} {under_smithy} {cleanup}"
    );
}

#[test]
fn official_log_entries_group_by_turn_with_their_gains() {
    let cards = card_db();
    let names: Vec<String> = ["Ann", "Bo"].map(String::from).to_vec();
    let entry = |seq, kind: &str, player, text: &str| dominion_protocol::LogEntry {
        seq,
        kind: kind.into(),
        player,
        card: None,
        text: text.into(),
    };
    let log = [
        entry(
            0,
            "official-starts-with",
            Some(0),
            "Ann starts with 7 Copper, 3 Estate.",
        ),
        entry(1, "turn-start", Some(0), "Ann starts turn 1"),
        entry(2, "official-play", Some(0), "Ann plays 3 Copper, 1 Silver."),
        entry(3, "decision", Some(0), "Ann answered"),
        entry(
            4,
            "official-buy-and-gain",
            Some(0),
            "Ann buys and gains 1 Witch.",
        ),
        entry(5, "official-gain", Some(1), "Bo gains 1 Curse."),
        entry(
            5,
            "official-buy-and-gain",
            Some(0),
            "Ann buys and gains 1 Sack Of Loot.",
        ),
        entry(6, "turn-start", Some(1), "Bo starts turn 1"),
        entry(
            8,
            "official-trash",
            Some(1),
            "Bo trashes 1 Estate, 2 Copper.",
        ),
        entry(
            7,
            "official-gain-to-hand",
            Some(1),
            "Bo gains 2 Silver to their hand.",
        ),
    ];
    let turns = log_turns(&log, &names, &cards);
    assert_eq!(turns.len(), 3);
    assert!(turns[0].head.is_none());
    assert_eq!(
        turns[0].lines[0].text(&["A".into(), "B".into()]),
        "A starts with 7 Coppers and 3 Estates."
    );
    let line = |t: usize, i: usize| turns[t].lines[i].text(&["A".into(), "B".into()]);
    assert_eq!(turns[1].head.as_ref().unwrap().turn, Some(1));
    assert_eq!(line(1, 0), "A plays 3 Coppers and a Silver.");
    assert_eq!(line(1, 1), "A buys and gains a Witch.");
    assert_eq!(line(1, 3), "A buys and gains a Sack of Loot.");
    let items = |v: &[(&str, u32)]| -> Vec<(String, u32)> {
        v.iter().map(|(c, n)| (c.to_string(), *n)).collect()
    };
    assert_eq!(
        turns[1].gains,
        [
            (0, items(&[("Witch", 1), ("Sack of Loot", 1)])),
            (1, items(&[("Curse", 1)]))
        ]
    );
    assert_eq!(turns[2].gains, [(1, items(&[("Silver", 2)]))]);
    assert!(turns[1].trashes.is_empty());
    assert_eq!(
        turns[2].trashes,
        [(1, items(&[("Estate", 1), ("Copper", 2)]))]
    );
}

#[test]
fn a_card_trashed_from_the_supply_is_no_ones_loss() {
    let cards = card_db();
    let names: Vec<String> = ["Ann", "Bo"].map(String::from).to_vec();
    let entry = |seq, kind: &str, card: Option<&str>, text: &str| dominion_protocol::LogEntry {
        seq,
        kind: kind.into(),
        player: Some(0),
        card: card.map(String::from),
        text: text.into(),
    };
    let log = [
        entry(0, "turn-start", None, "Ann starts turn 1"),
        entry(1, "trashed", Some("Estate"), "Ann trashes Estate"),
        entry(
            2,
            "trashed",
            Some("Nobles"),
            "Ann trashes Nobles from the Supply",
        ),
        entry(
            3,
            "trashed",
            Some("Gladiator"),
            "Ann trashes Gladiator from its pile",
        ),
    ];
    let turns = log_turns(&log, &names, &cards);
    assert_eq!(turns[0].trashes, [(0, vec![("Estate".to_string(), 1)])]);
    let short = ["A".into(), "B".into()];
    assert_eq!(turns[0].lines[0].text(&short), "A trashes an Estate.");
    assert_eq!(
        turns[0].lines[1].text(&short),
        "A trashes a Nobles from the Supply."
    );
    assert_eq!(
        turns[0].lines[2].text(&short),
        "A trashes a Gladiator from its pile."
    );
}

#[test]
fn every_log_entry_is_worded_by_a_rule() {
    let cards = card_db();
    let names: Vec<String> = ["Ann", "Bo Peep", "Cy", "Di"].map(String::from).to_vec();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for seed in 0..200 {
        let players = 2 + (seed % 3) as usize;
        let mut c = GameConfig::random(players as u8, Set::ALL, seed);
        c.turn_limit = Some(16);
        let seats = names[..players].to_vec();
        let mut table = Table::new(format!("g{seed}"), c, seats.clone()).unwrap();
        let mut rng = StdRng::seed_from_u64(seed);
        for _ in 0..600 {
            let Some(seat) = table.deciding() else { break };
            let view = table.view(seat);
            let d = view.decision.clone().unwrap();
            let sel = click_until_legal(&d, &interaction(&view, &d, &cards), &mut rng);
            table.answer(seat, &sel.answer(&d).unwrap()).unwrap();
        }
        let log = table.view_from(PlayerId(0), 0).since_last_decision;
        let watched = table.watch_view(0).unwrap().since_last_decision;
        for e in log.iter().chain(&watched) {
            assert!(entry::parse(e, &seats).is_some(), "no rule reads {e:?}");
            *kinds.entry(e.kind.clone()).or_default() += 1;
        }
        let short = dominion_web::game::logfmt::initials(&seats);
        for l in log_lines(&log, &seats, &cards) {
            let text = l.text(&short);
            assert!(
                l.is_turn() || text.ends_with('.') || text.ends_with(')'),
                "{text}"
            );
        }
    }
    println!("{kinds:?}");
}

#[test]
fn way_questions_read_like_dominion_games() {
    let cards = card_db();
    let mut c = config(&["Village", "Smithy"], 2, 3);
    c.landscapes = vec![Card::WayOfTheOx];
    let mut table = Table::new("g", c, vec![]).unwrap();
    let mut rng = StdRng::seed_from_u64(3);
    let (mut hinted, mut asked) = (0, 0);
    while let Some(seat) = table.deciding() {
        let view = table.view(seat);
        let d = view.decision.clone().unwrap();
        if d.prompt.ends_with(dominion_agent::WAY_HINT) {
            hinted += 1;
            assert!(!wording::own_prompt(&d).contains("Way"), "{}", d.prompt);
        }
        if d.options
            .iter()
            .any(|o| o.card.as_deref() == Some("Way of the Ox"))
        {
            asked += 1;
            let source = d.source.clone().unwrap();
            assert_eq!(
                wording::prompt_parts(&d, &cards, &wording::Asking::default()),
                [
                    "Consider the Way you play".to_string(),
                    format!("a {source}")
                ]
            );
        }
        let sel = steer(&view, &cards, &["Village", "Smithy"], &mut rng);
        table.answer(seat, &sel.answer(&d).unwrap()).unwrap();
        if hinted > 0 && asked > 2 {
            return;
        }
    }
    panic!("hinted {hinted}, asked {asked}");
}

#[test]
fn way_buttons_answer_the_way_question_in_advance() {
    let cards = card_db();
    let is_way_question = |d: &AgentDecision| {
        d.options
            .iter()
            .any(|o| o.card.as_deref() == Some("Way of the Ox"))
    };
    let mut c = config(&["Village", "Smithy", "Throne Room", "Market"], 2, 5);
    c.landscapes = vec![Card::WayOfTheOx];
    let mut table = Table::new("g", c, vec![]).unwrap();
    let mut rng = StdRng::seed_from_u64(5);
    let (mut pre_answered, mut used) = (false, 0);
    while let Some(seat) = table.deciding() {
        let view = table.view(seat);
        let d = view.decision.clone().unwrap();
        assert!(!(pre_answered && is_way_question(&d)), "asked again: {d:?}");
        let inter = interaction(&view, &d, &cards);
        assert_eq!(!inter.ways.is_empty(), wording::may_ask_way(&d));
        let buttons: Vec<&Target> = inter.targets.iter().filter(|t| t.takes_way).collect();
        for t in &buttons {
            assert_eq!(inter.ways, ["Way of the Ox"]);
            let card = cards.get(t.card.as_deref().unwrap()).unwrap();
            assert!(card.types.iter().any(|t| t == "Action"), "{t:?}");
            assert!(t.action == "play" || d.purpose == "play", "{t:?}");
        }
        pre_answered = false;
        if let Some(t) = buttons.choose(&mut rng) {
            let way = if rng.random_bool(0.5) {
                WayChoice::Way(Card::WayOfTheOx)
            } else {
                WayChoice::None
            };
            let answer = Selection::new(vec![t.options[0]]).answer(&d).unwrap();
            table.answer_with(seat, &answer, Some(way)).unwrap();
            pre_answered = true;
            used += 1;
            continue;
        }
        let sel = steer(
            &view,
            &cards,
            &["Throne Room", "Village", "Smithy"],
            &mut rng,
        );
        table.answer(seat, &sel.answer(&d).unwrap()).unwrap();
    }
    assert!(used > 10, "used {used}");
}

/// A dominion.games game marks its split and mixed piles with notes, the view having no
/// structure for them: the pile's mini card prints the marker, as the engine's does.
/// dominion.games deals Ruins, no Kingdom pile, with them, sorted by cost.
#[test]
fn ruins_are_drawn_in_the_kingdom_grid() {
    let cards = card_db();
    let table = Table::new("g", config(&["Marauder", "Village"], 2, 7), vec![]).unwrap();
    let view = table.view(PlayerId(0));
    let ruins = view.supply.iter().find(|p| p.card == "Ruins").unwrap();
    assert!(!ruins.kingdom);
    let b = board(&view, None, &Default::default(), &cards);
    let kingdom: Vec<&str> = b
        .supply
        .kingdom
        .iter()
        .flatten()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(kingdom.len(), view.game.kingdom.len() + 1);
    assert!(kingdom.contains(&"Ruins"), "{kingdom:?}");
    assert!(b.supply.basic.iter().all(|p| p.name != "Ruins"));
}

#[test]
fn a_noted_split_pile_prints_its_marker() {
    let cards = card_db();
    let table = Table::new("g", config(&["Gladiator", "Knights"], 2, 7), vec![]).unwrap();
    let engine = board(&table.view(PlayerId(0)), None, &Default::default(), &cards);
    let mut view = table.view(PlayerId(0));
    for p in view.supply.iter_mut() {
        p.structure = None;
    }
    for (source, pile) in [("Split pile", "Gladiator"), ("Mixed pile", "Knights")] {
        view.notes.push(dominion_protocol::NoteView {
            setup: None,
            source: source.into(),
            player: None,
            pile: Some(pile.into()),
            card: None,
            count: 1,
        });
    }
    let noted = board(&view, None, &Default::default(), &cards);
    for (name, marker) in [
        ("Gladiator", PileMarker::Split),
        ("Knights", PileMarker::Mixed),
    ] {
        for b in [&engine, &noted] {
            let pile = b
                .supply
                .kingdom
                .iter()
                .flatten()
                .find(|p| p.name == name)
                .unwrap();
            assert_eq!(pile.markers, [marker], "{pile:?}");
            assert!(pile.badges.is_empty(), "{pile:?}");
        }
    }
    assert!(noted.notes.is_empty(), "{:?}", noted.notes);
}

/// A note naming a face-down pile is on it, unless a pile shown has its name.
#[test]
fn a_noted_face_down_pile_prints_its_marker() {
    let cards = card_db();
    let table = Table::new("g", config(&["Sack of Loot", "Black Market"], 2, 7), vec![]).unwrap();
    let mut view = table.view(PlayerId(0));
    for p in view.supply.iter_mut().chain(view.non_supply.iter_mut()) {
        p.structure = None;
    }
    for pile in ["Loot", "Black Market"] {
        view.notes.push(dominion_protocol::NoteView {
            setup: None,
            source: "Mixed pile".into(),
            player: None,
            pile: Some(pile.into()),
            card: None,
            count: 1,
        });
    }
    let b = board(&view, None, &Default::default(), &cards);
    let piles: Vec<_> = (b.supply.kingdom.iter().flatten())
        .chain(&b.non_supply)
        .filter(|p| p.name == "Loot" || p.name == "Black Market")
        .map(|p| (p.name.as_str(), p.hidden, p.markers.clone()))
        .collect();
    assert_eq!(
        piles,
        [
            ("Black Market", false, vec![PileMarker::Mixed]),
            ("Loot", true, vec![PileMarker::Mixed]),
            ("Black Market", true, vec![]),
        ],
    );
}

/// A back shows under each pile whose cards differ and can be looked through.
#[test]
fn piles_of_different_cards_are_shadowed() {
    let cards = card_db();
    let kingdom = ["Castles", "Augurs", "Gladiator", "Knights", "Village"];
    let table = Table::new("g", config(&kingdom, 2, 7), vec![]).unwrap();
    let seat = PlayerId(0);
    let b = board(&table.view(seat), None, &table.extras(seat), &cards);
    let shadowed: BTreeSet<_> = (b.supply.basic.iter())
        .chain(b.supply.kingdom.iter().flatten())
        .filter(|p| p.shadowed)
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(shadowed, BTreeSet::from(["Augurs", "Castles", "Gladiator"]));
}

#[test]
fn studies_and_projects_share_the_two_cubes_on_the_player_bar() {
    let cards = card_db();
    let mut c = config(&["Footman", "Archivist"], 2, 1);
    c.landscapes = vec![Card::Coinage];
    let table = Table::new("g", c, vec![]).unwrap();
    let seat = PlayerId(0);
    let view = table.view(seat);
    let mut b = board(&view, None, &table.extras(seat), &cards);
    assert_eq!(b.landscapes.iter().filter(|l| l.kind == "study").count(), 2);
    assert_eq!(b.project_cubes(b.front().unwrap()), 2);
    b.you.as_mut().unwrap().projects.push("Hunting".into());
    assert_eq!(b.project_cubes(b.front().unwrap()), 1);
    b.you.as_mut().unwrap().projects.push("Coinage".into());
    assert_eq!(b.project_cubes(b.front().unwrap()), 0);
}

#[test]
fn prophecy_badge_changes_from_suns_to_active() {
    let cards = card_db();
    let mut c = config(&["Poet"], 2, 1);
    c.landscapes = vec![Card::FlourishingTrade];
    let table = Table::new("g", c, vec![]).unwrap();
    let seat = PlayerId(0);
    let mut view = table.view(seat);
    let extras = table.extras(seat);

    let initial = board(&view, None, &extras, &cards);
    let prophecy = initial.landscapes.first().unwrap();
    assert_eq!(prophecy.badges[0].kind, "sun");
    assert!(prophecy.badges[0].count.unwrap() > 0);

    for active in [Some(true), None] {
        let prophecy = view.landscapes.first_mut().unwrap();
        prophecy.suns = Some(0);
        prophecy.active = active;
        let b = board(&view, None, &extras, &cards);
        let [badge] = &b.landscapes[0].badges[..] else {
            panic!("expected one badge");
        };
        assert_eq!(badge.kind, "prophecy-active");
        assert_eq!(badge.count, None);
    }
}

#[test]
fn enlightenment_adds_action_to_treasures_on_the_table() {
    let cards = card_db();
    let mut c = config(&["Poet", "Charlatan"], 2, 1);
    c.landscapes = vec![Card::Enlightenment];
    let table = Table::new("g", c, vec![]).unwrap();
    let mut view = table.view(PlayerId(0));
    let copper = cards.get("Copper").unwrap();
    let curse = cards.get("Curse").unwrap();
    let initial = LiveTypes::from_view(&view);
    assert!(initial.added_types(copper).is_empty());
    assert!(initial.added_types(curse).is_empty());

    view.landscapes[0].suns = Some(0);
    view.landscapes[0].active = None;
    let curse_pile = view.supply.iter_mut().find(|p| p.card == "Curse").unwrap();
    curse_pile.types = ["Action", "Treasure", "Curse"].map(String::from).to_vec();
    let active = LiveTypes::from_view(&view);
    assert_eq!(active.added_types(copper), ["Action"]);
    assert_eq!(active.added_types(curse), ["Action", "Treasure"]);
    assert_eq!(
        active.added_types(cards.get("Lucky Coin").unwrap()),
        ["Action"]
    );
    assert!(
        active
            .added_types(cards.get("Farm").unwrap())
            .contains(&"Action")
    );
    assert!(active.added_types(cards.get("Estate").unwrap()).is_empty());

    view.landscapes[0].suns = None;
    let copper_pile = view.supply.iter_mut().find(|p| p.card == "Copper").unwrap();
    copper_pile.types.insert(0, "Action".into());
    assert_eq!(LiveTypes::from_view(&view).added_types(copper), ["Action"]);
}

#[test]
fn inheritance_landscape_shows_each_players_set_aside_card() {
    let cards = card_db();
    let mut c = config(&["Village", "Moat"], 2, 1);
    c.landscapes = vec![Card::Inheritance];
    let table = Table::new("g", c, vec!["Alice".into(), "Bob".into()]).unwrap();
    let seat = PlayerId(0);
    let mut view = table.view(seat);
    for (player, card) in [(0, "Village"), (1, "Moat")] {
        view.notes.push(dominion_protocol::NoteView {
            source: "Inheritance".into(),
            player: Some(player),
            pile: None,
            card: Some(card.into()),
            count: 0,
            setup: None,
        });
    }
    let b = board(&view, None, &table.extras(seat), &cards);
    let inheritance = b
        .landscapes
        .iter()
        .find(|l| l.card == "Inheritance")
        .unwrap();
    assert_eq!(
        inheritance
            .badges
            .iter()
            .map(|b| (b.player, b.card.as_deref(), b.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (Some(0), Some("Village"), "Alice · Village"),
            (Some(1), Some("Moat"), "Bob · Moat"),
        ],
    );
    assert!(b.notes.iter().all(|n| n.source != "Inheritance"));
}

#[test]
fn every_setup_set_aside_is_shown_to_seats_and_spectators() {
    let cards = card_db();
    let mut config = config(&["Riverboat", "Druid", "Young Witch", "Ferryman"], 2, 7);
    config.landscapes = vec![Card::WayOfTheMouse, Card::Obelisk];
    config.setup_choices = BTreeMap::from([
        (Card::Riverboat, vec![Card::Laboratory]),
        (Card::WayOfTheMouse, vec![Card::Village]),
        (
            Card::Druid,
            vec![Card::TheFieldsGift, Card::TheSkysGift, Card::TheWindsGift],
        ),
        (Card::YoungWitch, vec![Card::Moat]),
        (Card::Ferryman, vec![Card::Smithy]),
        (Card::Obelisk, vec![Card::Riverboat]),
    ]);
    let table = Table::new("g", config, vec![]).unwrap();
    for view in [
        table.view(PlayerId(0)),
        table.view(PlayerId(1)),
        table.watch_view(0).unwrap(),
    ] {
        let board = board(&view, None, &Default::default(), &cards);
        let set_asides: BTreeSet<_> = board
            .set_asides
            .iter()
            .map(|s| (s.source.as_str(), s.card.as_str()))
            .collect();
        assert_eq!(
            set_asides,
            BTreeSet::from([
                ("Riverboat", "Laboratory"),
                ("Way of the Mouse", "Village"),
                ("Druid", "The Field's Gift"),
                ("Druid", "The Sky's Gift"),
                ("Druid", "The Wind's Gift"),
            ])
        );
        let pile = |name: &str| {
            board
                .supply
                .kingdom
                .iter()
                .flatten()
                .chain(&board.non_supply)
                .find(|p| p.name == name)
                .unwrap_or_else(|| panic!("missing {name}"))
                .clone()
        };
        for (name, marker) in [
            ("Riverboat", PileMarker::Obelisk),
            ("Moat", PileMarker::Bane),
        ] {
            let pile = pile(name);
            assert!(pile.markers.contains(&marker), "{pile:?}");
            assert!(pile.badges.is_empty(), "{pile:?}");
        }
        let obelisk = board
            .landscapes
            .iter()
            .find(|l| l.card == "Obelisk")
            .unwrap();
        assert_eq!(
            obelisk.pile.as_ref().map(|p| p.name.as_str()),
            Some("Riverboat")
        );
        let smithy = pile("Smithy");
        assert_eq!(smithy.badges.len(), 1, "{smithy:?}");
        assert_eq!(smithy.badges[0].kind, "note");
        assert_eq!(smithy.badges[0].card.as_deref(), Some("Ferryman"));
    }
}

#[test]
fn druids_boons_sit_beside_the_kingdom_and_answer_druid() {
    let cards = card_db();
    let mut table = Table::new("g", config(&["Druid"], 2, 7), vec![]).unwrap();
    let mut rng = StdRng::seed_from_u64(7);
    while let Some(seat) = table.deciding() {
        let view = table.view(seat);
        let d = view.decision.clone().unwrap();
        let b = board(&view, Some(seat.0), &Default::default(), &cards);
        assert_eq!(b.set_asides.len(), 3);
        if d.source.as_deref() == Some("Druid") {
            let inter = interaction(&view, &d, &cards);
            let spots = spots(&b, &inter);
            let boons: Vec<Spot> = b
                .set_asides
                .iter()
                .map(|s| Spot::Landscape(s.card.clone()))
                .collect();
            assert_eq!(spots, boons);
            return;
        }
        let sel = steer(&view, &cards, &["Druid"], &mut rng);
        table.answer(seat, &sel.answer(&d).unwrap()).unwrap();
    }
    panic!("Druid never asked");
}

#[test]
fn a_game_ended_early_says_who_ended_it_to_every_viewer() {
    let cards = card_db();
    let names = vec!["Ada".to_string(), "Bo".to_string()];
    let c = config(&["Village", "Smithy"], 2, 1);
    let mut table = Table::new("g", c, names).unwrap();
    table.resign(PlayerId(1)).unwrap();
    let user = |name: &str, kind| {
        Some(UserRef {
            name: name.into(),
            kind,
            rating: Some(1500),
            pools: vec![],
            owner: None,
            avatar: None,
        })
    };
    let meta = GameMeta {
        users: vec![
            user("Ada", UserKind::Registered),
            user("Bo", UserKind::Guest),
        ],
        connected: vec![true, false],
        rated: true,
        watchers: 2,
        ended: Some("abandoned".into()),
        ..GameMeta::default()
    };
    let views = [
        (table.view(PlayerId(0)), table.extras(PlayerId(0))),
        (table.watch_view(0).unwrap(), table.watch_extras().unwrap()),
    ];
    for (view, extras) in views {
        let plain = board(&view, None, &extras, &cards);
        assert!(!plain.status.running);
        assert_eq!(plain.end_reason.as_deref(), Some("Bo resigned."));
        assert!(plain.players().all(|p| p.account.is_none()));
        let b = plain.with_meta(&meta);
        assert_eq!(b.end_reason.as_deref(), Some("Bo forfeited."));
        assert_eq!((b.rated, b.timed, b.watchers), (true, false, 2));
        let result = b.result.as_ref().unwrap();
        assert_eq!(
            dominion_web::game::meta::ended_lines(result, b.ended.as_deref()),
            ["Bo has forfeited: away, or too long over a decision."]
        );
        let bo = b.players().find(|p| p.seat == 1).unwrap();
        let account = bo.account.as_ref().unwrap();
        assert_eq!(
            (account.tag().as_str(), account.connected),
            ("guest 1500", false)
        );
        assert!(b.players().find(|p| p.seat == 0).unwrap().account.is_some());
    }
}

#[test]
fn a_server_agent_goes_by_its_model_in_the_board_and_the_log() {
    let cards = card_db();
    let names = vec!["Ada".to_string(), "Astra High".to_string()];
    let mut table = Table::new("g", config(&["Village", "Smithy"], 2, 1), names.clone()).unwrap();
    let mut rng = StdRng::seed_from_u64(1);
    for _ in 0..12 {
        let seat = table.deciding().unwrap();
        let view = table.view(seat);
        let sel = steer(&view, &cards, &[], &mut rng);
        let answer = sel.answer(view.decision.as_ref().unwrap()).unwrap();
        table.answer(seat, &answer).unwrap();
    }
    let meta = GameMeta {
        agents: vec![
            None,
            Some(SeatAgent {
                agent: "Astra High".into(),
                program: Some("OpenAI".into()),
                model: Some("gpt-6.2-astra".into()),
                effort: Some("high".into()),
                ..SeatAgent::default()
            }),
        ],
        ..GameMeta::default()
    };
    let view = table.view_from(PlayerId(0), 0);
    let b = board(&view, None, &table.extras(PlayerId(0)), &cards).with_meta(&meta);
    assert_eq!(b.opponents[0].name, "GPT-6.2-Astra High");

    let shown = shown_names(&view, &meta);
    assert_eq!(shown, ["Ada", "GPT-6.2-Astra High"]);
    let heads: Vec<String> = log_turns(&view.since_last_decision, &names, &cards)
        .into_iter()
        .filter_map(|t| t.with_names(&shown).head)
        .map(|h| h.text(&initials(&shown)))
        .collect();
    let agents = heads.iter().filter(|h| h.contains("GPT-6.2-Astra High"));
    assert!(agents.count() > 0, "{heads:?}");
    assert!(
        !heads.iter().any(|h| h.ends_with("- Astra High")),
        "{heads:?}"
    );
}

#[test]
fn deck_composition_preserves_deductions_and_uncertainty() {
    let cards = card_db();
    let t = Table::new("composition", config(&[], 2, 7), vec![]).unwrap();
    let view = t.view(PlayerId(0));
    let b = board(
        &view,
        t.deciding().map(|p| p.0),
        &t.extras(PlayerId(0)),
        &cards,
    );
    let own = PlayerEntry::composition(b.you.as_ref().unwrap());
    let other = PlayerEntry::composition(&b.opponents[0]);
    let own_deck = &own.iter().find(|z| z.key == "deck").unwrap().zone;
    let other_deck = &other.iter().find(|z| z.key == "deck").unwrap().zone;
    assert_eq!(own_deck.count, 5);
    assert_eq!(
        own_deck.unknown, 0,
        "starting cards minus the known hand identify the deck"
    );
    assert_eq!(
        other_deck.unknown, 3,
        "the private split retains uncertainty beyond public starting-deck deductions"
    );
    assert_eq!(
        other_deck
            .known
            .iter()
            .map(|s| (s.card.as_str(), s.count))
            .collect::<Vec<_>>(),
        [("Copper", 2)]
    );
    assert_eq!(
        other.iter().find(|z| z.key == "owned").unwrap().zone.count,
        10
    );
    let rest = b.opponents[0].rest().unwrap();
    assert_eq!(rest.label, "Draw pile + Hand");
    assert_eq!((rest.zone.count, rest.zone.unknown), (10, 0));
    assert_eq!(
        rest.zone
            .known
            .iter()
            .map(|s| (s.card.as_str(), s.count))
            .collect::<Vec<_>>(),
        [("Copper", 7), ("Estate", 3)]
    );
    assert_eq!(b.you.as_ref().unwrap().rest(), None);

    // A card seen in a third zone is not among them, and an unknown card owned is.
    let count = |cards: &[(&str, u32)]| -> BTreeMap<String, u32> {
        cards.iter().map(|&(c, n)| (c.to_string(), n)).collect()
    };
    let mut partial = view.clone();
    let p = &mut partial.opponents[0];
    p.owned.known = count(&[("Copper", 7), ("Estate", 2)]);
    p.owned.unknown = 1;
    (p.deck.count, p.deck.unknown) = (4, 3);
    p.deck.known = count(&[("Copper", 1)]);
    p.discard = dominion_protocol::ZoneView {
        count: 1,
        known: count(&[("Estate", 1)]),
        unknown: 0,
        order: vec![],
    };
    let seen = |view: &AgentView| {
        let b = board(
            view,
            t.deciding().map(|p| p.0),
            &t.extras(PlayerId(0)),
            &cards,
        );
        b.opponents[0].rest().map(|rest| {
            let known: Vec<_> = rest
                .zone
                .known
                .iter()
                .cloned()
                .map(|s| (s.card, s.count))
                .collect();
            (rest.label, rest.zone.count, known, rest.zone.unknown)
        })
    };
    assert_eq!(
        seen(&partial),
        Some((
            "Draw pile + Hand".into(),
            9,
            vec![("Copper".into(), 7), ("Estate".into(), 1)],
            1
        ))
    );
    // A zone naming a card the player isn't known to own leaves nothing to subtract from.
    partial.opponents[0].discard.known = count(&[("Silver", 1)]);
    assert_eq!(seen(&partial), None);

    let watch = t.watch_view(0).unwrap();
    let b = board(
        &watch,
        t.deciding().map(|p| p.0),
        &t.watch_extras().unwrap(),
        &cards,
    );
    for p in b.players() {
        for z in p.composition() {
            assert_eq!(z.zone.unknown, 0);
            assert_eq!(zone_sum(&z.zone), z.zone.count);
        }
    }
}

#[test]
fn cards_set_aside_for_archive_have_its_tab_for_every_viewer() {
    let cards = card_db();
    let mut checked = 0;
    for seed in 0..6 {
        let mut table = Table::new("g", config(&["Archive"], 2, seed), vec![]).unwrap();
        let mut rng = StdRng::seed_from_u64(seed);
        while let Some(seat) = table.deciding() {
            let view = table.view(seat);
            let other = PlayerId(1 - seat.0);
            let watch = (table.watch_view(0).unwrap(), table.watch_extras().unwrap());
            for (v, extras) in [
                (view.clone(), table.extras(seat)),
                (table.view(other), table.extras(other)),
                watch,
            ] {
                let b = board(&v, Some(seat.0), &extras, &cards);
                for p in b.you.iter().chain(&b.opponents) {
                    let aside = p.zones.iter().find(|z| z.key == "setAside");
                    let effects = v.lasting.iter().filter(|l| l.owner == p.seat).count();
                    let Some(aside) = aside.filter(|_| effects > 0) else {
                        assert!(p.set_aside_for.is_empty());
                        continue;
                    };
                    // Archive is the only card here that sets cards aside.
                    let [archive] = &p.set_aside_for[..] else {
                        panic!("seed {seed}: {:?}", p.set_aside_for)
                    };
                    assert_eq!(archive.card, "Archive");
                    assert!(archive.effects as usize <= effects);
                    let rest = p.set_aside_rest();
                    let rest_n = rest.as_ref().map_or(0, |z| z.count);
                    assert_eq!(archive.zone.count + rest_n, aside.zone.count);
                    if aside.zone.unknown == 0 {
                        assert_eq!(archive.zone.unknown, 0, "seed {seed}");
                    }
                    // Only while an Archive asks which card to take are some cards set
                    // aside that no effect holds yet.
                    let asking = view
                        .decision
                        .as_ref()
                        .is_some_and(|d| d.source.as_deref() == Some("Archive"));
                    assert!(asking || rest.is_none(), "seed {seed}: {rest:?}");
                    checked += 1;
                }
            }
            let sel = steer(&view, &cards, &["Archive"], &mut rng);
            let d = view.decision.as_ref().unwrap();
            table.answer(seat, &sel.answer(d).unwrap()).unwrap();
        }
    }
    assert!(checked > 0);
}

#[test]
fn deck_composition_keeps_private_set_aside_cards_unknown() {
    let cards = card_db();
    let t = Table::new("composition", config(&[], 2, 7), vec![]).unwrap();
    let mut view = t.view(PlayerId(0));
    view.opponents[0].other_zones.insert(
        "setAside".into(),
        dominion_protocol::ZoneView {
            count: 2,
            known: BTreeMap::new(),
            unknown: 2,
            order: vec![],
        },
    );
    let b = board(
        &view,
        t.deciding().map(|p| p.0),
        &t.extras(PlayerId(0)),
        &cards,
    );
    let sections = PlayerEntry::composition(&b.opponents[0]);
    let aside = sections.iter().find(|z| z.key == "setAside").unwrap();
    assert_eq!(aside.label, "Set aside");
    assert_eq!(aside.zone.count, 2);
    assert_eq!(aside.zone.unknown, 2);
    assert!(aside.zone.known.is_empty());
}

#[test]
fn counted_tokens_sit_on_their_pile_or_landscape_as_tokens() {
    let cards = card_db();
    let mut c = config(&["Village", "Smithy"], 2, 1);
    c.landscapes = vec![Card::SinisterPlot];
    let table = Table::new("g", c, vec!["Ada".into(), "Bo".into()]).unwrap();
    let mut view = table.view(PlayerId(0));
    let note = |source: &str, player, pile: Option<&str>, count| dominion_protocol::NoteView {
        source: source.into(),
        player,
        pile: pile.map(Into::into),
        card: None,
        count,
        setup: None,
    };
    view.notes
        .push(note("Family of Inventors", None, Some("Smithy"), 2));
    view.notes.push(note("Sinister Plot", Some(1), None, 3));
    let b = board(&view, None, &table.extras(PlayerId(0)), &cards);
    let smithy = b
        .supply
        .kingdom
        .iter()
        .flatten()
        .find(|p| p.name == "Smithy");
    let favors = &smithy.unwrap().badges[0];
    assert_eq!((favors.kind.as_str(), favors.count), ("favors", Some(2)));
    let plot = b.landscapes.iter().find(|l| l.card == "Sinister Plot");
    let plot = &plot.unwrap().badges[0];
    assert_eq!(
        (plot.kind.as_str(), plot.count, plot.player),
        ("sinister-plot", Some(3), Some(1))
    );
}

#[test]
fn notes_are_listed_in_words_unless_the_table_draws_them() {
    let cards = card_db();
    let c = config(&["Village", "Smithy"], 2, 1);
    let table = Table::new("g", c, vec!["Ada".into(), "Bo".into()]).unwrap();
    let mut view = table.view(PlayerId(0));
    let note = |source: &str, player, pile: Option<&str>, card: Option<&str>, count, setup| {
        dominion_protocol::NoteView {
            source: source.into(),
            player,
            pile: pile.map(Into::into),
            card: card.map(Into::into),
            count,
            setup,
        }
    };
    view.notes = vec![
        // Drawn as its pile's marker, and as a card beside the kingdom.
        note(
            "Young Witch",
            None,
            Some("Village"),
            None,
            0,
            Some(SetupRole::Bane),
        ),
        note(
            "Druid",
            None,
            None,
            Some("The Sea's Gift"),
            0,
            Some(SetupRole::SetAside),
        ),
        note("Contraband", Some(1), None, Some("Gold"), 0, None),
        note("Reminder", Some(0), None, Some("Merchant"), 1, None),
        note("Trade Route", None, None, None, 1, None),
        note("Reminder", Some(0), None, Some("Bridge"), 1, None),
        note("Reminder", Some(0), None, Some("Merchant"), 1, None),
    ];
    let b = board(&view, None, &table.extras(PlayerId(0)), &cards);
    let lines: Vec<(&str, Option<&str>, &str)> = (b.notes.iter())
        .map(|n| {
            let player = n.player.as_ref().map(|w| w.name.as_str());
            (n.source.as_str(), player, n.text.as_str())
        })
        .collect();
    assert_eq!(
        lines,
        [
            ("Contraband", Some("Bo"), "Gold"),
            ("Reminder", Some("Ada"), "Merchant ×2, Bridge"),
            ("Trade Route", None, "1 Coin token on its mat"),
        ]
    );
}

#[test]
fn sinister_plot_buttons_use_the_deciding_players_token_count() {
    let cards = card_db();
    let mut c = config(&["Village", "Smithy"], 2, 1);
    c.landscapes = vec![Card::SinisterPlot];
    let mut table = Table::new("g", c, vec![]).unwrap();
    let player = PlayerId(0);
    let mut expected = ["Draw 0 cards", "Draw a card", "Draw 2 cards"].into_iter();
    for _ in 0..80 {
        let seat = table.deciding().unwrap();
        let view = table.view(seat);
        let d = view.decision.as_ref().unwrap();
        let inter = interaction(&view, d, &cards);
        let target = if d.source.as_deref() == Some("Sinister Plot") {
            assert_eq!(seat, player);
            assert_eq!(wording::prompt(d, &cards), "Sinister Plot");
            assert_eq!(wording::own_prompt(d), "Sinister Plot");
            assert!(inter.targets.iter().all(|t| t.place == Place::Button));
            let draw = expected.next().unwrap();
            assert_eq!(inter.targets[0].label, "Add token");
            assert_eq!(inter.targets[1].label, draw);
            if draw == "Draw 2 cards" {
                let answer = Selection::new(inter.targets[1].options.clone())
                    .answer(d)
                    .unwrap();
                table.answer(seat, &answer).unwrap();
                let after = table.view(seat);
                assert_eq!(
                    after.you.unwrap().hand.count,
                    view.you.unwrap().hand.count + 2
                );
                assert!(after.notes.iter().any(|n| n.source == "Sinister Plot"
                    && n.player == Some(player.0)
                    && n.count == 0));
                return;
            }
            &inter.targets[0]
        } else {
            inter
                .targets
                .iter()
                .find(|t| {
                    seat == player
                        && t.action == "buy-landscape"
                        && t.card.as_deref() == Some("Sinister Plot")
                })
                .or_else(|| inter.targets.iter().find(|t| t.action == "play"))
                .or_else(|| inter.targets.iter().find(|t| t.action == "end-phase"))
                .unwrap()
        };
        let answer = Selection::new(vec![target.options[0]]).answer(d).unwrap();
        table.answer(seat, &answer).unwrap();
    }
    panic!("did not get to draw two cards with Sinister Plot");
}
