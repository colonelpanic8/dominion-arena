use super::*;
use dominion_protocol::round_robin::{
    NewRoundRobin, RoundRobinSettings, RoundRobinStage, RoundRobinView,
};
use dominion_server::rating::{Rating, after_game};

fn field() -> NewRoundRobin {
    NewRoundRobin {
        contestants: [ADA, SOL, "Luna", "Mars"].map(player).into(),
        settings: RoundRobinSettings {
            pick_seconds: 60,
            scout_seconds: 90,
            ..Default::default()
        },
    }
}

impl World {
    fn event(&self, id: &str) -> RoundRobinView {
        self.arena.round_robin(Some(&self.host), id).unwrap()
    }

    fn coach_meeting(&mut self, id: &str) {
        for stage in [SeriesStage::Pick, SeriesStage::Respond] {
            for job in self.jobs().into_iter().filter(|j| j.series == id) {
                assert!(job.round_robin);
                assert_eq!(job.stage, stage);
                if stage == SeriesStage::Pick {
                    self.call(
                        &job,
                        "write_notebook",
                        json!({"text": format!("Notebook of {}.", job.agent)}),
                    )
                    .unwrap();
                    self.call(&job, "submit_pick", pick("Secret plan."))
                        .unwrap();
                } else {
                    self.call(&job, "submit_brief", json!({"brief": "Private answer."}))
                        .unwrap();
                }
            }
            self.drive();
        }
        assert_eq!(self.stage(id), SeriesStage::Play);
    }
}

fn meetings(v: &RoundRobinView) -> Vec<String> {
    v.rounds[v.summary.round - 1]
        .pairings
        .iter()
        .map(|p| p.series.as_ref().unwrap().id.clone())
        .collect()
}

#[test]
fn a_restart_between_finishes_preserves_the_scouting_boundary_and_each_notebook() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = World::open(Some(dir.path()));
    let v = w.arena.create_round_robin(&w.host, &field()).unwrap();
    let id = v.summary.id.clone();
    assert!(v.manage);
    assert_eq!(v.summary.total_rounds, 3);
    assert_eq!(w.jobs().len(), 4);
    assert_eq!(v.rounds[0].pairings[0].contestants, [0, 3]);
    assert!(v.rounds[1].pairings.iter().all(|p| p.series.is_none()));
    let first = meetings(&v);
    let [a, b] = first.as_slice() else { panic!() };
    let view = w.view(a);
    assert_eq!(
        view.coaching[0].ends_at,
        Some(view.summary.created + 60_000)
    );
    assert_eq!(view.summary.round_robin.unwrap().id, id);
    assert!(!view.manage);
    assert!(matches!(
        w.arena.cancel_series(&w.host, a),
        Err(Error::Conflict(_))
    ));
    w.coach_meeting(a);
    let games_a = w.games(a);
    w.play(a, [0, 0]);
    assert_eq!(w.event(&id).summary.completed, 1);
    let first_rating = w.view(a).summary.rated;
    let full = after_game(&[Rating::default(); 2], &[1, 2], 0);
    assert!(first_rating[0].1 > 1500. && first_rating[0].1 < full[0].rating);
    drop(w);

    let mut w = World::open(Some(dir.path()));
    assert_eq!(w.event(&id).summary.round, 1);
    assert_eq!(w.event(&id).summary.completed, 1);
    let jobs = w.jobs();
    assert_eq!(jobs.len(), 2);
    let job = &jobs[0];
    assert_eq!(job.series, *b);
    let before = w.call(job, "scout", json!({"contestant":0})).unwrap().text;
    assert!(!before.contains(&games_a[0]));
    assert!(!before.contains("2 points"));
    assert!(w.call(job, "scout", json!({"game": games_a[0]})).is_err());
    assert!(w.call(job, "scout", json!({"round":1})).is_err());

    w.coach_meeting(b);
    let games_b = w.games(b);
    w.play(b, [1, 0]);
    assert!(matches!(
        w.call(job, "scout", json!({})),
        Err(Error::Forbidden(_))
    ));
    let second = w.event(&id);
    assert_eq!(second.summary.round, 2);
    let jobs = w.jobs();
    assert_eq!(jobs.len(), 4);
    let job = jobs.iter().find(|j| j.agent == ADA).unwrap();
    let meeting = w.view(&job.series);
    assert_eq!(meeting.summary.contestants[1].player, "Luna");
    assert_eq!(
        meeting.coaching[0].ends_at,
        Some(meeting.summary.created + 150_000)
    );
    let prompt = w.told(job);
    for needle in [
        "event round 2 of 3",
        "Notebook of Opus.",
        "Pick (2:30)",
        "scout",
        "goes second",
    ] {
        assert!(prompt.contains(needle), "{needle}: {prompt}");
    }
    assert!(!prompt.contains("Notebook of Mars"));
    let list = w.call(job, "scout", json!({})).unwrap().text;
    assert!(
        list.contains(&games_b[0]) && list.contains(&games_b[1]),
        "{list}"
    );
    assert!(list.contains("Luna (self-coached) (your opponent)"));
    assert!(list.contains("2 points in 2 games"));
    assert!(!list.contains(&games_a[0]));
    let all = w
        .call(job, "scout", json!({"contestant":0, "round":1}))
        .unwrap()
        .text;
    for game in games_a.iter().chain(&games_b) {
        assert!(all.contains(game));
        let record = w.call(job, "scout", json!({"game":game})).unwrap().text;
        for needle in [
            "first",
            "second",
            "Chapel",
            "hand 1: Copper x5",
            "final deck",
            "## Log",
        ] {
            assert!(record.contains(needle), "{needle}: {record}");
        }
        for hidden in [
            "Private answer",
            "Secret plan",
            "Trashing decides",
            "Notebook of",
            "on kingdom",
        ] {
            assert!(
                !record.contains(hidden) && !all.contains(hidden),
                "{hidden}: {record}"
            );
        }
        assert!(w.call(job, "series_game", json!({"game":game})).is_err());
    }
    let other = w.start([uncoached(ADA), uncoached(SOL)], short());
    w.play(&other, [0, 0]);
    let outside = w.games(&other)[0].clone();
    assert!(w.call(job, "scout", json!({"game":outside})).is_err());
    assert!(w.call(job, "scout", json!({"round":2})).is_err());
    assert!(
        !w.call(job, "scout", json!({"game":games_a[0], "log":false}))
            .unwrap()
            .text
            .contains("## Log")
    );

    for round in 2..=3 {
        let v = w.event(&id);
        assert_eq!(v.summary.round, round);
        for s in meetings(&v) {
            w.coach_meeting(&s);
            w.play(&s, [0, 0]);
        }
    }
    let finished = w.event(&id);
    assert_eq!(finished.summary.stage, RoundRobinStage::Finished);
    assert_eq!(finished.summary.completed, 6);
    assert!(w.jobs().is_empty());
    assert_eq!(finished.standings[0].points, 6.);
    assert_eq!(finished.standings[0].contestant, 0);
    assert!(
        finished
            .standings
            .iter()
            .all(|s| s.played == 6 && s.meetings == 3)
    );
    assert_eq!(w.arena.series_list().unwrap().series.len(), 7);
    drop(w);
    let mut w = World::open(Some(dir.path()));
    w.drive();
    assert_eq!(w.event(&id), finished);
    assert!(w.jobs().is_empty());
    assert_eq!(
        w.arena.round_robin_list().unwrap().round_robins,
        [finished.summary]
    );
    w.arena.void_series(&w.host, b).unwrap();
    assert_eq!(w.view(a).summary.rated, first_rating);
    assert_eq!(w.event(&id).standings, finished.standings);
}

#[test]
fn a_bye_preserves_the_team_notebook_and_scout_time_only_extends_the_first_pick() {
    let mut w = World::open(None);
    let mut new = field();
    new.settings.games_per_meeting = 4;
    new.contestants = vec![
        player(ADA),
        NewContestant {
            coach: Some(SOL.into()),
            ..player(ADA)
        },
        player("Luna"),
    ];
    let v = w.arena.create_round_robin(&w.host, &new).unwrap();
    let id = &v.summary.id;
    assert_eq!(v.rounds[0].bye, Some(0));
    let mut prior_game = None;
    for r in 1..=3 {
        let event = w.event(id);
        assert_eq!(event.summary.round, r);
        let s = &meetings(&event)[0];
        let first = w.view(s);
        let duration = if r == 1 { 60_000 } else { 150_000 };
        assert_eq!(
            first.coaching[0].ends_at,
            Some(first.summary.created + duration)
        );
        if r == 2 {
            assert_eq!(event.rounds[1].bye, Some(1));
            let fresh = w.job(0);
            assert_eq!(fresh.agent, ADA);
            assert!(w.told(&fresh).contains("Your notebook is empty"));
            assert!(w.call(&fresh, "scout", json!({"game":prior_game})).is_ok());
        }
        if r == 3 {
            let [a, b] = [w.job(0), w.job(1)];
            for (job, own, other) in [(&a, ADA, SOL), (&b, SOL, ADA)] {
                let prompt = w.told(job);
                assert!(prompt.contains(&format!("Notebook of {own}.")));
                assert!(!prompt.contains(&format!("Notebook of {other}.")));
            }
        }
        w.coach_meeting(s);
        let games = w.games(s);
        w.play(s, [0, 0]);
        let second = w.view(s);
        assert_eq!(second.summary.stage, SeriesStage::Pick);
        let job = w.job(0);
        assert!(w.told(&job).contains("Pick (1 minute)"));
        assert!(
            w.call(&job, "series_game", json!({"game":games[0]}))
                .is_ok()
        );
        assert!(w.call(&job, "scout", json!({"game":games[0]})).is_err());
        w.coach_meeting(s);
        prior_game = Some(w.games(s)[1].clone());
        w.play(s, [1, 1]);
        assert_eq!(w.view(s).summary.winner, None);
    }
    let end = w.event(id);
    assert_eq!(end.summary.stage, RoundRobinStage::Finished);
    assert!(
        end.standings
            .iter()
            .all(|r| r.rank == 1 && r.played == 8 && r.points == 4.)
    );
}

#[test]
fn scouting_pages_only_include_the_selected_round_and_contestant() {
    let mut w = World::open(None);
    let mut new = field();
    new.settings.games_per_meeting = 14;
    new.contestants = vec![player(ADA), uncoached(SOL), uncoached("Luna")];
    let v = w.arena.create_round_robin(&w.host, &new).unwrap();
    let id = &meetings(&v)[0];
    let mut games = vec![];
    for _ in 0..7 {
        games.extend(w.games(id));
        w.play(id, [0, 1]);
    }
    let job = w.job(0);
    let scout = |args| w.call(&job, "scout", args).unwrap().text;
    let first = scout(json!({"round":1}));
    let next = scout(json!({"round":1, "offset":12}));
    assert!(first.contains("offset 12") && !next.contains("More games"));
    for (i, game) in games.iter().enumerate() {
        let entry = format!("- {game} (");
        assert_eq!(first.contains(&entry), i < 12);
        assert_eq!(next.contains(&entry), i >= 12);
    }
    assert!(scout(json!({"contestant":1})).contains("0 games for contestant #1"));
    assert!(w.call(&job, "scout", json!({"contestant":4})).is_err());
}

#[test]
fn pre_tournament_ratings_replay_at_full_weight_after_migration() {
    let dir = tempfile::tempdir().unwrap();
    let w = World::open(Some(dir.path()));
    let old = w.start([uncoached(ADA), uncoached(SOL)], short());
    w.play(&old, [0, 0]);
    let rated = w.view(&old).summary.rated;
    drop(w);
    let db = rusqlite::Connection::open(dir.path().join("dominion.sqlite")).unwrap();
    db.execute_batch(
        "ALTER TABLE series DROP COLUMN weight;
         DROP TABLE round_robins;
         PRAGMA user_version = 12;",
    )
    .unwrap();
    drop(db);
    let w = World::open(Some(dir.path()));
    let mut new = field();
    for team in &mut new.contestants {
        team.uncoached = true;
    }
    let v = w.arena.create_round_robin(&w.host, &new).unwrap();
    w.play(&meetings(&v)[0], [1, 1]);
    let series = w.view(&old).summary;
    assert_eq!(series.rated, rated);
    assert!(series.round_robin.is_none());
}

#[test]
fn a_failed_round_start_rolls_back_every_pairing_and_retries_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = World::open(Some(dir.path()));
    let v = w.arena.create_round_robin(&w.host, &field()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("dominion.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER stop_round BEFORE INSERT ON series WHEN NEW.number = 4
         BEGIN SELECT RAISE(FAIL, 'second pairing failed'); END;",
    )
    .unwrap();
    for s in meetings(&v) {
        w.coach_meeting(&s);
        w.play(&s, [0, 0]);
    }
    assert!(w.jobs().is_empty());
    assert_eq!(w.event(&v.summary.id).summary.round, 1);
    assert_eq!(w.arena.series_list().unwrap().series.len(), 2);
    drop(w);
    db.execute_batch("DROP TRIGGER stop_round").unwrap();
    let mut w = World::open(Some(dir.path()));
    w.drive();
    w.drive();
    let next = w.event(&v.summary.id);
    assert_eq!(next.summary.round, 2);
    assert_eq!(meetings(&next), ["s3", "s4"]);
    assert_eq!(w.jobs().len(), 4);
    assert_eq!(w.arena.series_list().unwrap().series.len(), 4);
}

#[test]
fn only_started_games_use_seats_when_the_server_fills_up_between_kingdoms() {
    let mut w = World::with_settings(
        None,
        Settings {
            agent_seats_per_day: 24,
            ..settings()
        },
    );
    w.arena.hub.set_max_games(3);
    let v = w.arena.create_round_robin(&w.host, &field()).unwrap();
    let pair = meetings(&v);
    for s in &pair {
        w.coach_meeting(s);
    }
    let left = || w.arena.lobby(Some(&w.host)).house.left.unwrap();
    assert!(w.view(&pair[1]).waiting.is_some());
    assert_eq!(w.arena.hub.list().len(), 3);
    assert_eq!(left(), 18);
    w.play(&pair[0], [0, 1]);
    assert!(w.view(&pair[1]).waiting.is_none());
    assert_eq!(left(), 16);
    w.play(&pair[1], [1, 0]);
    assert_eq!(w.event(&v.summary.id).summary.round, 2);
}

#[test]
fn cancelling_stops_active_games_and_coaches_but_keeps_completed_results() {
    let mut w = World::open(None);
    let v = w.arena.create_round_robin(&w.host, &field()).unwrap();
    let id = &v.summary.id;
    let (_, session) = w.arena.guest(IP, None).unwrap();
    let guest = w.arena.identify(&session).unwrap();
    assert!(!w.arena.round_robin(Some(&guest), id).unwrap().manage);
    assert!(matches!(
        w.arena.cancel_round_robin(&guest, id),
        Err(Error::Forbidden(_))
    ));
    for s in meetings(&v) {
        w.coach_meeting(&s);
        w.play(&s, [0, 1]);
    }
    let next = meetings(&w.event(id));
    w.coach_meeting(&next[0]);
    let games = w.games(&next[0]);
    w.resign(&games[0], 0, "resigned");
    w.drive();
    assert!(w.arena.hub.debrief_pending(&games[0], 1));
    let job = w.jobs()[0].clone();
    let ended = w.arena.cancel_round_robin(&w.host, id).unwrap();
    assert_eq!(ended.summary.stage, RoundRobinStage::Cancelled);
    assert_eq!(ended.summary.completed, 2);
    assert!(w.jobs().is_empty());
    assert!(w.call(&job, "scout", json!({})).is_err());
    for game in games {
        let report = w.arena.hub.report(&game).unwrap();
        assert!(!report.running && report.settled);
    }
    let stopped = w.view(&next[0]);
    let boards = &stopped.rounds[0].boards;
    assert_eq!(boards[0].game.as_ref().unwrap().reason, "resigned");
    let cancelled = boards[1].game.as_ref().unwrap();
    assert!(!cancelled.running && cancelled.reason == "cancelled");
    for s in next {
        assert_eq!(w.stage(&s), SeriesStage::Cancelled);
        assert!(w.view(&s).summary.rated.is_empty());
    }
    w.drive();
    assert_eq!(w.event(id), ended);
    assert!(w.arena.cancel_round_robin(&w.host, id).is_err());
}

#[test]
fn duplicate_teams_and_invalid_formats_leave_no_series_or_event() {
    let mut w = World::open(None);
    for invalid in ["duplicate", "odd", "two", "clock", "coach"] {
        let mut new = field();
        match invalid {
            "duplicate" => {
                new.contestants[3] = NewContestant {
                    coach: Some("OPUS".into()),
                    ..player("opus")
                }
            }
            "odd" => new.settings.games_per_meeting = 3,
            "two" => new.contestants.truncate(2),
            "clock" => new.settings.scout_seconds = u32::MAX,
            _ => new.contestants[3] = player("Tactician"),
        }
        assert!(
            matches!(
                w.arena.create_round_robin(&w.host, &new),
                Err(Error::BadRequest(_))
            ),
            "{invalid}"
        );
    }
    assert!(w.jobs().is_empty());
    assert!(w.arena.round_robin_list().unwrap().round_robins.is_empty());
    assert!(w.arena.series_list().unwrap().series.is_empty());
    w.start([player(ADA), player(SOL)], short());
    let job = w.jobs()[0].clone();
    assert!(!job.round_robin);
    assert!(w.call(&job, "scout", json!({})).is_err());
}
