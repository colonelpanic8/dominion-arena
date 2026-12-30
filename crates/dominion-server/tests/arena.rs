//! Accounts, the lobby and finished games' records, driven through the `Arena`.

use dominion_agent::Answer;
use dominion_engine::PlayerId;
use dominion_protocol::lobby::{
    Arranged, Beyond, ChatKind, Credentials, FeaturedPool, History, HistoryQuery, Leader,
    LeaderboardQuery, MatchRequest, NewInvite, NewTable, Opponents, PlayedBy, Pool, QueueState,
    Ranked, SeatEdit, SeatKind, Source, TableSpec, UndoRule, UserKind, Venue,
};
use dominion_server::arena::{Arena, Error, Ident, Settings, SkillAnchor};
use dominion_server::hub::{Hub, Seat, Timing};
use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

const IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

fn arena() -> Arc<Arena> {
    Arena::open(Arc::new(Hub::default()), Settings::default()).unwrap()
}

fn register(arena: &Arena, name: &str) -> Ident {
    let credentials = Credentials {
        name: name.into(),
        password: "correct horse".into(),
        invite: None,
    };
    let (_, token) = arena.register(IP, &credentials, None).unwrap();
    arena.identify(&token.unwrap()).unwrap()
}

fn guest(arena: &Arena, name: &str) -> Ident {
    let (_, token) = arena.guest(IP, Some(name)).unwrap();
    arena.identify(&token).unwrap()
}

/// A table of `host`'s that `others` have joined, everyone ready: its game's id.
fn start_table(arena: &Arena, spec: TableSpec, host: &Ident, others: &[&Ident]) -> String {
    let seats = Some(vec![SeatEdit::Open; others.len()]);
    let table = arena
        .new_table(
            host,
            &NewTable {
                spec,
                seats,
                watch: false,
            },
        )
        .unwrap();
    for other in others {
        arena.join_table(other, &table.id, None).unwrap();
        arena.ready(other, &table.id, true).unwrap();
    }
    let table = arena.ready(host, &table.id, true).unwrap();
    table.game.expect("the game started")
}

/// Plays `game` to its end with every decision's first option.
fn play_out(arena: &Arena, game: &str) {
    let hub = &arena.hub;
    for _ in 0..50_000 {
        let summary = hub.list().into_iter().find(|g| g.game_id == game).unwrap();
        let Some(deciding) = summary.deciding else {
            return;
        };
        let seat = Seat {
            game: game.into(),
            seat: dominion_engine::PlayerId(deciding),
            model: false,
        };
        let d = hub.view(&seat).unwrap().0.decision.unwrap();
        let min = d.min.unwrap_or(1).max(1) as usize;
        let picks = d.options.iter().take(min).map(|o| o.index).collect();
        hub.answer(&seat, &Answer::indices(&d.id, picks)).unwrap();
    }
    panic!("the game never ended");
}

#[test]
fn a_tables_featured_pool_deals_its_game_and_is_kept_in_the_record() {
    let arena = arena();
    let ada = register(&arena, "Ada");
    let bo = register(&arena, "Bo");
    let featured = FeaturedPool {
        kingdom: Some(2),
        landscapes: Some(1),
        ..FeaturedPool::new(vec!["Lab Rats".into(), "Scribe".into(), "Cairn".into()])
    };
    let spec = TableSpec {
        rated: false,
        featured: Some(featured.clone()),
        ..TableSpec::default()
    };
    let json = serde_json::to_value(&spec).unwrap();
    assert_eq!(
        json["featured"],
        serde_json::json!({"cards": ["Lab Rats", "Scribe", "Cairn"], "kingdom": 2, "landscapes": 1})
    );
    assert_eq!(serde_json::from_value::<TableSpec>(json).unwrap(), spec);
    let defaults: TableSpec =
        serde_json::from_value(serde_json::json!({"featured": {"cards": ["Arcana"]}})).unwrap();
    assert_eq!(
        defaults.featured,
        Some(FeaturedPool::new(vec!["Arcana".into()]))
    );
    let bad = TableSpec {
        rated: false,
        featured: Some(FeaturedPool::new(vec!["Estate".into()])),
        ..TableSpec::default()
    };
    let table = arena.new_table(&ada, &NewTable::default()).unwrap();
    let refused = arena.set_spec(&ada, &table.id, &bad).unwrap_err();
    assert!(
        refused.to_string().contains("Estate can't be featured"),
        "{refused}"
    );
    arena.leave_table(&ada).unwrap();

    let game = start_table(&arena, spec, &ada, &[&bo]);
    let summary = arena
        .hub
        .list()
        .into_iter()
        .find(|g| g.game_id == game)
        .unwrap();
    for card in ["Lab Rats", "Scribe", "Cairn"] {
        assert!(
            summary
                .kingdom
                .iter()
                .chain(&summary.landscapes)
                .any(|c| c == card),
            "{summary:?}"
        );
    }
    assert!(!summary.rated);
    arena
        .hub
        .resign(&my_seat(&arena, &ada, &game), "resigned")
        .unwrap();
    let history = finished(&arena, None, 10).unwrap();
    assert_eq!(history.games[0].featured, Some(featured));
}

#[test]
fn a_table_names_a_preset_and_its_record_keeps_the_name() {
    let arena = arena();
    let ada = register(&arena, "Ada");
    let bo = register(&arena, "Bo");
    let spec: TableSpec = serde_json::from_value(serde_json::json!({
        "rated": false,
        "sets": ["Base"],
        "featured": {"preset": "Arcana Preview"},
    }))
    .unwrap();
    let unknown = TableSpec {
        featured: Some(FeaturedPool::preset("Nope")),
        ..spec.clone()
    };
    let table = arena.new_table(&ada, &NewTable::default()).unwrap();
    let refused = arena.set_spec(&ada, &table.id, &unknown).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("\"Nope\" is no featured-pool preset"),
        "{refused}"
    );
    arena.leave_table(&ada).unwrap();

    let game = start_table(&arena, spec, &ada, &[&bo]);
    let summary = arena
        .hub
        .list()
        .into_iter()
        .find(|g| g.game_id == game)
        .unwrap();
    let arcana = |cards: &[String]| {
        (cards.iter())
            .map(|c| dominion_engine::Card::from_name(c).unwrap())
            .filter(|c| c.set() == dominion_engine::Set::Arcana)
            .filter(|c| c.kind() != dominion_engine::Kind::Study)
            .count()
    };
    assert_eq!(arcana(&summary.kingdom), 3, "{summary:?}");
    assert_eq!(arcana(&summary.landscapes), 1, "{summary:?}");
    arena
        .hub
        .resign(&my_seat(&arena, &ada, &game), "resigned")
        .unwrap();
    let record = finished(&arena, None, 10).unwrap().games[0]
        .featured
        .clone()
        .unwrap();
    assert_eq!(record.preset.as_deref(), Some("Arcana Preview"));
    assert_eq!(
        (record.cards.len(), record.kingdom, record.landscapes),
        (28, Some(3), Some(1))
    );
}

fn finished(arena: &Arena, user: Option<&str>, limit: usize) -> Result<History, Error> {
    arena.history(&HistoryQuery {
        user: user.map(str::to_string),
        limit: Some(limit),
        ..HistoryQuery::default()
    })
}

fn my_seat(arena: &Arena, ident: &Ident, game: &str) -> Seat {
    let lobby = arena.lobby(Some(ident));
    let mine = lobby.games.iter().find(|g| g.game_id == game).unwrap();
    arena.hub.claim(game, &mine.token).unwrap()
}

#[test]
fn accounts_sign_in_with_their_password_and_names_are_one_persons() {
    let arena = arena();
    let ada = register(&arena, "Ada");
    assert!(!ada.agent);
    let me = arena.me(&ada).unwrap();
    assert_eq!(
        (me.user.name.as_str(), me.user.kind),
        ("Ada", UserKind::Registered)
    );
    assert_eq!(me.user.rating, None);
    let again = Credentials {
        name: "ada".into(),
        password: "another one".into(),
        invite: None,
    };
    assert!(matches!(
        arena.register(IP, &again, None),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        arena.login(IP, &again),
        Err(Error::Unauthorized(_))
    ));
    let right = Credentials {
        name: " ADA ".into(),
        password: "correct horse".into(),
        invite: None,
    };
    let (_, token) = arena.login(IP, &right).unwrap();
    assert_eq!(arena.identify(&token), Some(ada.clone()));
    let short = Credentials {
        name: "Bo".into(),
        password: "short".into(),
        invite: None,
    };
    assert!(matches!(
        arena.register(IP, &short, None),
        Err(Error::BadRequest(_))
    ));
    arena.logout(&token);
    assert_eq!(arena.identify(&token), None);
}

#[test]
fn a_new_password_ends_the_other_sessions() {
    let arena = arena();
    let ada = register(&arena, "Ada");
    let login = Credentials {
        name: "Ada".into(),
        password: "correct horse".into(),
        invite: None,
    };
    let (_, here) = arena.login(IP, &login).unwrap();
    let (_, there) = arena.login(IP, &login).unwrap();
    let wrong = arena.set_password(&ada, &here, "not it", "battery staple");
    assert!(matches!(wrong, Err(Error::Unauthorized(_))));
    arena
        .set_password(&ada, &here, "correct horse", "battery staple")
        .unwrap();
    assert!(arena.identify(&here).is_some());
    assert_eq!(arena.identify(&there), None);
    assert!(arena.login(IP, &login).is_err());
}

#[test]
fn a_guest_who_registers_keeps_their_account() {
    let arena = arena();
    let guest = guest(&arena, "Wanderer");
    assert_eq!(arena.me(&guest).unwrap().user.kind, UserKind::Guest);
    let credentials = Credentials {
        name: String::new(),
        password: "correct horse".into(),
        invite: None,
    };
    let (me, token) = arena.register(IP, &credentials, Some(&guest)).unwrap();
    assert_eq!(token, None, "the guest's session goes on");
    assert_eq!(
        (me.user.name.as_str(), me.user.kind),
        ("Wanderer", UserKind::Registered)
    );
    let login = Credentials {
        name: "wanderer".into(),
        password: "correct horse".into(),
        invite: None,
    };
    let (_, token) = arena.login(IP, &login).unwrap();
    assert_eq!(arena.identify(&token), Some(guest));
}

#[test]
fn closed_servers_take_no_accounts_or_guests() {
    let settings = Settings {
        registration: false,
        guests: false,
        ..Settings::default()
    };
    let arena = Arena::open(Arc::new(Hub::default()), settings).unwrap();
    let credentials = Credentials {
        name: "Ada".into(),
        password: "correct horse".into(),
        invite: None,
    };
    assert!(matches!(
        arena.register(IP, &credentials, None),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(arena.guest(IP, None), Err(Error::Forbidden(_))));
}

#[test]
fn admins_invite_people_to_a_closed_server() {
    let dir = tempfile::tempdir().unwrap();
    let open = |settings: Settings| {
        let (hub, _) = Hub::open(dir.path(), Duration::from_secs(3600)).unwrap();
        Arena::open(Arc::new(hub), settings).unwrap()
    };
    register(&open(Settings::default()), "Root");
    let closed = Settings {
        registration: false,
        guests: false,
        admins: vec!["root".into()],
        ..Settings::default()
    };
    let arena = open(closed);
    let login = Credentials {
        name: "Root".into(),
        password: "correct horse".into(),
        invite: None,
    };
    let root = arena.identify(&arena.login(IP, &login).unwrap().1).unwrap();
    assert!(arena.me(&root).unwrap().admin);
    let new = NewInvite {
        uses: Some(2),
        note: Some("the Tuesday group".into()),
        ..NewInvite::default()
    };
    let invite = arena.new_invite(&root, &new).unwrap();
    assert_eq!(invite.by.as_deref(), Some("Root"));
    let join = |name: &str, code: Option<&str>| {
        let credentials = Credentials {
            name: name.into(),
            password: "correct horse".into(),
            invite: code.map(String::from),
        };
        arena.register(IP, &credentials, None)
    };
    assert!(matches!(join("Ada", None), Err(Error::Forbidden(_))));
    assert!(matches!(
        join("Ada", Some("NOPE-NOPE-NOPE")),
        Err(Error::Forbidden(_))
    ));
    let typed = invite.code.to_lowercase().replace('-', " ");
    let (_, token) = join("Ada", Some(&typed)).unwrap();
    let ada = arena.identify(&token.unwrap()).unwrap();
    assert!(!arena.me(&ada).unwrap().admin);
    assert!(matches!(
        arena.new_invite(&ada, &NewInvite::default()),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        join("Root", Some(&invite.code)),
        Err(Error::Conflict(_))
    ));
    join("Bo", Some(&invite.code)).unwrap();
    assert!(matches!(
        join("Cy", Some(&invite.code)),
        Err(Error::Forbidden(_))
    ));
    let listed = arena.invites(&root).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].used_by, ["Ada", "Bo"]);
    arena.revoke_invite(&root, &invite.code).unwrap();
    assert!(arena.invites(&root).unwrap().is_empty());
    assert!(
        arena
            .login(
                IP,
                &Credentials {
                    name: "Bo".into(),
                    ..login
                }
            )
            .is_ok()
    );
}

#[test]
fn one_address_makes_only_so_many_guests() {
    let arena = arena();
    let made = (0..40).filter(|_| arena.guest(IP, None).is_ok()).count();
    assert_eq!(made, 20);
    assert!(matches!(arena.guest(IP, None), Err(Error::TooMany(..))));
    let elsewhere: IpAddr = "10.0.0.7".parse().unwrap();
    assert!(arena.guest(elsewhere, None).is_ok());
}

#[test]
fn a_bot_signs_in_with_its_key_until_the_key_is_replaced() {
    let arena = arena();
    let ada = register(&arena, "Ada");
    let made = arena.new_bot(&ada, "Adabot").unwrap();
    assert_eq!(made.bot.kind, UserKind::Bot);
    assert_eq!(made.bot.owner.as_deref(), Some("Ada"));
    let bot = arena.identify(&made.key).unwrap();
    assert!(bot.agent);
    assert_eq!(arena.me(&ada).unwrap().bots.len(), 1);
    let replaced = arena.new_bot_key(&ada, "adabot").unwrap();
    assert_eq!(arena.identify(&made.key), None);
    assert_eq!(arena.identify(&replaced.key), Some(bot));
    let wanderer = guest(&arena, "Wanderer");
    assert!(matches!(
        arena.new_bot(&wanderer, "Wanderbot"),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        arena.new_bot_key(&wanderer, "Adabot"),
        Err(Error::Forbidden(_))
    ));
    arena.delete_bot(&ada, "Adabot").unwrap();
    assert_eq!(arena.identify(&replaced.key), None);
}

#[test]
fn the_banned_list_is_each_accounts_own() {
    let settings = Settings {
        banned_cards: vec!["Possession".into()],
        ..Settings::default()
    };
    let arena = Arena::open(Arc::new(Hub::default()), settings).unwrap();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    assert_eq!(arena.banned_cards(Some(&ada)), ["Possession"]);
    let names = ["witch".to_string(), "Witch".into(), "Delve".into()];
    assert_eq!(
        arena.set_banned_cards(&ada, &names).unwrap(),
        ["Witch", "Delve"]
    );
    assert_eq!(arena.banned_cards(Some(&ada)), ["Witch", "Delve"]);
    assert_eq!(arena.banned_cards(Some(&bo)), ["Possession"]);
    assert_eq!(arena.banned_cards(None), ["Possession"]);
    assert!(arena.set_banned_cards(&ada, &["Copper".into()]).is_err());
}

#[test]
fn automatch_deals_only_from_the_players_allowed_cards() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let base = arena.set_allowed_cards(&ada, &["Base".into()]).unwrap();
    assert!(base.contains(&"Village".to_string()) && !base.contains(&"Adventurer".into()));
    assert_eq!(arena.allowed_cards(Some(&ada)), base);
    assert!(arena.set_allowed_cards(&ada, &["Copper".into()]).is_err());
    let few: Vec<String> = base[..9].to_vec();
    arena.set_allowed_cards(&bo, &few).unwrap();
    arena.search(&ada, &MatchRequest::default()).unwrap();
    let waiting = arena.search(&bo, &MatchRequest::default()).unwrap();
    assert_eq!(waiting.state, QueueState::Searching);
    arena.set_allowed_cards(&bo, &[]).unwrap();
    assert!(arena.allowed_cards(Some(&bo)).is_empty());
    let game = (arena.search(&bo, &MatchRequest::default()).unwrap())
        .game_id
        .unwrap();
    let config = arena.hub.configuration(&game).unwrap();
    assert_eq!(config.kingdom.len(), 10);
    assert!(
        config
            .kingdom
            .iter()
            .all(|c| base.iter().any(|b| b == c.name()))
    );
    assert!(config.landscapes.is_empty());
}

const BASE_PLUS_FIVE: [&str; 6] = [
    "Base",
    "Intrigue",
    "Seaside",
    "Prosperity",
    "Hinterlands",
    "Renaissance",
];

/// The sets the last game to end was dealt from.
fn dealt(arena: &Arena) -> HashSet<&'static str> {
    let record = &finished(arena, None, 1).unwrap().games[0];
    (record.kingdom.iter().chain(&record.landscapes))
        .map(|n| dominion_engine::Card::from_name(n).unwrap().set().name())
        .collect()
}

fn in_pool(pool: Pool) -> MatchRequest {
    MatchRequest {
        pool: Some(pool),
        ..MatchRequest::default()
    }
}

#[test]
fn a_game_is_dealt_from_the_widest_pool_its_players_share_and_moves_only_ratings_there() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    rated_win(&arena, &ada, &bo);
    let lists: Vec<String> = BASE_PLUS_FIVE.map(String::from).to_vec();
    arena.set_allowed_cards(&bo, &lists).unwrap();
    rated_win(&arena, &bo, &ada);
    assert!(dealt(&arena).iter().all(|s| BASE_PLUS_FIVE.contains(s)));

    let [ada_now, bo_now] = [&ada, &bo].map(|who| arena.me(who).unwrap());
    assert!(ada_now.rating.rating > 1500.0 && bo_now.rating.rating < 1500.0);
    let ([ada_five], [bo_five]) = (&ada_now.pools[..], &bo_now.pools[..]) else {
        panic!("{:?} {:?}", ada_now.pools, bo_now.pools);
    };
    assert_eq!(ada_five.pool, Pool::BasePlusFive);
    assert!(ada_five.rating.rating < 1500.0 && bo_five.rating.rating > 1500.0);
    assert_eq!((ada_now.rating.games, ada_five.rating.games), (1, 1));
    let names = |pool| {
        let q = LeaderboardQuery {
            pool,
            ..LeaderboardQuery::default()
        };
        let board = arena.leaderboard(&q).unwrap();
        (board.players.into_iter())
            .map(|p| p.user.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(Pool::Wide), ["Ada", "Bo"]);
    assert_eq!(names(Pool::BasePlusFive), ["Bo", "Ada"]);
    assert!(names(Pool::Base).is_empty());
    let record = &finished(&arena, None, 10).unwrap().games[0];
    assert_eq!(record.pool, Some(Pool::BasePlusFive));
    let bo_row = record.players.iter().find(|p| p.name == "Bo").unwrap();
    assert_eq!(bo_row.rating, Some((1500.0, bo_five.rating.rating)));
}

#[test]
fn a_search_may_ask_for_a_card_pool() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    arena.search(&ada, &in_pool(Pool::Base)).unwrap();
    let other = arena.search(&bo, &in_pool(Pool::Wide)).unwrap();
    assert_eq!(other.state, QueueState::Searching);
    let found = arena.search(&bo, &MatchRequest::default()).unwrap();
    let game = found.game_id.unwrap();
    (arena.hub)
        .resign(&my_seat(&arena, &ada, &game), "resigned")
        .unwrap();
    let record = &finished(&arena, None, 1).unwrap().games[0];
    assert!(record.rated);
    assert_eq!(record.pool, Some(Pool::Base));
    assert_eq!(dealt(&arena), HashSet::from(["Base"]));

    arena.set_allowed_cards(&bo, &["Base".into()]).unwrap();
    assert!(matches!(
        arena.search(&bo, &in_pool(Pool::Wide)),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn players_no_pool_fits_play_unrated() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let two = ["Intrigue", "Prosperity"].map(String::from);
    arena.set_allowed_cards(&bo, &two).unwrap();
    arena.search(&ada, &MatchRequest::default()).unwrap();
    let found = arena.search(&bo, &MatchRequest::default()).unwrap();
    let game = found.game_id.unwrap();
    (arena.hub)
        .resign(&my_seat(&arena, &ada, &game), "resigned")
        .unwrap();
    let record = &finished(&arena, None, 1).unwrap().games[0];
    assert_eq!((record.rated, record.pool), (false, None));
    assert!(arena.me(&ada).unwrap().pools.is_empty());
}

#[test]
fn a_table_says_which_card_pool_its_game_is_in() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let table = arena.new_table(&ada, &NewTable::default()).unwrap();
    assert_eq!((table.pool, table.missing.len()), (Some(Pool::Wide), 0));
    let set = |sets: &[&str], rated| {
        let spec = TableSpec {
            rated,
            sets: sets.iter().map(|s| s.to_string()).collect(),
            ..TableSpec::default()
        };
        arena.set_spec(&ada, &table.id, &spec)
    };
    assert_eq!(
        set(&BASE_PLUS_FIVE, true).unwrap().pool,
        Some(Pool::BasePlusFive)
    );
    let two = ["Base", "Intrigue"];
    assert!(matches!(set(&two, true), Err(Error::BadRequest(_))));
    let few = set(&two, false).unwrap();
    assert_eq!((few.pool, few.missing.len()), (None, 14));
    assert_eq!(set(&[], true).unwrap().pool, Some(Pool::Wide));
    arena.set_allowed_cards(&bo, &["Base".into()]).unwrap();
    let joined = arena.join_table(&bo, &table.id, None).unwrap();
    assert_eq!(joined.pool, Some(Pool::Base));
}

#[test]
fn only_an_admin_host_can_rate_a_custom_deal() {
    let settings = Settings {
        admins: vec!["Ada".into()],
        ..Settings::default()
    };
    let arena = Arena::open(Arc::default(), settings).unwrap();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let custom = TableSpec {
        pool: Some(Pool::BasePlusFive),
        kingdom: vec!["Village".into()],
        ..TableSpec::default()
    };
    let new = NewTable {
        spec: custom.clone(),
        ..Default::default()
    };
    assert!(matches!(
        arena.new_table(&bo, &new),
        Err(Error::Forbidden(_))
    ));
    let t = arena.new_table(&bo, &NewTable::default()).unwrap();
    assert!(matches!(
        arena.set_spec(&bo, &t.id, &custom),
        Err(Error::Forbidden(_))
    ));
    assert_eq!(arena.table(&t.id).unwrap().spec, TableSpec::default());
    arena.leave_table(&bo).unwrap();
    let game = start_table(&arena, custom.clone(), &ada, &[&bo]);
    let meta = arena.hub.meta(&game).unwrap();
    assert!(meta.rated);
    assert_eq!(meta.pool, Some(Pool::BasePlusFive));
    assert!(
        arena
            .hub
            .configuration(&game)
            .unwrap()
            .kingdom
            .contains(&dominion_engine::Card::Village)
    );
    arena
        .hub
        .resign(&my_seat(&arena, &ada, &game), "resigned")
        .unwrap();
    let table = arena
        .new_table(
            &ada,
            &NewTable {
                spec: custom,
                ..Default::default()
            },
        )
        .unwrap();
    arena.join_table(&bo, &table.id, None).unwrap();
    assert_eq!(table.pool, Some(Pool::BasePlusFive));
    arena.leave_table(&ada).unwrap();
    assert_eq!(arena.table(&table.id).unwrap().pool, None);
}

#[test]
fn a_retired_pools_hand_picked_game_keeps_its_rating_after_restart() {
    use dominion_protocol::lobby::{PoolDefinition, PoolEdit};

    let dir = tempfile::tempdir().unwrap();
    let open = || {
        let hub = Hub::open(dir.path(), Duration::from_secs(3600)).unwrap().0;
        Arena::open(
            Arc::new(hub),
            Settings {
                admins: vec!["Ada".into()],
                pools_file: Some(dir.path().join("config/pools.toml")),
                ..Settings::default()
            },
        )
        .unwrap()
    };
    let arena = open();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let previous = arena.card_pools();
    let id = previous.next_id();
    let mut pool = PoolDefinition {
        id,
        name: "Coastal".into(),
        sets: vec!["Base".into(), "Seaside".into()],
        may_miss: 0,
        retired: false,
    };
    let previous = arena
        .edit_pool(
            &ada,
            PoolEdit {
                previous,
                pool: pool.clone(),
            },
        )
        .unwrap();
    let spec = TableSpec {
        pool: Some(id),
        kingdom: [
            "Cellar", "Chapel", "Moat", "Village", "Workshop", "Militia", "Smithy", "Festival",
            "Market", "Mine",
        ]
        .map(String::from)
        .to_vec(),
        slots: Some(vec![]),
        ..Default::default()
    };
    let game = start_table(&arena, spec, &ada, &[&bo]);
    arena
        .hub
        .resign(&my_seat(&arena, &bo, &game), "resigned")
        .unwrap();
    pool.retired = true;
    arena.edit_pool(&ada, PoolEdit { previous, pool }).unwrap();
    drop(arena);

    let arena = open();
    let profile = arena.profile("Ada").unwrap();
    assert_eq!(profile.recent[0].pool, Some(id));
    assert_eq!(profile.pools.len(), 1);
    assert_eq!(profile.pools[0].pool, id);
    assert_eq!(profile.pools[0].rating.wins, 1);
    assert_eq!(profile.pools[0].history.len(), 1);
    assert!(arena.card_pools().get(id).unwrap().retired);
}

#[test]
fn exact_pools_require_every_pile_and_landscape_at_tables_and_in_searches() {
    let arena = arena();
    let ada = register(&arena, "Ada");
    for (pool, name) in [(Pool::Base, "Witch"), (Pool::BasePlusFive, "Star Chart")] {
        let spec = TableSpec {
            sets: pool.sets().iter().map(|s| s.to_string()).collect(),
            ..TableSpec::default()
        };
        arena.set_banned_cards(&ada, &[name.to_string()]).unwrap();
        assert!(matches!(
            arena.search(&ada, &in_pool(pool)),
            Err(Error::Conflict(_))
        ));
        let table = arena
            .new_table(
                &ada,
                &NewTable {
                    spec: spec.clone(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(table.pool, None);
        let full = TableSpec {
            respect_banned: false,
            ..spec
        };
        assert_eq!(
            arena.set_spec(&ada, &table.id, &full).unwrap().pool,
            Some(pool)
        );
        arena.set_banned_cards(&ada, &[]).unwrap();
        assert!(arena.search(&ada, &in_pool(pool)).is_ok());
    }
}

#[test]
fn a_table_starts_its_game_once_every_seat_is_taken_and_ready() {
    let arena = arena();
    let (ada, bo, cy) = (
        register(&arena, "Ada"),
        register(&arena, "Bo"),
        register(&arena, "Cy"),
    );
    let table = arena.new_table(&ada, &NewTable::default()).unwrap();
    assert_eq!(table.host, "Ada");
    assert_eq!(table.seats.len(), 2);
    assert_eq!(table.seats[1].kind, SeatKind::Open);
    // Ready alone starts nothing: a seat is open.
    assert_eq!(arena.ready(&ada, &table.id, true).unwrap().game, None);
    let joined = arena.join_table(&bo, &table.id, None).unwrap();
    assert_eq!(joined.seats[1].user.as_ref().unwrap().name, "Bo");
    assert!(matches!(
        arena.join_table(&cy, &table.id, None),
        Err(Error::Conflict(_))
    ));
    let rules = TableSpec {
        rated: false,
        kingdom: vec!["Village".into()],
        ..TableSpec::default()
    };
    assert!(matches!(
        arena.set_spec(&bo, &table.id, &rules),
        Err(Error::Forbidden(_))
    ));
    // New rules: nobody is ready for them yet.
    let changed = arena.set_spec(&ada, &table.id, &rules).unwrap();
    assert!(changed.seats.iter().all(|s| !s.ready));
    let none = TableSpec {
        kingdom: vec!["Copper".into()],
        ..TableSpec::default()
    };
    assert!(arena.set_spec(&ada, &table.id, &none).is_err());
    arena.ready(&ada, &table.id, true).unwrap();
    let started = arena.ready(&bo, &table.id, true).unwrap();
    let game = started.game.clone().expect("the game started");
    let summary = arena
        .hub
        .list()
        .into_iter()
        .find(|g| g.game_id == game)
        .unwrap();
    assert_eq!(summary.source, Source::Table);
    assert!(!summary.rated && summary.watchable);
    assert!(summary.kingdom.contains(&"Village".to_string()));
    let mut names = summary.names.clone();
    names.sort();
    assert_eq!(names, ["Ada", "Bo"]);
    let users: Vec<&str> = (summary.users.iter())
        .map(|u| u.as_ref().unwrap().name.as_str())
        .collect();
    assert_eq!(users, summary.names);
    // Each account is handed its own seat's token, and nobody else's.
    for (ident, name) in [(&ada, "Ada"), (&bo, "Bo")] {
        let lobby = arena.lobby(Some(ident));
        assert_eq!(lobby.table.as_ref().unwrap().id, table.id);
        let [mine] = lobby.games.as_slice() else {
            panic!("{:?}", lobby.games);
        };
        assert_eq!(
            (mine.game_id.as_str(), mine.name.as_str()),
            (game.as_str(), name)
        );
        let seat = arena.hub.claim(&game, &mine.token).unwrap();
        assert_eq!(arena.hub.seat_name(&seat).unwrap(), name);
    }
    assert!(arena.lobby(Some(&cy)).games.is_empty());
    assert!(arena.lobby(None).games.is_empty());
    assert!(matches!(
        arena.set_spec(&ada, &table.id, &rules),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn the_host_hands_out_the_tokens_of_token_seats() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let new = NewTable {
        spec: TableSpec::default(),
        seats: Some(vec![SeatEdit::Token("Robo".into()), SeatEdit::Open]),
        watch: false,
    };
    let table = arena.new_table(&ada, &new).unwrap();
    arena.join_table(&bo, &table.id, None).unwrap();
    arena.ready(&bo, &table.id, true).unwrap();
    let game = arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
    let summary = arena
        .hub
        .list()
        .into_iter()
        .find(|g| g.game_id == game)
        .unwrap();
    assert!(
        !summary.rated,
        "a seat without an account plays for no rating"
    );
    let tokens = arena.lobby(Some(&ada)).table.unwrap().tokens;
    let [robo] = tokens.as_slice() else {
        panic!("{tokens:?}");
    };
    assert_eq!(robo.name, "Robo");
    let seat = arena.hub.claim(&game, &robo.token).unwrap();
    assert_eq!(arena.hub.seat_name(&seat).unwrap(), "Robo");
    assert!(arena.lobby(Some(&bo)).table.unwrap().tokens.is_empty());
}

#[test]
fn the_host_arranges_the_seats_and_the_next_player_hosts_when_they_leave() {
    let arena = arena();
    let (ada, bo, cy) = (
        register(&arena, "Ada"),
        register(&arena, "Bo"),
        register(&arena, "Cy"),
    );
    let table = arena.new_table(&ada, &NewTable::default()).unwrap();
    arena.join_table(&bo, &table.id, None).unwrap();
    let seats = [
        SeatEdit::Open,
        SeatEdit::Player("Ada".into()),
        SeatEdit::Token("Robo".into()),
    ];
    // Bo is left out: removed from the table.
    let arranged = arena.set_seats(&ada, &table.id, &seats).unwrap();
    let kinds: Vec<SeatKind> = arranged.seats.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [SeatKind::Open, SeatKind::Player, SeatKind::Token]);
    assert_eq!(arena.lobby(Some(&bo)).table, None);
    assert!(
        arena
            .set_seats(&ada, &table.id, &[SeatEdit::Open, SeatEdit::Open])
            .is_err()
    );
    assert!(matches!(
        arena.set_seats(&bo, &table.id, &seats),
        Err(Error::Forbidden(_))
    ));
    arena.join_table(&cy, &table.id, Some(0)).unwrap();
    arena.leave_table(&ada).unwrap();
    assert_eq!(arena.table(&table.id).unwrap().host, "Cy");
    // Sitting down elsewhere leaves this table, which goes with its last player.
    arena.new_table(&cy, &NewTable::default()).unwrap();
    assert!(matches!(arena.table(&table.id), Err(Error::NotFound(_))));
}

#[test]
fn automatch_pairs_searches_that_fit_each_other() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let bot = {
        let key = arena.new_bot(&ada, "Adabot").unwrap().key;
        arena.identify(&key).unwrap()
    };
    let humans = MatchRequest {
        opponents: Opponents::Humans,
        ..MatchRequest::default()
    };
    let status = arena.search(&ada, &humans).unwrap();
    assert_eq!(status.state, QueueState::Searching);
    // A bot is no human, and plays its owner for nothing anyway.
    let waiting = arena.search(&bot, &MatchRequest::default()).unwrap();
    assert_eq!(waiting.state, QueueState::Searching);
    let lobby = arena.lobby(Some(&bo));
    assert_eq!((lobby.searching.humans, lobby.searching.agents), (1, 1));
    let found = arena.search(&bo, &humans).unwrap();
    assert_eq!(found.state, QueueState::Matched);
    let game = found.game_id.unwrap();
    let ada_status = arena.queue_status(&ada).unwrap();
    assert_eq!(ada_status.game_id.as_deref(), Some(game.as_str()));
    assert_eq!(
        arena.queue_status(&bot).unwrap().state,
        QueueState::Searching
    );
    let summary = arena
        .hub
        .list()
        .into_iter()
        .find(|g| g.game_id == game)
        .unwrap();
    assert_eq!(summary.source, Source::Automatch);
    assert!(summary.rated);
    for ident in [&ada, &bo] {
        assert_eq!(arena.lobby(Some(ident)).games.len(), 1);
    }
    // In a timed game: no second search.
    assert!(matches!(
        arena.search(&ada, &humans),
        Err(Error::Conflict(_))
    ));
    arena.cancel_search(&ada);
    assert_eq!(arena.queue_status(&ada), None);
}

#[test]
fn a_users_bot_is_recorded_with_its_owner() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let bot = {
        let key = arena.new_bot(&ada, "Adabot").unwrap().key;
        arena.identify(&key).unwrap()
    };
    arena.search(&bot, &MatchRequest::default()).unwrap();
    let game = (arena.search(&bo, &MatchRequest::default()).unwrap())
        .game_id
        .unwrap();
    arena
        .hub
        .resign(&my_seat(&arena, &bot, &game), "resigned")
        .unwrap();
    let record = &finished(&arena, Some("Bo"), 10).unwrap().games[0];
    let by_name = |name: &str| {
        let seat = record.players.iter().find(|p| p.name == name).unwrap();
        seat.played_by.clone()
    };
    let owner = Some("Ada".to_string());
    assert_eq!(by_name("Adabot"), PlayedBy::Bot { owner });
    assert_eq!(by_name("Bo"), PlayedBy::Person);
    let ranked = |only| {
        let q = LeaderboardQuery {
            only,
            ..LeaderboardQuery::default()
        };
        let board = arena.leaderboard(&q).unwrap();
        let line = |p: &Leader| format!("{} {}", p.rank, p.user.name);
        board.players.iter().map(line).collect::<Vec<_>>()
    };
    assert_eq!(ranked(None), ["1 Bo", "2 Adabot"]);
    assert_eq!(ranked(Some(Ranked::People)), ["1 Bo"]);
    assert_eq!(ranked(Some(Ranked::Machines)), ["1 Adabot"]);
    assert_eq!(ranked(Some(Ranked::Bots)), ["1 Adabot"]);
    assert!(ranked(Some(Ranked::Agents)).is_empty());
}

#[test]
fn a_rated_game_moves_ratings_and_is_recorded() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    arena.search(&ada, &MatchRequest::default()).unwrap();
    let game = arena
        .search(&bo, &MatchRequest::default())
        .unwrap()
        .game_id
        .unwrap();
    arena
        .hub
        .resign(&my_seat(&arena, &bo, &game), "resigned")
        .unwrap();
    let (winner, loser) = (arena.me(&ada).unwrap(), arena.me(&bo).unwrap());
    assert!(winner.rating.rating > 1500.0 && loser.rating.rating < 1500.0);
    assert!(winner.rating.deviation < 350.0);
    assert_eq!((winner.stats.games, winner.stats.wins), (1, 1));
    assert_eq!((loser.stats.games, loser.stats.wins), (1, 0));
    assert_eq!((winner.rating.wins, loser.rating.wins), (1, 0));
    assert_eq!(
        winner.user.rating,
        Some(winner.rating.rating.round() as i32)
    );
    let history = finished(&arena, Some("bo"), 10).unwrap();
    let [record] = history.games.as_slice() else {
        panic!("{history:?}");
    };
    assert_eq!(
        (record.id.as_str(), record.reason.as_str()),
        (game.as_str(), "resigned")
    );
    assert!(record.rated && record.open);
    assert_eq!(
        (record.venue, record.arranged),
        (Venue::Arena, Some(Arranged::Automatch))
    );
    let bo_row = record.players.iter().find(|p| p.name == "Bo").unwrap();
    assert!(bo_row.resigned && bo_row.rank == 2);
    assert_eq!(bo_row.account.as_deref(), Some("Bo"));
    let (before, after) = bo_row.rating.unwrap();
    assert_eq!((before, after), (1500.0, loser.rating.rating));
    let board = arena.leaderboard(&Default::default()).unwrap();
    let names: Vec<&str> = board.players.iter().map(|p| p.user.name.as_str()).collect();
    assert_eq!(names, ["Ada", "Bo"]);
    assert_eq!(arena.profile("ADA").unwrap().recent.len(), 1);
    assert!(finished(&arena, Some("Nobody"), 10).is_err());
    // Free to search again.
    assert!(arena.search(&ada, &MatchRequest::default()).is_ok());
}

/// A rated automatch game between `winner` and `loser`.
fn rated_win(arena: &Arena, winner: &Ident, loser: &Ident) {
    arena.search(winner, &MatchRequest::default()).unwrap();
    let game = (arena.search(loser, &MatchRequest::default()).unwrap())
        .game_id
        .unwrap();
    (arena.hub)
        .resign(&my_seat(arena, loser, &game), "resigned")
        .unwrap();
}

#[test]
fn ratings_are_read_off_on_dominion_games_scale_once_the_anchors_are_settled() {
    let anchor = |player: &str, skill| SkillAnchor {
        player: player.into(),
        skill,
    };
    let settings = Settings {
        skill_anchors: vec![anchor("Ada", 40.0), anchor("Bo", 30.0)],
        ..Settings::default()
    };
    let arena = Arena::open(Arc::new(Hub::default()), settings).unwrap();
    let (ada, bo, cy) = (
        register(&arena, "Ada"),
        register(&arena, "Bo"),
        register(&arena, "Cy"),
    );
    rated_win(&arena, &ada, &bo);
    let official = |name: &str| arena.profile(name).unwrap().rating.official;
    assert_eq!(official("Ada"), None, "an anchor new here is no anchor yet");
    while (arena.me(&ada).unwrap().rating.deviation).max(arena.me(&bo).unwrap().rating.deviation)
        > 100.0
    {
        for _ in 0..3 {
            rated_win(&arena, &ada, &bo);
        }
        rated_win(&arena, &bo, &ada);
    }
    let (ada_skill, bo_skill) = (official("Ada").unwrap(), official("Bo").unwrap());
    assert!((ada_skill.skill - 40.0).abs() < 1e-9 && ada_skill.beyond.is_none());
    assert!((bo_skill.skill - 30.0).abs() < 1e-9, "{bo_skill:?}");
    assert!(bo_skill.deviation > 0.0 && bo_skill.deviation < 10.0);
    rated_win(&arena, &bo, &cy);
    let cy_skill = official("Cy").unwrap();
    assert_eq!(cy_skill.beyond, Some(Beyond::Below));
    let board = arena.leaderboard(&Default::default()).unwrap();
    assert!(board.players.iter().all(|p| p.rating.official.is_some()));
    assert_eq!(arena.me(&cy).unwrap().rating.official, Some(cy_skill));
}

#[test]
fn a_guests_game_is_recorded_and_moves_no_rating() {
    let arena = arena();
    let (ada, wanderer) = (register(&arena, "Ada"), guest(&arena, "Wanderer"));
    let spec = TableSpec {
        turn_limit: Some(2),
        ..TableSpec::default()
    };
    let game = start_table(&arena, spec, &ada, &[&wanderer]);
    play_out(&arena, &game);
    let me = arena.me(&ada).unwrap();
    assert_eq!(
        (me.rating.games, me.rating.rating, me.stats.games),
        (0, 1500.0, 1)
    );
    let record = &finished(&arena, None, 10).unwrap().games[0];
    assert_eq!(
        (record.rated, record.reason.as_str()),
        (false, "turn-limit")
    );
    assert!(record.players.iter().all(|p| p.rating.is_none()));
    assert!(
        arena
            .leaderboard(&Default::default())
            .unwrap()
            .players
            .is_empty()
    );
    // The table is free for another game.
    let table = arena.lobby(Some(&ada)).table.unwrap();
    let info = arena.table(&table.id).unwrap();
    assert_eq!((info.game, info.last_game), (None, Some(game)));
    assert!(info.seats.iter().all(|s| !s.ready));
}

#[test]
fn a_player_who_takes_too_long_in_a_timed_game_forfeits() {
    let settings = Settings {
        timing: Timing {
            away: Duration::ZERO,
            decision: Duration::from_millis(20),
        },
        ..Settings::default()
    };
    let arena = Arena::open(Arc::new(Hub::default()), settings).unwrap();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let untimed = TableSpec {
        timed: false,
        ..TableSpec::default()
    };
    let slow = start_table(&arena, untimed, &ada, &[&bo]);
    std::thread::sleep(Duration::from_millis(40));
    arena.sweep();
    let running = |game: &str| {
        let games = arena.hub.list();
        games
            .into_iter()
            .find(|g| g.game_id == game)
            .unwrap()
            .running
    };
    assert!(
        running(&slow),
        "an untimed game waits for as long as it takes"
    );
    arena
        .hub
        .resign(&my_seat(&arena, &ada, &slow), "resigned")
        .unwrap();

    let timed = start_table(&arena, TableSpec::default(), &ada, &[&bo]);
    let view = arena
        .hub
        .seat_view(&my_seat(&arena, &ada, &timed), None)
        .unwrap();
    assert!(view.meta.timed && view.meta.forfeit_at.is_some());
    let deciding = view.deciding.unwrap();
    std::thread::sleep(Duration::from_millis(40));
    arena.sweep();
    assert!(!running(&timed));
    let record = &finished(&arena, None, 1).unwrap().games[0];
    assert_eq!(record.reason, "abandoned");
    let quitter = record.players.iter().find(|p| p.resigned).unwrap();
    assert_eq!(quitter.seat, deciding);
}

#[test]
fn chat_is_for_the_lobby_and_for_those_at_the_table() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    arena.say(&ada, "lobby", "  anyone for\na game? ").unwrap();
    let log = arena.chat_log("lobby", 0);
    assert_eq!(log.messages.len(), 1);
    assert_eq!(
        (log.messages[0].from.as_str(), log.messages[0].seq),
        ("Ada", 1)
    );
    assert_eq!(log.messages[0].text, "anyone for a game?");
    assert!(arena.chat_log("lobby", 1).messages.is_empty());
    assert!(matches!(
        arena.say(&ada, "lobby", "   "),
        Err(Error::BadRequest(_))
    ));
    let table = arena.new_table(&ada, &NewTable::default()).unwrap();
    let channel = format!("table-{}", table.id);
    assert!(matches!(
        arena.say(&bo, &channel, "hello"),
        Err(Error::Forbidden(_))
    ));
    arena.join_table(&bo, &table.id, None).unwrap();
    arena.say(&bo, &channel, "hello").unwrap();
    let texts: Vec<String> = (arena.chat_log(&channel, 0).messages.into_iter())
        .map(|m| m.text)
        .collect();
    assert_eq!(texts, ["Bo sat down.", "hello"]);
    // A burst is cut off.
    let said = (0..20)
        .filter(|_| arena.say(&ada, "lobby", "spam").is_ok())
        .count();
    assert_eq!(said, 7);
}

#[test]
fn accounts_sessions_and_records_outlive_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        let (hub, _) = Hub::open(dir.path(), Duration::from_secs(3600)).unwrap();
        Arena::open(Arc::new(hub), Settings::default()).unwrap()
    };
    let (token, game) = {
        let arena = open();
        let credentials = Credentials {
            name: "Ada".into(),
            password: "correct horse".into(),
            invite: None,
        };
        let (_, token) = arena.register(IP, &credentials, None).unwrap();
        let ada = arena.identify(token.as_deref().unwrap()).unwrap();
        let bo = register(&arena, "Bo");
        arena.search(&ada, &MatchRequest::default()).unwrap();
        let game = arena
            .search(&bo, &MatchRequest::default())
            .unwrap()
            .game_id
            .unwrap();
        arena
            .hub
            .resign(&my_seat(&arena, &bo, &game), "resigned")
            .unwrap();
        (token.unwrap(), game)
    };
    // A server that stopped before noting the record written finds it there.
    let file = dir.path().join(format!("{game}.json"));
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains(r#""recorded":true"#));
    std::fs::write(
        &file,
        saved.replace(r#""recorded":true"#, r#""recorded":false"#),
    )
    .unwrap();
    let arena = open();
    let ada = arena.identify(&token).expect("the session is still good");
    let me = arena.me(&ada).unwrap();
    assert_eq!(me.user.name, "Ada");
    assert!(me.rating.rating > 1500.0);
    assert_eq!((me.rating.games, me.stats.games, me.stats.wins), (1, 1, 1));
    let history = finished(&arena, Some("Ada"), 10).unwrap();
    assert_eq!(
        history.games.len(),
        1,
        "recorded once, not again on reopening"
    );
    assert_eq!(history.games[0].id, game);
    let login = Credentials {
        name: "Bo".into(),
        password: "correct horse".into(),
        invite: None,
    };
    let (_, bo) = arena.login(IP, &login).unwrap();
    let bo = arena.identify(&bo).unwrap();
    // The seat is still Bo's while the finished game is kept.
    assert_eq!(arena.lobby(Some(&bo)).games[0].game_id, game);
    let wanderer = guest(&arena, "Wanderer");
    assert_ne!(wanderer.user, ada.user);
    assert_ne!(wanderer.user, bo.user);
}

/// Answers the deciding seat's open decision with its first option. The seat.
fn answer_first(arena: &Arena, game: &str) -> Seat {
    let summary = arena
        .hub
        .list()
        .into_iter()
        .find(|g| g.game_id == game)
        .unwrap();
    let seat = Seat {
        game: game.into(),
        seat: dominion_engine::PlayerId(summary.deciding.unwrap()),
        model: false,
    };
    let d = arena.hub.view(&seat).unwrap().0.decision.unwrap();
    let min = d.min.unwrap_or(1).max(1) as usize;
    let picks = d.options.iter().take(min).map(|o| o.index).collect();
    arena
        .hub
        .answer(&seat, &Answer::indices(&d.id, picks))
        .unwrap();
    seat
}

#[test]
fn answers_are_taken_back_only_where_the_table_allows_it() {
    use dominion_server::hub::HubError;
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let strict = TableSpec {
        turn_limit: Some(1),
        ..TableSpec::default()
    };
    let game = start_table(&arena, strict, &ada, &[&bo]);
    let seat = answer_first(&arena, &game);
    let view = arena.hub.seat_view(&seat, None).unwrap();
    assert_eq!(view.undo.rule, UndoRule::Off);
    assert!(!view.can_undo);
    let refused = arena.hub.undo(&seat, None);
    assert!(matches!(refused, Err(HubError::Forbidden(_))));
    arena
        .hub
        .resign(&my_seat(&arena, &ada, &game), "resigned")
        .unwrap();
    arena
        .hub
        .resign(&my_seat(&arena, &bo, &game), "resigned")
        .unwrap_err();

    let friendly = TableSpec {
        undo: UndoRule::Free,
        turn_limit: Some(1),
        ..TableSpec::default()
    };
    let game = start_table(&arena, friendly, &ada, &[&bo]);
    let seat = answer_first(&arena, &game);
    assert!(arena.hub.seat_view(&seat, None).unwrap().can_undo);
    assert!(arena.hub.undo(&seat, None).unwrap(), "nobody is asked");
    // Once it is over it has been recorded: the last answer stands.
    let mut last = seat;
    for _ in 0..10_000 {
        let running = arena
            .hub
            .list()
            .into_iter()
            .any(|g| g.game_id == game && g.running);
        if !running {
            break;
        }
        last = answer_first(&arena, &game);
    }
    assert!(!arena.hub.seat_view(&last, None).unwrap().can_undo);
    let refused = arena.hub.undo(&last, None);
    assert!(matches!(refused, Err(HubError::Forbidden(_))));
    assert_eq!(finished(&arena, Some("Ada"), 10).unwrap().games.len(), 2);
}

#[test]
fn an_automatch_undo_waits_for_the_opponent_to_allow_it() {
    use dominion_server::hub::HubError;
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    arena.search(&ada, &MatchRequest::default()).unwrap();
    let game = arena
        .search(&bo, &MatchRequest::default())
        .unwrap()
        .game_id
        .unwrap();
    let seat = answer_first(&arena, &game);
    let other = Seat {
        game: game.clone(),
        seat: PlayerId(1 - seat.seat.0),
        model: false,
    };
    let view = |s: &Seat| arena.hub.seat_view(s, None).unwrap();
    assert_eq!(view(&seat).undo.rule, UndoRule::Ask);
    assert!(view(&seat).can_undo && !view(&other).can_undo);

    assert!(!arena.hub.undo(&seat, None).unwrap(), "it waits");
    let request = view(&other).undo.request.unwrap();
    assert_eq!(request.by, seat.seat.0);
    assert_eq!((request.answers, request.waiting), (1, vec![other.seat.0]));
    let note = arena.hub.view(&other).unwrap().2.unwrap();
    assert!(note.contains("asks to take back 1 answer"), "{note}");
    assert!(matches!(
        arena.hub.answer_undo(&seat, true),
        Err(HubError::Conflict(_))
    ));
    assert!(!arena.hub.answer_undo(&other, false).unwrap());
    let refused = view(&seat);
    assert_eq!(refused.undo.request, None);
    assert_eq!(refused.undo.refused_by, Some(other.seat.0));
    assert_eq!(refused.undos, 0);
    let said = arena.chat_log(&format!("game-{game}"), 0).messages;
    let last = said.last().unwrap();
    assert_eq!(last.kind, ChatKind::System);
    let v = view(&seat).view;
    let (asker, refuser) = (v.you.unwrap().name, v.opponents[0].name.clone());
    assert_eq!(last.text, format!("{refuser} refused {asker}'s undo."));

    assert!(!arena.hub.undo(&seat, None).unwrap());
    assert_eq!(view(&seat).undo.refused_by, None);
    arena.hub.cancel_undo(&seat).unwrap();
    assert_eq!(view(&other).undo.request, None);

    assert!(!arena.hub.undo(&seat, None).unwrap());
    let decision = view(&seat).view.decision;
    assert!(arena.hub.answer_undo(&other, true).unwrap());
    let undone = view(&seat);
    assert_eq!((undone.undos, undone.undo.request), (1, None));
    assert!(!undone.can_undo, "its only answer was taken back");
    assert_ne!(undone.view.decision, decision);

    // Answering withdraws the asking seat's request.
    let seat = answer_first(&arena, &game);
    assert!(!arena.hub.undo(&seat, None).unwrap());
    if arena
        .hub
        .seat_view(&seat, None)
        .unwrap()
        .view
        .decision
        .is_some()
    {
        answer_first(&arena, &game);
        assert_eq!(view(&seat).undo.request, None);
    }
    let _ = arena.hub.cancel_undo(&seat);

    // A refusal lasts until anyone answers.
    let seat = answer_first(&arena, &game);
    let other = Seat {
        seat: PlayerId(1 - seat.seat.0),
        ..seat.clone()
    };
    assert!(!arena.hub.undo(&seat, None).unwrap());
    assert!(!arena.hub.answer_undo(&other, false).unwrap());
    assert!(view(&seat).undo.refused_by.is_some());
    answer_first(&arena, &game);
    assert_eq!(view(&seat).undo.refused_by, None);
}

#[test]
fn an_account_has_a_picture_only_when_it_is_an_image_and_others_see_its_version() {
    let arena = arena();
    let ada = register(&arena, "Ada");
    let refused = |image: &[u8]| matches!(arena.set_avatar(&ada, image), Err(Error::BadRequest(_)));
    assert!(refused(b"<svg xmlns='http://www.w3.org/2000/svg'/>"));
    let mut big = vec![0xff, 0xd8, 0xff];
    big.resize(64 * 1024 + 1, 0);
    assert!(refused(&big));
    assert_eq!(arena.me(&ada).unwrap().user.avatar, None);

    let jpeg = [0xff, 0xd8, 0xff, 0xe0, 1, 2, 3];
    let set = arena.set_avatar(&ada, &jpeg).unwrap().user.avatar;
    assert!(set.is_some());
    assert_eq!(
        arena.avatar("ada").unwrap(),
        ("image/jpeg".into(), jpeg.to_vec())
    );
    assert_eq!(arena.profile("Ada").unwrap().user.avatar, set);

    assert_eq!(arena.clear_avatar(&ada).unwrap().user.avatar, None);
    assert!(matches!(arena.avatar("Ada"), Err(Error::NotFound(_))));
}

#[test]
fn finished_games_populate_advanced_global_and_player_stats_and_backfill_from_store() {
    use dominion_protocol::stats::{BoardTerm, StatsQuery};

    let dir = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::open(dir.path(), Duration::from_secs(3600)).unwrap().0);
    let arena = Arena::open(hub, Settings::default()).unwrap();
    let ada = register(&arena, "Ada");
    let bob = register(&arena, "Bob");

    let spec = TableSpec {
        kingdom: vec![
            "Village".into(),
            "Smithy".into(),
            "Chapel".into(),
            "Market".into(),
            "Moat".into(),
            "Cellar".into(),
            "Workshop".into(),
            "Militia".into(),
            "Mine".into(),
            "Festival".into(),
        ],
        turn_limit: Some(4),
        rated: false,
        randomize_order: false,
        ..TableSpec::default()
    };
    let game = start_table(&arena, spec, &ada, &[&bob]);
    play_out(&arena, &game);

    let global = arena.global_stats(&StatsQuery::default()).unwrap();
    let mut parts = arena.stats_summary(&StatsQuery::default()).unwrap();
    assert!(parts.cards.is_empty());
    parts.cards = arena.card_stats(&StatsQuery::default()).unwrap();
    assert_eq!(parts, global);
    assert_eq!(global.overview.games, 1);
    // Turn-limit games are classified as "other" and excluded from decided turn/VP averages.
    assert_eq!(global.overview.decided_games, 0);
    assert_eq!(global.overview.other_endings, 1);
    assert_eq!(global.playstyle.detailed_games, 1);
    assert_eq!(global.playstyle.seat_games, 2);
    assert_eq!(global.players.len(), 2);
    assert!(
        global
            .cards
            .iter()
            .any(|c| c.card == "Village" && c.detailed_board_games == 1)
    );
    assert!(
        global
            .board_tags
            .iter()
            .any(|t| t.id == "trashing" && t.games == 1)
    );

    let with_chapel = arena
        .global_stats(&StatsQuery {
            cards: vec![BoardTerm::has("Chapel")],
            ..StatsQuery::default()
        })
        .unwrap();
    assert_eq!(with_chapel.overview.games, 1);

    let with_witch = arena
        .global_stats(&StatsQuery {
            cards: vec![BoardTerm::has("Witch")],
            ..StatsQuery::default()
        })
        .unwrap();
    assert_eq!(with_witch.overview.games, 0);

    let ada_stats = arena.player_stats("Ada", &StatsQuery::default()).unwrap();
    assert_eq!(ada_stats.overview.games, 1);
    assert_eq!(ada_stats.playstyle.detailed_games, 1);
    assert!(ada_stats.field_playstyle.is_some());
    assert!(ada_stats.cards.iter().any(|c| c.card == "Village"));

    let history = finished(&arena, None, 10).unwrap();
    let flow = history.games[0].flow.as_ref().unwrap();
    assert_eq!(flow.seats.len(), 2);
    assert!(global.playstyle.economy.coin_turns > 0);
    let filter = HistoryQuery {
        style: Some(flow.matchup.unwrap().key().into()),
        ..Default::default()
    };
    assert_eq!(arena.history(&filter).unwrap().games[0].id, game);

    // A legacy skip must remain retryable, even across several failed repairs.
    use dominion_server::hub::ActivityError;
    use std::fs;
    arena.hub.retire(&game).unwrap();
    let path = dir.path().join("expired").join(format!("{game}.json"));
    let bytes = fs::read(&path).unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("dominion.sqlite")).unwrap();
    conn.execute("UPDATE game_stats SET stats = ''", [])
        .unwrap();
    drop(conn);
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        arena.hub.game_activity(&game),
        Err(ActivityError::Missing)
    ));
    assert_eq!(arena.index_game_stats().unwrap(), 0);
    fs::create_dir(&path).unwrap();
    assert!(matches!(
        arena.hub.game_activity(&game),
        Err(ActivityError::Read(_))
    ));
    assert_eq!(arena.index_game_stats().unwrap(), 0);
    fs::remove_dir(&path).unwrap();
    fs::write(&path, b"{").unwrap();
    assert!(matches!(
        arena.hub.game_activity(&game),
        Err(ActivityError::Invalid(_))
    ));
    assert_eq!(arena.index_game_stats().unwrap(), 0);
    fs::write(&path, bytes).unwrap();
    assert_eq!(arena.index_game_stats().unwrap(), 1);
    assert_eq!(arena.index_game_stats().unwrap(), 0);
    let restored = arena.global_stats(&StatsQuery::default()).unwrap();
    assert_eq!(restored.playstyle.seat_games, 2);
    assert_eq!(restored.playstyle.economy, global.playstyle.economy);
    assert_eq!(
        arena.history(&filter).unwrap().games[0].flow.as_ref(),
        Some(flow)
    );

    // Simulate a legacy DB without cached game_stats, then verify index_game_stats rebuilds it.
    drop(arena);
    {
        let conn = rusqlite::Connection::open(dir.path().join("dominion.sqlite")).unwrap();
        conn.execute("DELETE FROM game_stats", []).unwrap();
    }
    let hub2 = Arc::new(Hub::open(dir.path(), Duration::from_secs(3600)).unwrap().0);
    let arena2 = Arena::open(hub2, Settings::default()).unwrap();
    let _ = arena2.index_game_stats().unwrap();
    assert_eq!(arena2.index_game_stats().unwrap(), 0);
    let rebuilt = arena2.global_stats(&StatsQuery::default()).unwrap();
    assert_eq!(rebuilt.playstyle.detailed_games, 1);
    assert_eq!(rebuilt.playstyle.seat_games, 2);
}
