//! Coaches between their picks: when they are woken, what they may watch, and what of their
//! work the next pick begins with.

use super::*;
use dominion_protocol::round_robin::{NewRoundRobin, RoundRobinSettings};

fn long() -> SeriesSettings {
    SeriesSettings {
        min_games: 4,
        max_games: 4,
        ..SeriesSettings::default()
    }
}

fn planned() -> Value {
    let mut plan = pick("Planned ahead.");
    plan["kingdom"][0] = "Festival".into();
    plan
}

fn trio(settings: RoundRobinSettings) -> NewRoundRobin {
    NewRoundRobin {
        contestants: [ADA, SOL, "Luna"].map(player).into(),
        settings,
    }
}

impl World {
    /// The coaches at work between their picks.
    fn studies(&mut self) -> Vec<CoachJob> {
        self.jobs();
        (self.coaching.iter())
            .filter(|j| j.stage == SeriesStage::Play)
            .cloned()
            .collect()
    }

    fn study(&mut self, agent: &str) -> CoachJob {
        let studies = self.studies();
        (studies.into_iter().find(|j| j.agent == agent)).expect("a coach at work")
    }

    fn end(&self, game: &str, loser: u8) {
        self.resign(game, loser, "resigned");
        for at in 0..2 {
            let _ = self.arena.hub.submit_debrief(&seat(game, at), "Fine.");
        }
        self.drive();
    }
}

fn says(text: &str) -> TranscriptInput {
    TranscriptInput {
        attempt: "study".into(),
        offset: 0,
        time: now_ms(),
        kind: TranscriptKind::Message,
        block: "m".into(),
        append: false,
        text: text.into(),
        evaluation: None,
        usage: Default::default(),
        batch: None,
    }
}

#[test]
fn a_coach_is_woken_as_games_are_played_and_its_plan_is_its_next_draft() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = World::open(Some(dir.path()));
    let id = w.start([player(ADA), player(SOL)], long());
    assert!(w.studies().is_empty());
    w.coach_both();
    w.coach_both();
    assert_eq!(w.stage(&id), SeriesStage::Play);

    let [ada, sol] = [w.study(ADA), w.study(SOL)];
    assert_eq!(w.view(&id).studying, [0, 1]);
    let games = w.games(&id);
    let context = w.told(&ada);
    for told in [
        "time between picks",
        "0 of its 2 games",
        &games[0],
        &games[1],
    ] {
        assert!(context.contains(told), "{told}: {context}");
    }
    let seen = w.call(&ada, "watch", json!({"game": games[0]})).unwrap();
    assert!(seen.text.contains("7 Copper") && seen.text.contains("## Log"));
    assert!(
        w.call(&ada, "series_game", json!({"game": games[0]}))
            .is_err()
    );
    assert!(w.call(&ada, "submit_pick", pick("Too soon.")).is_err());

    // Done, it is left alone until a game ends.
    assert!(w.call(&ada, "finish", Value::Null).unwrap().done);
    assert!(matches!(
        w.call(&ada, "series", Value::Null),
        Err(Error::Forbidden(_))
    ));
    w.drive();
    assert_eq!(w.studies(), std::slice::from_ref(&sol));
    w.end(&games[0], 0);
    let woken = w.study(ADA);
    assert_ne!(woken.token, ada.token);
    assert_eq!(w.study(SOL).token, sol.token);
    let read = w
        .call(&woken, "series_game", json!({"game": games[0]}))
        .unwrap();
    assert!(read.text.contains("Your player won"));

    // It may ask to be woken before that.
    let sleep = |minutes: u32| w.call(&woken, "finish", json!({"wake_in_minutes": minutes}));
    assert!(sleep(0).is_err());
    assert!(sleep(5).unwrap().done);
    w.arena.drive_series(now_ms() + 4 * 60_000);
    assert_eq!(w.studies().len(), 1);
    w.arena.drive_series(now_ms() + 6 * 60_000);
    let woken = w.study(ADA);

    let mut short = planned();
    short["kingdom"].as_array_mut().unwrap().pop();
    assert!(w.call(&woken, "save_draft", short).is_err());
    w.call(&woken, "save_draft", planned()).unwrap();
    w.call(&woken, "write_notebook", json!({"text": "Sol stalls."}))
        .unwrap();
    drop(w);

    let mut w = World::open(Some(dir.path()));
    let again = w.study(ADA);
    let context = w.told(&again);
    assert!(context.contains("Planned ahead.") && context.contains("Sol stalls."));
    let sol = w.study(SOL);
    assert!(!w.told(&sol).contains("Planned ahead."));
    w.end(&games[1], 0);

    assert_eq!(w.stage(&id), SeriesStage::Pick);
    assert!(w.studies().is_empty());
    assert!(w.call(&again, "save_draft", planned()).is_err());
    let job = w.job(0);
    let context = w.told(&job);
    assert!(context.contains("Your saved draft") && context.contains("Planned ahead."));
    // Out of time, it is what is played.
    for minutes in [30, 60] {
        w.arena.drive_series(now_ms() + minutes * 60_000);
    }
    w.arena.drive_series(now_ms() + 90 * 60_000);
    let board = &w.view(&id).rounds[1].boards[0];
    assert!(!board.dealt && board.kingdom.contains(&"Festival".to_string()));
}

#[test]
fn nobody_is_woken_after_the_last_pick_or_where_it_is_turned_off() {
    let mut w = World::open(None);
    let last = SeriesSettings {
        min_games: 2,
        max_games: 2,
        ..SeriesSettings::default()
    };
    let off = SeriesSettings {
        downtime: false,
        ..long()
    };
    for settings in [last, off] {
        let id = w.start([player(ADA), player(SOL)], settings);
        w.coach_both();
        w.coach_both();
        assert_eq!(w.stage(&id), SeriesStage::Play);
        assert!(w.studies().is_empty());
        w.arena.cancel_series(&w.host, &id).unwrap();
    }
    let id = w.start([player(ADA), uncoached(SOL)], long());
    w.coach_both();
    w.coach_both();
    assert_eq!(w.studies().len(), 1);
    w.arena.cancel_series(&w.host, &id).unwrap();
    assert!(w.studies().is_empty());
}

#[test]
fn what_coaches_plan_during_a_round_is_shown_with_the_next_one() {
    let mut w = World::open(None);
    let id = w.start([player(ADA), player(SOL)], long());
    w.coach_both();
    w.coach_both();
    let study = w.study(ADA);
    std::thread::sleep(Duration::from_millis(5));
    w.arena
        .append_coaching(&study.token, &[says("Festival next.")])
        .unwrap();
    let shown = |w: &World| w.arena.series_transcript(&id, 0).unwrap().entries.len();
    assert_eq!(shown(&w), 0);
    w.play(&id, [0, 1]);
    assert_eq!(w.stage(&id), SeriesStage::Pick);
    assert_eq!(shown(&w), 0);
    w.coach_both();
    w.coach_both();
    w.play(&id, [0, 0]);
    assert_eq!(w.stage(&id), SeriesStage::Finished);
    assert_eq!(shown(&w), 1);
}

#[test]
fn a_bye_and_a_finished_meeting_leave_time_to_watch_the_field() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = World::open(Some(dir.path()));
    let new = trio(RoundRobinSettings {
        games_per_meeting: 4,
        ..RoundRobinSettings::default()
    });
    let v = w.arena.create_round_robin(&w.host, &new).unwrap();
    let id = v.summary.id.clone();
    let meeting = v.rounds[0].pairings[0].series.as_ref().unwrap().id.clone();
    let event = |w: &World| w.arena.round_robin(Some(&w.host), &id).unwrap();

    // The first contestant has a bye while the others pick.
    let bye = w.study(ADA);
    assert_eq!((bye.series.as_str(), bye.side), (id.as_str(), 0));
    assert_eq!(event(&w).studying, [0]);
    let context = w.told(&bye);
    assert!(context.contains("bye") && context.contains("event round 2 of 3"));
    assert!(context.contains("No game you can watch"));
    w.coach_both();
    w.coach_both();

    let games = w.games(&meeting);
    let list = w.call(&bye, "watch", Value::Null).unwrap().text;
    assert!(list.contains(&games[0]) && list.contains(&games[1]));
    let seen = w.call(&bye, "watch", json!({"game": games[0]})).unwrap();
    assert!(!seen.text.contains("The pick's plan") && !seen.text.contains("Trashing decides"));
    w.call(&bye, "save_draft", planned()).unwrap();
    w.call(&bye, "write_notebook", json!({"text": "Sol stalls."}))
        .unwrap();
    (w.arena)
        .append_coaching(&bye.token, &[says("Festival next.")])
        .unwrap();
    assert!(
        w.arena
            .series_transcript(&id, 0)
            .unwrap()
            .entries
            .is_empty()
    );

    // With a pick of this meeting to come, the others see no further than before.
    let sol = w.study(SOL);
    assert_eq!(sol.series, meeting);
    let context = w.told(&sol);
    assert!(context.contains("the next round of this meeting"));
    assert!(w.call(&sol, "scout", json!({"round": 1})).is_err());
    w.play(&meeting, [0, 1]);
    w.coach_both();
    w.coach_both();
    let sol = w.study(SOL);
    assert_eq!(sol.series, id);
    // Its own bye comes first.
    assert!(w.told(&sol).contains("event round 3 of 3"));

    // A meeting's end closes the round here, and the plan made on the bye is a draft.
    w.play(&meeting, [0, 1]);
    assert_eq!(event(&w).summary.round, 2);
    let job = (w.jobs().into_iter())
        .find(|j| j.agent == ADA)
        .expect("a pick");
    let context = w.told(&job);
    assert!(context.contains("Planned ahead.") && context.contains("Sol stalls."));
}

#[test]
fn a_restart_keeps_what_a_coach_did_once_its_meeting_was_over() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = World::open(Some(dir.path()));
    let new = NewRoundRobin {
        contestants: [ADA, SOL, "Luna", "Mars"].map(player).into(),
        settings: RoundRobinSettings::default(),
    };
    let v = w.arena.create_round_robin(&w.host, &new).unwrap();
    let [first, second] = [0, 1].map(|i| {
        let pair = &v.rounds[0].pairings[i];
        pair.series.as_ref().unwrap().id.clone()
    });
    for submit in ["submit_pick", "submit_brief"] {
        for job in w.jobs().into_iter().filter(|j| j.series == first) {
            let given = match submit {
                "submit_pick" => pick("Plan."),
                _ => json!({"brief": "Answer."}),
            };
            w.call(&job, submit, given).unwrap();
        }
        w.drive();
    }
    let games = w.games(&first);
    w.play(&first, [0, 0]);

    let ada = w.study(ADA);
    let context = w.told(&ada);
    assert!(context.contains("Your meeting with Mars is over"));
    let read = |w: &World, job: &CoachJob, tool: &str| {
        w.call(job, tool, json!({"game": games[0]})).unwrap().text
    };
    assert!(read(&w, &ada, "series_game").contains("Your player's debrief"));
    assert!(read(&w, &ada, "scout").contains("final deck"));
    w.call(
        &ada,
        "write_notebook",
        json!({"text": "After the meeting."}),
    )
    .unwrap();
    w.call(&ada, "save_draft", planned()).unwrap();
    // The meeting still under way sees none of it.
    let other = (w.jobs().into_iter())
        .find(|j| j.series == second)
        .expect("a pick");
    assert!(w.call(&other, "scout", json!({"game": games[0]})).is_err());
    drop(w);

    let mut w = World::open(Some(dir.path()));
    let ada = w.study(ADA);
    let context = w.told(&ada);
    assert!(context.contains("After the meeting.") && context.contains("Planned ahead."));
}
