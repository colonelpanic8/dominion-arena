//! The server's own agents: seated at tables and in searches of agents, within each
//! player's day and account limits, with the runner told the seats they hold.

use dominion_protocol::lobby::{
    Credentials, HistoryQuery, MatchRequest, NewTable, Opponents, PlayedBy, QueueState, SeatAgent,
    SeatEdit, SeatKind, TableSpec, UserKind, Venue,
};
use dominion_server::arena::{AgentLimit, Arena, Error, Ident, Settings};
use dominion_server::house::{Job, Offer, OfferedModel, ToRunner};
use dominion_server::hub::Hub;
use std::net::IpAddr;
use std::sync::Arc;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

fn arena(per_day: u32) -> Arc<Arena> {
    let settings = Settings {
        agent_seats_per_day: per_day,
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

fn runner(arena: &Arena, names: &[&str]) -> UnboundedReceiver<ToRunner> {
    let (send, told) = unbounded_channel();
    let offers = (names.iter())
        .map(|n| Offer {
            name: n.to_string(),
            about: "Claude Code (opus)".into(),
            ..Default::default()
        })
        .collect();
    arena.runner_connected(offers, send);
    told
}

/// The last list of jobs the runner was told, if it was told anything since.
fn jobs(told: &mut UnboundedReceiver<ToRunner>) -> Option<Vec<Job>> {
    let mut last = None;
    while let Ok(message) = told.try_recv() {
        if let ToRunner::Jobs { jobs, .. } = message {
            last = Some(jobs);
        }
    }
    last
}

fn with_agent(agent: &str) -> NewTable {
    NewTable {
        spec: TableSpec::default(),
        seats: Some(vec![SeatEdit::Agent(agent.into())]),
        watch: false,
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
fn a_table_seats_an_agent_and_the_runner_is_told_its_seat_until_the_game_ends() {
    let arena = arena(5);
    let mut told = runner(&arena, &["Claude Opus"]);
    assert_eq!(jobs(&mut told), Some(vec![]));
    let ada = register(&arena, "Ada");
    let house = arena.lobby(Some(&ada)).house;
    assert_eq!((house.agents.len(), house.left), (1, Some(5)));
    assert_eq!(house.agents[0].user.kind, UserKind::Bot);

    let (_, token) = arena.guest(IP, Some("Gus")).unwrap();
    let gus = arena.identify(&token).unwrap();
    assert!(matches!(
        arena.new_table(&gus, &with_agent("Claude Opus")),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        arena.new_table(&ada, &with_agent("Clippy")),
        Err(Error::BadRequest(_))
    ));

    let table = arena.new_table(&ada, &with_agent("claude opus")).unwrap();
    let seat = &table.seats[1];
    assert_eq!(seat.kind, SeatKind::Agent);
    assert_eq!(seat.user.as_ref().unwrap().name, "Claude Opus");
    assert!(seat.ready && seat.here);
    let game = arena.ready(&ada, &table.id, true).unwrap().game.unwrap();

    let jobs_now = jobs(&mut told).unwrap();
    let [job] = jobs_now.as_slice() else {
        panic!("{jobs_now:?}");
    };
    assert_eq!(
        (job.agent.as_str(), job.game_id.as_str()),
        ("Claude Opus", game.as_str())
    );
    let claimed = arena.hub.claim(&game, &job.token).unwrap();
    assert_eq!(arena.hub.seat_name(&claimed).unwrap(), "Claude Opus");
    let house = arena.lobby(Some(&ada)).house;
    assert_eq!((house.left, house.agents[0].playing), (Some(4), 1));
    assert!(
        arena
            .hub
            .list()
            .iter()
            .any(|g| g.game_id == game && g.rated)
    );

    end(&arena, &game);
    assert_eq!(jobs(&mut told), Some(vec![]));
    let profile = arena.profile("Claude Opus").unwrap();
    assert_eq!(profile.stats.games, 1);
}

/// A game `host` and `other` play at a table.
fn game_between(arena: &Arena, host: &Ident, other: &Ident, rated: bool) -> String {
    let spec = TableSpec {
        rated,
        ..TableSpec::default()
    };
    let table = arena.new_table(
        host,
        &NewTable {
            spec,
            seats: None,
            watch: false,
        },
    );
    let table = table.unwrap();
    arena.join_table(other, &table.id, None).unwrap();
    arena.ready(other, &table.id, true).unwrap();
    arena.ready(host, &table.id, true).unwrap().game.unwrap()
}

#[test]
fn a_player_attaches_an_agent_to_their_own_seat_and_the_runner_is_told_until_it_is_sent_away() {
    let arena = arena(5);
    let mut told = runner(&arena, &["Claude Opus"]);
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let attach = |game: &str, who: &Ident, seat| {
        arena.attach_model(who, game, seat, "Claude Opus", Default::default())
    };
    let game = game_between(&arena, &ada, &bo, true);
    let own = arena.hub.owned_in(&game, &ada.user).remove(0);
    let seat = own.seat.0;
    assert!(matches!(attach(&game, &bo, seat), Err(Error::Hub(_))));
    attach(&game, &ada, seat).unwrap();
    assert_eq!(arena.lobby(Some(&ada)).house.left, Some(4));
    let jobs_now = jobs(&mut told).unwrap();
    let [job] = jobs_now.as_slice() else {
        panic!("{jobs_now:?}");
    };
    assert!(job.attached && !job.transcript && job.agent == "Claude Opus");
    assert_eq!(
        (job.game_id.as_str(), job.seat, job.name.as_str()),
        (game.as_str(), seat, "Ada")
    );
    assert!(
        job.brief
            .as_ref()
            .unwrap()
            .contains("attached to Ada's seat")
    );
    let model = arena.hub.claim(&game, &job.token).unwrap();
    assert!(model.model && !own.model && model.seat == own.seat);

    arena.detach_model(&ada, &game, seat).unwrap();
    assert_eq!(jobs(&mut told), Some(vec![]));
    assert!(arena.hub.claim(&game, &job.token).is_err());
}

#[test]
fn only_the_accounts_granted_agents_seat_them() {
    let settings = Settings {
        agent_seats_per_day: 1,
        agent_players: Some(vec!["ada".into(), "Bo Agents".into()]),
        ..Settings::default()
    };
    let arena = Arena::open(Arc::new(Hub::default()), settings).unwrap();
    let mut told = runner(&arena, &["Claude Opus"]);
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let bot = |owner: &Ident, name: &str| {
        let key = arena.new_bot(owner, name).unwrap().key;
        arena.identify(&key).unwrap()
    };
    assert_eq!(arena.lobby(Some(&bo)).house.left, None);
    assert!(matches!(
        arena.new_table(&bo, &with_agent("Claude Opus")),
        Err(Error::Forbidden(_))
    ));
    let adas_bot = bot(&ada, "Ada Bot");
    assert!(matches!(
        arena.new_table(&adas_bot, &with_agent("Claude Opus")),
        Err(Error::Forbidden(_))
    ));
    assert_eq!(arena.lobby(Some(&ada)).house.left, Some(1));

    let agents = bot(&bo, "Bo Agents");
    assert_eq!(arena.lobby(Some(&agents)).house.left, Some(1));
    let table = arena
        .new_table(&agents, &with_agent("Claude Opus"))
        .unwrap();
    let game = arena.ready(&agents, &table.id, true).unwrap().game.unwrap();
    assert_eq!(jobs(&mut told).map(|j| j.len()), Some(1));
    end(&arena, &game);
    assert_eq!(arena.lobby(Some(&agents)).house.left, Some(0));
    assert_eq!(arena.lobby(Some(&ada)).house.left, Some(1));
}

#[test]
fn a_limited_account_and_its_bots_have_only_so_many_agent_games_at_once() {
    let settings = Settings {
        agent_seats_per_day: 0,
        agent_limits: vec![AgentLimit {
            player: "mastermind".into(),
            games_at_once: 1,
        }],
        ..Settings::default()
    };
    let arena = Arena::open(Arc::new(Hub::default()), settings).unwrap();
    let mut told = runner(&arena, &["Claude Opus"]);
    let (mastermind, bo) = (register(&arena, "Mastermind"), register(&arena, "Bo"));
    let bot = |owner: &Ident, name: &str| {
        let key = arena.new_bot(owner, name).unwrap().key;
        arena.identify(&key).unwrap()
    };
    let bos_bot = bot(&bo, "Bo Bot");
    assert!(matches!(
        arena.new_table(&bos_bot, &with_agent("Claude Opus")),
        Err(Error::Forbidden(_))
    ));

    let their_bot = bot(&mastermind, "Mastermind Bot");
    let table = arena
        .new_table(&their_bot, &with_agent("Claude Opus"))
        .unwrap();
    let game = arena
        .ready(&their_bot, &table.id, true)
        .unwrap()
        .game
        .unwrap();
    assert_eq!(jobs(&mut told).map(|j| j.len()), Some(1));

    let second = arena
        .new_table(&mastermind, &with_agent("Claude Opus"))
        .unwrap();
    assert!(matches!(
        arena.ready(&mastermind, &second.id, true),
        Err(Error::Conflict(_))
    ));
    let theirs = arena.new_table(&bo, &with_agent("Claude Opus")).unwrap();
    arena.ready(&bo, &theirs.id, true).unwrap().game.unwrap();

    end(&arena, &game);
    arena
        .ready(&mastermind, &second.id, true)
        .unwrap()
        .game
        .unwrap();
}

#[test]
fn an_agents_search_of_agents_gets_a_server_agent_within_its_accounts_limit() {
    let settings = Settings {
        agent_limits: vec![AgentLimit {
            player: "Mastermind".into(),
            games_at_once: 1,
        }],
        ..Settings::default()
    };
    let arena = Arena::open(Arc::new(Hub::default()), settings).unwrap();
    let _told = runner(&arena, &["Claude Opus"]);
    let (mastermind, bo) = (register(&arena, "Mastermind"), register(&arena, "Bo"));
    let bot = |owner: &Ident, name: &str| {
        let key = arena.new_bot(owner, name).unwrap().key;
        arena.identify(&key).unwrap()
    };
    let agents = MatchRequest {
        opponents: Opponents::Agents,
        ..MatchRequest::default()
    };
    let bos_bot = bot(&bo, "Bo Bot");
    let waiting = arena.search(&bos_bot, &agents).unwrap();
    assert_eq!(waiting.state, QueueState::Searching);
    arena.cancel_search(&bos_bot);
    let named = MatchRequest {
        agent: Some("Claude Opus".into()),
        ..agents.clone()
    };
    assert!(matches!(
        arena.search(&bos_bot, &named),
        Err(Error::Forbidden(_))
    ));
    assert!(arena.queue_status(&bos_bot).is_none());

    let their_bot = bot(&mastermind, "Mastermind Bot");
    let found = arena.search(&their_bot, &named).unwrap();
    assert_eq!(found.state, QueueState::Matched);
    let over_mcp = Ident {
        agent: true,
        ..mastermind.clone()
    };
    let waiting = arena.search(&over_mcp, &agents).unwrap();
    assert_eq!(waiting.state, QueueState::Searching);
    end(&arena, &found.game_id.unwrap());
    let found = arena.search(&over_mcp, &agents).unwrap();
    assert_eq!(found.state, QueueState::Matched);
}

#[test]
fn a_host_who_watches_their_table_starts_its_game_between_a_bot_and_an_agent() {
    let arena = arena(5);
    let mut told = runner(&arena, &["Claude Opus"]);
    let ada = register(&arena, "Ada");
    let key = arena.new_bot(&ada, "Ada Bot").unwrap().key;
    let bot = arena.identify(&key).unwrap();
    let table = arena.new_table(&ada, &with_agent("Claude Opus")).unwrap();

    let table = arena.spectate_table(&ada, &table.id).unwrap();
    assert_eq!(table.seats[0].kind, SeatKind::Open);
    assert_eq!(table.spectators[0].name, "Ada");
    assert_eq!(
        arena.lobby(Some(&ada)).table.map(|t| t.id),
        Some(table.id.clone())
    );
    let table = arena.join_table(&bot, &table.id, None).unwrap();
    let table = arena.ready(&bot, &table.id, true).unwrap();
    assert_eq!(table.game, None);
    // Watching and sitting down again leaves it to say it is ready again.
    let table = arena.spectate_table(&bot, &table.id).unwrap();
    assert_eq!(table.spectators.len(), 2);
    let table = arena.join_table(&bot, &table.id, None).unwrap();
    assert!(!table.seats[0].ready);
    arena.ready(&bot, &table.id, true).unwrap();
    let game = arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
    assert_eq!(jobs(&mut told).map(|j| j.len()), Some(1));
    let meta = arena.hub.meta(&game).unwrap();
    assert_eq!(meta.agents.iter().filter(|a| **a).count(), 1);
    assert_eq!(arena.lobby(Some(&ada)).house.left, Some(4));
}

#[test]
fn a_host_may_make_a_table_to_watch_with_agents_in_every_seat() {
    let arena = arena(5);
    let mut told = runner(&arena, &["Claude Opus", "Codex"]);
    let ada = register(&arena, "Ada");
    let agents = || {
        Some(vec![
            SeatEdit::Agent("Claude Opus".into()),
            SeatEdit::Agent("Codex".into()),
        ])
    };
    let unwatchable = NewTable {
        spec: TableSpec {
            watchable: false,
            ..TableSpec::default()
        },
        seats: agents(),
        watch: true,
    };
    assert!(matches!(
        arena.new_table(&ada, &unwatchable),
        Err(Error::BadRequest(_))
    ));

    let new = NewTable {
        spec: TableSpec::default(),
        seats: agents(),
        watch: true,
    };
    let table = arena.new_table(&ada, &new).unwrap();
    assert_eq!(table.seats.len(), 2);
    assert!(table.seats.iter().all(|s| s.kind == SeatKind::Agent));
    assert_eq!(table.spectators[0].name, "Ada");
    let game = arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
    assert_eq!(jobs(&mut told).map(|j| j.len()), Some(2));
    let meta = arena.hub.meta(&game).unwrap();
    assert!(meta.agents.iter().all(|a| *a));
    assert_eq!(arena.lobby(Some(&ada)).house.left, Some(3));

    let open = NewTable {
        watch: true,
        ..NewTable::default()
    };
    let table = arena.new_table(&ada, &open).unwrap();
    assert_eq!(table.seats.len(), 2);
    assert!(table.seats.iter().all(|s| s.kind == SeatKind::Open));
}

#[test]
fn anyone_at_a_table_may_seat_an_agent_and_it_counts_as_theirs() {
    let arena = arena(1);
    let _told = runner(&arena, &["Claude Opus", "Codex"]);
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let new = NewTable {
        spec: TableSpec::default(),
        seats: Some(vec![SeatEdit::Open, SeatEdit::Open]),
        watch: false,
    };
    let table = arena.new_table(&ada, &new).unwrap();
    arena.join_table(&bo, &table.id, Some(1)).unwrap();
    let codex = SeatEdit::Agent("Codex".into());
    let table = arena.set_table_seat(&bo, &table.id, 2, &codex).unwrap();
    assert_eq!(table.seats[2].by.as_deref(), Some("Bo"));
    assert!(matches!(
        arena.set_table_seat(&bo, &table.id, 1, &codex),
        Err(Error::Forbidden(_))
    ));
    // Leaving takes the agent away with Bo; sitting down again brings nothing back.
    arena.leave_table(&bo).unwrap();
    assert_eq!(
        arena.table(&table.id).unwrap().seats[2].kind,
        SeatKind::Open
    );
    arena.join_table(&bo, &table.id, Some(1)).unwrap();
    arena.set_table_seat(&bo, &table.id, 2, &codex).unwrap();
    // The host may change what another seated, which stays theirs.
    let table = arena
        .set_seats(
            &ada,
            &table.id,
            &[
                SeatEdit::Player("Ada".into()),
                SeatEdit::Player("Bo".into()),
                SeatEdit::Agent("Codex".into()),
            ],
        )
        .unwrap();
    assert_eq!(table.seats[2].by.as_deref(), Some("Bo"));

    arena.ready(&bo, &table.id, true).unwrap();
    arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
    assert_eq!(arena.lobby(Some(&bo)).house.left, Some(0));
    assert_eq!(arena.lobby(Some(&ada)).house.left, Some(1));
}

#[test]
fn agents_play_concurrently_without_global_cap_within_each_players_daily_limit() {
    let arena = arena(1);
    let mut told = runner(&arena, &["Claude Opus", "Codex"]);
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let first = arena.new_table(&ada, &with_agent("Claude Opus")).unwrap();
    let game_a = arena.ready(&ada, &first.id, true).unwrap().game.unwrap();
    let second = arena.new_table(&bo, &with_agent("Codex")).unwrap();
    let game_b = arena.ready(&bo, &second.id, true).unwrap().game.unwrap();
    assert_eq!(jobs(&mut told).unwrap().len(), 2);
    end(&arena, &game_a);
    end(&arena, &game_b);
    assert_eq!(jobs(&mut told), Some(vec![]));
    // Ada filled her one seat of the day.
    arena.leave_table(&ada).unwrap();
    let third = arena.new_table(&ada, &with_agent("Codex")).unwrap();
    assert!(matches!(
        arena.ready(&ada, &third.id, true),
        Err(Error::TooMany(..))
    ));
}

#[test]
fn unlimited_concurrent_agent_games_run_and_legacy_runner_hello_is_accepted() {
    let hello: dominion_server::house::FromRunner =
        serde_json::from_str(r#"{"type":"hello","agents":[],"capacity":2}"#).unwrap();
    assert_eq!(
        hello,
        dominion_server::house::FromRunner::Hello { agents: vec![] }
    );

    let arena = arena(0);
    let mut told = runner(&arena, &["Opus", "Sol"]);
    let ada = register(&arena, "Ada");
    for _ in 0..4 {
        arena
            .create_game(Some(&ada), &agent_game(false, &[Some("Opus"), Some("Sol")]))
            .unwrap();
    }
    assert_eq!(jobs(&mut told).unwrap().len(), 8);
}

#[test]
fn a_search_of_agents_by_a_registered_player_gets_the_agent_it_asks_for() {
    let arena = arena(5);
    let mut told = runner(&arena, &["Claude Opus", "Codex"]);
    let ada = register(&arena, "Ada");
    let codex = MatchRequest {
        opponents: Opponents::Agents,
        agent: Some("codex".into()),
        ..MatchRequest::default()
    };
    let found = arena.search(&ada, &codex).unwrap();
    assert_eq!(found.state, QueueState::Matched);
    let game = found.game_id.unwrap();
    let jobs_now = jobs(&mut told).unwrap();
    assert_eq!(jobs_now.len(), 1);
    assert_eq!(
        (jobs_now[0].agent.as_str(), jobs_now[0].game_id.as_str()),
        ("Codex", game.as_str())
    );

    // A guest waits for agents that come by themselves.
    let (_, token) = arena.guest(IP, Some("Gus")).unwrap();
    let gus = arena.identify(&token).unwrap();
    let any_agent = MatchRequest {
        opponents: Opponents::Agents,
        ..MatchRequest::default()
    };
    let waiting = arena.search(&gus, &any_agent).unwrap();
    assert_eq!(waiting.state, QueueState::Searching);
    assert!(matches!(
        arena.search(
            &gus,
            &MatchRequest {
                agent: Some("Clippy".into()),
                ..any_agent
            }
        ),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn a_runner_that_comes_back_is_told_the_seats_its_agents_still_hold() {
    let arena = arena(5);
    let mut first = runner(&arena, &["Claude Opus"]);
    let ada = register(&arena, "Ada");
    let table = arena.new_table(&ada, &with_agent("Claude Opus")).unwrap();
    let game = arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
    assert_eq!(jobs(&mut first).unwrap().len(), 1);
    // The newer runner takes the place of the older one.
    let mut second = runner(&arena, &["Claude Opus"]);
    let jobs_now = jobs(&mut second).unwrap();
    assert_eq!(jobs_now[0].game_id, game);
    assert!(first.try_recv().is_err());
}

#[test]
fn an_agent_named_like_someone_elses_account_is_refused() {
    let arena = arena(5);
    register(&arena, "Codex");
    let mut told = runner(&arena, &["Codex", "Claude Opus"]);
    let mut refused = vec![];
    while let Ok(message) = told.try_recv() {
        if let ToRunner::Refused { agent, .. } = message {
            refused.push(agent);
        }
    }
    assert_eq!(refused, ["Codex"]);
    let agents = arena.lobby(None).house.agents;
    let names: Vec<&str> = agents.iter().map(|a| a.user.name.as_str()).collect();
    assert_eq!(names, ["Claude Opus"]);
}

#[test]
fn an_agent_keeps_its_first_model_and_a_new_version_is_an_agent_of_its_own() {
    let arena = arena(5);
    let offer = |name: &str, id: &str, on_demand: bool| Offer {
        name: name.into(),
        model: Some(OfferedModel {
            program: "OpenAI".into(),
            id: id.into(),
            name: id.to_uppercase(),
            effort: Some("high".into()),
            fast_mode: false,
            supports_clock_aware: true,
            speeds: vec![],
            supplements: vec![],
        }),
        on_demand,
        ..Default::default()
    };
    let (send, _) = unbounded_channel();
    arena.runner_connected(vec![offer("Astra High", "gpt-6.2-astra", false)], send);
    // A profile pointed at the next version is refused; its catalog agent is offered.
    let (send, mut told) = unbounded_channel();
    arena.runner_connected(
        vec![
            offer("Astra High", "gpt-6.3-astra", false),
            offer("GPT-6.3-Astra High", "gpt-6.3-astra", true),
        ],
        send,
    );
    let mut refused = vec![];
    while let Ok(message) = told.try_recv() {
        if let ToRunner::Refused { agent, reason } = message {
            assert!(reason.contains("gpt-6.2-astra"), "{reason}");
            refused.push(agent);
        }
    }
    assert_eq!(refused, ["Astra High"]);
    let ada = register(&arena, "Ada");
    let table = arena
        .new_table(&ada, &with_agent("GPT-6.3-Astra High"))
        .unwrap();
    assert_eq!(
        table.seats[1].user.as_ref().unwrap().name,
        "GPT-6.3-Astra High"
    );
}

#[test]
fn no_daily_limit_when_seats_per_day_is_zero() {
    let arena = arena(0);
    let mut told = runner(&arena, &["Claude Opus"]);
    let ada = register(&arena, "Ada");
    assert_eq!(
        arena.lobby(Some(&ada)).house.left,
        Some(dominion_protocol::lobby::House::UNLIMITED)
    );
    for _ in 0..3 {
        let table = arena.new_table(&ada, &with_agent("Claude Opus")).unwrap();
        let game = arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
        end(&arena, &game);
        jobs(&mut told);
        arena.leave_table(&ada).unwrap();
    }
}

#[test]
fn an_agent_offered_on_demand_has_an_account_once_seated_and_after_its_runner_returns() {
    let arena = arena(5);
    let offer = |name: &str, effort: &str| Offer {
        name: name.into(),
        about: format!("Claude Code, claude-opus-5-5, {effort} effort"),
        model: Some(OfferedModel {
            speeds: vec![],
            supports_clock_aware: name != "Opus High",
            fast_mode: false,
            program: "Claude Code".into(),
            id: "claude-opus-5-5".into(),
            name: "Opus 5.5".into(),
            effort: Some(effort.into()),
            supplements: vec![],
        }),
        on_demand: name != "Opus High",
    };
    let offers = vec![offer("Opus High", "high"), offer("Opus 5.5 Max", "max")];
    let (send, mut told) = unbounded_channel();
    let runner = arena.runner_connected(offers.clone(), send);
    let ada = register(&arena, "Ada");
    let house = arena.lobby(Some(&ada)).house;
    let names: Vec<_> = house.agents.iter().map(|a| a.user.name.as_str()).collect();
    assert_eq!(names, ["Opus High"]);
    let [model] = house.models.as_slice() else {
        panic!("{:?}", house.models);
    };
    let choices: Vec<_> = (model.choices.iter())
        .map(|c| (c.effort.as_deref(), c.agent.as_str()))
        .collect();
    assert_eq!(
        (model.name.as_str(), choices),
        (
            "Opus 5.5",
            vec![(Some("high"), "Opus High"), (Some("max"), "Opus 5.5 Max")]
        )
    );
    assert!(arena.profile("Opus 5.5 Max").is_err());

    let selected = |name: &str| NewTable {
        spec: TableSpec::default(),
        seats: Some(vec![SeatEdit::Agent(
            dominion_protocol::lobby::AgentSelection::new(
                name.into(),
                dominion_protocol::lobby::RunnerStrategy::ClockAware,
            ),
        )]),
        watch: false,
    };
    assert!(arena.new_table(&ada, &selected("Opus High")).is_err());
    let table = arena.new_table(&ada, &selected("Opus 5.5 Max")).unwrap();
    assert_eq!(table.seats[1].user.as_ref().unwrap().name, "Opus 5.5 Max");
    let game = arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
    let job = |told: &mut UnboundedReceiver<ToRunner>| {
        let jobs = jobs(told).unwrap();
        assert!(jobs.iter().all(|j| !j.options.strategy.is_classic()));
        jobs.iter()
            .map(|j| (j.agent.clone(), j.game_id.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(job(&mut told), [("Opus 5.5 Max".into(), game.clone())]);

    // Offered again, it plays the game it holds a seat in.
    arena.runner_gone(runner);
    let (send, mut told) = unbounded_channel();
    let runner = arena.runner_connected(offers, send);
    assert_eq!(job(&mut told), [("Opus 5.5 Max".into(), game.clone())]);

    // No longer offered, it can't be seated, but plays out the game it holds a seat in.
    arena.offers_changed(runner, vec![offer("Opus High", "high")]);
    assert_eq!(jobs(&mut told), None);
    let house = arena.lobby(Some(&ada)).house;
    assert_eq!(house.models[0].choices.len(), 1);
    assert!(matches!(
        arena.new_table(&ada, &with_agent("Opus 5.5 Max")),
        Err(Error::BadRequest(_))
    ));
    end(&arena, &game);
    assert_eq!(job(&mut told), []);

    // Its record says what it was, though no longer offered when the game ended.
    let max = SeatAgent {
        speed: None,
        runner_strategy: dominion_protocol::lobby::RunnerStrategy::ClockAware,
        agent: "Opus 5.5 Max".into(),
        program: Some("Claude Code".into()),
        model: Some("claude-opus-5-5".into()),
        name: Some("Opus 5.5".into()),
        effort: Some("max".into()),
        supplements: vec![],
    };
    let query = HistoryQuery {
        q: Some("claude-opus".into()),
        ..HistoryQuery::default()
    };
    let games = arena.history(&query).unwrap().games;
    let seat = |name: &str| {
        let player = games[0].players.iter().find(|p| p.name == name).unwrap();
        player.played_by.clone()
    };
    assert_eq!(seat("Ada"), PlayedBy::Person);
    assert_eq!(seat("Opus 5.5 Max"), PlayedBy::Agent(max.clone()));
    assert_eq!(
        arena.profile("Opus 5.5 Max").unwrap().agent,
        Some(SeatAgent {
            speed: None,
            runner_strategy: Default::default(),
            ..max
        })
    );
    assert_eq!(arena.profile("Ada").unwrap().agent, None);
}

#[test]
fn a_seat_may_ask_only_for_the_speeds_its_model_offers() {
    use dominion_protocol::lobby::{AgentSelection, InferenceSpeed::*, LaunchOptions};
    let arena = arena(5);
    let offer = |name: &str, id: &str, speeds| Offer {
        name: name.into(),
        about: name.into(),
        model: Some(OfferedModel {
            speeds,
            supports_clock_aware: false,
            fast_mode: false,
            program: "Codex".into(),
            id: id.into(),
            name: id.into(),
            effort: Some("high".into()),
            supplements: vec![],
        }),
        on_demand: false,
    };
    let offers = vec![
        offer("Sol High", "gpt-6.2-sol", vec![Fast, Ultrafast]),
        offer("Terra High", "gpt-6.1-terra", vec![]),
    ];
    let (send, mut told) = unbounded_channel();
    let _runner = arena.runner_connected(offers, send);
    let ada = register(&arena, "Ada");
    let speeds: Vec<_> = (arena.lobby(Some(&ada)).house.models.iter())
        .map(|m| m.choices[0].speeds.clone())
        .collect();
    assert_eq!(speeds, [vec![Fast, Ultrafast], vec![]]);
    let seat = |agent: &str, speed| NewTable {
        spec: TableSpec::default(),
        seats: Some(vec![SeatEdit::Agent(AgentSelection::new(
            agent.into(),
            LaunchOptions {
                speed: Some(speed),
                ..LaunchOptions::default()
            },
        ))]),
        watch: false,
    };
    assert!(matches!(
        arena.new_table(&ada, &seat("Terra High", Fast)),
        Err(Error::BadRequest(_))
    ));
    arena
        .new_table(&ada, &seat("Terra High", Standard))
        .unwrap();
    arena.leave_table(&ada).unwrap();
    let table = arena.new_table(&ada, &seat("Sol High", Ultrafast)).unwrap();
    arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
    let jobs = jobs(&mut told).unwrap();
    assert_eq!(
        (jobs.len(), jobs[0].agent.as_str(), jobs[0].options.speed),
        (1, "Sol High", Some(Ultrafast))
    );
}

#[test]
fn a_record_kept_with_only_an_agents_name_shows_what_it_is_offered_as_now() {
    let arena = arena(5);
    let (send, _told) = unbounded_channel();
    let bare = Offer {
        name: "Sol High".into(),
        about: "OpenAI".into(),
        ..Default::default()
    };
    let runner = arena.runner_connected(vec![bare], send);
    let ada = register(&arena, "Ada");
    let table = arena.new_table(&ada, &with_agent("Sol High")).unwrap();
    let game = arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
    end(&arena, &game);
    let sol = || {
        let games = arena.history(&HistoryQuery::default()).unwrap().games;
        let player = games[0].players.iter().find(|p| p.name == "Sol High");
        player.unwrap().played_by.clone()
    };
    assert_eq!(
        sol(),
        PlayedBy::Agent(SeatAgent {
            agent: "Sol High".into(),
            ..SeatAgent::default()
        })
    );

    let offered = Offer {
        name: "Sol High".into(),
        about: "OpenAI, gpt-6.2-sol, high effort".into(),
        model: Some(OfferedModel {
            speeds: vec![],
            supports_clock_aware: false,
            fast_mode: false,
            program: "OpenAI".into(),
            id: "gpt-6.2-sol".into(),
            name: "GPT-6.2-Sol".into(),
            effort: Some("high".into()),
            supplements: vec![],
        }),
        on_demand: false,
    };
    arena.offers_changed(runner, vec![offered]);
    let full = SeatAgent {
        speed: None,
        runner_strategy: Default::default(),
        agent: "Sol High".into(),
        program: Some("OpenAI".into()),
        model: Some("gpt-6.2-sol".into()),
        name: Some("GPT-6.2-Sol".into()),
        effort: Some("high".into()),
        supplements: vec![],
    };
    assert_eq!(sol(), PlayedBy::Agent(full.clone()));
    assert_eq!(arena.profile("Sol High").unwrap().agent, Some(full));
}

#[test]
fn an_agent_recorded_without_a_model_has_the_one_its_transcript_names() {
    use dominion_protocol::transcript::{TokenUsage, TranscriptInput, TranscriptKind, Usage};
    let arena = arena(5);
    let _told = runner(&arena, &["Sonnet Low"]);
    let ada = register(&arena, "Ada");
    let table = arena.new_table(&ada, &with_agent("Sonnet Low")).unwrap();
    let game = arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
    let agents = arena.hub.meta(&game).unwrap().agents;
    let at = agents.iter().position(|a| *a).unwrap();
    let seat = dominion_server::hub::Seat {
        game: game.clone(),
        seat: dominion_engine::PlayerId(at as u8),
        model: false,
    };
    let sample = TokenUsage {
        model: "claude-sonnet-5-5-low".into(),
        speed: dominion_protocol::lobby::InferenceSpeed::Standard,
        turn: Some(1),
        player: Some(1),
        uncached: 2,
        cached: 0,
        written: 0,
        output: 4,
        reasoning: 0,
        estimated_micros: None,
    };
    let input = TranscriptInput {
        attempt: "run".into(),
        offset: 1,
        time: 100,
        kind: TranscriptKind::Action,
        block: "move".into(),
        append: false,
        text: "move".into(),
        evaluation: None,
        batch: None,
        usage: Usage {
            samples: vec![sample],
            reported_micros: None,
        },
    };
    arena.append_transcript(&seat, vec![input]).unwrap();
    end(&arena, &game);

    let games = arena.history(&HistoryQuery::default()).unwrap().games;
    let sonnet = games[0].players.iter().find(|p| p.name == "Sonnet Low");
    let shown = sonnet.unwrap().display_name(Venue::Arena);
    assert_eq!(shown, "Sonnet 5.5 Low");
}

#[test]
fn running_game_views_and_summaries_carry_versioned_agent_metadata_even_after_disconnect() {
    let arena = arena(5);
    let (send, _told) = unbounded_channel();
    let runner_id = arena.runner_connected(
        vec![Offer {
            name: "Astra High".into(),
            about: "OpenAI, gpt-6.2-astra, high effort".into(),
            model: Some(OfferedModel {
                speeds: vec![],
                supports_clock_aware: false,
                fast_mode: false,
                program: "OpenAI".into(),
                id: "gpt-6.2-astra".into(),
                name: "GPT-6.2-Astra".into(),
                effort: Some("high".into()),
                supplements: vec![],
            }),
            on_demand: false,
        }],
        send,
    );
    let ada = register(&arena, "Ada");
    let created = arena
        .create_game(Some(&ada), &agent_game(false, &[None, Some("Astra High")]))
        .unwrap();
    let summaries = arena.hub.list_of(Some(&created.game_id), true);
    let summary_agent = summaries[0].agents[1].as_ref().expect("seat 1 agent");
    assert_eq!(
        summary_agent.display_name("Astra High"),
        "GPT-6.2-Astra High"
    );

    let view = arena.hub.watch_view(&created.game_id, 0, None).unwrap();
    assert_eq!(
        view.meta.seat_display_name(1, "Astra High"),
        "GPT-6.2-Astra High"
    );

    // Even after the runner disconnects, pinned models from SQLite preserve the version.
    arena.runner_gone(runner_id);
    let after = arena.hub.watch_view(&created.game_id, 0, None).unwrap();
    assert_eq!(
        after.meta.seat_display_name(1, "Astra High"),
        "GPT-6.2-Astra High"
    );
}

#[test]
fn a_search_for_any_agent_gets_one_when_none_has_an_account_yet() {
    let arena = arena(5);
    let offer = |name: &str, effort: &str| Offer {
        name: name.into(),
        about: "Claude Code".into(),
        model: Some(OfferedModel {
            speeds: vec![],
            supports_clock_aware: false,
            fast_mode: false,
            program: "Claude Code".into(),
            id: "claude-opus-5-5".into(),
            name: "Opus 5.5".into(),
            effort: Some(effort.into()),
            supplements: vec![],
        }),
        on_demand: true,
    };
    let (send, mut told) = unbounded_channel();
    arena.runner_connected(
        vec![offer("Opus 5.5 Low", "low"), offer("Opus 5.5 High", "high")],
        send,
    );
    let ada = register(&arena, "Ada");
    let request = MatchRequest {
        players: vec![2],
        opponents: Opponents::Agents,
        ..MatchRequest::default()
    };
    arena.search(&ada, &request).unwrap();
    let jobs = jobs(&mut told).unwrap();
    let agents: Vec<_> = jobs.iter().map(|j| j.agent.as_str()).collect();
    assert_eq!(agents, ["Opus 5.5 High"]);
}

fn setup(agent: &str, version: &str) -> dominion_protocol::lobby::AgentSetup {
    dominion_protocol::lobby::AgentSetup {
        speed: None,
        runner_strategy: Default::default(),
        agent: agent.into(),
        program: "Claude Code".into(),
        model: Some("claude-opus-5-5".into()),
        model_name: None,
        effort: Some("high".into()),
        version: Some(version.into()),
        playbook: Some(dominion_protocol::lobby::Playbook {
            path: "/playbook".into(),
            commit: Some("abc123".into()),
            dirty: false,
            supplements: vec![],
            digest: "d1".into(),
        }),
    }
}

fn agent_game(rated: bool, agents: &[Option<&str>]) -> dominion_server::hub::NewGame {
    dominion_server::hub::NewGame {
        players: agents.len() as u8,
        agents: agents.iter().map(|a| a.map(Into::into)).collect(),
        seed: (!rated).then_some(7),
        rated: Some(rated),
        ..Default::default()
    }
}

#[test]
fn a_rated_game_has_a_different_server_agent_in_every_seat() {
    let arena = arena(0);
    let _told = runner(&arena, &["Opus", "Sol"]);
    let ada = register(&arena, "Ada");
    for agents in [
        &[Some("Opus"), None][..],
        &[Some("Opus"), Some("Opus")],
        &[None, None],
    ] {
        assert!(matches!(
            arena.create_game(Some(&ada), &agent_game(true, agents)),
            Err(Error::BadRequest(_))
        ));
    }
    let game = (arena.create_game(Some(&ada), &agent_game(true, &[Some("Opus"), Some("Sol")])))
        .unwrap()
        .game_id;
    let meta = arena.hub.meta(&game).unwrap();
    assert!(meta.rated);
    assert_eq!(meta.undo, dominion_protocol::lobby::UndoRule::Off);
}

#[test]
fn a_record_names_what_played_each_agent_seat_and_why_an_attempt_stopped() {
    let arena = arena(0);
    let _told = runner(&arena, &["Opus", "Sol"]);
    let ada = register(&arena, "Ada");
    let mixed = (arena.create_game(Some(&ada), &agent_game(false, &[Some("Opus"), None])))
        .unwrap()
        .game_id;
    assert!(
        (arena.hub)
            .agent_attempt(&mixed, 1, "x".into(), setup("Opus", "v1"))
            .is_err()
    );

    let game = (arena.create_game(Some(&ada), &agent_game(true, &[Some("Opus"), Some("Sol")])))
        .unwrap()
        .game_id;
    let hub = &arena.hub;
    let seed = hub.configuration(&game).unwrap().seed;
    hub.agent_attempt(&game, 0, "a1".into(), setup("Opus", "v1"))
        .unwrap();
    hub.agent_attempt(&game, 1, "b1".into(), setup("Sol", "v1"))
        .unwrap();
    hub.agent_failed(&game, 0, "a1", "429 rate limited")
        .unwrap();
    hub.agent_attempt(&game, 0, "a2".into(), setup("Opus", "v2"))
        .unwrap();
    end(&arena, &game);

    let rated = dominion_protocol::lobby::HistoryQuery {
        rated: true,
        ..Default::default()
    };
    let history = arena.history(&rated).unwrap();
    let record = history.games.iter().find(|r| r.id == game).unwrap();
    assert!(record.rated);
    assert_eq!(
        record.arranged,
        Some(dominion_protocol::lobby::Arranged::Agents)
    );
    assert_eq!(record.seed, Some(seed));
    let opus = record.players.iter().find(|p| p.seat == 0).unwrap();
    assert!(opus.rating.is_some());
    let run = opus.agent.as_ref().unwrap();
    assert_eq!(run.setup, setup("Opus", "v1"));
    let attempts: Vec<_> = (run.attempts.iter())
        .map(|a| (a.archive.as_str(), a.error.as_deref(), a.setup.as_ref()))
        .collect();
    assert_eq!(
        attempts,
        [
            ("a1", Some("429 rate limited"), None),
            ("a2", None, Some(&setup("Opus", "v2"))),
        ]
    );
    let sol = record.players.iter().find(|p| p.seat == 1).unwrap();
    assert_eq!(sol.agent.as_ref().unwrap().attempts.len(), 1);
}

#[test]
fn a_rated_game_an_agent_abandons_is_recorded_voided_and_moves_no_rating() {
    let arena = arena(0);
    let _told = runner(&arena, &["Opus", "Sol"]);
    let ada = register(&arena, "Ada");
    let game = (arena.create_game(Some(&ada), &agent_game(true, &[Some("Opus"), Some("Sol")])))
        .unwrap()
        .game_id;
    let seat = dominion_server::hub::Seat {
        game: game.clone(),
        seat: dominion_engine::PlayerId(1),
        model: false,
    };
    arena.hub.resign(&seat, "abandoned").unwrap();
    let with_voided = dominion_protocol::lobby::HistoryQuery {
        voided: true,
        ..Default::default()
    };
    assert!(
        (arena.history(&Default::default()).unwrap().games.iter()).all(|r| r.id != game),
        "left out unless asked for"
    );
    let all = arena.history(&with_voided).unwrap();
    let record = all.games.iter().find(|r| r.id == game).unwrap();
    assert!(!record.rated && record.voided.is_some());
    assert!(record.players.iter().all(|p| p.rating.is_none()));
    let rated = dominion_protocol::lobby::HistoryQuery {
        rated: true,
        ..Default::default()
    };
    assert!(arena.history(&rated).unwrap().games.is_empty());
    assert!(
        arena
            .leaderboard(&Default::default())
            .unwrap()
            .players
            .is_empty()
    );
    for agent in ["Opus", "Sol"] {
        let stats = arena.profile(agent).unwrap().stats;
        assert_eq!((stats.games, stats.wins), (0, 0), "{agent}");
    }
}

#[test]
fn leaderboard_visibility_follows_individual_agent_accounts_across_restarts() {
    use dominion_protocol::lobby::{LeaderboardQuery, LeaderboardVisibility, Ranked};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("leaderboard.toml");
    let open = || {
        let hub = Hub::open(dir.path(), std::time::Duration::MAX).unwrap().0;
        Arena::open(
            Arc::new(hub),
            Settings {
                admins: vec!["Ada".into()],
                leaderboard_hidden: vec!["Opus Coached High".into()],
                leaderboard_file: Some(file.clone()),
                ..Settings::default()
            },
        )
        .unwrap()
    };
    let arena = open();
    let _told = runner(&arena, &["Opus Coached High", "Opus Low"]);
    let ada = register(&arena, "Ada");
    let game = arena
        .create_game(
            Some(&ada),
            &agent_game(true, &[Some("Opus Low"), Some("Opus Coached High")]),
        )
        .unwrap();
    end(&arena, &game.game_id);
    let q = LeaderboardQuery {
        only: Some(Ranked::Agents),
        ..Default::default()
    };
    let board = arena.leaderboard(&q).unwrap();
    assert_eq!(board.players.len(), 1);
    assert_eq!(board.players[0].user.name, "Opus Low");
    assert_eq!(arena.lobby(Some(&ada)).house.agents.len(), 2);
    let show = LeaderboardVisibility {
        name: "OPUS coached high".into(),
        visible: true,
    };
    arena.set_leaderboard_visibility(&ada, &show).unwrap();
    drop(arena);
    let arena = open();
    let board = arena.leaderboard(&q).unwrap();
    assert_eq!(board.players.len(), 2);
    assert_eq!(board.players[0].user.name, "Opus Coached High");
    let next = arena
        .leaderboard(&LeaderboardQuery { offset: 1, ..q })
        .unwrap();
    assert_eq!(next.players, board.players[1..]);

    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let hide = LeaderboardVisibility {
        visible: false,
        ..show
    };
    assert!(matches!(
        arena.set_leaderboard_visibility(&ada, &hide),
        Err(Error::Storage(_))
    ));
    assert_eq!(arena.leaderboard(&q).unwrap(), board);
}

#[test]
fn the_cards_board_has_agents_with_what_they_are_kept_from_but_no_hidden_ones() {
    use dominion_protocol::lobby::LeaderboardVisibility;
    let settings = Settings {
        admins: vec!["Ada".into()],
        leaderboard_hidden: vec!["Opus Coached High".into()],
        agent_excluded_cards: [(
            "opus low".into(),
            vec!["Alchemy".into(), "Moat".into(), "Star Chart".into()],
        )]
        .into(),
        ..Settings::default()
    };
    let arena = Arena::open(Arc::new(Hub::default()), settings).unwrap();
    let _told = runner(&arena, &["Opus Coached High", "Opus Low"]);
    let ada = register(&arena, "Ada");
    let game = arena
        .create_game(
            Some(&ada),
            &agent_game(true, &[Some("Opus Low"), Some("Opus Coached High")]),
        )
        .unwrap();
    end(&arena, &game.game_id);

    let coverage = arena.card_coverage().unwrap();
    let [low] = &coverage.players[..] else {
        panic!("{:?}", coverage.players);
    };
    assert_eq!(low.user.name, "Opus Low");
    assert!(low.agent.is_some());
    for (e, plays) in coverage.expansions.iter().zip(&low.plays) {
        let mut left = e.cards;
        match e.name.as_str() {
            "Alchemy" => left = Default::default(),
            "Base" => left.piles -= 1,
            "Renaissance" => left.landscapes -= 1,
            _ => {}
        }
        assert_eq!(*plays, left, "{}", e.name);
    }

    let show = LeaderboardVisibility {
        name: "Opus Coached High".into(),
        visible: true,
    };
    arena.set_leaderboard_visibility(&ada, &show).unwrap();
    assert_eq!(arena.card_coverage().unwrap().players.len(), 2);
}

#[test]
fn only_admins_can_choose_the_deal_for_rated_agent_games() {
    let arena = Arena::open(
        Arc::default(),
        Settings {
            admins: vec!["Ada".into()],
            agent_seats_per_day: 0,
            ..Settings::default()
        },
    )
    .unwrap();
    let _told = runner(&arena, &["GPT-6.3-Astra High", "Neon High"]);
    let ada = register(&arena, "Ada");
    let req: dominion_server::hub::NewGame = serde_json::from_value(serde_json::json!({
        "players": 2,
        "agents": ["GPT-6.3-Astra High", "Neon High"],
        "rated": true,
        "featured": {"preset": "Arcana Preview"},
    }))
    .unwrap();
    let bo = register(&arena, "Bo");
    let mut random = req.clone();
    random.featured = None;
    random.pool = Some(dominion_protocol::lobby::Pool::Base);
    let game = arena.create_game(Some(&bo), &random).unwrap().game_id;
    assert_eq!(
        arena.hub.meta(&game).unwrap().pool,
        Some(dominion_protocol::lobby::Pool::Base)
    );
    assert!(
        arena
            .hub
            .configuration(&game)
            .unwrap()
            .kingdom
            .iter()
            .all(|c| c.set() == dominion_engine::Set::Base)
    );
    end(&arena, &game);
    let mut pinned = random.clone();
    pinned.kingdom = vec!["Village".into()];
    pinned.pool = Some(dominion_protocol::lobby::Pool::BasePlusFive);
    assert!(matches!(
        arena.create_game(Some(&bo), &pinned),
        Err(Error::Forbidden(_))
    ));
    let game = arena.create_game(Some(&ada), &pinned).unwrap().game_id;
    let meta = arena.hub.meta(&game).unwrap();
    assert!(meta.rated);
    assert_eq!(meta.pool, pinned.pool);
    let config = arena.hub.configuration(&game).unwrap();
    assert_eq!(config.kingdom.len(), 10);
    assert!(config.kingdom.contains(&dominion_engine::Card::Village));
    end(&arena, &game);
    pinned.pool = Some(dominion_protocol::lobby::Pool::Base);
    pinned.kingdom = vec!["Wharf".into()];
    assert!(matches!(
        arena.create_game(Some(&ada), &pinned),
        Err(Error::BadRequest(_))
    ));
    random.seed = Some(7);
    for custom in [&random, &req] {
        assert!(
            matches!(arena.create_game(Some(&bo), custom), Err(Error::Forbidden(e)) if e.contains("random deal"))
        );
    }
    random.rated = Some(false);
    assert!(arena.create_game(Some(&bo), &random).is_ok());
    let arcana = dominion_server::presets::Preset::find("Arcana Preview")
        .unwrap()
        .cards();
    for _ in 0..10 {
        let game = arena.create_game(Some(&ada), &req).unwrap().game_id;
        assert!(arena.hub.meta(&game).unwrap().rated);
        let summary = (arena.hub.list().into_iter())
            .find(|g| g.game_id == game)
            .unwrap();
        let from_pool = |cards: &[String]| {
            (cards.iter())
                .filter_map(|c| dominion_engine::Card::from_name(c))
                .filter(|c| arcana.contains(c))
                .collect::<Vec<_>>()
        };
        let piles = from_pool(&summary.kingdom);
        let landscapes = from_pool(&summary.landscapes);
        assert!(
            piles.len() >= 3 && piles.iter().all(|c| c.def().kingdom),
            "{summary:?}"
        );
        assert!(
            !landscapes.is_empty()
                && (landscapes.iter()).all(|c| c.kind() == dominion_engine::Kind::Project),
            "{summary:?}"
        );
        arena.hub.retire(&game).ok();
    }
}

#[test]
fn a_search_prefers_an_agent_that_plays_the_widest_pool() {
    use dominion_protocol::lobby::{MatchRequest, Opponents, Pool};
    let others: Vec<String> = (dominion_engine::Set::ALL.iter())
        .map(|s| s.name().to_string())
        .filter(|s| !Pool::BasePlusFive.sets().contains(&s.as_str()))
        .collect();
    for (narrow, wide) in [("Opus", "TGG Search"), ("TGG Search", "Opus")] {
        let settings = Settings {
            agent_seats_per_day: 0,
            agent_excluded_cards: [(narrow.to_lowercase(), others.clone())].into(),
            ..Settings::default()
        };
        let arena = Arena::open(Arc::default(), settings).unwrap();
        let _told = runner(&arena, &["TGG Search", "Opus"]);
        let bo = register(&arena, "Bo");
        for (agent, pool) in [(None, Pool::Wide), (Some(narrow), Pool::BasePlusFive)] {
            let search = MatchRequest {
                opponents: Opponents::Agents,
                agent: agent.map(String::from),
                ..MatchRequest::default()
            };
            let game = arena.search(&bo, &search).unwrap().game_id.unwrap();
            end(&arena, &game);
            let record = &arena.history(&Default::default()).unwrap().games[0];
            let faced = record.players.iter().find(|p| p.name != "Bo").unwrap();
            assert_eq!(faced.name, agent.unwrap_or(wide));
            assert_eq!((record.pool, record.rated), (Some(pool), true));
        }
    }
}

#[test]
fn an_agent_is_never_dealt_the_cards_it_does_not_play() {
    use dominion_engine::{Card, Set};
    use dominion_protocol::lobby::{AgentCards, MatchRequest, Opponents};
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        let settings = Settings {
            admins: vec!["Ada".into()],
            agent_seats_per_day: 0,
            agent_excluded_cards: [("tgg search".into(), vec!["Arcana".into()])].into(),
            agent_cards_file: Some(dir.path().join("agent-cards.toml")),
            ..Settings::default()
        };
        Arena::open(Arc::default(), settings).unwrap()
    };
    let arena = open();
    let _told = runner(&arena, &["TGG Search", "Opus"]);
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let excluded = |arena: &Arena, name: &str| {
        let agents = arena.lobby(None).house.agents;
        let agent = agents.into_iter().find(|a| a.user.name == name).unwrap();
        agent.excluded
    };
    assert_eq!(excluded(&arena, "TGG Search"), ["Arcana"]);

    // Half of what these sets have is Arcana's, so it would be dealt if it could.
    let sets = ["Arcana", "Base"].map(String::from).to_vec();
    let no_arcana = |game: &str| {
        let config = arena.hub.configuration(game).unwrap();
        assert!(config.excluded.iter().all(|c| c.set() == Set::Arcana));
        assert!(config.excluded.contains(&Card::Potter));
        let mut cards = config.kingdom.iter().chain(&config.landscapes);
        assert!(cards.all(|c| c.set() != Set::Arcana), "{config:?}");
    };
    let with = |spec: TableSpec| NewTable {
        spec: TableSpec {
            respect_banned: false,
            rated: false,
            ..spec
        },
        ..with_agent("TGG Search")
    };
    let start = |spec: TableSpec| {
        let table = arena.new_table(&bo, &with(spec)).unwrap();
        arena.ready(&bo, &table.id, true).map(|t| t.game.unwrap())
    };
    let direct = |given: serde_json::Value| {
        let mut req = serde_json::json!({"players": 2, "agents": ["TGG Search", "Opus"]});
        req.as_object_mut()
            .unwrap()
            .extend(given.as_object().unwrap().clone());
        let req = serde_json::from_value(req).unwrap();
        arena.create_game(Some(&bo), &req).map(|g| g.game_id)
    };
    for _ in 0..5 {
        let game = start(TableSpec {
            sets: sets.clone(),
            ..TableSpec::default()
        });
        let game = game.unwrap();
        no_arcana(&game);
        end(&arena, &game);
        no_arcana(&direct(serde_json::json!({ "sets": sets })).unwrap());
    }
    let search = MatchRequest {
        opponents: Opponents::Agents,
        agent: Some("TGG Search".into()),
        ..MatchRequest::default()
    };
    let game = arena.search(&bo, &search).unwrap().game_id.unwrap();
    no_arcana(&game);
    end(&arena, &game);

    let refused = |started: Result<String, Error>, why: &str| match started {
        Err(Error::Conflict(e)) => assert!(e.contains(why), "{e}"),
        other => panic!("{other:?}"),
    };
    refused(
        start(TableSpec {
            kingdom: vec!["Potter".into()],
            ..TableSpec::default()
        }),
        "TGG Search doesn't play Potter",
    );
    refused(
        start(TableSpec {
            sets: vec!["Arcana".into()],
            ..TableSpec::default()
        }),
        "fewer than 10",
    );
    refused(
        direct(serde_json::json!({"kingdom": ["Potter"]})),
        "TGG Search doesn't play Potter",
    );
    refused(
        direct(serde_json::json!({"sets": ["Arcana"]})),
        "fewer than 10",
    );
    refused(
        direct(serde_json::json!({"featured": {"preset": "Arcana Preview"}})),
        "none of the cards the kingdom features",
    );

    let change = |agent: &str, cards: &[&str]| AgentCards {
        agent: agent.into(),
        excluded: cards.iter().map(|c| c.to_string()).collect(),
    };
    assert!(matches!(
        arena.set_agent_cards(&bo, &change("Opus", &["Witch"])),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        arena.set_agent_cards(&ada, &change("Bo", &["Witch"])),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        arena.set_agent_cards(&ada, &change("Opus", &["Copper"])),
        Err(Error::BadRequest(_))
    ));
    let kept = arena.set_agent_cards(&ada, &change("opus", &["witch", "base", "Witch"]));
    assert_eq!(kept.unwrap(), change("Opus", &["Witch", "Base"]));
    drop(arena);
    let arena = open();
    let _told = runner(&arena, &["TGG Search", "Opus"]);
    assert_eq!(excluded(&arena, "Opus"), ["Witch", "Base"]);
    assert_eq!(excluded(&arena, "TGG Search"), ["Arcana"]);
    let ada = register(&arena, "Ada");
    let all = arena.set_agent_cards(&ada, &change("TGG Search", &[]));
    assert!(all.unwrap().excluded.is_empty());
    assert!(excluded(&arena, "TGG Search").is_empty());
}

#[test]
fn superseded_models_are_explicit_only_even_when_the_successor_is_on_demand() {
    use dominion_protocol::lobby::{LeaderboardQuery, Ranked};
    let arena = Arena::open(
        Default::default(),
        Settings {
            superseded_by: [("gemini-4-hydrogen".into(), "gemini-helium".into())].into(),
            agent_seats_per_day: 0,
            ..Settings::default()
        },
    )
    .unwrap();
    let offer = |name: &str, id: &str, effort: &str, on_demand| Offer {
        name: name.into(),
        model: Some(OfferedModel {
            program: "Antigravity".into(),
            id: id.into(),
            name: id.into(),
            effort: Some(effort.into()),
            fast_mode: false,
            supports_clock_aware: false,
            speeds: vec![],
            supplements: vec![],
        }),
        on_demand,
        ..Default::default()
    };
    let (send, mut told) = unbounded_channel();
    let runner = arena.runner_connected(
        vec![
            offer("Hydrogen", "gemini-4-hydrogen", "high", false),
            offer("Hydrogen Low", "gemini-4-hydrogen", "low", false),
            offer("Helium", "gemini-helium", "high", true),
        ],
        send,
    );
    let ada = register(&arena, "Ada");
    let house = arena.lobby(Some(&ada)).house;
    assert_eq!(house.models[0].model, "gemini-helium");
    assert_eq!(
        house.models[1].superseded_by.as_deref(),
        Some("gemini-helium")
    );
    assert_eq!(house.models[1].choices.len(), 2);
    assert_eq!(house.agents.len(), 2);
    assert!(
        house
            .agents
            .iter()
            .all(|a| a.superseded_by.as_deref() == Some("gemini-helium"))
    );

    for (agent, expected) in [(None, "Helium"), (Some("Hydrogen Low"), "Hydrogen Low")] {
        let game = arena
            .search(
                &ada,
                &MatchRequest {
                    players: vec![2],
                    opponents: Opponents::Agents,
                    agent: agent.map(String::from),
                    ..Default::default()
                },
            )
            .unwrap()
            .game_id
            .unwrap();
        assert_eq!(jobs(&mut told).unwrap()[0].agent, expected);
        end(&arena, &game);
    }

    let game = arena
        .create_game(
            Some(&ada),
            &agent_game(true, &[Some("Helium"), Some("Hydrogen")]),
        )
        .unwrap();
    end(&arena, &game.game_id);
    arena.runner_gone(runner);
    let query = LeaderboardQuery {
        only: Some(Ranked::Agents),
        limit: Some(1),
        ..Default::default()
    };
    let board = arena.leaderboard(&query).unwrap();
    assert_eq!(board.players[0].user.name, "Helium");
    let all = arena
        .leaderboard(&LeaderboardQuery {
            include_superseded: true,
            limit: None,
            ..query
        })
        .unwrap();
    assert!(
        all.players
            .iter()
            .any(|p| p.user.name == "Hydrogen"
                && p.superseded_by.as_deref() == Some("gemini-helium"))
    );
}

#[test]
fn a_successor_cycle_is_rejected() {
    let result = Arena::open(
        Default::default(),
        Settings {
            superseded_by: [("a".into(), "b".into()), ("b".into(), "a".into())].into(),
            ..Default::default()
        },
    );
    assert!(matches!(result, Err(e) if e.kind() == std::io::ErrorKind::InvalidInput));
}
