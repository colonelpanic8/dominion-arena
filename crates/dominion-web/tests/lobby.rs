//! The table's rules to and from the server's, the deal they ask for, the seats as the
//! host changes them, the Tables tab's lines, the kingdom text and the card selector's
//! search, against the engine's card table.

mod common;

use common::card_db;
use dominion_protocol::api::{DealSlot, GameSummary, Progress, SeatProgress};
use dominion_protocol::lobby::{
    FeaturedPreset, Lobby, Me, MyTable, OfficialAccount, OfficialGame, RatingInfo, Searching,
    SeatAgent, SeatEdit, SeatKind, Source, Stats, TableInfo, TableSeat, TableSpec, UserRef,
};
use dominion_web::lobby::rules::{
    Featured, KINGDOM_SLOTS, LandscapeSlot, Pick, TableRules, TableStatus, Ternary, expansions,
    featurable, free_seat_name, search, seat_edits, selectable, sets_with_removed, waiting_for,
};
use dominion_web::lobby::tables::{Action, SeatMark, TableSort, TablesOrder, listing, sort_lines};

fn sets() -> Vec<String> {
    expansions(&card_db())
}

fn table() -> TableRules {
    TableRules::new(&sets())
}

#[test]
fn choosing_a_pool_resets_custom_deals_and_only_admins_can_keep_them_rated() {
    use dominion_protocol::lobby::{Pool, PoolCatalog, PoolDefinition};
    let mut catalog = PoolCatalog::default();
    let pool = PoolDefinition {
        id: Pool::Custom(1),
        name: "Coast".into(),
        sets: vec!["Seaside".into()],
        may_miss: 0,
        retired: false,
    };
    catalog.pools.push(pool.clone());
    let all = sets();
    let mut t = table();
    t.slots.clear();
    t.kingdom.push(Pick::Card("Village".into()));
    t.featured.cards.push("Village".into());
    t.shelters = Ternary::Yes;
    t.deal_from(&pool, &all);
    assert!(t.random_deal(&catalog, &all));
    assert_eq!(t.spec(&all).unwrap().pool, Some(pool.id));
    assert_eq!(t.spec(&all).unwrap().sets, ["Seaside"]);
    t.kingdom.push(Pick::Card("Wharf".into()));
    t.apply_pool_rules(&catalog, &all, true);
    assert!(t.rated);
    assert_eq!(t.spec(&all).unwrap().pool, Some(pool.id));
    t.apply_pool_rules(&catalog, &all, false);
    assert!(!t.rated);
    assert_eq!(t.required_piles(), ["Wharf"]);
}

#[test]
fn a_tables_rules_are_the_servers_spec_and_back() {
    let db = card_db();
    let all = sets();
    // A new table's rules say what the server's default does, slots spelled out.
    let fresh = table();
    let spec = fresh.spec(&all).unwrap();
    let two = vec![
        DealSlot {
            kinds: ["event", "landmark", "project", "way", "trait"]
                .map(String::from)
                .to_vec(),
            optional: true,
        },
        DealSlot {
            kinds: ["event", "landmark", "project", "trait"]
                .map(String::from)
                .to_vec(),
            optional: true,
        },
    ];
    assert_eq!(
        spec,
        TableSpec {
            slots: Some(two),
            ..TableSpec::default()
        }
    );
    assert_eq!(TableRules::from_spec(&spec, &all), fresh);

    let mut t = table();
    t.sets = ["Base", "Seaside"].map(String::from).into();
    assert!(t.add(&db, "Witch"));
    assert!(t.add(&db, "Smithy"));
    assert!(t.add_from_set("Prosperity"));
    assert!(t.add(&db, "Delve"));
    t.slots = vec![LandscapeSlot {
        kinds: 1 | (1 << 3),
        empty: false,
    }];
    t.colonies = Ternary::Yes;
    t.shelters = Ternary::No;
    t.turn_limit = " 30 ".into();
    t.randomize_order = false;
    t.respect_banned = false;
    t.rated = false;
    t.timed = false;
    let spec = t.spec(&all).unwrap();
    assert_eq!(spec.sets, ["Base", "Seaside"]);
    assert_eq!(spec.kingdom, ["Witch", "Smithy"]);
    assert_eq!(spec.from_sets, ["Prosperity"]);
    assert_eq!(spec.landscapes, ["Delve"]);
    let slots = spec.slots.clone().unwrap();
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].kinds, ["event", "way"]);
    assert!(!slots[0].optional);
    assert_eq!((spec.colonies, spec.shelters), (Some(true), Some(false)));
    assert_eq!(spec.turn_limit, Some(30));
    assert!(!spec.randomize_order && !spec.respect_banned && !spec.rated && !spec.timed);
    assert!(spec.watchable);
    let back = TableRules::from_spec(&spec, &all);
    t.turn_limit = "30".into();
    assert_eq!(back, t);
    assert_eq!(back.spec(&all).unwrap(), spec);

    t.turn_limit = "soon".into();
    assert!(t.spec(&all).is_err());
    t.turn_limit.clear();
    t.sets.clear();
    assert!(t.spec(&all).is_err(), "random cards need an expansion");
}

#[test]
fn removed_cards_are_off_until_turned_on_for_an_expansion() {
    let db = card_db();
    let all = sets();
    let with_removed = sets_with_removed(&db, &all);
    assert_eq!(
        with_removed,
        [
            "Base",
            "Intrigue",
            "Seaside",
            "Prosperity",
            "Cornucopia & Guilds",
            "Hinterlands"
        ]
    );
    let mut t = table();
    assert!(t.spec(&all).unwrap().removed_from.is_empty());

    t.sets = ["Base", "Seaside"].map(String::from).into();
    t.toggle_removed("Prosperity");
    assert!(t.sets.contains("Prosperity"));
    let spec = t.spec(&all).unwrap();
    assert_eq!(spec.removed_from, ["Prosperity"]);
    assert_eq!(TableRules::from_spec(&spec, &all), t);
    assert_eq!(
        t.deal_request(&all, 2, &[]).unwrap().removed_from,
        ["Prosperity"]
    );

    t.include_removed(&with_removed);
    assert_eq!(t.removed_from, t.sets);
    // An expansion turned off and on again deals its current cards.
    t.toggle_set("Seaside");
    t.toggle_set("Seaside");
    assert!(!t.removed_from.contains("Seaside"));
    t.toggle_removed("Prosperity");
    assert!(t.sets.contains("Prosperity") && !t.removed_from.contains("Prosperity"));
    t.clear_selection(&all);
    assert!(t.removed_from.is_empty());
}

#[test]
fn the_featured_pool_takes_cards_and_sets_and_goes_to_the_server_with_its_counts() {
    let db = card_db();
    let all = sets();
    let mut t = table();
    assert_eq!(t.featured, Featured::default());
    assert_eq!(t.spec(&all).unwrap().featured, None);

    assert_eq!(t.featured.add_set(&db, "Arcana"), 28);
    let arcana = t.featured.cards.clone();
    assert!(arcana.iter().all(|n| featurable(db.get(n).unwrap())));
    for left_out in [
        "Cart",
        "Witch's Tower",
        "Herb Garden",
        "Adept",
        "Hunting",
        "Art of Memory",
        "Pottery",
    ] {
        assert!(!t.featured.has(left_out), "{left_out}");
    }
    assert_eq!(t.featured.counts(&db), (17, 11));
    assert_eq!(t.featured.shortfall(&db), None);
    assert_eq!(t.featured.add_set(&db, "Arcana"), 0);
    assert!(
        t.featured
            .apply_text(&db, "Footman, hunting, POTTERY, Art of Memory")
            .is_empty()
    );
    assert_eq!(t.featured.cards, arcana);
    assert!(!t.featured.add(&db, "Lab Rats"));
    assert!(!t.featured.add(&db, "Copper"));
    assert!(!t.featured.add(&db, "Possession"));
    t.featured.remove("Lab Rats");
    assert!(!t.featured.has("Lab Rats"));

    let unknown = t
        .featured
        .apply_text(&db, "lab rats, Alms, Nonsense, promos");
    assert_eq!(unknown, ["Nonsense"]);
    assert!(t.featured.has("Lab Rats") && t.featured.has("Alms") && t.featured.has("Stash"));

    t.featured.kingdom = 2;
    t.featured.landscapes = 2;
    let spec = t.spec(&all).unwrap();
    let pool = spec.featured.clone().unwrap();
    assert_eq!(pool.cards, t.featured.cards);
    assert_eq!((pool.kingdom, pool.landscapes), (Some(2), Some(2)));
    assert_eq!(TableRules::from_spec(&spec, &all), t);
    assert_eq!(t.deal_request(&all, 2, &[]).unwrap().featured, Some(pool));

    t.featured.landscapes = 3;
    assert!(t.spec(&all).unwrap_err().contains("2 landscape slots"));
    t.featured.landscapes = 1;
    t.featured.kingdom = 11;
    assert!(t.spec(&all).is_err());

    let mut small = Featured::default();
    small.add(&db, "Scribe");
    assert_eq!(
        small.shortfall(&db).as_deref(),
        Some("The pool has only 1 Kingdom pile and 0 landscapes: only those are dealt from it.")
    );
    small.landscapes = 0;
    small.kingdom = 1;
    assert_eq!(small.shortfall(&db), None);

    t.featured.kingdom = 3;
    t.take_deal(&dominion_protocol::api::Dealt::default());
    assert_eq!(t.spec(&all).unwrap().featured, None);
}

#[test]
fn a_preset_fills_the_pool_and_its_counts_and_stays_named_until_its_cards_change() {
    let db = card_db();
    let all = sets();
    let mut t = table();
    let preset = FeaturedPreset {
        name: "Arcana Preview".into(),
        about: String::new(),
        cards: vec!["Scribe".into(), "Cairn".into(), "Geology".into()],
        kingdom: 3,
        landscapes: 1,
    };
    t.featured.kingdom = 0;
    t.featured.add(&db, "Alms");
    t.featured.apply_preset(&preset);
    assert_eq!(t.featured.cards, preset.cards);
    assert_eq!((t.featured.kingdom, t.featured.landscapes), (3, 1));
    t.featured.kingdom = 1;
    let spec = t.spec(&all).unwrap();
    let pool = spec.featured.clone().unwrap();
    assert_eq!(pool.preset.as_deref(), Some("Arcana Preview"));
    assert_eq!((pool.kingdom, pool.landscapes), (Some(1), Some(1)));
    assert_eq!(TableRules::from_spec(&spec, &all), t);

    t.featured.remove("Nothing");
    assert!(t.featured.preset.is_some());
    t.featured.remove("Cairn");
    assert_eq!(t.featured.preset, None);
    t.featured.apply_preset(&preset);
    t.featured.add(&db, "Alms");
    assert_eq!(t.featured.preset, None);
    assert_eq!(t.spec(&all).unwrap().featured.unwrap().preset, None);

    let named: TableSpec =
        serde_json::from_value(serde_json::json!({"featured": {"preset": "Arcana Preview"}}))
            .unwrap();
    let t = TableRules::from_spec(&named, &all);
    assert_eq!(t.featured.preset.as_deref(), Some("Arcana Preview"));
    assert_eq!((t.featured.kingdom, t.featured.landscapes), (3, 1));
    assert!(t.spec(&all).unwrap().featured.is_some());
}

#[test]
fn a_deal_asks_for_the_rules_and_the_ban_list_only_while_they_respect_it() {
    let db = card_db();
    let all = sets();
    let mut t = table();
    assert!(t.add(&db, "Witch"));
    let banned = vec!["Village".to_string(), "Moat".to_string()];
    let req = t.deal_request(&all, 3, &banned).unwrap();
    assert_eq!(req.players, 3);
    assert_eq!(req.kingdom, ["Witch"]);
    assert_eq!(req.banned, banned);
    assert_eq!(req.seed, None);
    t.respect_banned = false;
    assert!(t.deal_request(&all, 3, &banned).unwrap().banned.is_empty());
}

fn user(name: &str) -> UserRef {
    UserRef {
        name: name.into(),
        ..UserRef::default()
    }
}

fn player(name: &str, ready: bool) -> TableSeat {
    TableSeat {
        kind: SeatKind::Player,
        user: Some(user(name)),
        ready,
        here: true,
        ..TableSeat::default()
    }
}

fn token(name: &str) -> TableSeat {
    TableSeat {
        kind: SeatKind::Token,
        name: Some(name.into()),
        ready: true,
        ..TableSeat::default()
    }
}

fn info(id: &str, seats: Vec<TableSeat>) -> TableInfo {
    TableInfo {
        id: id.into(),
        host: (seats.iter())
            .find_map(|s| s.user.as_ref().map(|u| u.name.clone()))
            .unwrap_or_default(),
        spec: TableSpec::default(),
        pool: None,
        missing: vec![],
        seats,
        spectators: vec![],
        host_ready: false,
        game: None,
        last_game: None,
        match_played: None,
    }
}

#[test]
fn the_host_sends_the_seats_back_and_names_new_ones_apart() {
    let seats = vec![
        player("Ada", true),
        TableSeat::default(),
        token("Agent 1"),
        player("agent 2", false),
        TableSeat {
            kind: SeatKind::Agent,
            ..player("Claude Opus", true)
        },
    ];
    assert_eq!(
        seat_edits(&seats),
        [
            SeatEdit::Player("Ada".into()),
            SeatEdit::Open,
            SeatEdit::Token("Agent 1".into()),
            SeatEdit::Player("agent 2".into()),
            SeatEdit::Agent("Claude Opus".into()),
        ]
    );
    assert_eq!(free_seat_name(&seats, "Agent"), "Agent 3");
    assert_eq!(free_seat_name(&seats, "Player"), "Player 1");
}

#[test]
fn a_table_says_what_it_waits_for() {
    let mut t = info(
        "t1",
        vec![player("Ada", false), TableSeat::default(), token("Agent 1")],
    );
    assert_eq!(TableStatus::of(&t), TableStatus::New);
    assert!(waiting_for(&t, "Ada").unwrap().contains("empty slot"));
    t.seats[1] = player("Bob", false);
    assert_eq!(
        waiting_for(&t, "Ada").unwrap(),
        "The game starts when everyone is ready."
    );
    t.seats[1].ready = true;
    assert_eq!(
        waiting_for(&t, "Ada").unwrap(),
        "The game starts when you are ready."
    );
    assert_eq!(
        waiting_for(&t, "Bob").unwrap(),
        "Waiting for Ada to be ready."
    );
    t.seats[0].ready = true;
    assert_eq!(waiting_for(&t, "Ada"), None);
    t.game = Some("g1".into());
    assert_eq!(TableStatus::of(&t), TableStatus::Running);
    assert_eq!(waiting_for(&t, "Ada"), None);
    t.last_game = t.game.take();
    assert_eq!(TableStatus::of(&t), TableStatus::PostGame);
}

#[test]
fn a_table_whose_host_watches_waits_for_them_to_start_it() {
    let mut t = info("t1", vec![token("Ada Bot"), token("Agent 1")]);
    t.host = "Ada".into();
    t.spectators = vec![user("Ada"), user("Bob")];
    assert_eq!(
        waiting_for(&t, "Ada").unwrap(),
        "The game starts when you start it."
    );
    assert_eq!(
        waiting_for(&t, "Bob").unwrap(),
        "Waiting for Ada to start the game."
    );
    t.host_ready = true;
    assert_eq!(waiting_for(&t, "Bob"), None);
}

fn game(id: &str, names: &[&str], running: bool, watchable: bool) -> GameSummary {
    GameSummary {
        game_id: id.into(),
        names: names.iter().map(|n| n.to_string()).collect(),
        running,
        deciding: None,
        joined: vec![],
        kingdom: vec![],
        landscapes: vec![],
        source: Source::Automatch,
        rated: false,
        watchable,
        users: names.iter().map(|n| Some(user(n))).collect(),
        agents: vec![],
        started: None,
        progress: None,
        match_game: None,
    }
}

#[test]
fn the_tables_tab_offers_what_each_line_allows() {
    let mut mine = info("t1", vec![player("Ada", false), TableSeat::default()]);
    mine.last_game = Some("g0".into());
    let open = info("t2", vec![player("Bob", false), TableSeat::default()]);
    let full = info("t3", vec![player("Cy", true), token("Agent 1")]);
    let mut playing = info("t4", vec![player("Di", false), player("Ed", false)]);
    playing.game = Some("g4".into());
    let mut hidden = info("t5", vec![player("Flo", false), player("Gus", false)]);
    hidden.game = Some("g5".into());
    let lobby = Lobby {
        card_pools: Default::default(),
        version: 1,
        you: Some(Me {
            user: user("Ada"),
            pools: vec![],
            rating: RatingInfo {
                rating: 1500.0,
                deviation: 350.0,
                games: 0,
                wins: 0,
                ties: 0,
                volatility: None,
                official: None,
            },
            stats: Stats { games: 0, wins: 0 },
            bots: vec![],
            admin: false,
        }),
        online: 1,
        searching: Searching::default(),
        tables: vec![mine, open, full, playing, hidden],
        table: Some(MyTable {
            id: "t1".into(),
            tokens: vec![],
        }),
        queue: None,
        games: vec![],
        house: Default::default(),
        bots: vec![],
        official: vec![],
    };
    let games = [
        game("g0", &["Ada", "Zed"], false, true),
        game("g4", &["Di", "Ed"], true, true),
        game("g5", &["Flo", "Gus"], true, false),
        game("g6", &["Hal", "Ada"], true, true),
        game("g7", &["Ida", "Jo"], true, true),
        game("g8", &["Kim", "Lu"], false, true),
        game("g9", &["Mo", "Ada"], false, true),
    ];
    let mut games = games;
    let progress = Progress {
        player: 1,
        turn: 4,
        extra: None,
        phase: "buy".into(),
        seats: vec![],
    };
    games[1].progress = Some(progress.clone());
    games[4].agents = vec![None, Some(SeatAgent::default())];
    let held = |g: &str| ["g0", "g6", "g9"].contains(&g);
    let lines = listing(&lobby, &games, &held);
    let by = |key: &str| {
        (lines.iter())
            .find(|l| l.table.as_deref() == Some(key) || l.game.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no line for {key}"))
    };
    assert_eq!(by("t1").action, Action::Open);
    assert_eq!(by("t1").marks(), [SeatMark::You, SeatMark::Open]);
    assert_eq!(by("t1").status, TableStatus::PostGame);
    assert_eq!(by("t2").action, Action::Join);
    assert_eq!(by("t3").action, Action::Spectate, "no open seat");
    assert_eq!(
        by("t3").marks(),
        [
            SeatMark::Player("Cy".into()),
            SeatMark::Token("Agent 1".into())
        ]
    );
    assert_eq!(by("t4").action, Action::Watch);
    assert_eq!(by("t5").action, Action::None, "not watchable");
    assert_eq!(by("g6").action, Action::Play);
    assert_eq!(
        by("g6").marks(),
        [SeatMark::Player("Hal".into()), SeatMark::You]
    );
    assert_eq!(by("g7").action, Action::Watch);
    assert_eq!(
        by("g7").marks(),
        [SeatMark::Player("Ida".into()), SeatMark::Agent("Jo".into())],
        "an agent's seat is the agent's, whatever account holds it"
    );
    assert_eq!(
        by("t4").progress,
        Some(progress),
        "a table shows its game's turn"
    );
    assert_eq!(
        by("t4").marks(),
        [SeatMark::Player("Di".into()), SeatMark::Player("Ed".into())]
    );
    // A table's game is the table's line, and finished games aren't listed, held or not.
    let listed = |key: &str| {
        lines
            .iter()
            .filter(|l| l.game.as_deref() == Some(key))
            .count()
    };
    assert_eq!(
        (listed("g0"), listed("g4"), listed("g8"), listed("g9")),
        (0, 1, 0, 0)
    );
    assert_eq!(lines.len(), 7);
}

#[test]
fn the_kingdom_text_is_dominion_games_and_typing_it_rebuilds_the_table() {
    let db = card_db();
    let mut t = table();
    for c in ["Witch", "Smithy", "Delve", "Cellar"] {
        assert!(t.add(&db, c));
    }
    t.colonies = Ternary::Yes;
    t.shelters = Ternary::No;
    let code = t.kingdom_code(&db);
    assert_eq!(code, "cellar, smithy, witch, delve, No Shelters, Colonies");

    let mut u = table();
    assert!(u.apply_text(&db, &code).is_empty());
    let mut a = t.required_piles();
    let mut b = u.required_piles();
    a.sort();
    b.sort();
    assert_eq!(a, b);
    assert_eq!(u.landscapes, ["Delve"]);

    let mut played = table();
    assert!(played.apply_text(&db, "footman, hunting").is_empty());
    assert_eq!(played.required_piles(), ["Footman"]);
    assert!(played.landscapes.is_empty());
    assert_eq!((u.colonies, u.shelters), (Ternary::Yes, Ternary::No));
    assert_eq!(u.apply_text(&db, "throne room, nonsense"), ["nonsense"]);
    assert!(u.required_piles().contains(&"Throne Room"));
}

#[test]
fn the_selector_ranks_names_initials_and_prefixes_as_dominion_games() {
    let db = card_db();
    let all: Vec<_> = db.all().iter().filter(|c| selectable(c)).collect();
    let names = |q: &str| -> Vec<String> {
        search(&db, &all, q)
            .into_iter()
            .map(|c| c.name.clone())
            .collect()
    };
    assert_eq!(&names("wit")[..2], ["Witch", "Witch's Apprentice"]);
    assert_eq!(names("cotr")[0], "Coin of the Realm");
    assert!(names("tr").iter().take(5).any(|n| n == "Throne Room"));
    assert_eq!(names("mouse")[0], "Way of the Mouse");
    assert!(names("itc").is_empty(), "a part needs four letters");
    assert!(names("itch").contains(&"Witch".to_string()));
}

#[test]
fn a_full_kingdom_takes_no_more_piles_and_landscapes_stop_at_four() {
    let db = card_db();
    let mut t = table();
    for c in [
        "Cellar",
        "Chapel",
        "Moat",
        "Harbinger",
        "Merchant",
        "Vassal",
        "Village",
        "Workshop",
        "Bureaucrat",
    ] {
        assert!(t.add(&db, c));
    }
    assert!(t.add_from_set("Seaside"));
    assert_eq!(t.kingdom.len(), KINGDOM_SLOTS);
    assert!(!t.can_add(&db, "Smithy"));
    assert!(!t.add_from_set("Base"));
    assert!(!t.can_add(&db, "Cellar"));
    assert!(t.add(&db, "Delve"));
    assert!(t.add(&db, "Alms"));
    assert!(!t.can_add(&db, "Bonfire"), "two slots and two landscapes");
    t.slots.pop();
    assert!(t.add(&db, "Bonfire"));
    t.remove("Cellar");
    assert!(!t.kingdom.contains(&Pick::Card("Cellar".into())));
    assert!(t.can_add(&db, "Smithy"));
}

#[test]
fn a_running_official_game_is_listed_for_watching() {
    let game = |running| OfficialGame {
        id: "123".into(),
        running,
        rated: true,
        players: vec!["Rival".into(), "Mine".into()],
        seat: Some(1),
        kingdom: vec![],
        landscapes: vec![],
        others: vec![],
        emptied: vec![],
        levels: vec![],
        started: None,
    };
    let account = |id: &str, running| OfficialAccount {
        id: id.into(),
        account: "Mine".into(),
        owner: "Ada".into(),
        connected: true,
        searching: false,
        agent: Some("Claude".into()),
        game: Some(game(running)),
    };
    let lobby = Lobby {
        card_pools: Default::default(),
        version: 1,
        you: None,
        online: 0,
        searching: Searching::default(),
        tables: vec![],
        table: None,
        queue: None,
        games: vec![],
        house: Default::default(),
        bots: vec![],
        official: vec![account("main", true), account("other", false)],
    };
    let lines = listing(&lobby, &[], &|_| false);
    assert_eq!(lines.len(), 1, "a finished official game isn't listed");
    let line = &lines[0];
    assert_eq!(line.official.as_deref(), Some("main"));
    assert_eq!(line.action, Action::Watch);
    assert_eq!(
        line.marks(),
        [
            SeatMark::Player("Rival".into()),
            SeatMark::Agent("Claude".into())
        ]
    );
}

#[test]
fn tables_sort_by_progress_vp_started_rating_players_and_status() {
    let rated = |name: &str, rating: Option<i32>| UserRef {
        name: name.into(),
        rating,
        ..UserRef::default()
    };
    let mut t_new = info("t_new", vec![player("Zed", false), TableSeat::default()]);
    t_new.seats[0].user = Some(rated("Zed", Some(1600)));

    let mut t_post = info("t_post", vec![player("Ada", false), player("Bea", false)]);
    t_post.last_game = Some("g_old".into());

    let seat_vp = |vp| SeatProgress {
        vp,
        owned: Default::default(),
    };

    let mut g_early = game("g_early", &["Cam", "Dan"], true, true);
    g_early.users = vec![
        Some(rated("Cam", Some(1800))),
        Some(rated("Dan", Some(1600))),
    ];
    g_early.started = Some(3000);
    g_early.progress = Some(Progress {
        player: 0,
        turn: 5,
        extra: None,
        phase: "action".into(),
        seats: vec![seat_vp(3), seat_vp(3)],
    });

    let mut g_mid_buy = game("g_mid_buy", &["Eli", "Fay", "Gus"], true, true);
    g_mid_buy.users = vec![
        Some(rated("Eli", Some(1900))),
        Some(rated("Fay", Some(1700))),
        Some(rated("Gus", Some(1500))),
    ];
    g_mid_buy.started = Some(2000);
    g_mid_buy.progress = Some(Progress {
        player: 0,
        turn: 5,
        extra: None,
        phase: "buy".into(),
        seats: vec![seat_vp(12), seat_vp(9), seat_vp(6)],
    });

    let mut g_mid_extra = game("g_mid_extra", &["Hal", "Ida"], true, true);
    g_mid_extra.users = vec![Some(rated("Hal", Some(1500))), Some(rated("Ida", None))];
    g_mid_extra.started = Some(1500);
    g_mid_extra.progress = Some(Progress {
        player: 0,
        turn: 5,
        extra: Some("Outpost".into()),
        phase: "action".into(),
        seats: vec![seat_vp(12), seat_vp(11)],
    });

    let mut g_late = game("g_late", &["Jo", "Kim", "Lu", "Mo"], true, true);
    g_late.users = vec![
        Some(rated("Jo", Some(2000))),
        Some(rated("Kim", Some(2000))),
        Some(rated("Lu", Some(2000))),
        Some(rated("Mo", Some(2000))),
    ];
    g_late.started = Some(1000);
    g_late.progress = Some(Progress {
        player: 2,
        turn: 14,
        extra: None,
        phase: "cleanup".into(),
        seats: vec![seat_vp(36), seat_vp(30), seat_vp(24), seat_vp(18)],
    });

    let lobby = Lobby {
        card_pools: Default::default(),
        version: 1,
        you: None,
        online: 0,
        searching: Searching::default(),
        tables: vec![t_new, t_post],
        table: None,
        queue: None,
        games: vec![],
        house: Default::default(),
        bots: vec![],
        official: vec![],
    };
    let games = [g_early, g_mid_buy, g_mid_extra, g_late];
    let base = listing(&lobby, &games, &|_| false);

    let ordered = |order: TablesOrder| -> Vec<String> {
        let mut lines = base.clone();
        sort_lines(&mut lines, order);
        lines
            .into_iter()
            .map(|l| l.table.or(l.game).unwrap())
            .collect()
    };

    // Default: tables first (A-Z), then standalone games (A-Z).
    assert_eq!(
        ordered(TablesOrder::default()),
        [
            "t_post",
            "t_new",
            "g_early",
            "g_mid_buy",
            "g_mid_extra",
            "g_late"
        ]
    );
    assert_eq!(
        ordered(TablesOrder::default().flip()),
        [
            "g_late",
            "g_mid_extra",
            "g_mid_buy",
            "g_early",
            "t_new",
            "t_post"
        ]
    );

    // Turn: furthest along first by default; non-running tables stay at the bottom either way.
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Turn)),
        [
            "g_late",
            "g_mid_extra",
            "g_mid_buy",
            "g_early",
            "t_post",
            "t_new"
        ]
    );
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Turn).flip()),
        [
            "g_early",
            "g_mid_buy",
            "g_mid_extra",
            "g_late",
            "t_post",
            "t_new"
        ]
    );

    // VP: highest max VP first, tiebreaking by total VP (g_mid_buy: 12/27 vs g_mid_extra: 12/23).
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Vp)),
        [
            "g_late",
            "g_mid_buy",
            "g_mid_extra",
            "g_early",
            "t_post",
            "t_new"
        ]
    );
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Vp).flip()),
        [
            "g_early",
            "g_mid_extra",
            "g_mid_buy",
            "g_late",
            "t_post",
            "t_new"
        ]
    );

    // Started: newest first by default, oldest first when flipped; non-running last either way.
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Started)),
        [
            "g_early",
            "g_mid_buy",
            "g_mid_extra",
            "g_late",
            "t_post",
            "t_new"
        ]
    );
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Started).flip()),
        [
            "g_late",
            "g_mid_extra",
            "g_mid_buy",
            "g_early",
            "t_post",
            "t_new"
        ]
    );

    // Rating: exact average rating (g_late 2000, g_mid_buy 1700 max 1900, g_early 1700 max 1800,
    // t_new 1600, g_mid_extra 1500, t_post unrated -> last).
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Rating)),
        [
            "g_late",
            "g_mid_buy",
            "g_early",
            "t_new",
            "g_mid_extra",
            "t_post"
        ]
    );
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Rating).flip()),
        [
            "g_mid_extra",
            "t_new",
            "g_early",
            "g_mid_buy",
            "g_late",
            "t_post"
        ]
    );

    // Players: 2P -> 3P -> 4P+ by default.
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Players)),
        [
            "t_post",
            "t_new",
            "g_early",
            "g_mid_extra",
            "g_mid_buy",
            "g_late"
        ]
    );
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Players).flip()),
        [
            "g_late",
            "g_mid_buy",
            "t_post",
            "t_new",
            "g_early",
            "g_mid_extra"
        ]
    );

    // Status: New -> Running (furthest turn first) -> Post-game.
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Status)),
        [
            "t_new",
            "g_late",
            "g_mid_extra",
            "g_mid_buy",
            "g_early",
            "t_post"
        ]
    );
    assert_eq!(
        ordered(TablesOrder::for_key(TableSort::Status).flip()),
        [
            "t_post",
            "g_late",
            "g_mid_extra",
            "g_mid_buy",
            "g_early",
            "t_new"
        ]
    );
}

#[test]
fn leaderboard_versions_belong_to_the_model_and_qualifiers_to_the_caption() {
    use dominion_web::lobby::who::leaderboard_lines;

    let lines = |account: &str, model: &str, name: &str, program: &str, effort: Option<&str>| {
        leaderboard_lines(
            account,
            &SeatAgent {
                agent: account.into(),
                name: Some(name.into()),
                model: Some(model.into()),
                program: Some(program.into()),
                effort: effort.map(Into::into),
                ..Default::default()
            },
        )
    };
    for (account, version) in [("Astra High", "6.2"), ("GPT-6.3-Astra High", "6.3")] {
        let title = format!("GPT-{version}-Astra");
        let row = lines(
            account,
            &title.to_lowercase(),
            &title,
            "OpenAI",
            Some("high"),
        );
        assert_eq!(row.title, title);
        assert_eq!(row.effort.as_deref(), Some("High"));
        assert_eq!(row.caption, "OpenAI");
    }
    for (account, caption) in [
        ("Opus High", "Anthropic · Claude Code"),
        ("Opus 5.5 High", "Anthropic · Claude Code"),
        ("Opus Coached High", "Anthropic · Claude Code · Coached"),
    ] {
        let row = lines(
            account,
            "claude-opus-5-5",
            "Opus 5.5",
            "Claude Code",
            Some("high"),
        );
        assert_eq!(row.title, "Opus 5.5");
        assert_eq!(row.caption, caption);
    }
    let opus_api = lines(
        "Opus API High",
        "claude-opus-5-5",
        "claude-opus-5-5",
        "Claude API",
        Some("high"),
    );
    assert_eq!(opus_api.title, "Opus 5.5");
    assert_eq!(opus_api.effort.as_deref(), Some("High"));
    assert_eq!(opus_api.caption, "Anthropic · Claude API");

    let id = "gemini-4-argon-high";
    let row = lines("Argon High", id, id, "Antigravity", None);
    assert_eq!(row.title, "Argon");
    assert_eq!(row.effort.as_deref(), Some("High"));
    assert_eq!(row.caption, "Google · Antigravity");

    let helium = lines(
        "Gemini Helium High",
        "gemini-helium",
        "Gemini Helium",
        "Antigravity",
        Some("high"),
    );
    assert_eq!(helium.title, "Helium");
    assert_eq!(helium.effort.as_deref(), Some("High"));
    assert_eq!(helium.caption, "Google · Antigravity");
}

#[test]
fn versioned_model_names_carry_through_history_and_tables() {
    use dominion_protocol::lobby::{House, HouseChoice, HouseModel, PastPlayer, PlayedBy, Venue};
    use dominion_web::lobby::who::{agent_title, seat_caption, seat_lines};

    let astra = SeatAgent {
        agent: "Astra High".into(),
        program: Some("OpenAI".into()),
        model: Some("gpt-6.2-astra".into()),
        name: Some("GPT-6.2-Astra".into()),
        effort: Some("high".into()),
        ..Default::default()
    };
    let argon = SeatAgent {
        agent: "Argon High".into(),
        program: Some("Antigravity".into()),
        model: Some("gemini-4-argon-high".into()),
        name: Some("gemini-4-argon-high".into()),
        effort: None,
        ..Default::default()
    };
    assert_eq!(
        agent_title(&argon),
        "Argon · High effort · Google · Antigravity"
    );

    let arena_seat = PastPlayer {
        seat: 0,
        name: "Astra High".into(),
        account: Some("Astra High".into()),
        played_by: PlayedBy::Agent(astra.clone()),
        vp: 42,
        rank: 1,
        turns: 14,
        resigned: false,
        rating: None,
        level: None,
        agent: None,
        model: None,
        held_by: None,
    };
    assert_eq!(arena_seat.display_name(Venue::Arena), "GPT-6.2-Astra High");
    assert_eq!(seat_caption(Venue::Arena, &arena_seat), "OpenAI");

    let official_seat = PastPlayer {
        name: "AstraDominion".into(),
        ..arena_seat.clone()
    };
    assert_eq!(official_seat.display_name(Venue::Official), "AstraDominion");
    assert_eq!(
        seat_caption(Venue::Official, &official_seat),
        "GPT-6.2-Astra · High"
    );

    let argon_seat = PastPlayer {
        name: "Argon High".into(),
        account: Some("Argon High".into()),
        played_by: PlayedBy::Agent(argon),
        ..arena_seat
    };
    let lines = seat_lines(&argon_seat);
    assert_eq!(lines.title, "Argon");
    assert_eq!(lines.effort.as_deref(), Some("High"));
    assert_eq!(lines.caption, "Google · Antigravity");

    let lobby = Lobby {
        card_pools: Default::default(),
        version: 1,
        you: None,
        online: 1,
        searching: Searching::default(),
        tables: vec![TableInfo {
            id: "t1".into(),
            host: "Ada".into(),
            spec: TableSpec::default(),
            pool: None,
            missing: vec![],
            seats: vec![
                TableSeat {
                    kind: SeatKind::Player,
                    user: Some(user("Ada")),
                    name: None,
                    ready: true,
                    here: true,
                    by: None,
                    options: Default::default(),
                },
                TableSeat {
                    kind: SeatKind::Agent,
                    user: Some(user("Astra High")),
                    name: None,
                    ready: true,
                    here: true,
                    by: Some("Ada".into()),
                    options: Default::default(),
                },
            ],
            spectators: vec![],
            host_ready: false,
            game: None,
            last_game: None,
            match_played: None,
        }],
        table: None,
        queue: None,
        games: vec![],
        house: House {
            models: vec![HouseModel {
                superseded_by: None,
                program: "OpenAI".into(),
                model: "gpt-6.2-astra".into(),
                name: "GPT-6.2-Astra".into(),
                choices: vec![HouseChoice {
                    agent: "Astra High".into(),
                    effort: Some("high".into()),
                    fast_mode: false,
                    supplements: vec![],
                    supports_clock_aware: false,
                    speeds: vec![],
                }],
            }],
            ..House::default()
        },
        bots: vec![],
        official: vec![],
    };
    let listed = listing(&lobby, &[], &|_| false);
    assert_eq!(
        listed[0].seats[1].display_name().as_deref(),
        Some("GPT-6.2-Astra High")
    );
}

#[test]
fn a_line_finds_what_the_models_say_of_its_game() {
    use dominion_protocol::transcript::{Assessment, SeatAssessments};
    use dominion_web::lobby::assessments::{latest, points};
    use dominion_web::notes::Standing;
    let said = |history: &[(u32, &str)]| SeatAssessments {
        seat: 1,
        history: (history.iter())
            .map(|&(turn, standing)| Assessment {
                turn,
                standing: standing.into(),
            })
            .collect(),
        read: String::new(),
    };
    let all = [
        ("77".to_string(), vec![said(&[(1, "even")])]),
        ("dominion.games-77".to_string(), vec![said(&[(2, "ahead")])]),
    ]
    .into();
    let lobby = Lobby {
        card_pools: Default::default(),
        version: 1,
        you: None,
        online: 0,
        searching: Searching::default(),
        tables: vec![],
        table: None,
        queue: None,
        games: vec![],
        house: Default::default(),
        bots: vec![],
        official: vec![],
    };
    let arena = listing(&lobby, &[game("77", &["Ada", "Bob"], true, true)], &|_| {
        false
    });
    assert_eq!(arena[0].assessments(&all)[0].history[0].standing, "even");
    let official = dominion_web::lobby::tables::Line {
        official: Some("main".into()),
        ..arena[0].clone()
    };
    assert_eq!(
        official.assessments(&all)[0].history[0].standing,
        "ahead",
        "a dominion.games id may be an Arena game's too"
    );

    let unclear = said(&[(1, "far ahead"), (3, "far behind"), (4, "unclear")]);
    assert_eq!(latest(&unclear), Some((Standing::Unclear, 4)));
    let xs: Vec<f64> = points(&unclear, 4, 0.0).iter().map(|p| p.0).collect();
    assert_eq!(
        xs,
        [12.5, 62.5],
        "an unclear game has no place on the chart"
    );
    let ys: Vec<f64> = points(&unclear, 4, 0.0).iter().map(|p| p.1).collect();
    assert!(ys[0] < 50.0 && ys[1] > 50.0);
    assert_eq!(latest(&said(&[(1, "winning")])), None);
}

#[test]
fn a_square_says_how_much_of_an_expansion_is_played() {
    use dominion_protocol::lobby::{CardCount, Expansion};
    use dominion_web::lobby::coverage::{Support, cell_title, share};
    let count = |piles, landscapes| CardCount { piles, landscapes };
    let all = count(25, 20);
    for (piles, support, percent) in [
        (25, Support::All, 100),
        (24, Support::Most, 96),
        (19, Support::Most, 76),
        (18, Support::Some, 72),
        (1, Support::Some, 4),
        (0, Support::None, 0),
    ] {
        assert_eq!(
            (Support::of(piles, all.piles), share(piles, all.piles)),
            (support, percent),
            "{piles}"
        );
    }
    let expansion = |cards| Expansion {
        name: "Renaissance".into(),
        counted: true,
        cards,
    };
    assert_eq!(
        cell_title(&expansion(all), count(19, 20)),
        "Renaissance: 19 of 25 Kingdom piles, 20 of 20 landscapes"
    );
    assert_eq!(
        cell_title(&expansion(count(25, 0)), count(0, 0)),
        "Renaissance: 0 of 25 Kingdom piles"
    );
}

#[test]
fn each_leaderboard_has_an_address() {
    use dominion_protocol::lobby::Pool;
    use dominion_web::app::Route;
    use dominion_web::lobby::Board;
    for (board, address) in [
        (Board::Pool(Pool::Wide), "/leaderboard"),
        (
            Board::Pool(Pool::BasePlusFive),
            "/leaderboard/pool/base-plus-five",
        ),
        (Board::Pool(Pool::Base), "/leaderboard/pool/base"),
        (Board::Pool(Pool::Custom(7)), "/leaderboard/pool/pool-7"),
        (Board::Cards, "/leaderboard/cards"),
        (Board::Series, "/leaderboard/coachs-pick"),
        (Board::Online, "/leaderboard/dominion.games"),
    ] {
        assert_eq!(board.route().to_string(), address);
        assert_eq!(address.parse::<Route>().ok(), Some(board.route()));
    }
    for pool in Pool::ALL {
        assert_eq!(serde_json::to_value(pool).unwrap(), pool.slug());
    }
    let unknown = "/leaderboard/pool/nonsense".parse::<Route>().unwrap();
    assert!(matches!(unknown, Route::NotFound { .. }));
}
