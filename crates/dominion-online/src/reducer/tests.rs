use super::*;
use crate::catalog::CardInfo;
use crate::questions::{QuestionDescription, QuestionKind};

fn catalog() -> Arc<Catalog> {
    let cards = [
        ("BACK", "Back", vec![]),
        ("COPPER", "Copper", vec!["Treasure"]),
        ("VILLAGE", "Village", vec!["Action"]),
        ("GOLD", "Gold", vec!["Treasure"]),
    ]
    .into_iter()
    .map(|(key, name, types)| CardInfo {
        key: key.into(),
        name: name.into(),
        cost: view::Cost {
            coins: 0,
            potions: 0,
            debt: 0,
        },
        types: types.into_iter().map(str::to_string).collect(),
        kingdom: name == "Village",
    })
    .collect();
    Arc::new(Catalog {
        cards,
        enums: BTreeMap::from([("Types".into(), vec!["ACTION".into(), "TREASURE".into()])]),
        labels: BTreeMap::new(),
        texts: BTreeMap::new(),
        productions: BTreeMap::new(),
    })
}
fn snapshot() -> model::Snapshot {
    let player = |id| model::Player {
        player_id: id,
        card_frequencies: vec![],
        reminders: vec![],
        bought_projects: vec![],
    };
    let zone = |index, kind, owner, cards| model::Zone {
        index,
        kind,
        pile_name: if kind == 4 { 2 } else { 0 },
        owner,
        cards,
        created_by: -1,
        attached_trait: 0,
        is_visible: true,
    };
    let cards = [1, 2, 3, 1, 3, 2, 1, 2]
        .into_iter()
        .enumerate()
        .map(|(id, name)| model::Card {
            id: id as i32,
            card_name: name,
            pile_name: name,
        })
        .collect();
    model::Snapshot {
        reconnect: false,
        game_id: 123,
        state: model::GameState {
            players: vec![player(42), player(99)],
            card_names: vec![1, 2, 3],
            pile_names: vec![1, 2, 3],
            card_counts: vec![3, 3, 2],
            cards,
            zones: vec![
                zone(0, 0, 0, vec![0]),
                zone(1, 1, 0, vec![1, 2]),
                zone(2, 2, 0, vec![3]),
                zone(3, 8, 0, vec![]),
                zone(10, 0, 1, vec![4]),
                zone(11, 1, 1, vec![5]),
                zone(12, 2, 1, vec![6]),
                zone(13, 8, 1, vec![]),
                zone(20, 4, -1, vec![7]),
                zone(30, 23, 0, vec![]),
            ],
            pile_markers: vec![],
            tokens: vec![],
            counters: vec![],
            turn: model::TurnDescription {
                owner_id: 0,
                turn_number: 1,
                turn_type: 0,
                controller_id: 0,
            },
            cost_reduction: model::CostReduction {
                generic: 0,
                by_type: vec![],
                by_card: vec![],
                cost_override: vec![],
            },
            temporary_effects: model::TemporaryEffects {
                renames: vec![],
                behaviour_changes: vec![],
                image_changes: vec![],
                card_type_changes: vec![],
            },
            associations: vec![],
            card_statuses: vec![],
        },
        autoplay_settings: vec![],
        table_options: model::TableOptions {
            players_see_spectator_chat: false,
            timer_settings: model::TimerSettings {
                settings: vec![],
                force_resign: false,
                preset: 4,
            },
        },
        events: vec![],
    }
}
fn reducer() -> Reducer {
    let mut r = Reducer::new(catalog(), 42);
    r.replace(snapshot()).unwrap();
    r
}
fn movement(from: i32, to: i32, before: Vec<i32>, after: Vec<i32>) -> model::Event {
    model::Event::CardMove(model::CardMove {
        from_zone: from,
        to_zone: to,
        before,
        after,
        movement_type: 1,
        animation_class: 5,
    })
}
fn question() -> Question {
    let story = Story {
        question_id: 0,
        arguments: vec![],
        context: None,
    };
    Question {
        index: 7,
        description: QuestionDescription {
            question_type: 11,
            association: -1,
            story: story.clone(),
            short_story: story,
        },
        kind: QuestionKind::Number {
            min: 0,
            max: 2,
            default: 0,
            decline: -1,
        },
    }
}
fn decision_id(r: &Reducer) -> String {
    r.view().unwrap().decision.unwrap().id
}

#[test]
fn initial_snapshot_hides_allocated_hand_and_deck_names() {
    let r = reducer();
    let v = r.view().unwrap();
    let you = v.you.as_ref().unwrap();
    assert_eq!(you.hand.known, BTreeMap::from([("Copper".into(), 1)]));
    assert_eq!((you.deck.count, you.deck.unknown), (2, 2));
    assert!(you.deck.known.is_empty());
    assert_eq!(
        (v.opponents[0].hand.count, v.opponents[0].hand.unknown),
        (1, 1)
    );
    assert_eq!(
        (v.opponents[0].deck.count, v.opponents[0].deck.unknown),
        (1, 1)
    );
    assert!(!serde_json::to_string(&v).unwrap().contains("Gold"));
}

#[test]
fn projects_public_setup_set_asides_from_zones_and_riverboats_association() {
    let mut catalog = catalog();
    let catalog_cards = &mut Arc::get_mut(&mut catalog).unwrap().cards;
    for (key, name, kind) in [
        ("DRUID", "Druid", "Action"),
        ("WAY_OF_THE_MOUSE", "Way of the Mouse", "Way"),
        ("RIVERBOAT", "Riverboat", "Action"),
        ("LABORATORY", "Laboratory", "Action"),
        ("THE_FIELDS_GIFT", "The Field's Gift", "Boon"),
        ("THE_SKYS_GIFT", "The Sky's Gift", "Boon"),
        ("THE_WINDS_GIFT", "The Wind's Gift", "Boon"),
    ] {
        catalog_cards.push(CardInfo {
            key: key.into(),
            name: name.into(),
            cost: view::Cost::default(),
            types: vec![kind.into()],
            kingdom: kind == "Action",
        });
    }
    let mut snapshot = snapshot();
    let mut allocate = |name: &str| {
        let id = snapshot.state.cards.len() as i32;
        let name = catalog.ordinal(name).unwrap();
        snapshot.state.cards.push(model::Card {
            id,
            card_name: name,
            pile_name: name,
        });
        id
    };
    let riverboat = allocate("Riverboat");
    let laboratory = allocate("Laboratory");
    let boons = ["The Field's Gift", "The Sky's Gift", "The Wind's Gift"].map(&mut allocate);
    let mut add_zone = |kind, pile_name, cards| {
        snapshot.state.zones.push(model::Zone {
            index: 40 + kind,
            kind,
            pile_name,
            owner: -1,
            cards,
            created_by: -1,
            attached_trait: 0,
            is_visible: kind != THE_BOX,
        });
    };
    add_zone(4, catalog.ordinal("Riverboat").unwrap(), vec![riverboat]);
    add_zone(
        DRUID_BOONS,
        catalog.ordinal("Druid").unwrap(),
        boons.to_vec(),
    );
    add_zone(
        MOUSE_CARD,
        catalog.ordinal("Way of the Mouse").unwrap(),
        vec![7],
    );
    add_zone(THE_BOX, 0, vec![laboratory]);
    // The Mouse's card is a single copy, separate from the normal Village pile.
    snapshot.state.zones.retain(|z| z.index != 20);
    snapshot.state.associations.extend([
        model::Association {
            card: laboratory,
            linked_cards: vec![riverboat],
        },
        model::Association {
            card: 1, // Allocated in a player's draw pile.
            linked_cards: vec![riverboat],
        },
    ]);
    for player_id in [42, 99, -1] {
        let mut r = Reducer::new(catalog.clone(), player_id);
        r.replace(snapshot.clone()).unwrap();
        let v = r.view().unwrap();
        assert!(v.non_supply.is_empty());
        let set_asides: Vec<_> = v
            .notes
            .iter()
            .filter(|n| n.setup == Some(view::SetupRole::SetAside))
            .map(|n| (n.source.as_str(), n.card.as_deref().unwrap()))
            .collect();
        assert_eq!(
            set_asides,
            [
                ("Druid", "The Field's Gift"),
                ("Druid", "The Sky's Gift"),
                ("Druid", "The Wind's Gift"),
                ("Way of the Mouse", "Village"),
                ("Riverboat", "Laboratory"),
            ]
        );
    }
}
#[test]
fn hidden_catalog_identity_is_unavailable_to_question_projection() {
    let r = reducer();
    assert_eq!(QuestionContext::card_name(&r, 0), Some("Copper".into()));
    assert_eq!(QuestionContext::card_name(&r, 2), None);
    assert_eq!(QuestionContext::card_name(&r, 4), None);
}
#[test]
fn reveal_anonymous_movement_and_shuffle_preserve_only_earned_knowledge() {
    let mut r = reducer();
    r.apply(model::Event::Inspection(model::Inspection {
        player: 0,
        cards: vec![2],
        from_zone: 1,
        to_zone: -1,
        is_public: false,
        linked_to_question: false,
    }))
    .unwrap();
    assert_eq!(
        r.view().unwrap().you.unwrap().deck.known,
        BTreeMap::from([("Gold".into(), 1)])
    );
    r.apply(movement(0, 1, vec![0], vec![-1])).unwrap();
    let you = r.view().unwrap().you.unwrap();
    assert_eq!(you.hand.count, 0);
    assert_eq!(you.deck.count, 3);
    assert_eq!(
        you.deck.known,
        BTreeMap::from([("Copper".into(), 1), ("Gold".into(), 1)])
    );
    r.apply(model::Event::Shuffle(model::Shuffle {
        owner: 0,
        include_discard: true,
    }))
    .unwrap();
    let you = r.view().unwrap().you.unwrap();
    assert_eq!(you.discard.count, 0);
    assert_eq!(you.deck.count, 4);
    assert!(!you.deck.order_known);
    assert_eq!(
        you.deck.known,
        BTreeMap::from([("Copper".into(), 2), ("Gold".into(), 1)])
    );
    r.apply(movement(1, 0, vec![-1], vec![-1])).unwrap();
    let you = r.view().unwrap().you.unwrap();
    assert_eq!(you.hand.count, 1);
    assert_eq!(you.hand.unknown, 1);
    assert_eq!(you.deck.count, 3);
    assert_eq!(you.deck.known, BTreeMap::from([("Copper".into(), 1)]));
    assert_eq!(you.owned.known.get("Gold"), Some(&1));
}
#[test]
fn snapshot_replacement_invalidates_answers_and_replay_is_deterministic() {
    let mut r = reducer();
    r.ask(question()).unwrap();
    let id = decision_id(&r);
    let old_epoch = r.epoch;
    r.apply(movement(0, 3, vec![0], vec![0])).unwrap();
    r.replace(snapshot()).unwrap();
    assert_eq!(r.epoch, old_epoch + 1);
    assert!(r.view().unwrap().decision.is_none());
    assert!(r.answer(&view::Answer::indices(id, vec![0]), None).is_err());
    let events = [
        movement(0, 3, vec![0], vec![0]),
        movement(1, 0, vec![-1], vec![2]),
        model::Event::Shuffle(model::Shuffle {
            owner: 0,
            include_discard: true,
        }),
    ];
    for event in &events {
        r.apply(event.clone()).unwrap();
    }
    let expected = serde_json::to_value(r.view().unwrap()).unwrap();
    r.replace(snapshot()).unwrap();
    for event in events {
        r.apply(event).unwrap();
    }
    assert_eq!(serde_json::to_value(r.view().unwrap()).unwrap(), expected);
}
#[test]
fn answers_reject_stale_ids_and_are_consumed_once() {
    let mut r = reducer();
    r.ask(question()).unwrap();
    let old = decision_id(&r);
    r.ask(question()).unwrap();
    let current = decision_id(&r);
    assert_ne!(old, current);
    assert!(
        r.answer(&view::Answer::indices(old, vec![0]), None)
            .is_err()
    );
    assert_eq!(
        r.answer(&view::Answer::indices(current.clone(), vec![1]), None)
            .unwrap(),
        (7, vec![1])
    );
    assert!(
        r.answer(&view::Answer::indices(current, vec![1]), None)
            .is_err()
    );
}
#[test]
fn malformed_batch_does_not_commit_earlier_moves_and_invalidates_question() {
    let mut r = reducer();
    r.ask(question()).unwrap();
    let before = r.view().unwrap();
    let state = serde_json::to_value(r.state().unwrap()).unwrap();
    let epoch = r.epoch;
    assert!(r.apply(movement(0, 3, vec![0, 999], vec![0, 999])).is_err());
    assert_eq!(serde_json::to_value(r.state().unwrap()).unwrap(), state);
    let after = r.view().unwrap();
    assert_eq!(after.you, before.you);
    assert_eq!(after.opponents, before.opponents);
    assert_eq!(after.supply, before.supply);
    assert_eq!(r.epoch, epoch + 1);
    assert!(after.decision.is_none());
}

#[test]
fn shuffle_forgets_observed_copy_identity_but_preserves_composition() {
    let mut r = reducer();
    r.apply(movement(0, 1, vec![0], vec![0])).unwrap();
    assert_eq!(QuestionContext::card_name(&r, 0), Some("Copper".into()));
    r.apply(model::Event::Shuffle(model::Shuffle {
        owner: 0,
        include_discard: false,
    }))
    .unwrap();
    let you = r.view().unwrap().you.unwrap();
    assert_eq!(you.deck.known.get("Copper"), Some(&1));
    assert_eq!(QuestionContext::card_name(&r, 0), None);
    assert_eq!(QuestionContext::card_zone(&r, 0), None);
}

#[test]
fn projected_snapshot_and_question_follow_shared_schema() {
    let schema: serde_json::Value = serde_json::from_str(include_str!(
        "../../../dominion-agent/protocol/agent-view.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let mut reducer = Reducer::new(catalog(), 42);
    reducer.replace(snapshot()).unwrap();
    let value = serde_json::to_value(reducer.view().unwrap()).unwrap();
    let errors: Vec<_> = validator
        .iter_errors(&value)
        .map(|e| e.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    sound(&reducer);
}

/// The reducer's view and table extras keep the conventions every producer keeps.
fn sound(r: &Reducer) {
    let (view, table) = (r.view().unwrap(), r.table().unwrap());
    let wrong = view::contract::violations(&view, Some(&table));
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn zones_go_by_the_names_every_view_uses() {
    let mut snap = snapshot();
    let mut zone = |index, kind, cards: Vec<i32>| {
        snap.state.zones.push(model::Zone {
            index,
            kind,
            pile_name: 0,
            owner: 0,
            cards,
            created_by: -1,
            attached_trait: 0,
            is_visible: true,
        })
    };
    // A Tavern mat, two set-aside zones, cards revealed, and an empty hidden window.
    zone(40, 10, vec![]);
    zone(41, 24, vec![]);
    zone(42, 26, vec![]);
    zone(43, 23, vec![]);
    zone(44, 9, vec![]);
    let mut r = Reducer::new(catalog(), 42);
    r.replace(snap).unwrap();
    r.apply(movement(0, 41, vec![0], vec![0])).unwrap();
    r.apply(movement(2, 42, vec![3], vec![3])).unwrap();
    r.apply(movement(1, 43, vec![-1], vec![1])).unwrap();
    let you = r.view().unwrap().you.unwrap();
    let zones: Vec<_> = you
        .other_zones
        .iter()
        .map(|(key, z)| (key.as_str(), z.count))
        .collect();
    assert_eq!(zones, [("looking", 1), ("setAside", 2)]);
    sound(&r);
}

#[test]
fn deck_reorder_accepts_anonymous_members_without_revealing_allocations() {
    let mut reducer = Reducer::new(catalog(), 42);
    reducer.replace(snapshot()).unwrap();
    reducer
        .apply(model::Event::PileReorder(model::PileReorder {
            pile: 1,
            cards: vec![-1, -1],
        }))
        .unwrap();
    let deck = reducer.view().unwrap().you.unwrap().deck;
    assert_eq!(deck.count, 2);
    assert_eq!(deck.unknown, 2);
    assert!(deck.known.is_empty());
}

#[test]
fn shared_boon_and_hex_pile_status_does_not_move_a_card_twice() {
    for discard_kind in [15, 16] {
        let mut snap = snapshot();
        for (id, name) in [(8, 2), (9, 3)] {
            snap.state.cards.push(model::Card {
                id,
                card_name: name,
                pile_name: name,
            });
        }
        for (index, kind, cards) in [(40, 13, vec![-1, -1]), (41, discard_kind, vec![])] {
            snap.state.zones.push(model::Zone {
                index,
                kind,
                owner: -1,
                pile_name: 0,
                cards,
                created_by: -1,
                attached_trait: 0,
                is_visible: true,
            });
        }
        let mut r = Reducer::new(catalog(), 42);
        r.replace(snap).unwrap();
        let status = |draw_size, discard_size, top_card_id| {
            model::Event::PilesStatus(model::PilesStatus {
                draw_index: 40,
                draw_size,
                discard_index: 41,
                discard_size,
                top_card_id,
            })
        };
        for (id, draw, discarded, previous_top) in [(8, 1, 0, -2), (9, 0, 1, 8)] {
            r.apply(status(draw, discarded, previous_top)).unwrap();
            r.apply(movement(40, 30, vec![id], vec![id])).unwrap();
            assert_eq!(r.zones[&40].count, draw as u32);
            r.apply(status(draw, discarded + 1, id)).unwrap();
            r.apply(movement(30, 41, vec![id], vec![id])).unwrap();
            assert_eq!(r.zones[&41].count, (discarded + 1) as u32);
        }
        r.apply(status(2, 0, -2)).unwrap();
        assert_eq!(r.zones[&41].count, 0);
        assert_eq!(r.zones[&40].known, BTreeMap::from([(2, 1), (3, 1)]));
        assert!(r.zones[&40].exact.is_empty());
        r.apply(status(1, 0, -2)).unwrap();
        r.apply(movement(40, 30, vec![9], vec![9])).unwrap();
        assert_eq!(r.zones[&40].count, 1);
    }
}

#[test]
fn a_pile_named_for_no_card_is_face_down_until_a_card_of_it_is_shown() {
    let mut catalog = (*catalog()).clone();
    let mut loot = catalog.cards[0].clone();
    (loot.key, loot.name) = ("LOOT_PILE".into(), "Loot".into());
    catalog.cards.push(loot);
    let mut snap = snapshot();
    snap.state.cards.push(model::Card {
        id: 8,
        card_name: 3,
        pile_name: 4,
    });
    snap.state.zones.push(model::Zone {
        index: 40,
        kind: 32,
        owner: -1,
        pile_name: 4,
        cards: vec![-1, -1],
        created_by: -1,
        attached_trait: 0,
        is_visible: true,
    });
    let mut r = Reducer::new(Arc::new(catalog), 42);
    r.replace(snap.clone()).unwrap();
    let pile = r.view().unwrap().non_supply.remove(0);
    assert!(pile.hidden);
    assert_eq!((pile.top, pile.cost), (None, None));
    // dominion.games' server names the next Loot.
    snap.state.zones.last_mut().unwrap().cards = vec![-1, 8];
    r.replace(snap).unwrap();
    let pile = r.view().unwrap().non_supply.remove(0);
    assert!(!pile.hidden && pile.cost.is_some());
    assert_eq!(
        (pile.card.as_str(), pile.top.as_deref()),
        ("Loot", Some("Gold"))
    );
}

#[test]
fn absent_pile_top_sentinels_are_not_card_identities() {
    let mut reducer = Reducer::new(catalog(), 42);
    reducer.replace(snapshot()).unwrap();
    reducer
        .apply(model::Event::PilesStatus(model::PilesStatus {
            draw_index: 1,
            draw_size: 2,
            discard_index: 2,
            discard_size: 0,
            top_card_id: -2,
        }))
        .unwrap();
    assert_eq!(reducer.view().unwrap().you.unwrap().discard.count, 0);
}

#[test]
fn controlled_turn_reveals_only_the_controlled_hand_and_not_its_deck() {
    let mut s = snapshot();
    s.state.turn.owner_id = 1;
    s.state.turn.controller_id = 0;
    let mut r = Reducer::new(catalog(), 42);
    r.replace(s).unwrap();
    let v = r.view().unwrap();
    assert!(v.turn.your_turn);
    assert_eq!(v.opponents[0].hand.known.get("Gold"), Some(&1));
    assert_eq!(v.opponents[0].deck.unknown, 1);
    assert_eq!(r.card_name(5), None);
}
#[test]
fn visible_auxiliary_state_is_projected_and_associations_are_no_notes() {
    let mut r = reducer();
    r.apply(model::Event::BehaviourChange(model::BehaviourChange {
        id: 0,
        card_name: 2,
    }))
    .unwrap();
    r.apply(model::Event::ImageChange(model::ImageChange {
        id: 0,
        card_name: 3,
    }))
    .unwrap();
    r.apply(model::Event::Association(model::Association {
        card: 0,
        linked_cards: vec![4, 3],
    }))
    .unwrap();
    r.state.as_mut().unwrap().tokens.push(model::Token {
        kind: 0,
        owner: 0,
        zone: 20,
        is_flipped: false,
    });
    r.state.as_mut().unwrap().counters.push(model::Counter {
        index: 0,
        kind: 9,
        owner: -1,
        value: 2,
        zone: 20,
        card: -1,
        is_visible: true,
    });
    r.state.as_mut().unwrap().counters.push(model::Counter {
        index: 1,
        kind: 14,
        owner: -1,
        value: 1,
        zone: 20,
        card: -1,
        is_visible: true,
    });
    r.state
        .as_mut()
        .unwrap()
        .card_statuses
        .push(model::CardStatus {
            card: 0,
            stays_out: true,
            played_card_lists: vec![],
            set_aside_card_lists: vec![vec![3, 4]],
            properties: vec![],
        });
    let v = r.view().unwrap();
    assert_eq!(v.supply[0].tokens.embargo, 2);
    assert_eq!(v.supply[0].tokens.blockade, 1);
    assert!(v.counters.is_empty());
    assert_eq!(v.supply[0].tokens.players.len(), 1);
    assert_eq!(v.lasting[0].cards, vec!["Copper"]);
    let sources: Vec<&str> = v.notes.iter().map(|n| n.source.as_str()).collect();
    assert_eq!(sources, ["Uses Village abilities"]);
    assert_eq!(r.state().unwrap().temporary_effects.image_changes.len(), 1);
}

#[test]
fn another_players_private_inspection_moves_anonymously() {
    let mut r = reducer();
    r.state.as_mut().unwrap().zones.push(model::Zone {
        index: 40,
        kind: 24,
        pile_name: 0,
        owner: 1,
        cards: vec![],
        created_by: -1,
        attached_trait: 0,
        is_visible: true,
    });
    r.zones.insert(40, KnowledgeZone::default());
    r.apply(model::Event::Inspection(model::Inspection {
        player: 1,
        cards: vec![5],
        from_zone: 11,
        to_zone: 40,
        is_public: false,
        linked_to_question: false,
    }))
    .unwrap();
    assert_eq!(r.zone_view(40).unwrap().unknown, 1);
    assert_eq!(r.card_name(5), None);
}

#[test]
fn upstream_placeholder_dialects_render_player_names_and_amounts_without_reparsing_names() {
    let mut r = reducer();
    r.names.insert(42, "PLAYER1".into());
    let args = vec![
        LogArgument::Player(0),
        LogArgument::Number(3),
        LogArgument::Amount {
            coins: 4,
            potions: 0,
            debt: 0,
        },
    ];
    assert_eq!(
        r.render_template(
            "Pass to PLAYER0; NUMBER1 CARDS1; AMOUNT2; Argument1.".into(),
            &args
        )
        .unwrap(),
        "Pass to PLAYER1; 3 3; $4, 0 Potions, 0 Debt; 3."
    );
}

#[test]
fn log_entries_carry_turns_players_and_entry_names() {
    let mut r = reducer();
    Arc::make_mut(&mut r.catalog).enums.extend([
        (
            "LogEntryNames".to_string(),
            vec!["NEW_TURN".to_string(), "BUY_AND_GAIN".to_string()],
        ),
        (
            "ExtraTurnTypes".to_string(),
            vec!["REGULAR".into(), "BETWEEN".into(), "VILLAGE".into()],
        ),
    ]);
    Arc::make_mut(&mut r.catalog).labels.insert(
        "LogEntryNames".into(),
        vec![
            Some("Argument0".into()),
            Some("Argument0 buys and gains Argument1.".into()),
        ],
    );
    r.names.insert(99, "Bo".into());
    let turn = |kind| model::LogEntry::Named {
        name: 0,
        depth: 0,
        arguments: vec![LogArgument::Turn {
            owner: 1,
            number: 3,
            kind,
            controller: 1,
        }],
    };
    let entry = r.log_entry(4, &turn(0)).unwrap();
    assert_eq!(entry.turn_number(), Some(3));
    assert_eq!(r.log_entry(5, &turn(2)).unwrap().turn_number(), Some(3));
    assert_eq!(
        (
            entry.seq,
            entry.kind.as_str(),
            entry.player,
            entry.card,
            entry.text.as_str()
        ),
        (4, "turn-start", Some(1), None, "Bo starts turn 3")
    );
    assert_eq!(
        r.log_entry(5, &turn(2)).unwrap().card.as_deref(),
        Some("Village")
    );
    assert_eq!(r.log_entry(6, &turn(1)).unwrap().kind, "between-turns");
    let gain = r
        .log_entry(
            7,
            &model::LogEntry::Named {
                name: 1,
                depth: 1,
                arguments: vec![
                    LogArgument::Player(1),
                    LogArgument::CardNames(vec![crate::questions::CardFrequency {
                        name: 3,
                        frequency: 1,
                    }]),
                ],
            },
        )
        .unwrap();
    assert_eq!(
        (
            gain.kind.as_str(),
            gain.player,
            gain.card.as_deref(),
            gain.text.as_str()
        ),
        (
            "official-buy-and-gain",
            Some(1),
            Some("Gold"),
            "Bo buys and gains 1 Gold."
        )
    );
}

#[test]
fn an_unreadable_log_entry_is_left_out_and_the_game_goes_on() {
    let mut r = reducer();
    let catalog = Arc::make_mut(&mut r.catalog);
    catalog
        .enums
        .insert("LogEntryNames".into(), vec!["DRAW".into()]);
    catalog.labels.insert(
        "LogEntryNames".into(),
        vec![Some("Argument0 draws Argument1.".into())],
    );
    r.ask(question()).unwrap();
    let id = decision_id(&r);
    let draw = model::LogEntry::Named {
        name: 0,
        depth: 0,
        arguments: vec![
            LogArgument::Player(1),
            LogArgument::CardNames(vec![crate::questions::CardFrequency {
                name: 0,
                frequency: 1,
            }]),
        ],
    };
    let unknown = model::LogEntry::Named {
        name: 1,
        depth: 0,
        arguments: vec![LogArgument::Zone(77)],
    };
    let unread = r
        .log(&model::LogChange {
            start_index: 3,
            entries: vec![draw.clone(), unknown, draw],
        })
        .unwrap();
    assert_eq!(unread, vec![4]);
    assert_eq!(r.logs.iter().map(|l| l.seq).collect::<Vec<_>>(), [3, 5]);
    assert_eq!(decision_id(&r), id);
    r.apply(movement(10, 13, vec![-1], vec![4])).unwrap();
    assert_eq!(r.view().unwrap().opponents[0].hand.count, 0);
}

#[test]
fn log_entries_name_unseen_cards_by_their_back_and_leave_out_missing_arguments() {
    let r = reducer();
    // Card 0 is in our hand, card 1 in our deck.
    assert_eq!(
        r.render_template(
            "Argument0 and Argument1; Argument2.".into(),
            &[LogArgument::Card(0), LogArgument::Card(1)]
        )
        .unwrap(),
        "Copper and Back; ."
    );
}

#[test]
fn adventures_tokens_and_piles_go_by_their_names() {
    let mut r = reducer();
    let token = |kind, owner| model::Token {
        kind,
        owner,
        zone: 20,
        is_flipped: false,
    };
    r.state.as_mut().unwrap().tokens = vec![token(1, 0), token(0, 1)];
    let tokens = &r.view().unwrap().supply[0].tokens.players;
    assert_eq!(
        tokens.iter().map(|t| t.token.as_str()).collect::<Vec<_>>(),
        ["+buy", "+action"]
    );
    // A log's token is an index into the table's tokens, not a kind.
    assert_eq!(
        r.render_argument(&LogArgument::Token(1)).as_deref(),
        Some("+Action token")
    );
    assert_eq!(
        r.render_argument(&LogArgument::Zone(20)).as_deref(),
        Some("Village")
    );
    let mut q = question();
    q.kind = QuestionKind::Choice {
        min: 1,
        max: 1,
        elements: crate::questions::QuestionElements::Zones(vec![20]),
        decline: -1,
        defaults: vec![],
        affected: vec![],
    };
    r.ask(q).unwrap();
    let d = r.view().unwrap().decision.unwrap();
    assert_eq!(
        (d.options[0].action.as_str(), d.options[0].card.as_deref()),
        ("pile", Some("Village"))
    );
}

#[test]
fn a_piles_types_are_its_top_cards_with_their_changes() {
    let types = |r: &Reducer| r.view().unwrap().supply[0].types.clone();
    let change = |added, removed| {
        model::Event::ChangeCardTypes(model::ChangeCardTypes {
            cards: vec![7],
            added,
            removed,
        })
    };
    let mut r = reducer();
    assert_eq!(types(&r), ["Action"]);
    r.apply(change(vec![1], vec![])).unwrap();
    assert_eq!(types(&r), ["Action", "Treasure"]);
    r.apply(change(vec![], vec![1])).unwrap();
    assert_eq!(types(&r), ["Action"]);

    let mut snapshot = snapshot();
    snapshot.state.temporary_effects.card_type_changes = vec![model::CardTypeChange {
        id: 7,
        added: vec![1],
    }];
    r.replace(snapshot).unwrap();
    assert_eq!(types(&r), ["Action", "Treasure"]);
}

mod campaign;

fn inspect(r: &mut Reducer, zone: i32, cards: Vec<i32>) {
    r.apply(model::Event::Inspection(model::Inspection {
        player: 0,
        cards,
        from_zone: zone,
        to_zone: -1,
        is_public: true,
        linked_to_question: false,
    }))
    .unwrap();
}

#[test]
fn anonymous_draws_keep_correlations_and_a_reveal_deduces_the_remaining_card() {
    let mut r = reducer();
    inspect(&mut r, 1, vec![1, 2]);
    r.apply(model::Event::Shuffle(model::Shuffle {
        owner: 0,
        include_discard: false,
    }))
    .unwrap();
    r.apply(movement(1, 0, vec![-1], vec![-1])).unwrap();
    let you = r.view().unwrap().you.unwrap();
    assert_eq!(you.deck.unknown, 1);
    assert_eq!(you.hand.unknown, 1);
    assert_eq!(
        you.uncertain,
        vec![view::Uncertain {
            zones: vec!["hand".into(), "deck".into()],
            count: 2,
            candidates: BTreeMap::from([("Village".into(), 1), ("Gold".into(), 1)]),
            outside: 0,
            unknown: 0,
        }]
    );
    r.apply(movement(0, 3, vec![-1], vec![1])).unwrap();
    let you = r.view().unwrap().you.unwrap();
    assert_eq!(you.deck.known, BTreeMap::from([("Gold".into(), 1)]));
    assert_eq!(you.deck.unknown, 0);
    assert!(you.uncertain.is_empty());
}

#[test]
fn opponents_get_the_same_deductions_without_their_hidden_allocation_names() {
    let mut s = snapshot();
    s.state
        .zones
        .iter_mut()
        .find(|z| z.index == 11)
        .unwrap()
        .cards = vec![4, 5];
    s.state
        .zones
        .iter_mut()
        .find(|z| z.index == 10)
        .unwrap()
        .cards
        .clear();
    let mut r = Reducer::new(catalog(), 42);
    r.replace(s).unwrap();
    inspect(&mut r, 11, vec![4, 5]);
    r.apply(model::Event::Shuffle(model::Shuffle {
        owner: 1,
        include_discard: false,
    }))
    .unwrap();
    r.apply(movement(11, 10, vec![-1], vec![-1])).unwrap();
    let opponent = &r.view().unwrap().opponents[0];
    assert_eq!(opponent.hand.unknown, 1);
    assert_eq!(opponent.uncertain[0].count, 2);
    r.apply(movement(10, 13, vec![-1], vec![5])).unwrap();
    assert_eq!(
        r.view().unwrap().opponents[0].deck.known,
        BTreeMap::from([("Gold".into(), 1)])
    );
}

#[test]
fn a_reshuffle_keeps_the_discard_pile_known_through_cards_never_seen_and_pile_updates() {
    let mut r = reducer();
    r.apply(model::Event::Shuffle(model::Shuffle {
        owner: 1,
        include_discard: true,
    }))
    .unwrap();
    r.apply(movement(11, 10, vec![-1], vec![-1])).unwrap();
    let shuffled = vec![view::Uncertain {
        zones: vec!["hand".into(), "deck".into()],
        count: 2,
        candidates: BTreeMap::from([("Copper".into(), 1)]),
        outside: 0,
        unknown: 1,
    }];
    assert_eq!(r.view().unwrap().opponents[0].uncertain, shuffled);
    r.apply(model::Event::PileUpdate(model::PileUpdate {
        index: 20,
        top_card_id: -1,
    }))
    .unwrap();
    let opponent = &r.view().unwrap().opponents[0];
    assert_eq!(opponent.uncertain, shuffled);
    assert_eq!(opponent.owned.known, BTreeMap::from([("Copper".into(), 1)]));
}

fn starts_with(player: i32, name: i32, frequency: i32) -> model::LogEntry {
    model::LogEntry::Named {
        name: 0,
        depth: 0,
        arguments: vec![
            LogArgument::Player(player),
            LogArgument::CardNames(vec![crate::questions::CardFrequency { name, frequency }]),
        ],
    }
}

#[test]
fn the_cards_players_are_said_to_start_with_are_known_before_they_are_seen() {
    let mut s = snapshot();
    s.state.turn.turn_number = 0;
    let mut r = Reducer::new(catalog(), 42);
    Arc::make_mut(&mut r.catalog)
        .enums
        .insert("LogEntryNames".into(), vec!["STARTS_WITH".into()]);
    r.replace(s).unwrap();
    r.log(&model::LogChange {
        start_index: 0,
        entries: vec![
            starts_with(0, 1, 2),
            starts_with(0, 2, 1),
            starts_with(0, 3, 1),
            starts_with(1, 1, 1),
            starts_with(1, 2, 1),
            starts_with(1, 3, 1),
        ],
    })
    .unwrap();
    let view = r.view().unwrap();
    assert_eq!(
        view.you.unwrap().deck.known,
        BTreeMap::from([("Village".into(), 1), ("Gold".into(), 1)])
    );
    let opponent = &view.opponents[0];
    assert_eq!(opponent.owned.unknown, 0);
    assert_eq!(
        opponent.uncertain,
        vec![view::Uncertain {
            zones: vec!["hand".into(), "deck".into()],
            count: 2,
            candidates: BTreeMap::from([("Village".into(), 1), ("Gold".into(), 1)]),
            outside: 0,
            unknown: 0,
        }]
    );
    r.apply(movement(10, 13, vec![-1], vec![4])).unwrap();
    assert_eq!(
        r.view().unwrap().opponents[0].deck.known,
        BTreeMap::from([("Village".into(), 1)])
    );
}

#[test]
fn what_players_started_with_says_nothing_once_turns_have_begun() {
    let mut r = reducer();
    Arc::make_mut(&mut r.catalog)
        .enums
        .insert("LogEntryNames".into(), vec!["STARTS_WITH".into()]);
    let before = r.view().unwrap().opponents[0].owned.clone();
    r.log(&model::LogChange {
        start_index: 0,
        entries: vec![starts_with(1, 3, 1)],
    })
    .unwrap();
    assert_eq!(r.view().unwrap().opponents[0].owned, before);
    assert_eq!(r.logs.len(), 1);
}

#[test]
fn hidden_transfer_keeps_cross_player_candidates_without_assigning_ownership() {
    let mut r = reducer();
    inspect(&mut r, 1, vec![1, 2]);
    r.apply(model::Event::Shuffle(model::Shuffle {
        owner: 0,
        include_discard: false,
    }))
    .unwrap();
    r.apply(movement(1, 10, vec![-1], vec![-1])).unwrap();
    let v = r.view().unwrap();
    assert_eq!(v.uncertain.len(), 1);
    assert_eq!(v.uncertain[0].count, 2);
    assert_eq!(
        v.uncertain[0].candidates,
        BTreeMap::from([("Village".into(), 1), ("Gold".into(), 1)])
    );
    assert!(!v.you.unwrap().owned.known.contains_key("Gold"));
    assert!(!v.opponents[0].owned.known.contains_key("Gold"));
}

#[test]
fn repeated_inspections_do_not_count_the_same_copy_twice() {
    let mut r = reducer();
    inspect(&mut r, 1, vec![2]);
    inspect(&mut r, 1, vec![2]);
    assert_eq!(
        r.view().unwrap().you.unwrap().deck.known,
        BTreeMap::from([("Gold".into(), 1)])
    );
    r.apply(model::Event::Shuffle(model::Shuffle {
        owner: 0,
        include_discard: false,
    }))
    .unwrap();
    inspect(&mut r, 1, vec![2]);
    let you = r.view().unwrap().you.unwrap();
    assert_eq!(you.deck.known, BTreeMap::from([("Gold".into(), 1)]));
    assert_eq!(you.deck.unknown, 1);
}

#[test]
fn a_snapshot_keeps_old_deductions_only_of_the_same_position() {
    let mut a = reducer();
    inspect(&mut a, 1, vec![1, 2]);
    let known = a.view().unwrap().you.unwrap().deck;
    assert_eq!(known.unknown, 0);
    let mut s = snapshot();
    s.state
        .zones
        .iter_mut()
        .find(|z| z.index == 1)
        .unwrap()
        .cards
        .reverse();
    a.replace(s).unwrap();
    assert_eq!(a.view().unwrap().you.unwrap().deck, known);
    let mut s = snapshot();
    s.state.turn.turn_number = 2;
    a.replace(s).unwrap();
    let mut fresh = reducer().view().unwrap().you.unwrap().deck;
    assert_eq!(fresh.unknown, 2);
    fresh.count = 2;
    assert_eq!(a.view().unwrap().you.unwrap().deck, fresh);
}

#[test]
fn a_snapshot_that_contradicts_old_deductions_discards_them() {
    let mut a = reducer();
    inspect(&mut a, 1, vec![1, 2]);
    let mut s = snapshot();
    // The same counts, with another card in hand than the Copper that was there.
    s.state.zones[0].cards = vec![7];
    s.state.zones[8].cards = vec![0];
    a.replace(s).unwrap();
    assert_eq!(a.view().unwrap().you.unwrap().deck.unknown, 2);
}

#[test]
fn a_snapshot_after_cards_left_and_joined_a_hidden_zone_discards_old_deductions() {
    let with_trash = |trash: Vec<i32>| {
        let mut s = snapshot();
        s.state.zones.push(model::Zone {
            index: 40,
            kind: 3,
            pile_name: 0,
            owner: -1,
            cards: trash,
            created_by: -1,
            attached_trait: 0,
            is_visible: true,
        });
        s
    };
    let mut a = Reducer::new(catalog(), 42);
    a.replace(with_trash(vec![])).unwrap();
    inspect(&mut a, 1, vec![1, 2]);
    assert_eq!(a.view().unwrap().you.unwrap().deck.unknown, 0);
    // Unseen, the Gold on the deck was trashed and the Supply's Village put there: the
    // deck holds as many cards as before.
    let mut s = with_trash(vec![2]);
    for z in &mut s.state.zones {
        match z.index {
            1 => z.cards = vec![1, 7],
            20 => z.cards = vec![],
            _ => {}
        }
    }
    a.replace(s).unwrap();
    let deck = a.view().unwrap().you.unwrap().deck;
    assert_eq!((deck.count, deck.unknown), (2, 2));
}

#[test]
fn hidden_id_permutations_are_ignored() {
    let mut a = reducer();
    let mut b = reducer();
    b.state.as_mut().unwrap().cards[4].card_name = 1;
    b.state.as_mut().unwrap().cards[5].card_name = 3;
    for r in [&mut a, &mut b] {
        r.apply(movement(11, 10, vec![-1], vec![-1])).unwrap();
    }
    assert_eq!(a.view().unwrap(), b.view().unwrap());
}

#[test]
fn contradictory_observation_rejects_the_event_without_corrupting_knowledge() {
    let mut r = reducer();
    let before = r.view().unwrap();
    // The observed Copper in this hand cannot be a Gold without an identity change.
    assert!(r.apply(movement(0, 3, vec![-1], vec![2])).is_err());
    assert_eq!(r.view().unwrap().you, before.you);
}

#[test]
fn count_correction_keeps_unaffected_visible_cards_and_never_invents_a_destination() {
    let mut r = reducer();
    inspect(&mut r, 1, vec![1, 2]);
    r.apply(model::Event::PilesStatus(model::PilesStatus {
        draw_index: 1,
        draw_size: 1,
        discard_index: 2,
        discard_size: 1,
        top_card_id: 3,
    }))
    .unwrap();
    let you = r.view().unwrap().you.unwrap();
    assert_eq!(you.deck.count, 1);
    assert_eq!(you.deck.unknown, 1);
    assert_eq!(you.discard.known, BTreeMap::from([("Copper".into(), 1)]));
    assert_eq!(QuestionContext::card_name(&r, 0), Some("Copper".into()));
}

#[test]
fn the_table_lists_cards_in_play_in_the_order_they_were_played() {
    let mut r = reducer();
    r.apply(movement(0, 3, vec![0], vec![0])).unwrap();
    r.apply(movement(1, 3, vec![-1], vec![1])).unwrap();
    r.apply(movement(2, 3, vec![3], vec![3])).unwrap();
    r.apply(model::Event::CardStatus(model::CardStatus {
        card: 1,
        stays_out: true,
        played_card_lists: vec![],
        set_aside_card_lists: vec![],
        properties: vec![],
    }))
    .unwrap();
    let table = r.table().unwrap();
    let played: Vec<_> = table.players[0]
        .in_play
        .iter()
        .map(|c| (c.card.as_str(), c.stays))
        .collect();
    assert_eq!(
        played,
        [("Copper", false), ("Village", true), ("Copper", false)]
    );
    assert!(table.players[1].in_play.is_empty());
    sound(&r);
}

#[test]
fn the_table_groups_set_aside_cards_by_the_card_holding_them() {
    let mut r = reducer();
    let zone = |index, owner, created_by| {
        model::Event::ZoneCreated(model::ZoneCreated {
            index,
            owner,
            kind: 24,
            created_by,
        })
    };
    let status = |card, lists| {
        model::Event::CardStatus(model::CardStatus {
            card,
            stays_out: true,
            played_card_lists: vec![],
            set_aside_card_lists: lists,
            properties: vec![],
        })
    };
    // Ours: a Village in play holds a Gold set aside, which we may look at.
    r.apply(movement(1, 3, vec![-1], vec![1])).unwrap();
    r.apply(zone(40, 0, 1)).unwrap();
    r.apply(movement(1, 40, vec![-1], vec![2])).unwrap();
    r.apply(status(1, vec![vec![2]])).unwrap();
    // Theirs: a Copper in play holds a card set aside face down.
    r.apply(movement(10, 13, vec![4], vec![4])).unwrap();
    r.apply(zone(41, 1, 4)).unwrap();
    r.apply(movement(11, 41, vec![-1], vec![-1])).unwrap();
    r.apply(status(4, vec![vec![-1]])).unwrap();
    let table = r.table().unwrap();
    let held = |seat: usize| -> Vec<_> {
        (table.players[seat].set_aside.iter())
            .map(|s| (s.card.as_str(), s.count, s.known.clone()))
            .collect()
    };
    assert_eq!(
        held(0),
        [("Village", 1, BTreeMap::from([("Gold".into(), 1)]))]
    );
    assert_eq!(held(1), [("Gold", 1, BTreeMap::new())]);
    sound(&r);
}

#[test]
fn a_landscape_is_named_by_the_card_in_its_zone() {
    let mut snap = snapshot();
    snap.state.cards.push(model::Card {
        id: 8,
        card_name: 2,
        pile_name: 2,
    });
    snap.state.zones.push(model::Zone {
        index: 40,
        kind: 7,
        pile_name: 0,
        owner: -1,
        cards: vec![8],
        created_by: -1,
        attached_trait: 0,
        is_visible: true,
    });
    snap.state.counters.push(model::Counter {
        index: 0,
        kind: 7,
        owner: -1,
        value: 6,
        zone: 40,
        card: -1,
        is_visible: true,
    });
    let mut r = Reducer::new(catalog(), 42);
    r.replace(snap).unwrap();
    let view = r.view().unwrap();
    let shown: Vec<_> = view
        .landscapes
        .iter()
        .map(|l| (l.card.as_str(), l.vp))
        .collect();
    assert_eq!(shown, [("Village", Some(6))]);
    assert_eq!(view.game.landscapes, ["Village"]);
    sound(&r);
}

#[test]
fn landscapes_have_their_kind_and_only_bought_ones_a_cost() {
    let mut catalog = (*catalog()).clone();
    for (key, name, kind) in [
        ("ALMS", "Alms", "Event"),
        ("WAY_OF_THE_OX", "Way of the Ox", "Way"),
        ("HUNTING", "Hunting", "Study"),
    ] {
        catalog.cards.push(CardInfo {
            key: key.into(),
            name: name.into(),
            cost: view::Cost::default(),
            types: vec![kind.into()],
            kingdom: false,
        });
    }
    let mut snap = snapshot();
    for (i, name) in [4, 5, 6].into_iter().enumerate() {
        let id = 8 + i as i32;
        snap.state.cards.push(model::Card {
            id,
            card_name: name,
            pile_name: name,
        });
        snap.state.zones.push(model::Zone {
            index: 40 + i as i32,
            kind: 7,
            pile_name: 0,
            owner: -1,
            cards: vec![id],
            created_by: -1,
            attached_trait: 0,
            is_visible: true,
        });
    }
    let mut r = Reducer::new(Arc::new(catalog), 42);
    r.replace(snap).unwrap();
    assert!(!r.name_choices().iter().any(|(_, n)| n == "Hunting"));
    let shown: Vec<(String, String, Option<view::Cost>)> = r
        .view()
        .unwrap()
        .landscapes
        .into_iter()
        .map(|l| (l.card, l.kind, l.cost))
        .collect();
    assert_eq!(
        shown,
        [
            ("Alms".into(), "event".into(), Some(view::Cost::default())),
            ("Way of the Ox".into(), "way".into(), None),
            ("Hunting".into(), "study".into(), None)
        ]
    );
    sound(&r);
}

#[test]
fn sinister_plot_projects_counters_for_its_owners_regardless_of_visibility() {
    let mut catalog = catalog();
    let cards = &mut Arc::get_mut(&mut catalog).unwrap().cards;
    let plot = cards.len() as i32;
    cards.push(CardInfo {
        key: "SINISTER_PLOT".into(),
        name: "Sinister Plot".into(),
        cost: view::Cost {
            coins: 4,
            potions: 0,
            debt: 0,
        },
        types: vec!["Project".into()],
        kingdom: false,
    });
    let mut snap = snapshot();
    snap.state.players[0].bought_projects.push(plot);
    snap.state.counters = vec![
        model::Counter {
            index: 0,
            kind: SINISTER_PLOT,
            owner: 0,
            value: 2,
            zone: -1,
            card: -1,
            is_visible: false,
        },
        model::Counter {
            index: 1,
            kind: SINISTER_PLOT,
            owner: 1,
            value: 4,
            zone: -1,
            card: -1,
            is_visible: true,
        },
    ];
    let mut r = Reducer::new(catalog, 42);
    r.replace(snap).unwrap();
    let plot_counts = |r: &Reducer| {
        let view = r.view().unwrap();
        assert!(view.you.unwrap().counters.is_empty());
        view.notes
            .into_iter()
            .filter(|n| n.source == "Sinister Plot")
            .map(|n| (n.player, n.count))
            .collect::<Vec<_>>()
    };
    assert_eq!(plot_counts(&r), [(Some(0), 2)]);
    r.apply(model::Event::CounterChange(model::CounterChange {
        index: 0,
        new_value: 0,
    }))
    .unwrap();
    assert_eq!(plot_counts(&r), [(Some(0), 0)]);
}

#[test]
fn favors_on_a_pile_are_family_of_inventors_tokens_in_a_game_with_it() {
    let mut catalog = (*catalog()).clone();
    let ally = catalog.cards.len() as i32;
    catalog.cards.push(CardInfo {
        key: "FAMILY_OF_INVENTORS".into(),
        name: "Family of Inventors".into(),
        cost: view::Cost::default(),
        types: vec!["Ally".into()],
        kingdom: false,
    });
    let mut snap = snapshot();
    snap.state.counters.push(model::Counter {
        index: 0,
        kind: FAVORS,
        owner: -1,
        value: 2,
        zone: 20,
        card: -1,
        is_visible: true,
    });
    let mut r = Reducer::new(Arc::new(catalog), 42);
    r.replace(snap.clone()).unwrap();
    let view = r.view().unwrap();
    assert!(view.notes.is_empty());
    assert_eq!(view.counters.values().collect::<Vec<_>>(), [&2]);

    snap.state.cards.push(model::Card {
        id: 8,
        card_name: ally,
        pile_name: ally,
    });
    snap.state.zones.push(model::Zone {
        index: 40,
        kind: 7,
        pile_name: 0,
        owner: -1,
        cards: vec![8],
        created_by: -1,
        attached_trait: 0,
        is_visible: true,
    });
    r.replace(snap).unwrap();
    let view = r.view().unwrap();
    let notes: Vec<_> = (view.notes.iter())
        .map(|n| (n.source.as_str(), n.pile.as_deref(), n.count))
        .collect();
    assert_eq!(notes, [("Family of Inventors", Some("Village"), 2)]);
    assert!(view.counters.is_empty());
    sound(&r);
}

#[test]
fn recorded_inputs_fold_to_the_views_they_were_recorded_at() {
    use crate::record::Input;
    let mut live = Reducer::new(catalog(), 42);
    let mut inputs = vec![Input::Begin {
        game: 1,
        client: crate::catalog::VERSION.into(),
        player: 42,
        names: vec![(42, "Me".into())],
    }];
    live.feed(&inputs[0]).unwrap();
    let mut views = vec![];
    let mut take = |live: &mut Reducer, input: Input| {
        live.feed(&input).unwrap();
        inputs.push(input);
        inputs.push(Input::Frame);
        views.push(serde_json::to_value(live.view().unwrap()).unwrap());
    };
    take(
        &mut live,
        Input::Snapshot {
            snapshot: Box::new(snapshot()),
        },
    );
    take(
        &mut live,
        Input::Event {
            event: movement(1, 0, vec![-1], vec![2]),
        },
    );
    take(
        &mut live,
        Input::Question {
            question: Box::new(question()),
        },
    );
    let id = decision_id(&live);
    live.answer(&view::Answer::indices(id, vec![0]), None)
        .unwrap();
    take(&mut live, Input::Cleared);
    take(
        &mut live,
        Input::Event {
            event: movement(0, 3, vec![0], vec![0]),
        },
    );
    let text = inputs
        .iter()
        .map(|i| serde_json::to_string(i).unwrap() + "\n")
        .collect::<String>();
    let mut replay = Reducer::new(catalog(), -1);
    let mut seen = vec![];
    for line in text.lines() {
        let input: Input = serde_json::from_str(line).unwrap();
        replay.feed(&input).unwrap();
        if input == Input::Frame {
            seen.push(serde_json::to_value(replay.view().unwrap()).unwrap());
        }
    }
    assert_eq!(seen, views);
    assert!(views[2]["decision"].is_object() && views[3]["decision"].is_null());
}

/// A mixed pile (Knights, Castles, Ruins, split piles) whose snapshot names several of
/// its cards: the client stacks them bottom first, so the last named one is on top.
#[test]
fn a_mixed_piles_top_is_the_card_on_top_or_nothing() {
    let mut snap = snapshot();
    for name in [3, 1, 2] {
        let id = snap.state.cards.len() as i32;
        snap.state.cards.push(model::Card {
            id,
            card_name: name,
            pile_name: 2,
        });
    }
    snap.state.zones.retain(|z| z.index != 20);
    snap.state.zones.push(model::Zone {
        index: 21,
        kind: 4,
        pile_name: 2,
        owner: -1,
        cards: vec![8, 9, 10],
        created_by: -1,
        attached_trait: 0,
        is_visible: true,
    });
    let mut r = Reducer::new(catalog(), 42);
    r.replace(snap).unwrap();
    let top = |r: &Reducer| {
        let v = r.view().unwrap();
        let p = v.supply.iter().find(|p| p.card == "Village").unwrap();
        (p.count, p.top.clone(), p.types.clone())
    };
    // The top is the Village itself: nothing to add, and not the Gold at the bottom.
    assert_eq!(top(&r), (3, None, vec!["Action".into()]));
    r.apply(movement(21, 2, vec![10], vec![10])).unwrap();
    assert_eq!(top(&r), (2, Some("Copper".into()), vec!["Treasure".into()]));
    sound(&r);
    // A card returned unseen covers the top.
    r.apply(movement(2, 21, vec![-1], vec![-1])).unwrap();
    assert_eq!(top(&r).1, None);
    // The server says what is on top.
    r.apply(model::Event::PileUpdate(model::PileUpdate {
        index: 21,
        top_card_id: 8,
    }))
    .unwrap();
    assert_eq!(top(&r).1, Some("Gold".into()));
    sound(&r);
}

#[test]
fn a_supply_pile_known_to_hold_two_names_is_shadowed_unless_marked_mixed() {
    let mut snap = snapshot();
    for zone in &mut snap.state.zones {
        match zone.index {
            2 => zone.cards.clear(),
            20 => zone.cards = vec![3, 7],
            _ => {}
        }
    }
    let mut r = Reducer::new(catalog(), 42);
    r.replace(snap.clone()).unwrap();
    assert_eq!(r.table().unwrap().shadowed, ["Village"]);
    sound(&r);
    r.apply(movement(20, 2, vec![3], vec![3])).unwrap();
    assert!(r.table().unwrap().shadowed.is_empty());

    snap.state.pile_markers.push(model::PileMarker {
        kind: MIXED_PILE,
        zone_index: 20,
    });
    r.replace(snap).unwrap();
    assert!(r.table().unwrap().shadowed.is_empty());
}

/// Their client flags the Ruins pile a Kingdom card and deals it in the kingdom zone; it
/// is no Kingdom pile.
#[test]
fn ruins_in_the_kingdom_zone_is_no_kingdom_pile() {
    let mut snap = snapshot();
    let id = snap.state.cards.len() as i32;
    snap.state.cards.push(model::Card {
        id,
        card_name: 4,
        pile_name: 4,
    });
    snap.state.zones.push(model::Zone {
        index: 21,
        kind: 4,
        pile_name: 4,
        owner: -1,
        cards: vec![id],
        created_by: -1,
        attached_trait: 0,
        is_visible: true,
    });
    let mut catalog = (*catalog()).clone();
    catalog.cards.push(CardInfo {
        key: "RUIN_PILE".into(),
        name: "Ruins".into(),
        cost: view::Cost {
            coins: 0,
            potions: 0,
            debt: 0,
        },
        types: ["Action", "Ruins", "Randomizer"].map(String::from).into(),
        kingdom: true,
    });
    let mut r = Reducer::new(Arc::new(catalog), 42);
    r.replace(snap).unwrap();
    let v = r.view().unwrap();
    let kingdom = |card: &str| v.supply.iter().find(|p| p.card == card).unwrap().kingdom;
    assert!(kingdom("Village") && !kingdom("Ruins"));
    assert_eq!(v.game.kingdom, ["Village"]);
}

/// The real server's sequence: each discard pile is an unowned zone of its own kind
/// named by no card, and a Boon kept until Clean-up waits in a hidden zone on its way.
#[test]
fn discarded_boons_and_hexes_lie_in_the_order_they_were_discarded() {
    let mut catalog = catalog();
    let cards = &mut Arc::get_mut(&mut catalog).unwrap().cards;
    for (key, name, kind) in [
        ("BOON_DRAWPILE", "Boon Drawpile", "Boon"),
        ("THE_FIELDS_GIFT", "The Field's Gift", "Boon"),
        ("THE_SKYS_GIFT", "The Sky's Gift", "Boon"),
        ("HEX_DRAWPILE", "Hex Drawpile", "Hex"),
        ("DELUSION", "Delusion", "Hex"),
        ("FEAR", "Fear", "Hex"),
    ] {
        cards.push(CardInfo {
            key: key.into(),
            name: name.into(),
            cost: view::Cost::default(),
            types: vec![kind.into()],
            kingdom: false,
        });
    }
    let o = |n: &str| catalog.ordinal(n).unwrap();
    for (draw, kind, first, second) in [
        ("Boon Drawpile", 15, "The Field's Gift", "The Sky's Gift"),
        ("Hex Drawpile", 16, "Delusion", "Fear"),
    ] {
        let mut snap = snapshot();
        // The second card discarded has the lower identity.
        for (id, name) in [(8, second), (9, first)] {
            snap.state.cards.push(model::Card {
                id,
                card_name: o(name),
                pile_name: o(name),
            });
        }
        for (index, kind, pile, cards) in [
            (40, 13, o(draw), vec![-1, -1]),
            (41, kind, 0, vec![]),
            (42, 19, 0, vec![]),
        ] {
            snap.state.zones.push(model::Zone {
                index,
                kind,
                owner: -1,
                pile_name: pile,
                cards,
                created_by: -1,
                attached_trait: 0,
                is_visible: true,
            });
        }
        let mut r = Reducer::new(catalog.clone(), 42);
        r.replace(snap).unwrap();
        let status = |draw_size, discard_size, top_card_id| {
            model::Event::PilesStatus(model::PilesStatus {
                draw_index: 40,
                draw_size,
                discard_index: 41,
                discard_size,
                top_card_id,
            })
        };
        // The first is kept aside until Clean-up, so the second reaches the pile first.
        r.apply(status(1, 0, -2)).unwrap();
        r.apply(movement(40, 30, vec![9], vec![9])).unwrap();
        r.apply(movement(30, 42, vec![9], vec![9])).unwrap();
        r.apply(status(0, 0, -2)).unwrap();
        r.apply(movement(40, 30, vec![8], vec![8])).unwrap();
        r.apply(status(0, 1, 8)).unwrap();
        r.apply(movement(30, 41, vec![8], vec![8])).unwrap();
        r.apply(status(0, 2, 9)).unwrap();
        r.apply(movement(42, 41, vec![9], vec![9])).unwrap();
        let v = r.view().unwrap();
        let deck = if kind == 15 { v.boons } else { v.hexes }.unwrap();
        assert_eq!(
            (deck.count, deck.discard),
            (0, vec![second.into(), first.into()])
        );
        sound(&r);
    }
}

#[test]
fn an_undo_goes_back_to_the_accounts_last_answer_that_was_its_own_choice() {
    let mut r = reducer();
    Arc::make_mut(&mut r.catalog).enums.extend([
        ("LogEntryNames".to_string(), vec!["NEW_TURN".to_string()]),
        (
            "ExtraTurnTypes".to_string(),
            vec!["REGULAR".into(), "BETWEEN".into()],
        ),
    ]);
    let turn = |owner| model::LogEntry::Named {
        name: 0,
        depth: 0,
        arguments: vec![LogArgument::Turn {
            owner,
            number: 1,
            kind: 0,
            controller: owner,
        }],
    };
    let decision = |index, player, autoplayed| model::LogEntry::Decision {
        decision_index: index,
        player,
        decision: vec![0],
        autoplayed,
    };
    // Seat 0 is the account's, and the turn running is its own.
    let log = |r: &mut Reducer, start, entries| {
        r.log(&model::LogChange {
            start_index: start,
            entries,
        })
        .unwrap();
    };
    log(&mut r, 0, vec![decision(9, 0, false)]);
    assert_eq!(r.undo_target(false), None, "a decision of setup");
    log(
        &mut r,
        1,
        vec![
            turn(0),
            decision(10, 0, false),
            decision(11, 0, true),
            turn(1),
            decision(12, 1, false),
            turn(0),
            decision(13, 0, false),
        ],
    );
    assert_eq!(r.undo_target(false), Some(13));
    r.forced(13);
    assert_eq!(r.undo_target(false), Some(10));
    assert_eq!(r.decisions_from(10), 4);
    // A rated game goes back no further than the turn before the account's current one.
    log(&mut r, 8, vec![turn(1), turn(0)]);
    assert_eq!(r.undo_target(false), Some(10));
    assert_eq!(r.undo_target(true), None);
    // A rewound log takes its decisions with it.
    log(&mut r, 3, vec![]);
    assert_eq!(r.undo_target(true), Some(10));
    assert_eq!(r.decisions_from(11), 0);
}

#[test]
fn player_counters_count_wherever_the_official_client_finds_them() {
    let counter = |index, kind, owner, value, zone, card, is_visible| model::Counter {
        index,
        kind,
        owner,
        value,
        zone,
        card,
        is_visible,
    };
    let mut s = snapshot();
    s.state.counters = vec![
        // Debt marked invisible / attached to a card (as Imperial Envoy / Craftsman can be).
        counter(0, 6, 0, 0, -1, -1, false),
        counter(1, 6, 1, 0, -1, 4, false),
        // Coffers, Villagers, Favors with is_visible = false.
        counter(2, 5, 0, 3, -1, -1, false),
        counter(3, 12, 0, 1, -1, -1, false),
        counter(4, 15, 1, 2, -1, -1, false),
        // POINTS (4) is the one counter whose is_visible the official client checks.
        counter(5, 4, 0, 10, -1, -1, false),
        counter(6, 4, 1, 12, -1, -1, true),
    ];
    let mut r = Reducer::new(catalog(), 42);
    r.replace(s).unwrap();
    for (index, new_value) in [(0, 2), (1, 3)] {
        r.apply(model::Event::CounterChange(model::CounterChange {
            index,
            new_value,
        }))
        .unwrap();
    }
    let v = r.view().unwrap();
    assert_eq!(v.turn.debt, Some(2));
    let you = v.you.unwrap();
    assert_eq!(you.vp, None);
    assert_eq!(you.tokens.debt, 2);
    assert_eq!(you.tokens.coffers, 3);
    assert_eq!(you.tokens.villagers, 1);
    assert!(you.counters.is_empty());
    assert_eq!(v.opponents[0].vp, Some(12));
    assert_eq!(v.opponents[0].tokens.debt, 3);
    assert_eq!(v.opponents[0].tokens.favors, 2);
}

#[test]
fn pile_landscape_and_fallback_counters_ignore_is_visible() {
    let mut catalog = (*catalog()).clone();
    let prophecy = catalog.cards.len() as i32;
    catalog.cards.push(CardInfo {
        key: "APPROACHING_ARMY".into(),
        name: "Approaching Army".into(),
        cost: view::Cost {
            coins: 0,
            potions: 0,
            debt: 0,
        },
        types: vec!["Prophecy".into()],
        kingdom: false,
    });
    catalog.enums.insert(
        "CounterNames".into(),
        (0..=18).map(|i| format!("Counter {i}")).collect(),
    );
    let mut s = snapshot();
    let card_id = s.state.cards.len() as i32;
    s.state.cards.push(model::Card {
        id: card_id,
        card_name: prophecy,
        pile_name: prophecy,
    });
    s.state.card_names.push(prophecy);
    s.state.pile_names.push(prophecy);
    s.state.card_counts.push(1);
    s.state.zones.push(model::Zone {
        index: 40,
        kind: 7,
        pile_name: 0,
        owner: -1,
        cards: vec![card_id],
        created_by: -1,
        attached_trait: 0,
        is_visible: true,
    });
    let counter = |index, kind, owner, value, zone| model::Counter {
        index,
        kind,
        owner,
        value,
        zone,
        card: -1,
        is_visible: false,
    };
    s.state.counters = vec![
        // Supply pile (zone 20): Debt, VP, Embargo, Blockade, Trade Route.
        counter(0, 6, -1, 2, 20),
        counter(1, 7, -1, 3, 20),
        counter(2, 9, -1, 1, 20),
        counter(3, BLOCKADE_TOKENS, -1, 1, 20),
        counter(4, 10, -1, 1, 20),
        // Landscape (zone 40): Sun tokens.
        counter(5, 18, -1, 4, 40),
        // Fallback player counter: REMAINING_HAND_PLAYS (17).
        counter(6, 17, 0, 2, -1),
    ];
    let mut r = Reducer::new(Arc::new(catalog), 42);
    r.replace(s).unwrap();
    let v = r.view().unwrap();
    let tokens = &v.supply[0].tokens;
    assert_eq!(tokens.debt, 2);
    assert_eq!(tokens.vp, 3);
    assert_eq!(tokens.embargo, 1);
    assert_eq!(tokens.blockade, 1);
    assert!(tokens.trade_route);
    assert_eq!(v.landscapes[0].suns, Some(4));
    assert_eq!(v.landscapes[0].active, Some(false));
    assert_eq!(v.you.unwrap().counters.get("counter 17"), Some(&2));
}

#[test]
fn an_official_result_says_how_the_game_ended() {
    assert_eq!(ending_reason(Some("TIMED_OUT"), &["PROVINCE"]), "timeout");
    assert_eq!(ending_reason(Some("FORCE_RESIGNED"), &[]), "abandoned");
    assert_eq!(ending_reason(Some("MANUAL"), &[]), "resigned");
    assert_eq!(ending_reason(None, &["PROVINCE"]), "provinces-gone");
    assert_eq!(ending_reason(None, &["COLONY", "CURSE"]), "colonies-gone");
    assert_eq!(
        ending_reason(None, &["CURSE", "ESTATE", "LURKER"]),
        "piles-empty"
    );
    assert_eq!(ending_reason(None, &[]), "official server result");
}

#[test]
fn reducer_populates_decision_and_turn_phase_and_alternatives_from_wire_ordinals() {
    let mut cat = (*catalog()).clone();
    cat.enums.insert(
        "QuestionIds".into(),
        vec![
            "GAME_RESOLVE_ABILITY".into(),
            "GAME_ACTION_PHASE".into(),
            "GAME_BUY_PHASE".into(),
            "GAME_MAY_PLAY_TREASURES".into(),
            "GAME_MAY_BUY".into(),
            "WHAT_NIGHT_TO_PLAY".into(),
        ],
    );
    cat.labels.insert(
        "QuestionIds".into(),
        vec![
            Some("Resolve an effect".into()),
            Some("You may play Actions".into()),
            Some("You may buy cards".into()),
            Some("You may play Treasures".into()),
            Some("You may buy cards".into()),
            Some("What Night to play?".into()),
        ],
    );
    cat.enums.insert(
        "DeclineButtonIds".into(),
        vec![
            "END_ACTION_PHASE".into(),
            "END_BUY_PHASE".into(),
            "END_TURN".into(),
        ],
    );
    cat.labels.insert(
        "DeclineButtonIds".into(),
        vec![
            Some("End Actions".into()),
            Some("End Buys".into()),
            Some("End Turn".into()),
        ],
    );

    let mut r = Reducer::new(Arc::new(cat), 42);
    r.replace(snapshot()).unwrap();

    let mk_story = |qid: i32| crate::questions::Story {
        question_id: qid,
        arguments: vec![],
        context: None,
    };
    let mk_desc = |qtype: i32, qid: i32| crate::questions::QuestionDescription {
        question_type: qtype,
        association: -1,
        story: mk_story(qid),
        short_story: mk_story(qid),
    };

    // Action phase question.
    r.ask(Question {
        index: 1,
        description: mk_desc(0, 1),
        kind: crate::questions::QuestionKind::Choice {
            min: 0,
            max: 1,
            elements: crate::questions::QuestionElements::Cards(vec![0]),
            decline: 0,
            defaults: vec![],
            affected: vec![],
        },
    })
    .unwrap();
    let v = r.view().unwrap();
    assert_eq!(v.turn.phase.as_deref(), Some("action"));
    let d = v.decision.as_ref().unwrap();
    assert_eq!(d.phase.as_deref(), Some("action"));
    assert!(d.alternatives.is_empty());
    sound(&r);

    // Compound OR Buy phase question.
    r.ask(Question {
        index: 2,
        description: mk_desc(18, 2),
        kind: crate::questions::QuestionKind::Complex(vec![
            Question {
                index: 2,
                description: mk_desc(9, 4),
                kind: crate::questions::QuestionKind::Choice {
                    min: 0,
                    max: 1,
                    elements: crate::questions::QuestionElements::BuyableCards(vec![(1, true)]),
                    decline: 1,
                    defaults: vec![],
                    affected: vec![],
                },
            },
            Question {
                index: 2,
                description: mk_desc(0, 3),
                kind: crate::questions::QuestionKind::Choice {
                    min: 0,
                    max: 1,
                    elements: crate::questions::QuestionElements::Cards(vec![0]),
                    decline: -1,
                    defaults: vec![],
                    affected: vec![],
                },
            },
        ]),
    })
    .unwrap();
    let v = r.view().unwrap();
    assert_eq!(v.turn.phase.as_deref(), Some("buy"));
    let d = v.decision.as_ref().unwrap();
    assert_eq!(d.phase.as_deref(), Some("buy"));
    assert_eq!(d.alternatives, vec![vec![0], vec![1]]);
    assert!(d.is_mutually_exclusive());
    sound(&r);

    // Night phase question.
    r.ask(Question {
        index: 3,
        description: mk_desc(0, 5),
        kind: crate::questions::QuestionKind::Choice {
            min: 0,
            max: 1,
            elements: crate::questions::QuestionElements::Cards(vec![0]),
            decline: 2,
            defaults: vec![],
            affected: vec![],
        },
    })
    .unwrap();
    let v = r.view().unwrap();
    assert_eq!(v.turn.phase.as_deref(), Some("night"));
    assert_eq!(v.decision.as_ref().unwrap().phase.as_deref(), Some("night"));
    sound(&r);
}
