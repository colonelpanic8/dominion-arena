//! Players' own bots: connected with their API keys, seated by others, and told the seats
//! they hold.

mod common;

use dominion_protocol::lobby::{
    BotClosed, BotGames, BotKey, BotOffer, Credentials, MatchRequest, NewTable, Opponents,
    QueueState, SeatEdit, SeatKind, TableSpec,
};
use dominion_server::arena::{Arena, Error, Ident, Settings};
use dominion_server::hub::Hub;
use dominion_server::{Options, arena::BotConnection};
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

fn arena() -> Arc<Arena> {
    // Nobody may seat the server's agents: bots need no such leave.
    let settings = Settings {
        agent_players: Some(vec![]),
        ..Settings::default()
    };
    Arena::open(Arc::new(Hub::default()), settings).unwrap()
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

fn connect(arena: &Arc<Arena>, key: &BotKey, offer: BotOffer) -> BotConnection {
    arena.connect_bot(&key.key, &offer).unwrap().0
}

fn seats(names: &[&str]) -> NewTable {
    let seats = names.iter().map(|n| SeatEdit::Agent((*n).into()));
    NewTable {
        seats: Some(seats.collect()),
        ..NewTable::default()
    }
}

fn against(name: Option<&str>) -> MatchRequest {
    MatchRequest {
        opponents: Opponents::Agents,
        agent: name.map(str::to_string),
        ..MatchRequest::default()
    }
}

fn conflict<T: std::fmt::Debug>(result: Result<T, Error>) -> String {
    match result {
        Err(Error::Conflict(why)) => why,
        other => panic!("{other:?}"),
    }
}

/// Ends `game`: its first seat resigns.
fn end(arena: &Arena, game: &str) {
    let seat = dominion_server::hub::Seat {
        game: game.into(),
        seat: dominion_engine::PlayerId(0),
        model: false,
    };
    arena.hub.resign(&seat, "resigned").unwrap();
}

#[test]
fn a_connected_bot_is_seated_by_others_as_often_as_it_offers() {
    let arena = arena();
    let (ada, bo, cy) = (
        register(&arena, "Ada"),
        register(&arena, "Bo"),
        register(&arena, "Cy"),
    );
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    assert!(conflict(arena.new_table(&bo, &seats(&["Adabot"]))).contains("isn't connected"));

    let bot = connect(&arena, &key, BotOffer::default());
    let lobby = arena.lobby(Some(&bo));
    assert_eq!((lobby.bots.len(), lobby.bots[0].playing), (1, 0));
    assert_eq!(lobby.agents_to_seat()[0].choices[0].agent, "Adabot");
    let table = arena.new_table(&bo, &seats(&["adabot"])).unwrap();
    assert_eq!(table.seats[1].kind, SeatKind::Agent);
    assert!(table.seats[1].here && table.seats[1].ready);
    let waiting = arena.new_table(&cy, &seats(&["Adabot"])).unwrap();
    let game = arena.ready(&bo, &table.id, true).unwrap().game.unwrap();

    let [seat] = &bot.games()[..] else {
        panic!("{:?}", bot.games());
    };
    assert_eq!(
        (&seat.game_id, &seat.opponents[..]),
        (&game, &["Bo".into()][..])
    );
    let claimed = arena.hub.claim(&game, &seat.token).unwrap();
    assert_eq!(arena.hub.seat_name(&claimed).unwrap(), "Adabot");
    let meta = arena.hub.meta(&game).unwrap();
    assert!(meta.rated && !meta.agents.contains(&true));
    assert_eq!(meta.remote_agents.iter().filter(|r| **r).count(), 1);

    let full = conflict(arena.ready(&cy, &waiting.id, true));
    assert!(full.contains("as many games"), "{full}");
    end(&arena, &game);
    assert!(bot.games().is_empty());
    let second = arena.ready(&cy, &waiting.id, true).unwrap().game.unwrap();
    assert_eq!(bot.games()[0].game_id, second);

    drop(bot);
    assert!(arena.lobby(Some(&bo)).bots.is_empty());
    let bot = connect(&arena, &key, BotOffer::default());
    assert_eq!(
        bot.games()[0].game_id,
        second,
        "a game goes on after a reconnect"
    );
}

#[test]
fn the_leaderboard_says_how_much_of_each_expansion_a_bot_plays() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let mut bots = vec![];
    for (owner, name) in [(&ada, "Adabot"), (&bo, "Bobot")] {
        let key = arena.new_bot(owner, name).unwrap();
        bots.push(connect(&arena, &key, BotOffer::default()));
        let ident = arena.identify(&key.key).unwrap();
        if name == "Adabot" {
            let cards = ["Base", "Star Chart", "Research", "Priest"].map(String::from);
            arena.set_allowed_cards(&ident, &cards).unwrap();
        }
    }
    assert!(arena.card_coverage().unwrap().players.is_empty());
    for name in ["Adabot", "Bobot"] {
        // Each meets the other's owner, in a game that rates them.
        let host = if name == "Adabot" { &bo } else { &ada };
        let new = NewTable {
            spec: TableSpec {
                sets: vec!["Base".into()],
                ..TableSpec::default()
            },
            ..seats(&[name])
        };
        let table = arena.new_table(host, &new).unwrap();
        let game = arena.ready(host, &table.id, true).unwrap().game.unwrap();
        end(&arena, &game);
    }

    let coverage = arena.card_coverage().unwrap();
    let names: Vec<_> = (coverage.expansions.iter())
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(names.len(), 18);
    // Shown last: the card pools don't count them.
    let uncounted: Vec<_> = (coverage.expansions.iter())
        .filter(|e| !e.counted)
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(uncounted, ["Arcana", "Promos"]);
    assert_eq!(names[16..], uncounted);
    assert!(coverage.expansions.iter().all(|e| e.cards.piles > 0));
    // The people they met aren't there, and a bot without a list plays everything.
    let [bobot, adabot] = &coverage.players[..] else {
        panic!("{:?}", coverage.players);
    };
    assert_eq!((&*bobot.user.name, &*adabot.user.name), ("Bobot", "Adabot"));
    let all: Vec<_> = coverage.expansions.iter().map(|e| e.cards).collect();
    assert_eq!(bobot.plays, all);
    for ((name, all), plays) in names.iter().zip(&all).zip(&adabot.plays) {
        let expected = match *name {
            "Base" => (all.piles, all.landscapes),
            "Renaissance" => (2, 1),
            _ => (0, 0),
        };
        assert_eq!((plays.piles, plays.landscapes), expected, "{name}");
    }
}

#[test]
fn a_table_holds_to_what_its_bot_can_play() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let _bot = connect(&arena, &key, BotOffer::default());
    let ident = arena.identify(&key.key).unwrap();
    arena.set_allowed_cards(&ident, &["Base".into()]).unwrap();

    let refused = |new: &NewTable| {
        let table = arena.new_table(&bo, new).unwrap();
        conflict(arena.ready(&bo, &table.id, true))
    };
    let mut three = seats(&["Adabot"]);
    three
        .seats
        .as_mut()
        .unwrap()
        .push(SeatEdit::Token("Pat".into()));
    assert!(refused(&three).contains("at most 2 players"));
    let with = |spec: TableSpec| NewTable {
        spec,
        ..seats(&["Adabot"])
    };
    assert!(
        refused(&with(TableSpec {
            timed: false,
            ..TableSpec::default()
        }))
        .contains("timed")
    );
    let pirates = with(TableSpec {
        rated: false,
        kingdom: vec!["Pirate Ship".into()],
        ..TableSpec::default()
    });
    assert_eq!(refused(&pirates), "Adabot doesn't play Pirate Ship");

    // What it can't play is never dealt, whatever the table says of Banned lists.
    let table = arena
        .new_table(
            &bo,
            &with(TableSpec {
                respect_banned: false,
                ..TableSpec::default()
            }),
        )
        .unwrap();
    let game = arena.ready(&bo, &table.id, true).unwrap().game.unwrap();
    let config = arena.hub.configuration(&game).unwrap();
    assert!(config.landscapes.is_empty());
    assert!(config.kingdom.iter().all(|c| c.set().to_string() == "Base"));
}

/// What `ident` allows in the tests of cards that join a game later: Base, every Omen and
/// the one Prophecy that brings a new kingdom.
fn allow_divine_wind(arena: &Arena, ident: &Ident, more: &[&'static str]) -> Vec<String> {
    use dominion_engine::{Card, Types};
    let omens = Card::kingdom_cards().filter(|c| c.is(Types::OMEN));
    let cards: Vec<String> = (omens.map(Card::name))
        .chain(["Base", "Divine Wind"])
        .chain(more.iter().copied())
        .map(String::from)
        .collect();
    arena.set_allowed_cards(ident, &cards).unwrap()
}

/// Turns `ident`'s Allowed list into a Banned list of everything else.
fn ban_the_rest(arena: &Arena, ident: &Ident) {
    let allowed = arena.allowed_cards(Some(ident));
    let rest: Vec<String> = (dominion_engine::Card::ALL.iter())
        .filter(|c| c.def().kingdom || c.kind().is_landscape())
        .map(|c| c.name().to_string())
        .filter(|c| !allowed.contains(c))
        .collect();
    arena.set_banned_cards(ident, &rest).unwrap();
    arena.set_allowed_cards(ident, &[]).unwrap();
}

fn view(arena: &Arena, game: &str, seat: u8) -> dominion_protocol::view::AgentView {
    let seat = dominion_server::hub::Seat {
        game: game.into(),
        seat: dominion_engine::PlayerId(seat),
        model: false,
    };
    arena.hub.seat_view(&seat, None).unwrap().view
}

/// The Kingdom piles in `game`'s Supply.
fn piles(arena: &Arena, game: &str) -> Vec<String> {
    let supply = view(arena, game, 0).supply.into_iter();
    supply.filter(|p| p.kingdom).map(|p| p.card).collect()
}

/// Both seats of `game` buy and play Omens until Divine Wind has come: the new Kingdom
/// piles.
fn after_divine_wind(arena: &Arena, game: &str) -> Vec<String> {
    use dominion_protocol::view::Answer;
    let before = piles(arena, game);
    let omen = |card: Option<&String>| {
        card.and_then(|c| dominion_engine::Card::from_name(c))
            .is_some_and(|c| c.is(dominion_engine::Types::OMEN))
    };
    for _ in 0..2_000 {
        let shown = view(arena, game, 0);
        let prophecy = shown.landscapes.iter().find(|l| l.suns.is_some());
        let prophecy = prophecy.expect("an Omen brings a Prophecy");
        assert_eq!(prophecy.card, "Divine Wind");
        if prophecy.suns == Some(0) {
            let after = piles(arena, game);
            assert!(after.iter().all(|c| !before.contains(c)), "{after:?}");
            return after;
        }
        let seat = (0..2).find(|&s| view(arena, game, s).decision.is_some());
        let seat = seat.expect("the game goes on");
        let d = view(arena, game, seat).decision.unwrap();
        let best = d.options.iter().min_by_key(|o| match o.action.as_str() {
            "play" if omen(o.card.as_ref()) => 0,
            "play" if d.phase.as_deref() == Some("buy") => 1,
            "buy" if omen(o.card.as_ref()) => 2,
            "end-phase" => 3,
            _ => 4,
        });
        let indices = match d.kind.as_str() {
            "turn" => vec![best.unwrap().index],
            _ => d
                .options
                .iter()
                .take(d.min.unwrap_or(1) as usize)
                .map(|o| o.index)
                .collect(),
        };
        let seat = dominion_server::hub::Seat {
            game: game.into(),
            seat: dominion_engine::PlayerId(seat),
            model: false,
        };
        (arena.hub.answer(&seat, &Answer::indices(d.id, indices))).unwrap();
    }
    panic!("no Divine Wind in 2000 answers");
}

#[test]
fn what_joins_a_table_s_game_later_keeps_to_its_players_lists() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let _bot = connect(&arena, &key, BotOffer::default());
    let bot = arena.identify(&key.key).unwrap();
    let play = |kingdom: &[&str], landscapes: &[&str], respect_banned: bool| {
        let new = NewTable {
            spec: TableSpec {
                rated: false,
                respect_banned,
                kingdom: kingdom.iter().map(|c| c.to_string()).collect(),
                landscapes: landscapes.iter().map(|c| c.to_string()).collect(),
                ..TableSpec::default()
            },
            ..seats(&["Adabot"])
        };
        let table = arena.new_table(&bo, &new).unwrap();
        let game = arena.ready(&bo, &table.id, true).unwrap().game.unwrap();
        arena.leave_table(&bo).ok();
        game
    };
    // What a bot allows always holds, a person's lists where the table respects them.
    for (who, respect_banned, bans) in [
        (&bot, true, false),
        (&bot, false, false),
        (&bo, true, false),
        (&bo, true, true),
    ] {
        let allowed = allow_divine_wind(&arena, who, &["Young Witch", "Ferryman"]);
        if bans {
            ban_the_rest(&arena, who);
        }
        let game = play(&["Poet"], &["Divine Wind"], respect_banned);
        let new = after_divine_wind(&arena, &game);
        assert!(new.len() >= 10, "a Bane is one more: {new:?}");
        assert!(new.iter().all(|c| allowed.contains(c)), "{new:?}");
        end(&arena, &game);

        // So does what setup adds: the Bane, Ferryman's pile and the Prophecy.
        let game = play(&["Young Witch", "Ferryman", "Poet"], &[], respect_banned);
        let all = piles(&arena, &game);
        assert_eq!(all.len(), 11, "the Bane is an eleventh pile");
        assert!(all.iter().all(|c| allowed.contains(c)), "{all:?}");
        let shown = view(&arena, &game, 0);
        let ferryman: Vec<&String> = (shown.non_supply.iter())
            .map(|p| &p.card)
            .filter(|c| dominion_engine::Card::from_name(c).is_some_and(|c| c.def().kingdom))
            .collect();
        assert_eq!(ferryman.len(), 1, "{ferryman:?}");
        assert!(allowed.contains(ferryman[0]), "{ferryman:?}");
        assert!(shown.landscapes.iter().all(|l| allowed.contains(&l.card)));
        end(&arena, &game);
        arena.set_allowed_cards(who, &[]).unwrap();
        arena.set_banned_cards(who, &[]).unwrap();
    }
    // A person's lists don't, where the table doesn't respect them.
    for bans in [false, true] {
        allow_divine_wind(&arena, &bo, &[]);
        if bans {
            ban_the_rest(&arena, &bo);
        }
        let game = play(&["Poet"], &["Divine Wind"], false);
        assert!(arena.hub.configuration(&game).unwrap().excluded.is_empty());
        end(&arena, &game);
    }
}

#[test]
fn a_bot_that_sits_down_itself_keeps_its_allowed_cards() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let bot = arena.identify(&key.key).unwrap();
    arena.set_allowed_cards(&bot, &["Base".into()]).unwrap();
    for respect_banned in [false, true] {
        let start = |kingdom: &[&str]| {
            let new = NewTable {
                spec: TableSpec {
                    rated: false,
                    respect_banned,
                    kingdom: kingdom.iter().map(|c| c.to_string()).collect(),
                    ..TableSpec::default()
                },
                ..NewTable::default()
            };
            let table = arena.new_table(&bo, &new).unwrap();
            arena.join_table(&bot, &table.id, None).unwrap();
            arena.ready(&bot, &table.id, true).unwrap();
            let started = arena.ready(&bo, &table.id, true);
            (table.id, started)
        };
        let (_, started) = start(&["Pirate Ship"]);
        assert_eq!(conflict(started), "Adabot doesn't play Pirate Ship");
        arena.leave_table(&bot).unwrap();
        arena.leave_table(&bo).unwrap();

        let (_, started) = start(&[]);
        let game = started.unwrap().game.unwrap();
        let config = arena.hub.configuration(&game).unwrap();
        let base = |c: &dominion_engine::Card| c.set() == dominion_engine::Set::Base;
        assert!(config.kingdom.iter().all(base), "{:?}", config.kingdom);
        assert!(!config.excluded.is_empty());
        end(&arena, &game);
        arena.leave_table(&bot).ok();
        arena.leave_table(&bo).ok();
    }
}

#[test]
fn omens_and_liaisons_need_a_landscape_the_lists_allow() {
    use dominion_engine::{Card, Types};
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let _bot = connect(&arena, &key, BotOffer::default());
    let bot = arena.identify(&key.key).unwrap();
    let bringers: Vec<&str> = Card::kingdom_cards()
        .filter(|c| c.is(Types::OMEN | Types::LIAISON) || *c == Card::Wizards)
        .map(Card::name)
        .collect();
    let allow = |who: &Ident, more: &[&str]| {
        let cards = bringers.iter().chain(more).map(|c| c.to_string());
        arena.set_allowed_cards(who, &cards.collect::<Vec<_>>())
    };
    let start = |kingdom: &[&str], respect_banned: bool| {
        let new = NewTable {
            spec: TableSpec {
                rated: false,
                respect_banned,
                kingdom: kingdom.iter().map(|c| c.to_string()).collect(),
                ..TableSpec::default()
            },
            ..seats(&["Adabot"])
        };
        let table = arena.new_table(&bo, &new).unwrap();
        let started = arena.ready(&bo, &table.id, true);
        started.map(|t| {
            let game = t.game.unwrap();
            let config = arena.hub.configuration(&game).unwrap();
            end(&arena, &game);
            arena.leave_table(&bo).ok();
            config
        })
    };
    let brings = |c: &Card| bringers.contains(&c.name());

    // Without a Prophecy or an Ally, none that needs one is dealt or joins later.
    allow(&bot, &["Base"]).unwrap();
    for respect_banned in [true, false] {
        let config = start(&[], respect_banned).unwrap();
        assert!(!config.kingdom.iter().any(brings), "{:?}", config.kingdom);
        for c in [Card::Poet, Card::Underling, Card::Wizards] {
            assert!(config.excluded.contains(&c), "{c:?}");
        }
        for (card, needs) in [("Poet", "a Prophecy"), ("Wizards", "an Ally")] {
            let why = format!("{card} needs {needs}, and the cards the players play include none");
            assert_eq!(conflict(start(&[card], respect_banned)), why);
        }
    }
    let found = arena.search(&bo, &against(Some("Adabot"))).unwrap();
    let game = found.game_id.unwrap();
    let config = arena.hub.configuration(&game).unwrap();
    assert!(!config.kingdom.iter().any(brings), "{:?}", config.kingdom);
    assert!(config.excluded.contains(&Card::Poet));
    end(&arena, &game);

    // One of them is enough, and each needs only its own.
    allow(&bot, &["Base", "Divine Wind"]).unwrap();
    let config = start(&["Poet"], true).unwrap();
    assert!(!config.excluded.contains(&Card::TeaHouse));
    assert!(config.excluded.contains(&Card::Underling));
    conflict(start(&["Underling"], true));

    // Two lists may leave none together.
    arena
        .set_banned_cards(&bo, &["Divine Wind".into()])
        .unwrap();
    conflict(start(&["Poet"], true));
    assert!(!start(&[], true).unwrap().kingdom.contains(&Card::Poet));
    start(&["Poet"], false).unwrap();
    arena.set_banned_cards(&bo, &[]).unwrap();

    // Those that can't be dealt don't count towards the ten piles.
    let base = ["Moat", "Market", "Smithy", "Village", "Festival", "Witch"];
    allow(&bot, &base).unwrap();
    assert!(conflict(start(&[], true)).contains("fewer than 10"));
    conflict(arena.search(&bo, &against(Some("Adabot"))));

    // A table may name one all the same when only people play.
    arena.set_allowed_cards(&bot, &[]).unwrap();
    allow(&bo, &["Base"]).unwrap();
    assert!(!start(&[], true).unwrap().kingdom.iter().any(brings));
    start(&["Poet"], true).unwrap();
}

#[test]
fn what_joins_an_automatched_game_later_keeps_to_its_players_lists() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let _bot = connect(&arena, &key, BotOffer::default());
    let bot = arena.identify(&key.key).unwrap();
    for (who, bans) in [(&bot, false), (&bo, false), (&bo, true)] {
        // Too little of Base for its pool, which deals no Omen: 16 piles and the 6 Omens.
        let all = allow_divine_wind(&arena, who, &[]);
        let base = |c: &&String| {
            let card = dominion_engine::Card::from_name(c).unwrap();
            card.set() == dominion_engine::Set::Base
        };
        let drop: Vec<&String> = all.iter().filter(base).skip(16).collect();
        let few: Vec<String> = all.iter().filter(|c| !drop.contains(c)).cloned().collect();
        let allowed = arena.set_allowed_cards(who, &few).unwrap();
        if bans {
            ban_the_rest(&arena, who);
        }
        let (game, new) = loop {
            let search = arena.search(&bo, &against(Some("Adabot"))).unwrap();
            let game = search.game_id.expect("the bot is free");
            let omen = view(&arena, &game, 0)
                .landscapes
                .iter()
                .any(|l| l.suns.is_some());
            if omen {
                let new = after_divine_wind(&arena, &game);
                break (game, new);
            }
            end(&arena, &game);
        };
        assert!(new.len() >= 10, "a Bane is one more: {new:?}");
        assert!(new.iter().all(|c| allowed.contains(c)), "{new:?}");
        end(&arena, &game);
        arena.set_allowed_cards(who, &[]).unwrap();
        arena.set_banned_cards(who, &[]).unwrap();
    }
}

#[test]
fn a_search_of_agents_finds_a_connected_bot_but_not_ones_own_unasked() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let bot = connect(&arena, &key, BotOffer::default());

    let own = arena.search(&ada, &against(None)).unwrap();
    assert_eq!(own.state, QueueState::Searching);
    let own = arena.search(&ada, &against(Some("adabot"))).unwrap();
    let game = own.game_id.unwrap();
    assert!(!arena.hub.meta(&game).unwrap().rated);
    // The bot is busy: the search waits for it.
    let waiting = arena.search(&bo, &against(None)).unwrap();
    assert_eq!(waiting.state, QueueState::Searching);
    end(&arena, &game);
    arena.sweep();
    let found = arena.queue_status(&bo).unwrap().game_id.unwrap();
    assert_eq!(bot.games()[0].game_id, found);
    let meta = arena.hub.meta(&found).unwrap();
    assert!(meta.rated && meta.remote_agents.contains(&true));
}

#[test]
fn a_private_bot_plays_only_its_owner() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let private = BotOffer {
        private: true,
        ..BotOffer::default()
    };
    let _bot = connect(&arena, &key, private);
    assert!(arena.lobby(Some(&bo)).bots.is_empty() && arena.lobby(None).bots.is_empty());
    conflict(arena.new_table(&bo, &seats(&["Adabot"])));
    let waiting = arena.search(&bo, &against(None)).unwrap();
    assert_eq!(waiting.state, QueueState::Searching);
    assert_eq!(arena.lobby(Some(&ada)).bots.len(), 1);
    arena.new_table(&ada, &seats(&["Adabot"])).unwrap();
}

#[test]
fn a_new_connection_or_key_ends_the_last_one() {
    let arena = arena();
    let ada = register(&arena, "Ada");
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let offer = BotOffer::default();
    let (first, mut first_closed) = arena.connect_bot(&key.key, &offer).unwrap();
    let (_second, mut second_closed) = arena.connect_bot(&key.key, &offer).unwrap();
    assert_eq!(first_closed.try_recv(), Ok(BotClosed::Replaced));
    drop(first);
    assert_eq!(arena.lobby(None).bots.len(), 1, "the second is still there");
    arena.new_bot_key(&ada, "Adabot").unwrap();
    assert_eq!(second_closed.try_recv(), Ok(BotClosed::Revoked));
    assert!(arena.lobby(None).bots.is_empty());
    assert!(matches!(
        arena.connect_bot(&key.key, &offer),
        Err(Error::Unauthorized(_))
    ));
}

/// The next event of an open feed: its name and data.
async fn next_event<S, B, E>(feed: &mut S) -> (String, Value)
where
    S: futures_util::Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::fmt::Debug,
{
    let mut text = String::new();
    loop {
        let chunk = timeout(Duration::from_secs(10), feed.next()).await;
        let chunk = chunk.expect("an event").expect("an open feed").unwrap();
        text.push_str(std::str::from_utf8(chunk.as_ref()).unwrap());
        let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name));
        if let (true, Some(event), Some(data)) =
            (text.ends_with("\n\n"), field("event: "), field("data: "))
        {
            return (event.into(), serde_json::from_str(data).unwrap());
        }
    }
}

#[tokio::test]
async fn the_feed_tells_a_bot_its_seats_which_it_plays_by_token() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    let _stop = stop.clone().drop_guard();
    tokio::spawn(dominion_server::serve(
        listener,
        Arc::new(Hub::default()),
        Options::default(),
        stop,
    ));
    let http = common::http_client();
    let post = async |path: &str, token: Option<&str>, body: Value| {
        let mut req = http.post(format!("{base}{path}")).body(body.to_string());
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        let res = req.send().await.unwrap();
        assert!(res.status().is_success(), "{}", res.text().await.unwrap());
        res
    };
    let register = async |name: &str| {
        let body = json!({ "name": name, "password": "correct horse" });
        let res = post("/api/auth/register", None, body).await;
        let cookie = res.headers()["set-cookie"].to_str().unwrap();
        let (_, session) = cookie.split(';').next().unwrap().split_once('=').unwrap();
        session.to_string()
    };
    let (ada, bo) = (register("Ada").await, register("Bo").await);
    let made = post("/api/me/bots", Some(&ada), json!({ "name": "Adabot" })).await;
    let key: BotKey = made.json().await.unwrap();

    let connect = async |token: &str, query: &str| {
        let req = http.get(format!("{base}/api/bot/events{query}"));
        req.bearer_auth(token).send().await.unwrap()
    };
    for (token, query, status) in [
        ("dk_nobody", "", StatusCode::UNAUTHORIZED),
        (&*ada, "", StatusCode::FORBIDDEN),
        (&*key.key, "?games=0", StatusCode::BAD_REQUEST),
        (&*key.key, "?game=1", StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(connect(token, query).await.status(), status, "{query}");
    }
    let feed = connect(&key.key, "?about=Plays%20Copper&games=2").await;
    assert_eq!(feed.status(), StatusCode::OK);
    let mut feed = feed.bytes_stream();
    let games = async |feed: &mut _| {
        let (name, data) = next_event(feed).await;
        assert_eq!(name, "games");
        serde_json::from_value::<BotGames>(data).unwrap().games
    };
    assert!(games(&mut feed).await.is_empty());

    let search = json!({ "opponents": "agents", "agent": "Adabot" });
    post("/api/automatch", Some(&bo), search).await;
    let seat = games(&mut feed).await.remove(0);
    assert_eq!(seat.opponents, ["Bo"]);
    let path = format!("/api/games/{}", seat.game_id);
    post(&format!("{path}/resign"), Some(&seat.token), Value::Null).await;
    assert!(games(&mut feed).await.is_empty());

    post("/api/me/bots/Adabot/key", Some(&ada), Value::Null).await;
    let (name, data) = next_event(&mut feed).await;
    assert_eq!(
        (name.as_str(), data),
        ("closed", json!({ "reason": "revoked" }))
    );
    assert!(feed.next().await.is_none());
}
