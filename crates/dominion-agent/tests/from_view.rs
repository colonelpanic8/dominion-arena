use dominion_agent::{
    AgentDecision, AgentOption, AgentView, Answer, DecisionGroup, FromViewError, Table,
};
use dominion_engine::{Card, GameConfig, PlayerId, Set};
use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use std::collections::BTreeSet;

fn normalize_view(mut v: AgentView) -> AgentView {
    v.since_last_decision.clear();
    if let Some(d) = &mut v.decision {
        d.id.clear();
    }
    v
}

fn option_sigs(d: &AgentDecision) -> BTreeSet<(String, Option<String>, Option<String>)> {
    d.options
        .iter()
        .map(|o| (o.action.clone(), o.card.clone(), o.zone.clone()))
        .collect()
}

fn pick_random_answer(view: &AgentView, rng: &mut ChaCha8Rng) -> Answer {
    use rand::Rng;
    let d = view.decision.as_ref().expect("open decision");
    if d.name_any {
        let pick = d
            .options
            .first()
            .and_then(|o| o.card.clone())
            .unwrap_or_else(|| "Copper".into());
        return Answer::name(d.id.clone(), pick);
    }
    let min = d.min.unwrap_or(0) as usize;
    let max = d.max.unwrap_or(1) as usize;
    if d.kind == "turn" {
        let i = rng.random_range(0..d.options.len());
        return Answer::indices(d.id.clone(), vec![d.options[i].index]);
    }
    let count = if min == max {
        min
    } else {
        rng.random_range(min..=max.min(d.options.len()))
    };
    let mut indices: Vec<u32> = d.options.iter().map(|o| o.index).collect();
    // Deterministic shuffle subset.
    for i in (1..indices.len()).rev() {
        let j = rng.random_range(0..=i);
        indices.swap(i, j);
    }
    indices.truncate(count);
    Answer::indices(d.id.clone(), indices)
}

fn verify_reconstruction(view: &AgentView, seat: PlayerId, rng: &mut ChaCha8Rng) {
    let mut r0 = ChaCha8Rng::seed_from_u64(rng.next_u64_val());
    let mut r1 = ChaCha8Rng::seed_from_u64(rng.next_u64_val());
    let mut t0 = Table::from_view(view, &mut r0).expect("from_view world 0");
    let t1 = Table::from_view(view, &mut r1).expect("from_view world 1");

    assert_eq!(t0.deciding(), Some(seat));
    assert_eq!(t1.deciding(), Some(seat));

    // All sampled worlds must produce the EXACT same searcher view (critical for MCTS root key).
    let v0 = normalize_view(t0.view_from(seat, t0.game().log().len()));
    let v1 = normalize_view(t1.view_from(seat, t1.game().log().len()));
    assert_eq!(
        v0, v1,
        "two sampled worlds produced different searcher views"
    );

    // Core public & private view fields must match the real view.
    assert_eq!(v0.turn.player, view.turn.player);
    assert_eq!(v0.turn.phase, view.turn.phase);
    assert_eq!(v0.turn.actions, view.turn.actions);
    assert_eq!(v0.turn.buys, view.turn.buys);
    assert_eq!(v0.turn.coins, view.turn.coins);
    assert_eq!(v0.turn.potions, view.turn.potions);

    let y0 = v0.you.as_ref().unwrap();
    let yr = view.you.as_ref().unwrap();
    assert_eq!(y0.hand, yr.hand);
    assert_eq!(y0.in_play, yr.in_play);
    assert_eq!(y0.deck.count, yr.deck.count);
    assert_eq!(y0.deck.known, yr.deck.known);
    assert_eq!(y0.discard, yr.discard);
    assert_eq!(y0.owned, yr.owned);
    assert_eq!(y0.tokens, yr.tokens);
    assert_eq!(y0.vp, yr.vp);

    for (o0, or) in v0.opponents.iter().zip(&view.opponents) {
        assert_eq!(o0.hand.count, or.hand.count);
        assert_eq!(o0.deck.count, or.deck.count);
        assert_eq!(o0.discard.count, or.discard.count);
        assert_eq!(o0.in_play, or.in_play);
        assert_eq!(o0.owned, or.owned);
        assert_eq!(o0.tokens, or.tokens);
        assert_eq!(o0.vp, or.vp);
    }

    assert_eq!(v0.trash, view.trash);
    assert_eq!(v0.supply.len(), view.supply.len());
    for (p0, pr) in v0.supply.iter().zip(&view.supply) {
        assert_eq!(p0.card, pr.card);
        assert_eq!(p0.count, pr.count);
        assert_eq!(p0.top, pr.top);
        assert_eq!(p0.cost, pr.cost);
        assert_eq!(p0.tokens, pr.tokens);
        assert_eq!(p0.traits, pr.traits);
    }

    // Offered decision options must match.
    let d0 = v0.decision.as_ref().unwrap();
    let dr = view.decision.as_ref().unwrap();
    assert_eq!(d0.kind, dr.kind);
    assert_eq!(d0.phase, dr.phase);
    assert_eq!(
        option_sigs(d0),
        option_sigs(dr),
        "reconstructed options diverged from real options"
    );

    // Step the reconstructed table forward several decisions to ensure Knowledge & Game
    // invariants hold during MCTS playouts.
    for _ in 0..8 {
        let Some(decider) = t0.deciding() else {
            break;
        };
        let dv = t0.view_from(decider, t0.game().log().len());
        let ans = pick_random_answer(&dv, &mut r0);
        t0.answer(decider, &ans)
            .expect("playing forward in reconstructed table");
    }
}

trait NextU64 {
    fn next_u64_val(&mut self) -> u64;
}
impl NextU64 for ChaCha8Rng {
    fn next_u64_val(&mut self) -> u64 {
        use rand::RngCore;
        self.next_u64()
    }
}

#[test]
fn round_trip_base_games_every_turn_decision() {
    let mut rng = ChaCha8Rng::seed_from_u64(42);
    let mut checked = 0usize;
    let mut skipped_non_turn = 0usize;

    for seed in 1..=8u64 {
        let mut config = GameConfig::random(2, &[Set::Base], seed);
        config.turn_limit = Some(16);
        let mut table = Table::new(
            format!("base-{seed}"),
            config,
            vec!["P0".into(), "P1".into()],
        )
        .unwrap();

        while let Some(seat) = table.deciding() {
            let view = table.view_from(seat, table.game().log().len());
            let d = view.decision.as_ref().unwrap();
            if d.kind == "turn" {
                verify_reconstruction(&view, seat, &mut rng);
                checked += 1;
            } else {
                let err = Table::from_view(&view, &mut rng).unwrap_err();
                assert!(
                    matches!(err, FromViewError::NotTurnDecision),
                    "expected NotTurnDecision at non-turn decision, got {err}"
                );
                skipped_non_turn += 1;
            }
            let ans = pick_random_answer(&view, &mut rng);
            table.answer(seat, &ans).unwrap();
        }
    }

    assert!(checked > 100, "checked only {checked} turn decisions");
    assert!(skipped_non_turn > 0, "expected some non-turn decisions");
}

#[test]
fn round_trip_mixed_expansion_games() {
    let mut rng = ChaCha8Rng::seed_from_u64(99);
    let sets = [
        Set::Base,
        Set::Intrigue,
        Set::Seaside,
        Set::Prosperity,
        Set::Hinterlands,
        Set::DarkAges,
        Set::Empires,
        Set::Renaissance,
        Set::Menagerie,
        Set::Plunder,
    ];
    let mut succeeded = 0usize;
    let mut unsupported = 0usize;

    for seed in 100..115u64 {
        let mut config = GameConfig::random(2, &sets, seed);
        config.turn_limit = Some(14);
        let mut table = Table::new(
            format!("mix-{seed}"),
            config,
            vec!["P0".into(), "P1".into()],
        )
        .unwrap();

        while let Some(seat) = table.deciding() {
            let view = table.view_from(seat, table.game().log().len());
            let d = view.decision.as_ref().unwrap();
            if d.kind == "turn" {
                match Table::from_view(&view, &mut ChaCha8Rng::seed_from_u64(seed * 997)) {
                    Ok(_) => {
                        verify_reconstruction(&view, seat, &mut rng);
                        succeeded += 1;
                    }
                    Err(FromViewError::Unsupported(_)) => {
                        unsupported += 1;
                    }
                    Err(other) => panic!("unexpected error on seed {seed}: {other}"),
                }
            }
            let ans = pick_random_answer(&view, &mut rng);
            table.answer(seat, &ans).unwrap();
        }
    }

    assert!(
        succeeded > 80,
        "expected most mixed-expansion turn decisions to reconstruct (succeeded={succeeded}, unsupported={unsupported})"
    );
}

#[test]
fn reconstructs_official_style_multi_group_buy_and_action_views() {
    let config = GameConfig::new(
        2,
        vec![
            Card::Village,
            Card::Smithy,
            Card::Market,
            Card::Cellar,
            Card::Militia,
            Card::Moat,
            Card::Laboratory,
            Card::Workshop,
            Card::Remodel,
            Card::Chapel,
        ],
        7,
    );
    let table = Table::new("official-sim", config, vec!["Sol".into(), "Opp".into()]).unwrap();
    let seat = table.deciding().unwrap();
    let mut view = table.view_from(seat, 0);

    // Mutate the Arena Buy-phase view into a dominion.games-style multi-group Buy decision:
    // turn.phase = None, decision.phase = None, decision.kind = "choose", purpose = "either",
    // group 0 = buyable cards + End Buys, group 1 = playable treasures, group 2 = Autoplay Treasures.
    view.turn.phase = None;
    view.decision = Some(AgentDecision {
        id: "q1".into(),
        player: Some(seat.0),
        prompt: "You may buy cards Answer from one alternative only: (a) options 0-2; (b) options 3-4; (c) options 5-5.".into(),
        kind: "choose".into(),
        purpose: "either".into(),
        source: None,
        phase: None,
        ordered: false,
        name_any: false,
        min: None,
        max: None,
        groups: vec![
            DecisionGroup {
                group: 0,
                kind: "cards".into(),
                prompt: "Buy a card".into(),
                min: 0,
                max: 1,
            },
            DecisionGroup {
                group: 1,
                kind: "cards".into(),
                prompt: "Play Treasures".into(),
                min: 0,
                max: 1,
            },
            DecisionGroup {
                group: 2,
                kind: "choose".into(),
                prompt: "Autoplay".into(),
                min: 0,
                max: 1,
            },
        ],
        options: vec![
            AgentOption {
                index: 0,
                group: 0,
                action: "buy".into(),
                label: "Buy Copper".into(),
                card: Some("Copper".into()),
                zone: Some("supply".into()),
                cost: None,
                value: None,
                player: None,
            },
            AgentOption {
                index: 1,
                group: 0,
                action: "end-phase".into(),
                label: "End Buys".into(),
                card: None,
                zone: None,
                cost: None,
                value: None,
                player: None,
            },
            AgentOption {
                index: 2,
                group: 1,
                action: "play".into(),
                label: "Play Copper".into(),
                card: Some("Copper".into()),
                zone: Some("hand".into()),
                cost: None,
                value: None,
                player: None,
            },
            AgentOption {
                index: 3,
                group: 2,
                action: "select".into(),
                label: "Autoplay Treasures".into(),
                card: None,
                zone: None,
                cost: None,
                value: None,
                player: None,
            },
        ],
    });

    let mut rng = ChaCha8Rng::seed_from_u64(123);
    let reconstructed = Table::from_view(&view, &mut rng).expect("official Buy view");
    let rv = reconstructed.view_from(seat, 0);
    assert_eq!(rv.turn.phase.as_deref(), Some("buy"));
    let rd = rv.decision.as_ref().unwrap();
    assert_eq!(rd.kind, "turn");
    assert_eq!(rd.phase.as_deref(), Some("buy"));
    // Because treasures were offered, `bought` must be false so engine offers playing Copper.
    assert!(
        rd.options
            .iter()
            .any(|o| o.action == "play" && o.card.as_deref() == Some("Copper"))
    );
    assert!(
        rd.options
            .iter()
            .any(|o| o.action == "buy" && o.card.as_deref() == Some("Copper"))
    );
}
