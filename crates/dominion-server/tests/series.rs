//! Coached series, with coaches and players that do as they are told: what each side is
//! shown, how rounds, warnings and scores go, and what a series does to ratings.

#[path = "series/downtime.rs"]
mod downtime;
#[path = "series/round_robin.rs"]
mod round_robin;

use dominion_engine::PlayerId;
use dominion_protocol::lobby::{Credentials, HistoryQuery, Source};
use dominion_protocol::series::{
    NewContestant, NewSeries, SeriesSettings, SeriesStage, SeriesView,
};
use dominion_protocol::stats::StatsQuery;
use dominion_protocol::transcript::{TranscriptInput, TranscriptKind};
use dominion_server::arena::{Arena, CoachReply, Error, Ident, Settings};
use dominion_server::house::{CoachJob, Offer, OfferedModel, ToRunner};
use dominion_server::hub::{Hub, Seat, now_ms};
use serde_json::{Value, json};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
const ADA: &str = "Opus";
const SOL: &str = "Sol";

struct World {
    arena: Arc<Arena>,
    told: UnboundedReceiver<ToRunner>,
    coaching: Vec<CoachJob>,
    host: Ident,
}

fn settings() -> Settings {
    Settings {
        agent_seats_per_day: 0,
        admins: vec!["Ivy".into()],
        ..Settings::default()
    }
}

fn offers() -> Vec<Offer> {
    let offer = |name: &str, program: &str| Offer {
        name: name.into(),
        about: program.into(),
        model: Some(OfferedModel {
            supports_clock_aware: false,
            speeds: vec![],
            program: program.into(),
            id: name.to_lowercase(),
            name: name.into(),
            effort: None,
            fast_mode: false,
            supplements: vec![],
        }),
        on_demand: false,
    };
    vec![
        offer(ADA, "Claude Code"),
        offer(SOL, "Codex"),
        offer("Luna", "Codex"),
        offer("Mars", "Claude Code"),
        offer(
            "Tactician",
            dominion_server::runner::Program::External.label(),
        ),
    ]
}

impl World {
    fn open(dir: Option<&Path>) -> World {
        Self::with_settings(dir, settings())
    }

    fn with_settings(dir: Option<&Path>, settings: Settings) -> World {
        let hub = match dir {
            Some(dir) => Hub::open(dir, Duration::from_secs(3600)).unwrap().0,
            None => Hub::default(),
        };
        let arena = Arena::open(Arc::new(hub), settings).unwrap();
        let (send, told) = unbounded_channel();
        arena.runner_connected(offers(), send);
        let credentials = Credentials {
            name: "Ivy".into(),
            password: "correct horse".into(),
            invite: None,
        };
        let token = match arena.register(IP, &credentials, None) {
            Ok((_, token)) => token.unwrap(),
            Err(_) => arena.login(IP, &credentials).unwrap().1,
        };
        let host = arena.identify(&token).unwrap();
        World {
            arena,
            told,
            coaching: vec![],
            host,
        }
    }

    fn start(&self, contestants: [NewContestant; 2], settings: SeriesSettings) -> String {
        let new = NewSeries {
            contestants: contestants.into(),
            settings,
        };
        let view = self.arena.create_series(&self.host, &new).unwrap();
        view.summary.id
    }

    fn view(&self, id: &str) -> SeriesView {
        self.arena.series(Some(&self.host), id).unwrap()
    }

    fn stage(&self, id: &str) -> SeriesStage {
        self.view(id).summary.stage
    }

    /// The picks and briefs the runner was told last that coaches owe.
    fn jobs(&mut self) -> Vec<CoachJob> {
        while let Ok(message) = self.told.try_recv() {
            if let ToRunner::Jobs { coaching, .. } = message {
                self.coaching = coaching;
            }
        }
        (self.coaching.iter())
            .filter(|j| j.stage != SeriesStage::Play)
            .cloned()
            .collect()
    }

    fn job(&mut self, side: u8) -> CoachJob {
        let jobs = self.jobs();
        jobs.into_iter().find(|j| j.side == side).expect("a job")
    }

    fn call(&self, job: &CoachJob, tool: &str, args: Value) -> Result<CoachReply, Error> {
        self.arena.coach_tool(&job.token, tool, args)
    }

    /// All a coach is told before it calls a tool.
    fn told(&self, job: &CoachJob) -> String {
        let text = |tool: &str| self.call(job, tool, Value::Null).unwrap().text;
        format!("{}\n{}", text("rules"), text("series"))
    }

    fn drive(&self) {
        self.arena.drive_series(now_ms());
    }

    /// Both coaches turn in what the stage asks for.
    fn coach_both(&mut self) {
        for job in self.jobs() {
            let reply = match job.stage {
                SeriesStage::Pick => self.call(&job, "submit_pick", pick("The pick's plan.")),
                _ => self.call(&job, "submit_brief", json!({"brief": "The answer's plan."})),
            };
            assert!(reply.unwrap().done);
        }
        self.drive();
    }

    fn games(&self, id: &str) -> [String; 2] {
        let view = self.view(id);
        let boards = &view.rounds.last().unwrap().boards;
        [0, 1].map(|i| boards[i].game.as_ref().unwrap().id.clone())
    }

    /// Ends the round's games, each won by the side given for its kingdom, and its
    /// players say how it went.
    fn play(&self, id: &str, winners: [u8; 2]) {
        for (picker, game) in self.games(id).iter().enumerate() {
            // Whoever chose the kingdom sits second.
            let seat_of = |side: u8| u8::from(usize::from(side) == picker);
            self.resign(game, seat_of(1 - winners[picker]), "resigned");
            for side in 0..2 {
                let said = format!("Side {side} on kingdom {picker}.");
                let seat = seat(game, seat_of(side));
                let _ = self.arena.hub.submit_debrief(&seat, &said);
            }
        }
        self.drive();
    }

    fn resign(&self, game: &str, at: u8, cause: &str) {
        self.arena.hub.resign(&seat(game, at), cause).unwrap();
    }
}

fn seat(game: &str, seat: u8) -> Seat {
    Seat {
        game: game.into(),
        seat: PlayerId(seat),
        model: false,
    }
}

fn player(name: &str) -> NewContestant {
    NewContestant {
        player: name.into(),
        coach: None,
        uncoached: false,
    }
}

fn uncoached(name: &str) -> NewContestant {
    NewContestant {
        uncoached: true,
        ..player(name)
    }
}

const KINGDOM: [&str; 10] = [
    "Village", "Smithy", "Market", "Moat", "Cellar", "Militia", "Mine", "Witch", "Library",
    "Chapel",
];

fn pick(brief: &str) -> Value {
    json!({
        "kingdom": KINGDOM,
        "shelters": false,
        "opening": ["Copper", "Copper", "Copper", "Copper", "Copper",
                    "Copper", "Copper", "Estate", "Estate", "Estate"],
        "brief": brief,
        "reason": "Trashing decides it.",
    })
}

fn short() -> SeriesSettings {
    SeriesSettings {
        min_games: 2,
        max_games: 4,
        ..SeriesSettings::default()
    }
}

#[test]
fn a_round_is_picked_answered_played_at_once_and_counted() {
    let mut w = World::open(None);
    let id = w.start([player(ADA), player(SOL)], short());
    assert_eq!(w.jobs().len(), 2);
    let ada = w.job(0);
    let reply = w.call(&ada, "submit_pick", pick("Open Chapel.")).unwrap();
    assert!(reply.done && reply.text.contains("hand 1: Copper x5"));

    // Nobody sees a kingdom until both are in.
    w.drive();
    assert_eq!(w.stage(&id), SeriesStage::Pick);
    assert!(w.view(&id).rounds[0].boards.is_empty());
    let sol = w.job(1);
    assert!(!w.jobs().iter().any(|j| j.side == 0));
    let context = w.told(&sol);
    assert!(!context.contains("Open Chapel") && !context.contains("Trashing decides"));
    w.call(&sol, "submit_pick", pick("Open Witch.")).unwrap();
    w.drive();

    // The answer's coach sees the kingdom, its cards and opening, and not the brief.
    assert_eq!(w.stage(&id), SeriesStage::Respond);
    let sol = w.job(1);
    let context = w.told(&sol);
    assert!(context.contains("Trash up to 4 cards from your hand"));
    assert!(context.contains("hand 1: Copper x5"));
    assert!(!context.contains("Open Chapel") && !context.contains("Trashing decides"));
    w.coach_both();

    assert_eq!(w.stage(&id), SeriesStage::Play);
    for (picker, game) in w.games(&id).iter().enumerate() {
        let meta = w.arena.hub.meta(game).unwrap();
        assert_eq!((meta.source, meta.rated), (Source::Series, false));
        let own = ["Open Chapel.", "Open Witch."][picker];
        let brief = |seat: usize| meta.briefs[seat].clone().unwrap();
        assert!(brief(1).contains(own) && brief(1).contains("your opponent goes first"));
        assert!(brief(0).contains("The answer's plan.") && !brief(0).contains(own));
        let hands = w.arena.hub.configuration(game).unwrap().opening.unwrap();
        assert_eq!(hands.len(), 10);
        let names = w.arena.hub.report(game).unwrap().names;
        assert_eq!(names[1], [ADA, SOL][picker]);
    }
    assert!(w.view(&id).rounds[0].boards[0].briefs.is_empty());

    w.play(&id, [0, 0]);
    let view = w.view(&id);
    assert_eq!(view.summary.stage, SeriesStage::Finished);
    assert_eq!(view.summary.score, [2.0, 0.0]);
    assert_eq!(view.summary.winner, Some(0));
    let board = &view.rounds[0].boards[1];
    assert_eq!(board.briefs[1].as_deref(), Some("Open Witch."));
    assert_eq!(board.debriefs[0].as_deref(), Some("Side 0 on kingdom 1."));
    assert_eq!(w.jobs(), []);
}

#[test]
fn a_coach_sees_its_own_side_of_the_games_so_far_and_never_the_other() {
    let mut w = World::open(None);
    let settings = SeriesSettings {
        min_games: 4,
        win_by: 3,
        pick_seconds: 90,
        ..SeriesSettings::default()
    };
    let id = w.start([player(ADA), player(SOL)], settings);
    for (side, note) in [(0, "Sol rushes."), (1, "Opus stalls.")] {
        let job = w.job(side);
        w.call(&job, "write_notebook", json!({ "text": note }))
            .unwrap();
        let brief = format!("Pick by {side}.");
        w.call(&job, "submit_pick", pick(&brief)).unwrap();
    }
    w.drive();
    for side in [0, 1] {
        let job = w.job(side);
        let brief =
            json!({"brief": format!("Answer by {side}."), "reason": format!("Why {side}.")});
        w.call(&job, "submit_brief", brief).unwrap();
    }
    w.drive();
    let games = w.games(&id);
    w.play(&id, [0, 1]);

    assert_eq!(w.stage(&id), SeriesStage::Pick);
    let job = w.job(0);
    let context = w.told(&job);
    for told in [
        "At least 4 games",
        "lead by 3",
        "Pick (1:30)",
        "it is tied 1-1 after 2 games",
        "Sol rushes.",
        "you won",
        "you lost",
        &games[1],
    ] {
        assert!(context.contains(told), "{told}: {context}");
    }
    assert!(!context.contains('{') && !context.contains("Opus stalls."));
    for (picker, game) in games.iter().enumerate() {
        let text = w
            .call(&job, "series_game", json!({ "game": game }))
            .unwrap()
            .text;
        let own = ["Pick by 0.", "Answer by 0."][picker];
        for told in [
            own,
            &format!("Side 0 on kingdom {picker}."),
            "final deck",
            "## Log",
        ] {
            assert!(text.contains(told), "{told}: {text}");
        }
        for hidden in ["by 1.", "Side 1 on", "Why 1.", "Opus stalls."] {
            assert!(!text.contains(hidden), "{hidden}: {text}");
        }
    }
    let other = w.start([uncoached(ADA), uncoached(SOL)], short());
    let theirs = w.games(&other)[0].clone();
    assert!(
        w.call(&job, "series_game", json!({ "game": theirs }))
            .is_err()
    );
    let round = &w.view(&id).rounds[0];
    assert_eq!(round.notebooks, ["Sol rushes.", "Opus stalls."]);
}

#[test]
fn what_coaches_say_shows_once_their_round_is_over() {
    let mut w = World::open(None);
    let id = w.start([player(ADA), player(SOL)], short());
    let say = |w: &World, job: &CoachJob, offset: u64| {
        let entry = TranscriptInput {
            attempt: format!("coach-{}", job.side),
            offset,
            time: now_ms(),
            kind: TranscriptKind::Message,
            block: format!("m{offset}"),
            append: false,
            text: "I like Chapel.".into(),
            evaluation: None,
            usage: Default::default(),
            batch: None,
        };
        w.arena.append_coaching(&job.token, &[entry])
    };
    let ada = w.job(0);
    say(&w, &ada, 1).unwrap();
    w.coach_both();
    // Its stage is over, and its last words still arrive.
    say(&w, &ada, 2).unwrap();
    let nobody = CoachJob {
        token: "nobody".into(),
        ..ada
    };
    assert!(matches!(say(&w, &nobody, 3), Err(Error::Forbidden(_))));
    assert!(
        w.arena
            .series_transcript(&id, 0)
            .unwrap()
            .entries
            .is_empty()
    );

    std::thread::sleep(Duration::from_millis(2));
    w.coach_both();
    w.play(&id, [0, 1]);
    assert_eq!(w.view(&id).summary.round, 2);
    let sol = w.job(1);
    std::thread::sleep(Duration::from_millis(2));
    say(&w, &sol, 1).unwrap();
    let page = w.arena.series_transcript(&id, 0).unwrap();
    let said: Vec<_> = page
        .entries
        .iter()
        .map(|e| (e.seat, e.agent.as_str()))
        .collect();
    assert_eq!(said, [(0, ADA), (0, ADA)]);
    // The page ends where what is hidden starts, so that it is read later.
    w.arena.cancel_series(&w.host, &id).unwrap();
    let rest = w.arena.series_transcript(&id, page.next).unwrap();
    assert_eq!(rest.entries.len(), 1);
    assert!(matches!(
        w.arena.series_transcript("s9", 0),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn a_late_coach_is_warned_once_and_then_its_draft_or_nothing_is_used() {
    let mut w = World::open(None);
    let id = w.start([player(ADA), player(SOL)], short());
    let start = w.view(&id).summary.created;
    let (ada, sol) = (w.job(0), w.job(1));
    let refused = w.call(&ada, "save_draft", json!({"kingdom": ["Village"]}));
    assert!(matches!(refused, Err(Error::BadRequest(_))));
    w.call(&ada, "save_draft", pick("Drafted.")).unwrap();

    w.arena.drive_series(start + 599_000);
    assert!(w.jobs().iter().all(|j| !j.warned));
    w.arena.drive_series(start + 601_000);
    assert!(w.jobs().iter().all(|j| j.warned) && w.jobs().len() == 2);
    let reply = w.call(&ada, "series", Value::Null).unwrap();
    assert!(reply.text.contains("TIME IS UP"));
    let (ends, now) = (w.view(&id).coaching[0].ends_at.unwrap(), start + 601_000);
    assert_eq!(ends, now + 60_000);
    w.arena.drive_series(ends - 1);
    assert_eq!(w.stage(&id), SeriesStage::Pick);
    w.arena.drive_series(ends);

    // Ada's draft stands and Sol's kingdom is dealt; neither can say more.
    assert_eq!(w.stage(&id), SeriesStage::Respond);
    for late in [&ada, &sol] {
        let refused = w.call(late, "submit_pick", pick("Late."));
        assert!(matches!(refused, Err(Error::Forbidden(_))));
    }
    let boards = w.view(&id).rounds[0].boards.clone();
    assert_eq!((boards[0].dealt, boards[1].dealt), (false, true));
    assert_eq!(boards[0].kingdom, KINGDOM);
    assert_eq!(boards[1].kingdom.len(), 10);

    // Sol answers in its last minute, and Ada not at all.
    w.arena.drive_series(ends + 301_000);
    let sol = w.job(1);
    assert!(sol.warned);
    w.call(&sol, "submit_brief", json!({"brief": "Just in time."}))
        .unwrap();
    let twice = w.call(&sol, "submit_brief", json!({"brief": "Again."}));
    assert!(matches!(twice, Err(Error::Conflict(_))));
    w.arena.drive_series(ends + 361_000);
    let brief = |picker: usize, seat: usize| {
        let meta = w.arena.hub.meta(&w.games(&id)[picker]).unwrap();
        meta.briefs[seat].clone().unwrap()
    };
    assert!(brief(0, 1).contains("Drafted.") && brief(0, 0).contains("Just in time."));
    assert!(!brief(1, 1).contains("Your coach's brief") && !brief(1, 0).contains("coach's brief"));
}

#[test]
fn coaches_lose_no_time_while_their_runner_is_away() {
    let mut w = World::open(None);
    let id = w.start([player(ADA), player(SOL)], short());
    let start = w.view(&id).summary.created;
    let runner = w.arena.runner_connected(offers(), unbounded_channel().0);
    w.arena.drive_series(start + 100_000);
    w.arena.runner_gone(runner);
    w.arena.drive_series(start + 900_000);
    let view = w.view(&id);
    assert!(view.waiting.is_some() && !view.coaching[0].warned);
    let (send, told) = unbounded_channel();
    w.arena.runner_connected(offers(), send);
    w.told = told;
    w.arena.drive_series(start + 901_000);
    assert!(w.jobs().iter().all(|j| !j.warned) && w.jobs().len() == 2);
    assert!(w.view(&id).waiting.is_none());
    w.arena.drive_series(start + 1_402_000);
    assert!(w.jobs().iter().all(|j| j.warned));
}

#[test]
fn a_series_goes_on_from_any_stage_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let restart = |w: World| {
        drop(w);
        World::open(Some(dir.path()))
    };
    let mut w = World::open(Some(dir.path()));
    let id = w.start([player(ADA), player(SOL)], short());
    let job = w.job(0);
    w.call(&job, "submit_pick", pick("Kept.")).unwrap();
    w = restart(w);
    let job = w.job(1);
    w.call(&job, "submit_pick", pick("Kept too.")).unwrap();
    w = restart(w);
    w.drive();
    assert_eq!(w.stage(&id), SeriesStage::Respond);
    w = restart(w);
    w.coach_both();
    let games = w.games(&id);
    w = restart(w);
    w.drive();
    assert_eq!(w.games(&id), games);
    w.resign(&games[0], 0, "resigned");
    w = restart(w);
    w.drive();
    assert_eq!(w.arena.hub.list().len(), 2);
    w.resign(&games[1], 0, "resigned");
    w.drive();
    for game in &games {
        for s in 0..2 {
            w.arena.hub.submit_debrief(&seat(game, s), "Well.").unwrap();
        }
    }
    w = restart(w);
    w.drive();
    // Each side won on its own kingdom.
    let view = w.view(&id);
    assert_eq!(view.summary.score, [1.0, 1.0]);
    assert_eq!(
        (view.summary.round, view.summary.stage),
        (2, SeriesStage::Pick)
    );
}

#[test]
fn a_game_made_just_before_a_crash_is_taken_up_not_made_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = World::open(Some(dir.path()));
    let id = w.start([player(ADA), player(SOL)], short());
    w.coach_both();
    // The series as it was saved before its games were made.
    let database = || rusqlite::Connection::open(dir.path().join("dominion.sqlite")).unwrap();
    for job in w.jobs() {
        w.call(&job, "submit_brief", json!({"brief": "Go."}))
            .unwrap();
    }
    w.drive();
    let games = w.games(&id);
    drop(w);
    let document: String = database()
        .query_row("SELECT document FROM series", [], |r| r.get(0))
        .unwrap();
    let mut document: Value = serde_json::from_str(&document).unwrap();
    let slot = &mut document["rounds"][0]["slots"][1];
    (slot["games"], slot["playing"]) = (json!([]), json!(false));
    database()
        .execute("UPDATE series SET document = ?1", [document.to_string()])
        .unwrap();
    w = World::open(Some(dir.path()));
    w.drive();
    assert_eq!(w.games(&id), games);
    assert_eq!(w.arena.hub.list().len(), 2);
}

#[test]
fn a_game_an_agent_never_finished_is_played_again_on_the_same_kingdom() {
    let w = World::open(None);
    let id = w.start([uncoached(ADA), uncoached(SOL)], short());
    let [first, other] = w.games(&id);
    let config = w.arena.hub.configuration(&first).unwrap();
    w.resign(&first, 0, "abandoned");
    w.drive();
    let [again, same] = w.games(&id);
    assert!(again != first && same == other);
    assert_eq!(w.arena.hub.configuration(&again).unwrap(), config);
    // It can't go on for ever.
    w.resign(&again, 0, "abandoned");
    w.drive();
    w.resign(&w.games(&id)[0], 0, "abandoned");
    w.resign(&other, 0, "resigned");
    w.drive();
    assert_eq!(w.view(&id).summary.score, [1.0, 1.0]);
}

#[test]
fn a_finished_series_rates_its_contestants_once_and_nothing_else() {
    let w = World::open(None);
    let new = [
        uncoached(ADA),
        NewContestant {
            coach: Some(ADA.into()),
            ..player(SOL)
        },
    ];
    let mut w = w;
    let id = w.start(new, short());
    w.coach_both();
    w.coach_both();
    w.play(&id, [1, 1]);
    let view = w.view(&id);
    assert_eq!(view.summary.winner, Some(1));
    let board = w.arena.series_leaderboard().unwrap().contestants;
    let named: Vec<_> = (board.iter())
        .map(|c| (c.player.as_str(), c.coach.as_deref()))
        .collect();
    assert_eq!(named, [(SOL, Some(ADA)), (ADA, None)]);
    let rating = |i: usize| board[i].rating.unwrap();
    assert!(rating(0).rating > 1500.0 && rating(1).rating < 1500.0);
    assert_eq!((rating(0).games, rating(0).wins), (1, 1));
    assert_eq!(view.summary.rated[1], (1500.0, rating(0).rating));
    w.drive();
    assert_eq!(w.arena.series_leaderboard().unwrap().contestants, board);

    // The players' own ratings and tallies, and the stats, are as they were.
    for name in [ADA, SOL] {
        let profile = w.arena.profile(name).unwrap();
        assert_eq!((profile.stats.games, profile.rating.games), (0, 0));
        assert_eq!(profile.recent.len(), 2);
        assert_eq!(profile.recent[0].series.as_ref().unwrap().id, id);
    }
    let games = |series| {
        let q = StatsQuery {
            series,
            ..StatsQuery::default()
        };
        w.arena.global_stats(&q).unwrap().overview.games
    };
    assert_eq!((games(false), games(true)), (0, 2));
    let history = w.arena.history(&HistoryQuery::default()).unwrap();
    assert_eq!(history.games.len(), 2);

    w.arena.void_series(&w.host, &id).unwrap();
    assert!(w.arena.series_leaderboard().unwrap().contestants.is_empty());
    assert!(w.view(&id).summary.voided.is_some());
    assert!(matches!(
        w.arena.void_series(&w.host, &id),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn a_cancelled_series_ends_its_games_and_rates_nobody() {
    let mut w = World::open(None);
    let id = w.start([uncoached(ADA), uncoached(SOL)], short());
    let games = w.games(&id);
    let view = w.arena.cancel_series(&w.host, &id).unwrap();
    assert_eq!(view.summary.stage, SeriesStage::Cancelled);
    assert!(
        games
            .iter()
            .all(|g| !w.arena.hub.report(g).unwrap().running)
    );
    w.drive();
    assert!(w.jobs().is_empty());
    assert!(w.arena.series_leaderboard().unwrap().contestants.is_empty());
    assert!(w.arena.cancel_series(&w.host, &id).is_err());
}

#[test]
fn a_series_is_two_different_contestants_who_can_play_and_coach() {
    let w = World::open(None);
    let refused = |contestants: [NewContestant; 2], settings: SeriesSettings| {
        let new = NewSeries {
            contestants: contestants.into(),
            settings,
        };
        w.arena
            .create_series(&w.host, &new)
            .unwrap_err()
            .to_string()
    };
    let same = refused([player(ADA), player(ADA)], short());
    assert!(same.contains("are the same"), "{same}");
    let external = refused([player("Tactician"), player(ADA)], short());
    assert!(external.contains("can't coach"), "{external}");
    let odd = SeriesSettings {
        min_games: 3,
        ..short()
    };
    assert!(refused([player(ADA), player(SOL)], odd).contains("even"));

    let coached = NewContestant {
        coach: Some(SOL.into()),
        ..player("Tactician")
    };
    w.start([coached, player(ADA)], short());
    // The same player with and without a coach is told apart at the table.
    let id = w.start([uncoached(ADA), uncoached("Tactician")], short());
    assert_eq!(w.stage(&id), SeriesStage::Play);
    let id = w.start([uncoached(ADA), player(ADA)], short());
    assert_eq!(
        w.view(&id).summary.contestants[1].coaching(),
        "self-coached"
    );
}
