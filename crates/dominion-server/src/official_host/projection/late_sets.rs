//! Allies, Plunder and Rising Sun: random games with copies of each admitted card dealt
//! into every starting deck. Every decision projects for every seat, and every wire answer
//! offered to the decider resolves to a response the engine accepts.
//! `LATE_SETS_CARDS=<names>` checks other cards; `LATE_SETS_REPORT=1` prints instead of failing.
use super::*;
use dominion_engine::{DecisionKind, Game, GameConfig, KnownCards, Move, Opt, Response, Set};
use dominion_online::questions::{Question, QuestionElements, QuestionKind};
use std::panic::{AssertUnwindSafe, catch_unwind};

const FILLER: &[Card] = &[
    Card::Village,
    Card::Smithy,
    Card::Market,
    Card::Cellar,
    Card::Militia,
    Card::Moat,
    Card::Laboratory,
    Card::Festival,
    Card::Workshop,
    Card::Remodel,
];

fn catalog() -> &'static WireCatalog {
    static C: std::sync::OnceLock<WireCatalog> = std::sync::OnceLock::new();
    C.get_or_init(super::tests::catalog)
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

fn update(game: &Game, seat: u8, index: i32) -> Result<ProjectedUpdate, ProjectionError> {
    let n = game.num_players();
    let names: Vec<_> = (0..n).map(|i| format!("Seat{}", i + 1)).collect();
    let context = HostGameContext {
        wire_ids: WireIdentity {
            game_id: 100,
            table_id: 31,
            player_ids: (0..n).map(|i| 1000 + (i as i32) * 13).collect(),
        },
        table_details: transport::TableDetails {
            table_id: 31,
            host_id: 1000,
            players: (0..n)
                .map(|i| transport::NamedId {
                    id: 1000 + (i as i32) * 13,
                    name: names[i].clone(),
                })
                .collect(),
            ready: vec![true; n],
            bots: vec![],
            spectators: vec![],
            reconnecting: vec![],
            rules: vec![],
            division: String::new(),
            match_games: vec![],
            match_score: None,
            tournament: None,
        },
        viewer_role: ViewerRole::Player(usize::from(seat)),
        table_options: dominion_protocol::lobby::TableSpec {
            timed: false,
            rated: false,
            ..Default::default()
        },
    };
    project(
        hub::SeatObservation {
            clock: None,
            view: game.view(PlayerId(seat)),
            known: &KnownCards::default(),
            names: &names,
            decision_id: game.pending().map(|_| "late-sets"),
            deciding: game.pending().map(|d| d.player),
            version: index as u64,
            undos: 0,
            outcome: game.outcome(),
            ended: None,
        },
        &context,
        catalog(),
        ProjectionRequest {
            question_index: index,
            reconnect: false,
            epoch: 19,
        },
    )
}

/// Leaf choices of a question: each element alone, the empty answer where it is allowed,
/// the largest selection and every rotation of a minimal one.
fn answers(q: &Question) -> Vec<Vec<i32>> {
    match &q.kind {
        QuestionKind::Complex(children) => children
            .iter()
            .enumerate()
            .flat_map(|(i, q)| {
                answers(q)
                    .into_iter()
                    .map(move |a| std::iter::once(i as i32).chain(a).collect())
            })
            .collect(),
        QuestionKind::Choice {
            min, max, elements, ..
        } => {
            let len = elements.len() as i32;
            let mut a = vec![];
            if *min == 0 {
                a.push(vec![]);
            }
            if *min <= 1 && *max >= 1 {
                a.extend((0..len).map(|i| vec![i]));
            }
            if *max > 1 {
                a.push((0..(*max).min(len)).rev().collect());
            }
            if *min > 1 {
                for offset in 0..len {
                    a.push((0..*min).map(|i| (offset + i) % len).collect());
                }
            }
            a
        }
        QuestionKind::Number { min, max, .. } => vec![vec![*min], vec![*max]],
        QuestionKind::Name => vec![vec![2]],
        _ => vec![],
    }
}

/// Deals copies of `card` in place of some of each player's starting Coppers.
fn deal(game: Game, card: Card) -> Game {
    let mut state = serde_json::to_value(&game).unwrap();
    let copper = serde_json::to_value(Card::Copper).unwrap();
    let with = serde_json::to_value(card).unwrap();
    for p in 0..game.num_players() {
        let mut changed = 0;
        for zone in ["hand", "deck"] {
            let ids: Vec<usize> = state["players"][p][zone]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as usize)
                .collect();
            for id in ids {
                if changed < 3 && state["cards"][id] == copper {
                    state["cards"][id] = with.clone();
                    changed += 1;
                }
            }
        }
    }
    serde_json::from_value(state).unwrap()
}

fn game_for(card: Card, seed: u64) -> Option<Game> {
    let mut kingdom: Vec<Card> = FILLER.to_vec();
    let pile = card.def().pile.filter(|p| p.def().kingdom);
    if let Some(pile) = pile.or(card.def().kingdom.then_some(card)) {
        kingdom.truncate(9);
        kingdom.push(pile);
    }
    // A Prophecy comes into effect once Omens take its Suns; Loot comes from its pile.
    if card.kind() == dominion_engine::Kind::Prophecy {
        kingdom.truncate(9);
        kingdom.push(Card::TeaHouse);
    }
    if card.is(dominion_engine::Types::LOOT) {
        kingdom.truncate(9);
        kingdom.push(Card::SackOfLoot);
    }
    // A Liaison's pile brings an Ally; a fixed one, not whichever setup would pick.
    let liaison = kingdom.iter().any(|&k| {
        Card::ALL
            .iter()
            .any(|c| (*c == k || c.def().pile == Some(k)) && c.is(dominion_engine::Types::LIAISON))
    });
    let mut cfg = GameConfig::new(2, kingdom, 5000 + seed);
    cfg.colonies = Some(false);
    cfg.shelters = Some(false);
    if liaison && card.kind() != dominion_engine::Kind::Ally {
        cfg.landscapes.push(Card::LeagueOfBankers);
    }
    if card.kind().is_landscape() {
        cfg.landscapes.push(card);
    }
    let game = Game::new(cfg).ok()?;
    Some(match card.kind() {
        dominion_engine::Kind::Card => deal(game, card),
        dominion_engine::Kind::Prophecy => deal(game, Card::TeaHouse),
        _ => game,
    })
}

fn respond_for(game: &Game, card: Card, rng: &mut Rng) -> Option<Response> {
    // A Prophecy comes into effect as its Omens are played.
    let card = match card.kind() {
        dominion_engine::Kind::Prophecy => Card::TeaHouse,
        _ => card,
    };
    let d = game.pending()?;
    let DecisionKind::Turn { moves, .. } = &d.kind else {
        return None;
    };
    let preferred: Vec<_> = moves
        .iter()
        .filter(|m| match m {
            Move::Play(id) => game.card(*id) == card,
            Move::BuyLandscape(l) => *l == card,
            _ => false,
        })
        .collect();
    if !preferred.is_empty() && rng.below(4) != 0 {
        return Some(Response::Move(*preferred[rng.below(preferred.len())]));
    }
    let others: Vec<_> = moves.iter().filter(|m| **m != Move::EndPhase).collect();
    Some(if others.is_empty() || rng.below(4) == 0 {
        Response::Move(Move::EndPhase)
    } else {
        Response::Move(*others[rng.below(others.len())])
    })
}

/// Plays `seeds` games and returns every refusal.
fn check(card: Card, seeds: u64) -> Vec<String> {
    let mut errors = std::collections::BTreeSet::new();
    for seed in 0..seeds {
        let Some(game) = game_for(card, seed) else {
            errors.insert("setup".into());
            continue;
        };
        play_on(game, card, &mut Rng(seed * 7919 + 101), 200, &mut errors);
    }
    errors.into_iter().collect()
}

/// Plays `steps` decisions of `game` on, projecting each for every seat and answering
/// with a random wire answer, and keeps every refusal.
fn play_on(
    mut game: Game,
    card: Card,
    rng: &mut Rng,
    steps: i32,
    errors: &mut std::collections::BTreeSet<String>,
) {
    for step in 0..steps {
        let Some(d) = game.pending() else { break };
        let view = game.view(d.player);
        // A table trashed down to nothing can play turns forever without a question.
        if view
            .players()
            .any(|p| p.hand_size() + p.deck_size() + p.discard_size() + p.in_play().len() < 5)
        {
            break;
        }
        let decider = d.player.0;
        let mut question = None;
        for seat in 0..game.num_players() as u8 {
            match catch_unwind(AssertUnwindSafe(|| update(&game, seat, step + 1))) {
                Ok(Ok(u)) if seat == decider => question = u.question,
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    errors.insert(format!("{:?} {:?}: {e}", d.source, d.purpose));
                }
                Err(_) => {
                    errors.insert("projection panicked".into());
                }
            }
        }
        let mut answers_offered = vec![];
        if let Some(q) = &question {
            for a in answers(&q.wire) {
                match q.answer_at(19, q.wire.index, &a) {
                    Ok(r) => match super::tests::apply(&mut game.clone(), &r) {
                        Ok(()) => answers_offered.push(r),
                        Err(e) => {
                            errors.insert(format!("{:?} {:?} {a:?}: {e}", d.source, d.purpose));
                        }
                    },
                    Err(e) => {
                        errors.insert(format!("{:?} {:?} {a:?}: {e:?}", d.source, d.purpose));
                    }
                }
            }
        }
        let answer = respond_for(&game, card, rng).map(Into::into).or_else(|| {
            (!answers_offered.is_empty())
                .then(|| answers_offered.swap_remove(rng.below(answers_offered.len())))
        });
        let Some(answer) = answer else { break };
        if super::tests::apply(&mut game, &answer).is_err() {
            break;
        }
    }
}

fn late_set(card: Card) -> bool {
    matches!(card.set(), Set::Allies | Set::Plunder | Set::RisingSun)
}

#[test]
fn allies_plunder_and_rising_sun_admitted_cards_project_and_resolve() {
    let only: Option<Vec<String>> = std::env::var("LATE_SETS_CARDS")
        .ok()
        .map(|s| s.split(',').map(|x| x.trim().to_lowercase()).collect());
    let seeds = std::env::var("LATE_SETS_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);
    let report = std::env::var("LATE_SETS_REPORT").is_ok();
    let cards: Vec<Card> = Card::ALL
        .iter()
        .copied()
        .filter(|&c| late_set(c) && c.kind() != dominion_engine::Kind::Randomizer)
        .filter(|&c| match &only {
            Some(only) => only.contains(&c.name().to_lowercase()),
            None => super::super::questions::semantics::set_requirements(c).is_some(),
        })
        .collect();
    let mut failures = vec![];
    for card in cards {
        let errors = check(card, seeds);
        if report {
            eprintln!("{}: {errors:?}", card.name());
        } else if !errors.is_empty() {
            failures.push(format!("{}: {errors:?}", card.name()));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The first position in a random game with `card` dealt where `found` holds.
fn first(card: Card, found: impl Fn(&Game) -> bool) -> Game {
    try_first(card, found).unwrap_or_else(|| panic!("no position found for {}", card.name()))
}

fn try_first(card: Card, found: impl Fn(&Game) -> bool) -> Option<Game> {
    for seed in 0..40 {
        let Some(mut game) = game_for(card, seed) else {
            continue;
        };
        let mut rng = Rng(seed * 104729 + 7);
        for step in 0..300 {
            if found(&game) {
                return Some(game);
            }
            let Some(d) = game.pending() else { break };
            let answer = respond_for(&game, card, &mut rng)
                .map(Into::into)
                .or_else(|| {
                    let q = update(&game, d.player.0, step + 1).ok()?.question?;
                    let mut options: Vec<_> = answers(&q.wire)
                        .into_iter()
                        .filter_map(|a| q.answer_at(19, q.wire.index, &a).ok())
                        .collect();
                    (!options.is_empty()).then(|| options.swap_remove(rng.below(options.len())))
                });
            if answer.is_none_or(|a| super::tests::apply(&mut game, &a).is_err()) {
                break;
            }
        }
    }
    None
}

fn question(game: &Game) -> (ProjectedUpdate, Question) {
    let seat = game.pending().unwrap().player.0;
    let u = update(game, seat, 1).unwrap();
    let q = u.question.as_ref().unwrap().wire.clone();
    (u, q)
}

fn pending(game: &Game, source: Card) -> bool {
    game.pending()
        .is_some_and(|d| d.source == Some(source) && matches!(d.kind, DecisionKind::Choose { .. }))
}

fn resolve(u: &ProjectedUpdate, values: &[i32]) -> Response {
    let q = u.question.as_ref().unwrap();
    q.resolve_at(19, q.wire.index, values).unwrap()
}

#[test]
fn a_shadow_card_in_the_deck_shows_there_and_its_play_resolves() {
    let in_deck = |g: &Game, id| matches!(g.zone(id), dominion_engine::Zone::Deck(_));
    let game = first(Card::Fishmonger, |g| {
        g.pending().is_some_and(|d| match &d.kind {
            DecisionKind::Turn { moves, .. } => moves
                .iter()
                .any(|m| matches!(m, Move::Play(id) if in_deck(g, *id))),
            _ => false,
        })
    });
    let d = game.pending().unwrap();
    let DecisionKind::Turn { moves, .. } = &d.kind else {
        unreachable!()
    };
    let played = moves
        .iter()
        .find(|m| matches!(m, Move::Play(id) if in_deck(&game, *id)))
        .copied()
        .unwrap();
    let (u, q) = question(&game);
    let fishmonger = catalog().card(Card::Fishmonger).unwrap();
    let deck = u
        .snapshot
        .state
        .zones
        .iter()
        .find(|z| z.kind == super::zone::DRAW && z.owner == i32::from(d.player.0))
        .unwrap();
    let shown: Vec<i32> = deck
        .cards
        .iter()
        .copied()
        .filter(|&id| id >= 0 && u.snapshot.state.cards[id as usize].card_name == fishmonger)
        .collect();
    assert!(
        !shown.is_empty(),
        "the deck shows its playable Shadow cards"
    );
    // The PLAY choice offers it; picking it plays that card from the deck.
    let path = |q: &Question| -> Option<Vec<i32>> {
        let pick = |elements: &QuestionElements| match elements {
            QuestionElements::Cards(ids) => ids.iter().position(|id| shown.contains(id)),
            _ => None,
        };
        match &q.kind {
            QuestionKind::Choice { elements, .. } => pick(elements).map(|i| vec![i as i32]),
            QuestionKind::Complex(children) => children.iter().enumerate().find_map(|(c, q)| {
                let QuestionKind::Choice { elements, .. } = &q.kind else {
                    return None;
                };
                pick(elements).map(|i| vec![c as i32, i as i32])
            }),
            _ => None,
        }
    };
    let response = resolve(&u, &path(&q).unwrap());
    let Response::Move(Move::Play(id)) = response else {
        panic!("{response:?}")
    };
    assert!(in_deck(&game, id) && game.card(id) == Card::Fishmonger);
    assert!(matches!(played, Move::Play(p) if game.card(p) == Card::Fishmonger));
}

#[test]
fn rotating_a_split_pile_offers_its_top_card_or_dont_rotate() {
    let game = first(Card::TownCrier, |g| {
        pending(g, Card::TownCrier)
            && g.pending().unwrap().purpose == dominion_engine::Purpose::Other
    });
    let (u, q) = question(&game);
    let top = u
        .snapshot
        .state
        .zones
        .iter()
        .find(|z| z.owner == -1 && z.pile_name == catalog().card(Card::Townsfolk).unwrap())
        .and_then(|z| z.cards.last().copied())
        .unwrap();
    let QuestionKind::Choice {
        elements, decline, ..
    } = &q.kind
    else {
        panic!("{q:?}")
    };
    assert_eq!(elements, &QuestionElements::Cards(vec![top]));
    assert_eq!(
        *decline,
        catalog().symbol("DeclineButtonIds", "DONT_ROTATE").unwrap()
    );
    assert_eq!(resolve(&u, &[0]), Response::option(Opt::Yes));
    assert_eq!(resolve(&u, &[]), Response::option(Opt::No));
}

#[test]
fn gang_of_pickpockets_asks_spend_a_favor_or_continue_as_buttons() {
    let game = first(Card::GangOfPickpockets, |g| {
        pending(g, Card::GangOfPickpockets)
    });
    let (u, q) = question(&game);
    let QuestionKind::Complex(children) = &q.kind else {
        panic!("{q:?}")
    };
    let buttons: Vec<i32> = children
        .iter()
        .map(|c| match &c.kind {
            QuestionKind::Choice { decline, .. } => *decline,
            _ => panic!("{c:?}"),
        })
        .collect();
    let symbol = |s| catalog().symbol("DeclineButtonIds", s).unwrap();
    assert_eq!(buttons, vec![symbol("SPEND_FAVOR"), symbol("CONTINUE")]);
    assert_eq!(resolve(&u, &[0]), Response::option(Opt::Yes));
    assert_eq!(resolve(&u, &[1]), Response::option(Opt::No));
}

#[test]
fn inherited_offers_starting_cards_by_name() {
    let game = first(Card::Inherited, |g| pending(g, Card::Inherited));
    let (u, q) = question(&game);
    let DecisionKind::Choose { options, .. } = &game.pending().unwrap().kind else {
        unreachable!()
    };
    let QuestionKind::Choice { elements, .. } = &q.kind else {
        panic!("{q:?}")
    };
    let names: Vec<i32> = options
        .iter()
        .map(|o| match o {
            Opt::Card(c) => catalog().card(*c).unwrap(),
            _ => panic!("{o:?}"),
        })
        .collect();
    assert_eq!(elements, &QuestionElements::Names(names));
    for (i, &o) in options.iter().enumerate() {
        assert_eq!(resolve(&u, &[i as i32]), Response::option(o));
    }
}

#[test]
fn bauble_topdeck_ability_names_the_gained_card() {
    let game = first(Card::Bauble, |g| {
        g.pending()
            .is_some_and(|d| d.purpose == dominion_engine::Purpose::Trigger)
            && g.view(g.pending().unwrap().player)
                .pending_triggers()
                .iter()
                .any(|t| t.card == Card::Bauble)
    });
    let (_, q) = question(&game);
    let QuestionKind::Choice {
        elements: QuestionElements::Abilities(abilities),
        ..
    } = &q.kind
    else {
        panic!("{q:?}")
    };
    let topdeck = catalog()
        .symbol("AbilityNames", "TOPDECK_REACTION")
        .unwrap();
    let ability = abilities.iter().find(|a| a.name == topdeck).unwrap();
    assert_eq!(ability.description_type, 2);
    assert!(matches!(
        ability.arguments.as_slice(),
        [dominion_online::questions::LogArgument::CardNames(names)] if names.len() == 1
    ));
}

#[test]
fn every_admitted_card_has_its_catalog_symbols() {
    let report = super::super::profile::coverage_report(catalog());
    let gaps: Vec<_> = report
        .cards
        .iter()
        .filter(|c| {
            c.semantic_mapped && ["Allies", "Plunder", "RisingSun"].contains(&c.set.as_str())
        })
        .flat_map(|c| c.gaps.iter().map(|g| g.to_string()))
        .collect();
    assert!(gaps.is_empty(), "{gaps:#?}");
}

#[test]
fn scrounge_trashes_the_card_picked_with_its_choice() {
    let game = first(Card::Scrounge, |g| pending(g, Card::Scrounge));
    let (u, q) = question(&game);
    let symbol = |s| catalog().symbol("QuestionIds", s).unwrap();
    let me = game.pending().unwrap().player;
    // The trash is the first branch, or the whole question beside "Don't trash".
    let (values, trash) = match &q.kind {
        QuestionKind::Complex(children) => (vec![0, 0], &children[0]),
        _ => (vec![0], &q),
    };
    assert_eq!(
        trash.description.story.question_id,
        symbol("SCROUNGE_MAY_TRASH")
    );
    let plan = u.question.as_ref().unwrap();
    let answer = plan.answer_at(19, plan.wire.index, &values).unwrap();
    assert_eq!(answer.first, Response::option(Opt::Mode(0)));
    let mut next = game.clone();
    super::tests::apply(&mut next, &answer).unwrap();
    let Response::Cards(trashed) = &answer.then[0].response else {
        panic!("the card picked");
    };
    assert!(game.hand(me).contains(&trashed[0]));
    assert!(next.trash().contains(&trashed[0]));
}

/// Each Prophecy once its Suns are gone and it is in effect: every decision after that
/// projects and resolves.
#[test]
fn every_prophecy_in_effect_projects_and_resolves() {
    for &prophecy in Card::ALL {
        if prophecy.kind() != dominion_engine::Kind::Prophecy || prophecy.def().unimplemented {
            continue;
        }
        let active = |g: &Game| {
            g.pending().is_some_and(|d| {
                matches!(d.kind, DecisionKind::Turn { .. })
                    && g.view(d.player)
                        .prophecy()
                        .is_some_and(|(_, suns)| suns == 0)
            })
        };
        let game = try_first(prophecy, active)
            .unwrap_or_else(|| panic!("{prophecy} never came into effect"));
        let mut errors = std::collections::BTreeSet::new();
        play_on(game, prophecy, &mut Rng(17), 150, &mut errors);
        assert!(errors.is_empty(), "{prophecy}: {errors:?}");
    }
}

#[test]
fn asceticism_asks_the_cards_it_pays_for() {
    let game = first(Card::Asceticism, |g| {
        g.pending().is_some_and(|d| {
            d.source == Some(Card::Asceticism) && matches!(d.kind, DecisionKind::Number { .. })
        })
    });
    let (u, q) = question(&game);
    let symbol = |t, s| catalog().symbol(t, s).unwrap();
    assert_eq!(
        q.description.story.question_id,
        symbol("QuestionIds", "ASCETICISM")
    );
    assert_eq!(
        q.description.question_type,
        symbol("QuestionTypes", "TRASH")
    );
    let QuestionKind::Choice { min: 0, max, .. } = q.kind else {
        panic!("{q:?}");
    };
    let plan = u.question.as_ref().unwrap();
    let none = plan.answer_at(19, plan.wire.index, &[]).unwrap();
    assert_eq!(none.first, Response::Number(0));
    let values: Vec<i32> = (0..max).collect();
    let all = plan.answer_at(19, plan.wire.index, &values).unwrap();
    assert_eq!(all.first, Response::Number(max));
    let mut next = game.clone();
    super::tests::apply(&mut next, &all).unwrap();
    assert_eq!(next.trash().len(), game.trash().len() + max as usize);
}
