//! Engine tests and shared helpers. Each set's card tests live in `tests/<set>.rs`.

mod adventures;
mod alchemy;
mod allies;
mod arcana;
mod base;
mod cornucopia_guilds;
mod dark_ages;
mod elder;
mod empires;
mod fuzz;
mod hinterlands;
mod interactions;
mod intrigue;
mod journal;
mod knowledge;
mod menagerie;
mod nocturne;
mod plunder;
mod promos;
mod prosperity;
mod renaissance;
mod rising_sun;
mod seaside;
mod setup;
mod shuffle_choices;
mod stage;
mod turns;

use crate::game::Zone;
use crate::*;
use rand::seq::{IndexedRandom, SliceRandom};
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

/// Sets whose cards are implemented; the fuzz test deals kingdoms from these.
pub(crate) const IMPLEMENTED: &[Set] = &[
    Set::Base,
    Set::Intrigue,
    Set::Seaside,
    Set::Alchemy,
    Set::Prosperity,
    Set::CornucopiaGuilds,
    Set::Hinterlands,
    Set::DarkAges,
    Set::Adventures,
    Set::Allies,
    Set::Empires,
    Set::Nocturne,
    Set::Renaissance,
    Set::Menagerie,
    Set::RisingSun,
    Set::Plunder,
    Set::Arcana,
    Set::Promos,
];

pub(crate) const P0: PlayerId = PlayerId(0);
pub(crate) const P1: PlayerId = PlayerId(1);
pub(crate) const P2: PlayerId = PlayerId(2);

/// An unstarted 2-player game: set up hands and decks, then call `g.start()`.
pub(crate) fn setup(kingdom: &[Card]) -> Game {
    setup_with(GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        ..GameConfig::new(2, kingdom.to_vec(), 7)
    })
}

pub(crate) fn setup_with(config: GameConfig) -> Game {
    crate::setup::build(config).unwrap()
}

/// Adds Kingdom piles mid-game, as Divine Wind does, with what they need.
pub(crate) fn add_kingdom_piles(g: &mut Game, cards: &[Card]) {
    let since = crate::setup::mark(g);
    for &card in cards {
        crate::setup::add_kingdom_pile(g, card);
    }
    crate::setup::complete(g, since);
}

/// Replaces the cards in `zone` with new copies of `cards`; old ones go to the trash.
pub(crate) fn replace(g: &mut Game, zone: Zone, cards: &[Card]) -> Vec<CardId> {
    let old = std::mem::take(g.zone_vec(zone));
    for c in old {
        g.zones[c.index()] = Zone::Trash;
        g.trash.push(c);
    }
    cards.iter().map(|&c| g.create(c, zone)).collect()
}

pub(crate) fn hand(g: &mut Game, p: PlayerId, cards: &[Card]) -> Vec<CardId> {
    replace(g, Zone::Hand(p), cards)
}

/// Sets a deck, listed top first.
pub(crate) fn deck(g: &mut Game, p: PlayerId, cards: &[Card]) -> Vec<CardId> {
    let ids = replace(g, Zone::Deck(p), cards);
    let mut stacked = ids.clone();
    stacked.reverse();
    g.players[p.index()].deck = stacked;
    ids
}

pub(crate) fn discard(g: &mut Game, p: PlayerId, cards: &[Card]) -> Vec<CardId> {
    replace(g, Zone::Discard(p), cards)
}

/// Whether the log has `events` in this order, maybe with others in between.
pub(crate) fn logged_in_order(g: &Game, events: &[Event]) -> bool {
    let mut log = g.log().iter();
    events.iter().all(|e| log.any(|l| l == e))
}

/// The game's own lines for cards moved with no event of their own.
pub(crate) fn moved(player: PlayerId, from: Zone, to: Zone, cards: &[Card], count: usize) -> Event {
    Event::Moved {
        player,
        from: Some(from),
        to,
        cards: cards.to_vec(),
        count,
        bottom: false,
        under: 0,
    }
}

pub(crate) fn respond(g: &mut Game, r: Response) {
    if let Err(e) = g.respond(r.clone()) {
        panic!("{r:?} rejected: {e} (pending {:?})", g.pending());
    }
}

/// Plays the first `card` in the deciding player's hand.
pub(crate) fn play(g: &mut Game, card: Card) {
    let p = g.pending().expect("a decision is pending").player;
    let id = find(g, p, card);
    respond(g, Response::Move(Move::Play(id)));
}

/// Has `p` play `card` from their hand right now, as an effect would on another
/// player's turn.
pub(crate) fn play_out_of_turn(g: &mut Game, p: PlayerId, card: Card) {
    let id = find(g, p, card);
    g.stack.push(crate::frame::Frame::play(p, id, true, vec![]));
    g.pending = None;
    g.run(crate::frame::Input::Start);
}

pub(crate) fn end_phase(g: &mut Game) {
    respond(g, Response::Move(Move::EndPhase));
}

pub(crate) fn buy(g: &mut Game, card: Card) {
    let pile = g.supply_pile(card).expect("pile in the Supply");
    respond(g, Response::Move(Move::Buy(pile)));
}

/// P0 plays an Ambassador, revealing the Gondola that is the rest of their hand and
/// returning none; P1 gains one and plays the only Action in their hand with it.
pub(crate) fn play_on_another_players_turn(g: &mut Game) {
    play(g, Card::Ambassador);
    choose(g, &[]);
    let d = g.pending().expect("a decision is pending");
    assert_eq!((d.player, d.purpose), (P1, Purpose::Trigger));
    respond(g, Response::option(Opt::Trigger(0)));
}

/// Ends phases until a decision other than the turn's own comes up.
pub(crate) fn end_phases(g: &mut Game) {
    while let Some(DecisionKind::Turn { .. }) = g.pending().map(|d| &d.kind) {
        end_phase(g);
    }
}

/// The cards of the abilities a pending trigger decision offers, in option order.
pub(crate) fn trigger_cards(g: &Game) -> Vec<Card> {
    let d = g.pending().expect("a decision is pending");
    assert_eq!(d.purpose, Purpose::Trigger, "{d:?}");
    g.view(d.player)
        .pending_triggers()
        .iter()
        .map(|t| t.card)
        .collect()
}

pub(crate) fn yes(g: &mut Game) {
    respond(g, Response::option(Opt::Yes));
}

pub(crate) fn no(g: &mut Game) {
    respond(g, Response::option(Opt::No));
}

pub(crate) fn choose(g: &mut Game, cards: &[CardId]) {
    respond(g, Response::Cards(cards.to_vec()));
}

/// Chooses candidates of the pending `Cards` decision by card kind.
pub(crate) fn choose_kinds(g: &mut Game, kinds: &[Card]) {
    let mut left = candidates(g);
    let mut chosen = vec![];
    for &k in kinds {
        let i = left
            .iter()
            .position(|&c| g.card(c) == k)
            .unwrap_or_else(|| panic!("no {k} among the candidates"));
        chosen.push(left.remove(i));
    }
    choose(g, &chosen);
}

pub(crate) fn choose_pile(g: &mut Game, card: Card) {
    let pile = g.pile_of(card).expect("pile exists");
    respond(g, Response::Pile(Some(pile)));
}

pub(crate) fn candidates(g: &Game) -> Vec<CardId> {
    match &g.pending().expect("a decision is pending").kind {
        DecisionKind::Cards { candidates, .. } => candidates.clone(),
        k => panic!("expected a Cards decision, got {k:?}"),
    }
}

pub(crate) fn purpose(g: &Game) -> Purpose {
    g.pending().expect("a decision is pending").purpose
}

pub(crate) fn find(g: &Game, p: PlayerId, card: Card) -> CardId {
    *g.hand(p)
        .iter()
        .find(|&&c| g.card(c) == card)
        .unwrap_or_else(|| panic!("no {card} in {p}'s hand"))
}

pub(crate) fn kinds(g: &Game, ids: &[CardId]) -> Vec<Card> {
    ids.iter().map(|&c| g.card(c)).collect()
}

pub(crate) fn hand_kinds(g: &Game, p: PlayerId) -> Vec<Card> {
    kinds(g, g.hand(p))
}

/// Deck, top first.
pub(crate) fn deck_kinds(g: &Game, p: PlayerId) -> Vec<Card> {
    g.player(p).deck.iter().rev().map(|&c| g.card(c)).collect()
}

/// Trashes `p`'s `card` from play: a card leaving play "somehow".
pub(crate) fn leave_play(g: &mut Game, p: PlayerId, card: Card) {
    let id = *g
        .in_play(p)
        .iter()
        .find(|&&c| g.card(c) == card)
        .unwrap_or_else(|| panic!("no {card} in {p}'s play area"));
    g.move_card(id, Zone::Trash, crate::game::Pos::Top);
}

/// Checks that every card is in exactly one zone, and that zones agree with `Game::zones`
/// and lasting effects with the cards in play.
pub(crate) fn check_zones(g: &Game) {
    let mut seen = vec![0u8; g.card_count()];
    let mut mark = |ids: &[CardId], zone: Zone| {
        for &c in ids {
            assert_eq!(g.zone(c), zone, "{c:?} ({}) is in {zone:?}", g.card(c));
            seen[c.index()] += 1;
        }
    };
    for p in 0..g.num_players() {
        let id = PlayerId(p as u8);
        let pl = g.player(id);
        mark(&pl.deck, Zone::Deck(id));
        mark(&pl.hand, Zone::Hand(id));
        mark(&pl.discard, Zone::Discard(id));
        mark(&pl.in_play, Zone::InPlay(id));
        mark(&pl.set_aside, Zone::SetAside(id));
        mark(&pl.looking, Zone::Looking(id));
        for c in &pl.face_up {
            assert!(
                pl.set_aside.contains(c) || pl.looking.contains(c),
                "face-up {c:?} is not set aside or looked at"
            );
        }
        for (&mat, cards) in &pl.mats {
            mark(cards, Zone::Mat(id, mat));
        }
    }
    for (i, pile) in g.piles().iter().enumerate() {
        mark(&pile.cards, Zone::Pile(PileId(i as u8)));
    }
    mark(g.trash(), Zone::Trash);
    for (i, &n) in seen.iter().enumerate() {
        assert_eq!(
            n,
            1,
            "card {i} ({}) is in {n} zones",
            g.printed(CardId(i as u32))
        );
    }
    check_lasting(g);
}

/// Checks that lasting effects keep only cards that are in play, and that a Duration's
/// effect that isn't ending has its card, and the card that replayed it, in play.
fn check_lasting(g: &Game) {
    let in_play = |c: &CardId| matches!(g.zone(*c), Zone::InPlay(_));
    for l in g.lasting() {
        assert!(
            l.keeps.iter().all(in_play),
            "{l:?} keeps a card not in play"
        );
        if l.source.is_some() && l.keeps.first() == l.source.as_ref() {
            assert!(!l.ending, "{l:?} is ending but keeps its card in play");
            assert!(
                l.tracker.as_ref().is_none_or(in_play),
                "{l:?} lost its tracker"
            );
        }
    }
}

/// Answers every decision with a uniformly random legal response.
pub(crate) struct Chaos(pub ChaCha8Rng);

impl Agent for Chaos {
    fn decide(&mut self, _view: &View<'_>, d: &Decision) -> Response {
        let rng = &mut self.0;
        match &d.kind {
            DecisionKind::Turn { moves, .. } => {
                let end = Move::EndPhase;
                let pick = *moves.choose(rng).unwrap();
                if pick != end && rng.random_bool(0.85) {
                    Response::Move(pick)
                } else if rng.random_bool(0.5) {
                    Response::Move(end)
                } else {
                    Response::Move(*moves.choose(rng).unwrap())
                }
            }
            DecisionKind::Cards {
                candidates,
                min,
                max,
                ..
            } => {
                let mut chosen = candidates.clone();
                chosen.shuffle(rng);
                chosen.truncate(rng.random_range(*min..=*max));
                Response::Cards(chosen)
            }
            DecisionKind::Pile { piles, optional } => Response::Pile(
                piles
                    .choose(rng)
                    .copied()
                    .filter(|_| !*optional || rng.random_bool(0.8)),
            ),
            DecisionKind::Choose {
                options, min, max, ..
            } => {
                let mut chosen = options.clone();
                chosen.shuffle(rng);
                chosen.truncate(rng.random_range(*min..=*max));
                Response::Options(chosen)
            }
            DecisionKind::NameCard => {
                let cards: Vec<Card> = Card::ALL
                    .iter()
                    .copied()
                    .filter(|c| c.kind() == Kind::Card)
                    .collect();
                Response::Name(*cards.choose(rng).unwrap())
            }
            DecisionKind::Number { min, max } => Response::Number(rng.random_range(*min..=*max)),
        }
    }
}

/// How many seeds a fuzz test runs: `default`, or `$FUZZ_SEEDS` if set.
pub(crate) fn fuzz_seeds(default: u64) -> u64 {
    std::env::var("FUZZ_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

/// Plays a game of random decisions, checking invariants at every decision.
pub(crate) fn random_game(config: GameConfig, seed: u64) -> Game {
    drive_randomly(Game::new(config).unwrap(), seed)
}

/// Answers every decision of a started game randomly until it ends, checking invariants.
pub(crate) fn drive_randomly(mut g: Game, seed: u64) -> Game {
    let players = g.num_players();
    let mut agents: Vec<Chaos> = (0..players)
        .map(|p| Chaos(ChaCha8Rng::seed_from_u64(seed * 10 + p as u64)))
        .collect();
    let mut steps = 0;
    while let Some(d) = g.pending().cloned() {
        check_zones(&g);
        let r = agents[d.player.index()].decide(&g.view(d.player), &d);
        if let Err(e) = g.respond(r.clone()) {
            panic!("seed {seed}: random response {r:?} to {d:?} rejected: {e}");
        }
        steps += 1;
        assert!(steps < 100_000, "seed {seed}: game does not end");
    }
    check_zones(&g);
    g
}

#[test]
fn random_games_keep_invariants() {
    for seed in 0..fuzz_seeds(200) {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let players = rng.random_range(2..=6);
        let mut config = GameConfig::random(players, IMPLEMENTED, seed);
        config.turn_limit = Some(80);
        let g = random_game(config, seed);
        assert!(!g.outcome().unwrap().winners.is_empty());
    }
}

#[test]
fn play_drives_a_game_to_the_end() {
    let mut config = GameConfig::new(3, vec![Card::Witch, Card::Moat, Card::Library], 3);
    config.turn_limit = Some(90);
    let mut g = Game::new(config).unwrap();
    let mut a = Chaos(ChaCha8Rng::seed_from_u64(1));
    let mut b = Chaos(ChaCha8Rng::seed_from_u64(2));
    let mut c = Chaos(ChaCha8Rng::seed_from_u64(3));
    assert_eq!(
        crate::play(&mut g.clone(), &mut [&mut a]).unwrap_err(),
        PlayError::AgentCount {
            players: 3,
            agents: 1
        }
    );
    let outcome = crate::play(&mut g, &mut [&mut a, &mut b, &mut c]).unwrap();
    assert_eq!(outcome.scores.len(), 3);
}

#[test]
fn card_data_is_consistent() {
    for &card in Card::ALL {
        let def = card.def();
        assert_eq!(Card::from_name(def.name), Some(card), "{card:?}");
        if card.kind() == Kind::Card && !def.unimplemented {
            assert!(def.cost.is_some(), "{card} has no cost");
        }
        if let Some(pile) = def.pile {
            assert!(
                pile.def().kingdom || matches!(pile, Card::Ruins | Card::Loot),
                "{card}'s pile {pile}"
            );
        }
        // The dividing line is a line of its own, and no line is the wrapped rest of a
        // sentence or carries stray whitespace.
        for line in card.text().lines() {
            assert!(line == "---" || !line.contains("---"), "{card}: {line:?}");
            assert_eq!(line, line.trim(), "{card}");
            assert!(!line.starts_with(char::is_lowercase), "{card}: {line:?}");
        }
    }
    assert_eq!(Card::from_name("king's court"), Some(Card::KingsCourt));
    assert_eq!(Card::Peddler.type_names(), ["Action"]);
    assert!(Card::Moat.text().contains("unaffected"));
    assert_eq!(Card::WayOfTheMouse.kind(), Kind::Way);
    assert_eq!(Card::Knights.pile_members().len(), 10);
}

#[test]
fn invalid_responses_are_rejected_without_side_effects() {
    let mut g = setup(&[Card::Chapel]);
    hand(
        &mut g,
        P0,
        &[
            Card::Chapel,
            Card::Copper,
            Card::Copper,
            Card::Copper,
            Card::Copper,
        ],
    );
    let extra = g.create(Card::Estate, Zone::Hand(P0));
    g.start();
    play(&mut g, Card::Chapel);
    let before = serde_json::to_string(&g).unwrap();
    let hand = g.hand(P0).to_vec();
    assert_eq!(
        g.respond(Response::Cards(hand.clone())),
        Err(ResponseError::WrongCount {
            got: 5,
            min: 0,
            max: 4
        })
    );
    assert_eq!(
        g.respond(Response::Cards(vec![extra, extra])),
        Err(ResponseError::Duplicate(extra))
    );
    assert_eq!(
        g.respond(Response::Move(Move::EndPhase)),
        Err(ResponseError::WrongKind { expected: "cards" })
    );
    assert_eq!(
        ResponseError::WrongCount {
            got: 5,
            min: 0,
            max: 4
        }
        .to_string(),
        "choose up to 4; you chose 5"
    );
    assert_eq!(serde_json::to_string(&g).unwrap(), before);
}

#[test]
fn games_resume_identically_after_serialization() {
    let mut g = setup(&[Card::Cellar]);
    hand(
        &mut g,
        P0,
        &[Card::Cellar, Card::Estate, Card::Estate, Card::Copper],
    );
    g.start();
    play(&mut g, Card::Cellar);
    let mut restored: Game = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
    let estates: Vec<_> = g
        .hand(P0)
        .iter()
        .copied()
        .filter(|&c| g.card(c) == Card::Estate)
        .collect();
    choose(&mut g, &estates);
    choose(&mut restored, &estates);
    assert_eq!(
        serde_json::to_string(&g).unwrap(),
        serde_json::to_string(&restored).unwrap()
    );
}

#[test]
fn view_hides_hidden_information() {
    let mut g = setup(&[Card::Harbinger]);
    hand(&mut g, P0, &[Card::Harbinger, Card::Copper]);
    deck(&mut g, P0, &[Card::Silver, Card::Gold]);
    let buried = discard(&mut g, P0, &[Card::Duchy, Card::Estate]);
    let theirs = g.hand(P1).to_vec();
    g.start();
    let v = g.view(P0);
    assert_eq!(v.card(theirs[0]), None);
    assert_eq!(v.card(buried[0]), None);
    assert_eq!(v.card(buried[1]), Some(Card::Estate));
    assert_eq!(v.card(g.player(P0).deck[0]), None);
    assert_eq!(g.view(P1).card(theirs[0]), Some(g.card(theirs[0])));

    play(&mut g, Card::Harbinger);
    assert_eq!(purpose(&g), Purpose::TopDeck);
    assert_eq!(g.view(P0).card(buried[0]), Some(Card::Duchy));
    assert_eq!(g.view(P1).card(buried[0]), None);
}

#[test]
fn a_spectator_sees_every_hand_but_no_deck_or_buried_discard() {
    let mut g = setup(&[Card::Harbinger]);
    hand(&mut g, P0, &[Card::Harbinger, Card::Copper]);
    deck(&mut g, P0, &[Card::Silver, Card::Gold]);
    let buried = discard(&mut g, P0, &[Card::Duchy, Card::Estate]);
    let theirs = g.hand(P1).to_vec();
    g.start();
    let v = g.spectate();
    assert_eq!(v.me(), None);
    assert!(v.pending().is_none());
    for p in [P0, P1] {
        assert_eq!(v.player(p).hand(), Some(g.hand(p)));
    }
    assert_eq!(v.card(theirs[0]), Some(g.card(theirs[0])));
    assert_eq!(g.watch().card(theirs[0]), None);
    assert_eq!(v.card(buried[0]), None);
    assert_eq!(v.card(g.player(P0).deck[0]), None);
}

/// A question about cards the player looks at shows them those cards, and only them.
#[test]
fn a_question_about_looked_at_cards_shows_them() {
    // (card, cards it draws first, cards it looks at)
    for (card, drawn, looked_at) in [
        (Card::JackOfAllTrades, 0, 1),
        (Card::Duchess, 0, 1),
        (Card::Navigator, 0, 5),
        (Card::Catacombs, 0, 3),
        (Card::Survivors, 0, 2),
        (Card::ZombieSpy, 1, 1),
        (Card::CrystalBall, 0, 1),
    ] {
        let mut g = setup(&[Card::JackOfAllTrades]);
        hand(&mut g, P0, &[card]);
        let top = deck(
            &mut g,
            P0,
            &[
                Card::Gold,
                Card::Curse,
                Card::Duchy,
                Card::Silver,
                Card::Province,
                Card::Copper,
            ],
        );
        g.start();
        play(&mut g, card);
        assert!(
            matches!(g.pending().unwrap().kind, DecisionKind::Choose { .. }),
            "{card}"
        );
        for &c in &top[drawn..drawn + looked_at] {
            assert_eq!(g.view(P0).card(c), Some(g.card(c)), "{card}");
            assert_eq!(g.view(P1).card(c), None, "{card}");
        }
        assert_eq!(g.view(P0).card(top[drawn + looked_at]), None, "{card}");
    }
}

#[test]
fn buying_a_card_pays_and_gains_it() {
    let mut g = setup(&[Card::Smithy]);
    hand(&mut g, P0, &[Card::Silver, Card::Silver]);
    g.start();
    play(&mut g, Card::Silver);
    play(&mut g, Card::Silver);
    buy(&mut g, Card::Smithy);
    assert_eq!(g.count_owned(P0, Card::Smithy), 1);
    assert!(g.log().contains(&Event::Bought {
        player: P0,
        card: Card::Smithy
    }));
    // No Buys left, so the turn ended on its own.
    assert_eq!(g.pending().unwrap().player, P1);
}

#[test]
fn a_buy_gains_nothing_once_another_card_tops_the_pile() {
    let mut g = setup(&[Card::Augurs, Card::Talisman]);
    g.players[0].projects.push(Card::Innovation);
    hand(&mut g, P0, &[Card::Talisman, Card::Silver]);
    deck(&mut g, P0, &[]);
    g.start();
    play(&mut g, Card::Talisman);
    play(&mut g, Card::Silver);
    buy(&mut g, Card::Augurs);
    // Talisman's copy, played with Innovation, rotates the Augurs.
    intrigue::trigger(&mut g, Card::Innovation);
    yes(&mut g);
    let augurs = g.supply_pile(Card::Augurs).unwrap();
    assert_eq!(g.pile_top(augurs).map(|c| g.card(c)), Some(Card::Acolyte));
    assert_eq!(g.count_owned(P0, Card::HerbGatherer), 1);
    assert_eq!(g.count_owned(P0, Card::Acolyte), 0);
}

#[test]
fn coffers_and_debt_can_be_used_in_every_phase() {
    let mut g = setup(&[Card::Smithy, Card::Monastery]);
    hand(&mut g, P0, &[Card::Smithy, Card::Monastery]);
    g.players[0].coffers = 3;
    g.players[0].debt = 3;
    g.start();
    for phase in [Phase::Action, Phase::Buy, Phase::Night] {
        let d = g.pending().unwrap();
        let DecisionKind::Turn { phase: at, moves } = &d.kind else {
            panic!("{d:?}");
        };
        assert_eq!(*at, phase);
        let coffers = g.player(P0).coffers;
        assert!(moves.contains(&Move::Coffers(coffers)), "{moves:?}");
        respond(&mut g, Response::Move(Move::Coffers(1)));
        assert_eq!(g.turn().coins, 1);
        respond(&mut g, Response::Move(Move::PayDebt(1)));
        end_phase(&mut g);
    }
    assert_eq!(g.pending().unwrap().player, P1);
    assert_eq!((g.player(P0).coffers, g.player(P0).debt), (0, 0));
    let spent = |counter| Event::Counter {
        player: Some(P0),
        pile: None,
        counter,
        delta: -1,
    };
    let each = [spent(Counter::Coffers), spent(Counter::Debt)];
    assert!(logged_in_order(
        &g,
        &[&each[..], &each[..], &each[..]].concat()
    ));
}

#[test]
fn debt_is_paid_off_in_one_move_and_logged_as_one_change() {
    let mut g = setup(&[Card::Smithy]);
    hand(&mut g, P0, &[Card::Gold, Card::Silver]);
    g.players[0].debt = 4;
    g.start();
    play(&mut g, Card::Gold);
    play(&mut g, Card::Silver);
    respond(&mut g, Response::Move(Move::PayDebt(4)));
    assert_eq!((g.player(P0).debt, g.turn().coins), (0, 1));
    assert!(logged_in_order(
        &g,
        &[Event::Counter {
            player: Some(P0),
            pile: None,
            counter: Counter::Debt,
            delta: -4,
        }]
    ));
}

#[test]
fn coffers_are_spent_in_one_move() {
    let mut g = setup(&[Card::Smithy]);
    hand(&mut g, P0, &[Card::Copper]);
    g.players[0].coffers = 4;
    g.start();
    let d = g.pending().unwrap();
    let DecisionKind::Turn { moves, .. } = &d.kind else {
        panic!("{d:?}");
    };
    assert!(
        (1..=4).all(|n| moves.contains(&Move::Coffers(n))),
        "{moves:?}"
    );
    assert!(!moves.contains(&Move::Coffers(5)));
    respond(&mut g, Response::Move(Move::Coffers(3)));
    assert_eq!((g.player(P0).coffers, g.turn().coins), (1, 3));
}

/// Games saved before Coffers and Debt were spent in amounts answered a bare `Coffers` or
/// `PayDebt`: one of each.
#[test]
fn a_saved_bare_pay_debt_is_one_debt() {
    let bare: Response = serde_json::from_str(r#"{"Move":"PayDebt"}"#).unwrap();
    assert_eq!(bare, Response::Move(Move::PayDebt(1)));
    let bare: Response = serde_json::from_str(r#"{"Move":"Coffers"}"#).unwrap();
    assert_eq!(bare, Response::Move(Move::Coffers(1)));
    let now = serde_json::to_string(&Response::Move(Move::PayDebt(3))).unwrap();
    assert_eq!(
        serde_json::from_str::<Response>(&now).unwrap(),
        Response::Move(Move::PayDebt(3))
    );
    let end: Move = serde_json::from_str(r#""EndPhase""#).unwrap();
    assert_eq!(end, Move::EndPhase);
}

#[test]
fn debt_taken_for_a_buy_is_logged_after_the_buy() {
    let mut g = setup(&[Card::Engineer]);
    hand(&mut g, P0, &[]);
    g.start();
    buy(&mut g, Card::Engineer);
    let order = [
        Event::Bought {
            player: P0,
            card: Card::Engineer,
        },
        Event::Counter {
            player: Some(P0),
            pile: None,
            counter: Counter::Debt,
            delta: 4,
        },
        Event::Gained {
            player: P0,
            card: Card::Engineer,
            to: Dest::Discard,
        },
    ];
    assert!(logged_in_order(&g, &order));
}

/// Outside the Buy phase the token moves wait for something to play, except paying Debt at
/// Night, after what reads `$` at the end of the Buy phase.
#[test]
fn token_moves_are_not_offered_where_nothing_can_be_played() {
    let mut g = setup(&[Card::Smithy]);
    hand(&mut g, P0, &[Card::Copper]);
    g.players[0].coffers = 1;
    g.players[0].debt = 1;
    g.start();
    let copper = find(&g, P0, Card::Copper);
    assert_eq!(
        g.pending().unwrap().kind,
        DecisionKind::Turn {
            phase: Phase::Buy,
            moves: vec![Move::Play(copper), Move::Coffers(1), Move::EndPhase]
        }
    );
    play(&mut g, Card::Copper);
    end_phase(&mut g);
    assert_eq!(
        g.pending().unwrap().kind,
        DecisionKind::Turn {
            phase: Phase::Night,
            moves: vec![Move::PayDebt(1), Move::EndPhase]
        }
    );
    respond(&mut g, Response::Move(Move::PayDebt(1)));
    assert_eq!(g.pending().unwrap().player, P1);
    assert_eq!((g.player(P0).coffers, g.player(P0).debt), (1, 0));
}

// ---- Shuffling ----

/// A draw short of cards shuffles first, so it logs the shuffle and then one draw of all
/// its cards.
#[test]
fn a_draw_short_of_cards_logs_the_shuffle_then_one_draw() {
    let mut g = setup(&[Card::Smithy]);
    hand(&mut g, P0, &[Card::Smithy]);
    deck(&mut g, P0, &[Card::Gold]);
    discard(&mut g, P0, &[Card::Copper; 5]);
    g.start();
    play(&mut g, Card::Smithy);
    let drew = |count| Event::Drew { player: P0, count };
    let order = [Event::Shuffled { player: P0 }, drew(3)];
    assert!(logged_in_order(&g, &order));
    assert!(!logged_in_order(&g, &[drew(1)]));
    // Clean-up's discards have no lines of their own.
    while g.turn().player == P0 {
        end_phase(&mut g);
    }
    assert!(!g.log().iter().any(|e| matches!(e, Event::Moved { .. })));
}

/// Resolves a pending Star Chart trigger, picking `card` to go on top of the shuffle.
#[test]
fn cost_reductions_leave_events_and_projects_alone() {
    type Reduce = fn(&mut Game);
    let cases: &[(Card, Reduce)] = &[
        (Card::Bridge, |g| play(g, Card::Bridge)),
        (Card::Highway, |g| play(g, Card::Highway)),
        (Card::Princess, |g| play(g, Card::Princess)),
        (Card::BridgeTroll, |g| play(g, Card::BridgeTroll)),
        (Card::Quarry, |g| play(g, Card::Quarry)),
        (Card::Inventor, |g| {
            play(g, Card::Inventor);
            choose_pile(g, Card::Silver);
        }),
        (Card::Renown, |g| play(g, Card::Renown)),
        (Card::Canal, |g| g.players[0].projects.push(Card::Canal)),
        (Card::FlourishingTrade, |g| {
            g.prophecy = Some((Card::FlourishingTrade, 0));
        }),
    ];
    for &(reducer, reduce) in cases {
        let mut g = setup_with(GameConfig {
            colonies: Some(false),
            shelters: Some(false),
            landscapes: vec![Card::Populate, Card::Citadel],
            ..GameConfig::new(2, vec![Card::Village], 7)
        });
        hand(&mut g, P0, &[reducer]);
        g.start();
        g.turn.coins = 3;
        reduce(&mut g);
        assert!(g.cost(Card::Village).less_than(Cost::coins(3)), "{reducer}");
        assert_eq!(g.cost(Card::Populate), Cost::coins(10), "{reducer}");
        assert_eq!(g.cost(Card::Citadel), Cost::coins(8), "{reducer}");
    }
}

fn star_chart(g: &mut Game, card: Card) {
    assert_eq!(trigger_cards(g)[0], Card::StarChart);
    respond(g, Response::option(Opt::Trigger(0)));
    choose_kinds(g, &[card]);
}

#[test]
fn inn_shuffling_the_deck_opens_the_shuffle_windows() {
    let mut g = setup(&[Card::Inn, Card::Village]);
    g.players[0].projects.push(Card::StarChart);
    hand(&mut g, P0, &[Card::Gold, Card::Gold]);
    deck(&mut g, P0, &[Card::Copper, Card::Estate, Card::Estate]);
    discard(&mut g, P0, &[Card::Village]);
    g.start();
    play(&mut g, Card::Gold);
    play(&mut g, Card::Gold);
    buy(&mut g, Card::Inn);
    choose_kinds(&mut g, &[Card::Village]);
    star_chart(&mut g, Card::Village);
    // Clean-up needs 5 cards from a deck of 4: the discard pile is shuffled under it
    // before anything is drawn.
    assert_eq!(g.player(P0).deck.len(), 7);
    assert!(g.hand(P0).is_empty());
    star_chart(&mut g, Card::Gold);
    assert_eq!(hand_kinds(&g, P0)[0], Card::Village);
}

/// The stop-moving rule: "If a card isn't where the effect would expect it to be, or has
/// moved away from there and then back, it can't move the card. ... Cards in discard
/// piles can be moved even if covered up by other cards; cards on top of a deck can't be
/// moved once covered up." A shuffled card has moved, wherever it ends up (Inn's page),
/// and a card put where it already is has not (Gatekeeper's page).
#[test]
fn a_card_has_stayed_until_it_is_moved_shuffled_or_covered_on_its_deck() {
    use crate::game::Pos;
    let mut g = setup(&[]);
    let [copper, estate] = hand(&mut g, P0, &[Card::Copper, Card::Estate])[..] else {
        panic!()
    };
    let [gold, silver] = deck(&mut g, P0, &[Card::Gold, Card::Silver])[..] else {
        panic!()
    };
    let curse = discard(&mut g, P0, &[Card::Curse])[0];
    g.start();
    let all = [copper, estate, gold, silver, curse];
    let stayed = |g: &Game, since| all.map(|c| g.stayed(c, since));

    let since = g.now();
    // Away and back.
    g.move_card(estate, Zone::Discard(P0), Pos::Top);
    g.move_card(estate, Zone::Hand(P0), Pos::Top);
    assert_eq!(stayed(&g, since), [true, false, true, true, true]);
    // Put where they already are.
    g.move_card(copper, Zone::Hand(P0), Pos::Top);
    g.move_card(gold, Zone::Deck(P0), Pos::Top);
    assert_eq!(stayed(&g, since), [true, false, true, true, true]);
    // Covered up: on a deck that loses the card, in a discard pile it doesn't.
    g.move_card(estate, Zone::Discard(P0), Pos::Top);
    g.move_card(copper, Zone::Deck(P0), Pos::Top);
    assert_eq!(stayed(&g, since), [false, false, false, true, true]);
    // Shuffled.
    g.stack.push(crate::frame::Frame::shuffle_deck(P0));
    g.pending = None;
    g.run(crate::frame::Input::Start);
    assert_eq!(stayed(&g, since), [false, false, false, false, true]);
    assert_eq!(stayed(&g, g.now()), [true; 5]);
}

/// Wiki, Star Chart: the card chosen goes on top of the shuffled cards, under the cards
/// still on the deck, which are drawn first.
#[test]
fn star_chart_puts_its_card_under_the_cards_left_on_the_deck() {
    let mut g = setup(&[Card::Smithy]);
    g.players[0].projects.push(Card::StarChart);
    hand(&mut g, P0, &[Card::Smithy]);
    deck(&mut g, P0, &[Card::Gold, Card::Silver]);
    discard(&mut g, P0, &[Card::Estate, Card::Duchy, Card::Province]);
    g.start();
    play(&mut g, Card::Smithy);
    assert!(g.hand(P0).is_empty());
    star_chart(&mut g, Card::Province);
    assert_eq!(
        hand_kinds(&g, P0),
        [Card::Gold, Card::Silver, Card::Province]
    );
}

#[test]
fn a_way_of_the_chameleon_draw_opens_the_shuffle_windows() {
    let mut g = setup(&[Card::Moneylender]);
    g.landscapes.push(Card::WayOfTheChameleon);
    g.players[0].projects.push(Card::StarChart);
    hand(&mut g, P0, &[Card::Moneylender, Card::Copper]);
    deck(&mut g, P0, &[]);
    discard(
        &mut g,
        P0,
        &[Card::Estate, Card::Gold, Card::Estate, Card::Estate],
    );
    g.start();
    play(&mut g, Card::Moneylender);
    respond(&mut g, Response::option(Opt::Card(Card::WayOfTheChameleon)));
    choose_kinds(&mut g, &[Card::Copper]);
    star_chart(&mut g, Card::Gold);
    assert_eq!(g.turn().coins, 0);
    assert_eq!(hand_kinds(&g, P0), [Card::Gold, Card::Estate, Card::Estate]);
}

#[test]
fn stash_and_star_chart_both_apply_to_one_shuffle() {
    let mut g = setup(&[Card::Smithy, Card::Stash]);
    g.players[0].projects.push(Card::StarChart);
    hand(&mut g, P0, &[Card::Smithy]);
    deck(&mut g, P0, &[]);
    discard(
        &mut g,
        P0,
        &[
            Card::Estate,
            Card::Stash,
            Card::Gold,
            Card::Estate,
            Card::Estate,
        ],
    );
    g.start();
    play(&mut g, Card::Smithy);
    let d = g.pending().unwrap();
    let DecisionKind::Choose { labels, .. } = &d.kind else {
        panic!("expected the trigger order, got {d:?}");
    };
    assert_eq!(labels.len(), 3);
    star_chart(&mut g, Card::Gold);
    respond(&mut g, Response::option(Opt::Trigger(0)));
    // Second from the top, under the Gold.
    respond(&mut g, Response::Number(1));
    assert_eq!(hand_kinds(&g, P0), [Card::Gold, Card::Stash, Card::Estate]);
}

/// +Actions and +Buys are for the turn's player only: a card played on another player's
/// turn gives them to no one.
#[test]
fn actions_and_buys_do_nothing_on_another_players_turn() {
    let check = |card: Card, rest: &[Card], answer: fn(&mut Game)| {
        let mut g = setup(&[Card::Ambassador, Card::Gondola, card]);
        hand(&mut g, P0, &[Card::Ambassador, Card::Gondola]);
        hand(&mut g, P1, &[&[card], rest].concat());
        deck(&mut g, P1, &[Card::Copper; 5]);
        g.start();
        play_on_another_players_turn(&mut g);
        answer(&mut g);
        assert_eq!(kinds(&g, g.in_play(P1)), [card]);
        let turn = g.turn();
        assert_eq!((turn.player, turn.actions, turn.buys), (P0, 0, 1), "{card}");
    };
    check(Card::Pawn, &[], |g| intrigue::modes(g, &[1, 2]));
    check(Card::Squire, &[], |g| {
        respond(g, Response::option(Opt::Mode(1)))
    });
    check(Card::Hamlet, &[Card::Estate, Card::Curse], |g| {
        choose_kinds(g, &[Card::Estate]);
        choose_kinds(g, &[Card::Curse]);
    });
    check(Card::Stables, &[Card::Copper], |g| {
        choose_kinds(g, &[Card::Copper])
    });
}

#[test]
fn an_attack_played_on_another_players_turn_starts_with_the_turn_player() {
    let mut g = setup_with(GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        ..GameConfig::new(3, vec![Card::Witch], 7)
    });
    let curses = g.supply_pile(Card::Curse).unwrap();
    for c in g.pile(curses).cards.clone().into_iter().skip(1) {
        g.move_card(c, Zone::Trash, crate::game::Pos::Top);
    }
    hand(&mut g, P1, &[Card::Witch]);
    g.start();
    play_out_of_turn(&mut g, P1, Card::Witch);
    // The last Curse goes to the player whose turn it is, not the one to P1's left.
    assert_eq!(g.count_owned(P0, Card::Curse), 1);
    assert_eq!(g.count_owned(P2, Card::Curse), 0);
}

/// Non-Attacks too: "each (other) player" goes in turn order from the turn's player.
#[test]
fn effects_on_several_players_start_with_the_turn_player_off_turn() {
    let check = |card: Card, rest: &[Card], answer: fn(&mut Game), first: PlayerId| {
        let mut g = setup_with(GameConfig {
            colonies: Some(false),
            shelters: Some(false),
            ..GameConfig::new(3, vec![card], 7)
        });
        hand(&mut g, P1, &[&[card], rest].concat());
        g.start();
        play_out_of_turn(&mut g, P1, card);
        answer(&mut g);
        assert_eq!(g.pending().unwrap().player, first, "{card}");
    };
    check(Card::Bishop, &[Card::Copper], |_| {}, P0);
    check(Card::Vault, &[Card::Copper], |g| choose(g, &[]), P0);
    check(Card::Duchess, &[], |_| {}, P0);
}

/// Wiki, Reaction: "If another player uses a Reaction, any previous players in turn order
/// get another chance to react (starting with the current player). However, once all
/// players have declined to use a Reaction, no one may use Reactions anymore."
#[test]
fn a_reaction_gives_players_who_declined_another_chance_to_react() {
    let mut g = setup_with(GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        ..GameConfig::new(3, vec![Card::Militia, Card::Moat], 7)
    });
    hand(&mut g, P0, &[Card::Militia]);
    for p in [P1, P2] {
        let coppers = [Card::Copper; 4];
        hand(&mut g, p, &[&[Card::Moat], &coppers[..]].concat());
    }
    g.start();
    play(&mut g, Card::Militia);
    let asked = |g: &Game| {
        let d = g.pending().unwrap();
        (d.player, d.purpose)
    };
    assert_eq!(asked(&g), (P1, Purpose::Trigger));
    no(&mut g);
    assert_eq!(asked(&g), (P2, Purpose::Trigger));
    respond(&mut g, Response::option(Opt::Trigger(0)));
    // P2 revealed a Moat: P1, who declined, may reveal theirs after all.
    assert_eq!(asked(&g), (P1, Purpose::Trigger));
    no(&mut g);
    // Everyone has declined now, and only P1 is affected.
    assert_eq!(asked(&g), (P1, Purpose::Discard));
    choose_kinds(&mut g, &[Card::Copper, Card::Copper]);
    assert_eq!(g.pending().unwrap().player, P0);
    assert_eq!(g.hand(P2).len(), 5);
}

/// "Note that this only applies to Reactions and not other abilities."
#[test]
fn a_reaction_does_not_bring_back_other_declined_abilities() {
    let mut g = setup(&[Card::RoyalSeal, Card::FoolsGold]);
    hand(&mut g, P0, &[Card::RoyalSeal, Card::Gold, Card::Gold]);
    hand(&mut g, P1, &[Card::FoolsGold]);
    g.start();
    for card in [Card::RoyalSeal, Card::Gold, Card::Gold] {
        play(&mut g, card);
    }
    buy(&mut g, Card::Province);
    assert_eq!(trigger_cards(&g), [Card::RoyalSeal]);
    no(&mut g);
    assert_eq!(trigger_cards(&g), [Card::FoolsGold]);
    respond(&mut g, Response::option(Opt::Trigger(0)));
    assert_eq!(deck_kinds(&g, P1)[0], Card::Gold);
    // Royal Seal is no Reaction: P0, who declined it, isn't asked again.
    let d = g.pending().unwrap();
    assert_ne!(d.purpose, Purpose::Trigger, "{d:?}");
}

/// An ability about a Reaction card (Changeling's exchange of a gained Tunnel) is no
/// Reaction: declined, it doesn't come back when another player reacts ...
#[test]
fn a_declined_ability_about_a_gained_reaction_card_is_not_offered_again() {
    let mut g = setup(&[Card::Changeling, Card::Tunnel, Card::BlackCat]);
    hand(&mut g, P0, &[Card::Copper, Card::Copper, Card::Copper]);
    hand(&mut g, P1, &[Card::BlackCat]);
    deck(&mut g, P1, &[Card::Copper, Card::Copper, Card::Copper]);
    g.start();
    for _ in 0..3 {
        play(&mut g, Card::Copper);
    }
    buy(&mut g, Card::Tunnel);
    assert_eq!(trigger_cards(&g), [Card::Changeling]);
    no(&mut g);
    assert_eq!(trigger_cards(&g), [Card::BlackCat]);
    respond(&mut g, Response::option(Opt::Trigger(0)));
    assert_eq!(g.count_owned(P0, Card::Curse), 1);
    let d = g.pending().unwrap();
    assert_ne!((d.player, d.purpose), (P0, Purpose::Trigger), "{d:?}");
}

/// ... and used, it gives no one another chance to react: "once all players have
/// declined to use a Reaction, no one may use Reactions anymore".
#[test]
fn an_ability_about_a_gained_reaction_card_gives_no_second_chance_to_react() {
    let mut g = setup(&[
        Card::Changeling,
        Card::Tunnel,
        Card::Ambassador,
        Card::Falconer,
    ]);
    hand(
        &mut g,
        P0,
        &[Card::Ambassador, Card::Tunnel, Card::Falconer],
    );
    g.start();
    play(&mut g, Card::Ambassador);
    choose_kinds(&mut g, &[Card::Tunnel]);
    choose(&mut g, &[]);
    // P1 gains a Tunnel: P0, whose turn it is, may play Falconer first.
    assert_eq!(g.pending().unwrap().player, P0);
    assert_eq!(trigger_cards(&g), [Card::Falconer]);
    no(&mut g);
    assert_eq!(g.pending().unwrap().player, P1);
    assert_eq!(trigger_cards(&g), [Card::Changeling]);
    respond(&mut g, Response::option(Opt::Trigger(0)));
    assert_eq!(g.count_owned(P1, Card::Changeling), 1);
    let d = g.pending().unwrap();
    assert_ne!((d.player, d.purpose), (P0, Purpose::Trigger), "{d:?}");
}

#[test]
fn the_game_ends_when_provinces_run_out() {
    let mut g = setup(&[Card::Smithy]);
    let provinces = g.supply_pile(Card::Province).unwrap();
    let all = g.pile(provinces).cards.clone();
    for &c in &all[1..] {
        g.move_card(c, Zone::Trash, crate::game::Pos::Top);
    }
    hand(&mut g, P0, &[Card::Gold, Card::Gold, Card::Gold]);
    g.start();
    for _ in 0..3 {
        play(&mut g, Card::Gold);
    }
    buy(&mut g, Card::Province);
    let outcome = g.outcome().expect("game over");
    assert_eq!(outcome.reason, EndReason::ProvincesGone);
    assert_eq!(outcome.winners, [P0]);
}

#[test]
fn a_score_during_a_turn_is_the_score_if_the_game_ended_now() {
    let mut g = setup_with(GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        landscapes: vec![Card::Keep],
        turn_limit: Some(1),
        ..GameConfig::new(2, vec![Card::Militia], 7)
    });
    g.players[0].projects.push(Card::Capitalism);
    let militia = hand(&mut g, P0, &[Card::Militia])[0];
    g.start();
    // Keep: 5 VP for having the most copies of a Treasure, which Militia is only during
    // P0's turns, so it doesn't count.
    assert!(g.is(militia, Types::TREASURE));
    let during = g.score(P0);
    while g.outcome().is_none() {
        end_phase(&mut g);
    }
    assert_eq!(g.outcome().unwrap().scores[0], during);

    // Plateau Shepherds pairs Favors with cards costing $2, which Estates are again once
    // this turn's Bridge is over.
    let mut g = setup_with(GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        landscapes: vec![Card::PlateauShepherds],
        ..GameConfig::new(2, vec![Card::Bridge], 7)
    });
    g.players[0].favors = 1;
    hand(&mut g, P0, &[Card::Bridge, Card::Estate]);
    g.start();
    let before = g.score(P0);
    play(&mut g, Card::Bridge);
    assert_eq!(g.cost(Card::Estate).coins, 1);
    assert_eq!(g.score(P0), before);
}

/// A random game in which every deck also starts with one of each Kingdom card (the top
/// card of each Kingdom pile), two Golds and, if the game has them, two Potions, so the
/// Kingdom cards actually get played.
pub(crate) fn random_game_with_kingdom_decks(config: GameConfig, seed: u64) -> Game {
    let mut g = setup_with(config);
    let mut extra: Vec<Card> = g
        .config()
        .kingdom
        .iter()
        .map(|&k| k.pile_members()[0])
        .collect();
    extra.extend([Card::Gold; 2]);
    if g.supply_pile(Card::Potion).is_some() {
        extra.extend([Card::Potion; 2]);
    }
    for p in 0..g.num_players() {
        for &card in &extra {
            g.create(card, Zone::Deck(PlayerId(p as u8)));
        }
        let mut deck = std::mem::take(&mut g.players[p].deck);
        g.rng_shuffle(&mut deck);
        g.players[p].deck = deck;
    }
    g.start();
    drive_randomly(g, seed)
}

/// Kingdom cards of the implemented sets that later editions removed, which
/// `GameConfig::random` never deals.
fn removed_kingdom_cards() -> Vec<Card> {
    Card::ALL
        .iter()
        .copied()
        .filter(|c| c.def().kingdom && c.def().removed && IMPLEMENTED.contains(&c.set()))
        .collect()
}

/// Kingdoms (and landscapes) dealt from every implemented set, with every player's deck
/// seeded with the Kingdom cards so cross-set interactions actually happen. Up to three
/// Kingdom piles are swapped for removed cards.
#[test]
fn cross_set_games_keep_invariants() {
    let removed = removed_kingdom_cards();
    for seed in 0..fuzz_seeds(100) {
        let mut rng = ChaCha8Rng::seed_from_u64(seed ^ 0xc0ffee);
        let players = rng.random_range(2..=6);
        let mut config = GameConfig::random(players, IMPLEMENTED, seed);
        for i in 0..rng.random_range(0..=3) {
            let card = *removed.choose(&mut rng).unwrap();
            if !config.kingdom.contains(&card) {
                config.kingdom[i] = card;
            }
        }
        config.turn_limit = Some(60);
        let g = random_game_with_kingdom_decks(config, seed);
        if std::env::var("FUZZ_STATS").is_ok() {
            let plays = g
                .log()
                .iter()
                .filter(|e| matches!(e, Event::Played { .. }))
                .count();
            let turns: u32 = g.outcome().unwrap().turns.iter().sum();
            eprintln!(
                "seed {seed}: {turns} turns, {plays} plays, {:?}",
                g.outcome().unwrap().reason
            );
        }
    }
}

fn public_table(g: &Game, v: PlayerId) -> String {
    let mut out = String::new();
    for p in 0..g.num_players() {
        let p = PlayerId(p as u8);
        let pl = g.player(p);
        out += &format!(
            "{p}: deck {} hand {} discard {} top {:?}\n",
            pl.deck.len(),
            pl.hand.len(),
            pl.discard.len(),
            pl.discard.last().map(|&c| g.card(c)),
        );
        if p == v {
            out += &format!("{:?}\n", hand_kinds(g, p));
        }
    }
    out
}

#[test]
fn gain_prompts_name_the_card_after_it_is_covered() {
    let mut g = setup(&[Card::Hoard, Card::RoyalSeal]);
    hand(
        &mut g,
        P0,
        &[Card::Hoard, Card::RoyalSeal, Card::Gold, Card::Gold],
    );
    g.start();
    for card in [Card::Hoard, Card::RoyalSeal, Card::Gold, Card::Gold] {
        play(&mut g, card);
    }
    buy(&mut g, Card::Province);
    assert_eq!(purpose(&g), Purpose::Trigger);
    assert!(
        trigger_question(&g).starts_with("You gain Province"),
        "{}",
        trigger_question(&g)
    );
    let hoard = trigger_cards(&g)
        .iter()
        .position(|&c| c == Card::Hoard)
        .unwrap();
    respond(&mut g, Response::option(Opt::Trigger(hoard as u16)));
    // Royal Seal for the Gold.
    assert!(
        trigger_question(&g).starts_with("You gain Gold"),
        "{}",
        trigger_question(&g)
    );
    respond(&mut g, Response::option(Opt::No));
    // Royal Seal for the Province, now under the Gold.
    assert_eq!(trigger_cards(&g), [Card::RoyalSeal]);
    assert!(
        trigger_question(&g).starts_with("You gain Province"),
        "{}",
        trigger_question(&g)
    );
}

#[test]
fn gain_reaction_prompts_name_cards_gained_to_another_hand() {
    let mut g = setup(&[Card::BlackCat, Card::Artisan]);
    hand(&mut g, P0, &[Card::Artisan, Card::Copper]);
    hand(&mut g, P1, &[Card::BlackCat]);
    g.start();
    play(&mut g, Card::Artisan);
    choose_pile(&mut g, Card::Duchy);
    assert!(logged_in_order(
        &g,
        &[Event::Gained {
            player: P0,
            card: Card::Duchy,
            to: Dest::Hand
        }]
    ));
    assert_eq!(g.pending().unwrap().player, P1);
    assert_eq!(
        trigger_question(&g),
        "P1 gains Duchy: you may use this ability"
    );
}

#[test]
fn discard_trigger_labels_name_every_card_discarded_together() {
    let mut g = setup(&[Card::Trail, Card::Tunnel, Card::Militia]);
    hand(&mut g, P0, &[Card::Militia]);
    hand(
        &mut g,
        P1,
        &[
            Card::Tunnel,
            Card::Trail,
            Card::Copper,
            Card::Copper,
            Card::Copper,
        ],
    );
    deck(&mut g, P1, &[Card::Silver; 3]);
    g.start();
    play(&mut g, Card::Militia);
    choose_kinds(&mut g, &[Card::Tunnel, Card::Trail]);
    let labels = trigger_labels(&g);
    assert!(labels[0].ends_with("[You discard Tunnel]"), "{labels:?}");
    assert!(labels[1].ends_with("[You discard Trail]"), "{labels:?}");
}

fn trigger_question(g: &Game) -> String {
    g.pending().unwrap().question.clone().unwrap_or_default()
}

/// A trigger's label without whose lasting effect it is ("P2's Gatekeeper").
pub(crate) fn unowned(label: &str) -> &str {
    match label.split_once("'s ") {
        Some((who, rest)) if who.starts_with('P') && who[1..].parse::<u8>().is_ok() => rest,
        _ => label,
    }
}

fn trigger_labels(g: &Game) -> Vec<String> {
    match &g.pending().unwrap().kind {
        DecisionKind::Choose { labels, .. } => labels.clone(),
        k => panic!("expected a Choose decision, got {k:?}"),
    }
}

#[test]
fn lasting_attack_headers_name_the_attacker() {
    for (attack, played) in [
        (Card::SwampHag, None),
        (Card::HauntedWoods, None),
        (Card::Gatekeeper, None),
        (Card::Frigate, Some(Card::Village)),
        (Card::Corsair, Some(Card::Silver)),
        (Card::Enchantress, Some(Card::Village)),
        (Card::Highwayman, Some(Card::Silver)),
    ] {
        let mut g = setup(&[attack, Card::Village]);
        hand(&mut g, P0, &[attack]);
        hand(&mut g, P1, &[played.unwrap_or(Card::Copper); 6]);
        deck(&mut g, P0, &[Card::Copper; 10]);
        deck(&mut g, P1, &[Card::Copper; 10]);
        g.start();
        play(&mut g, attack);
        while g.pending().unwrap().player == P0 {
            end_phase(&mut g);
        }
        let before = g.log().len();
        if let Some(card) = played {
            play(&mut g, card);
        } else {
            buy(&mut g, Card::Copper);
        }
        // Optional/order questions need no answer: a header is emitted at its first effect.
        if g.pending().unwrap().purpose == Purpose::TopDeck {
            let cards = candidates(&g);
            choose(&mut g, &cards);
        }
        if g.pending().unwrap().purpose == Purpose::Discard {
            let cards = candidates(&g);
            let min = match &g.pending().unwrap().kind {
                DecisionKind::Cards { min, .. } => *min,
                _ => unreachable!(),
            };
            choose(&mut g, &cards[..min]);
        }
        let headers: Vec<_> = g.log()[before..]
            .iter()
            .take_while(|e| !matches!(e, Event::TurnStart { .. }))
            .filter_map(|e| match e {
                Event::Resolved { player, card } if *card == attack => Some(*player),
                _ => None,
            })
            .collect();
        assert_eq!(headers, [P0], "{attack}: {:?}", &g.log()[before..]);
    }
}

#[test]
fn ownerless_moves_keep_their_actor_until_the_log_is_flushed() {
    let mut g = setup(&[Card::Village]);
    g.start();
    let id = g.pile_top(g.supply_pile(Card::Village).unwrap()).unwrap();
    g.log_actor(Some(P1));
    g.move_card(id, Zone::Trash, crate::game::Pos::Top);
    g.log_actor(Some(P0));
    g.sync_log(None);
    assert_eq!(
        g.log().last(),
        Some(&moved(
            P1,
            g.home_pile(Card::Village).map(Zone::Pile).unwrap(),
            Zone::Trash,
            &[Card::Village],
            1
        ))
    );
}
