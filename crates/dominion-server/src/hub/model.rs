use super::*;
use crate::model_control::{self, Attached, ModelControl, Moment, SharedSeat, Standing};

/// Seat `i` of game `id` with the game's table held: its control is read from the game's
/// `Meta` and committed to it.
struct HubSeat<'a> {
    hub: &'a Hub,
    id: &'a str,
    game: &'a Hosted,
    table: &'a mut Table,
    i: usize,
}

impl SharedSeat for HubSeat<'_> {
    fn at(&self) -> (String, u8) {
        (self.id.into(), self.i as u8)
    }

    fn control(&self) -> ModelControl {
        let meta = lock(&self.game.meta);
        meta.model_controls.get(self.i).cloned().unwrap_or_default()
    }

    fn moment(&self) -> Moment {
        Moment::of(&self.table.view(PlayerId(self.i as u8)))
    }

    fn keep(&mut self, control: ModelControl) -> Result<(), HubError> {
        let i = self.i;
        (self.hub).commit(self.game, self.table, None, |meta, table| {
            meta.model_controls
                .resize_with(table.names().len(), Default::default);
            meta.model_controls[i] = control;
        })?;
        self.game.version.send_modify(|v| *v += 1);
        Ok(())
    }
}

impl Hub {
    pub(crate) fn restore_model_host(
        &self,
        id: &str,
        agents: Vec<bool>,
        host: String,
    ) -> Result<(), HubError> {
        let game = self.game(id)?;
        let mut table = lock(&game.table);
        self.commit(&game, &mut table, None, |meta, _| {
            meta.agents = agents;
            meta.host = Some(host);
        })
    }

    /// Notes that an agent the server doesn't run plays `seat`, so it can be directed and
    /// taken over like the server's own.
    pub(crate) fn mark_remote_agent(&self, seat: &Seat) {
        let Ok(game) = self.game(&seat.game) else {
            return;
        };
        let i = seat.seat.index();
        if model_seat(&lock(&game.meta), i) {
            return;
        }
        let mut table = lock(&game.table);
        if table.is_over() || i >= table.names().len() {
            return;
        }
        let marked = self.commit(&game, &mut table, None, |meta, table| {
            meta.remote_agents.resize(table.names().len(), false);
            meta.remote_agents[i] = true;
        });
        if marked.is_ok() {
            game.version.send_modify(|v| *v += 1);
        }
    }

    pub(crate) fn model_prompts(&self, seat: &Seat) -> Vec<String> {
        self.read(&seat.game)
            .ok()
            .and_then(|g| {
                lock(&g.meta)
                    .model_controls
                    .get(seat.seat.index())
                    .map(|c| c.prompts.clone())
            })
            .unwrap_or_default()
    }

    /// The seat of game `id` that `who` holds for its model and plays from a view that
    /// carries no decision for them: `seat`, or the only one.
    pub(crate) fn held_seat(&self, id: &str, who: &str, seat: Option<u8>) -> Option<u8> {
        let game = self.game(id).ok()?;
        let meta = lock(&game.meta);
        let mut held = (meta.model_controls.iter().enumerate())
            .filter(|(_, c)| c.attached.is_none() && c.controller.as_deref() == Some(who))
            .map(|(i, _)| i as u8);
        match seat {
            Some(seat) => held.find(|&i| i == seat),
            None => held.next(),
        }
    }

    /// The seats of game `id` that `who` shares with a model or may: the models' own
    /// seats for someone with `standing` toward them (the host, an admin), the seat of
    /// `who`'s own a model is attached to and, with `attach`, the one they may attach
    /// a model to.
    pub(crate) fn model_seats(
        &self,
        id: &str,
        who: &str,
        standing: Option<Standing>,
        attach: bool,
    ) -> Result<Vec<dominion_protocol::api::ModelSeat>, HubError> {
        let game = self.game(id)?;
        let table = lock(&game.table);
        if table.is_over() {
            return Ok(vec![]);
        }
        let meta = lock(&game.meta);
        let own = |i: usize| meta.owners.get(i).and_then(Option::as_deref) == Some(who);
        Ok((0..table.names().len())
            .filter_map(|i| {
                let seat = i as u8;
                let control = meta.model_controls.get(i).cloned().unwrap_or_default();
                let mut shown = control.seat(who, seat, table.names()[i].clone());
                if control.attached.is_some() {
                    shown.can_hold = own(i);
                    return own(i).then_some(shown);
                }
                if !model_seat(&meta, i) {
                    // Theirs to play, with nobody to share it with yet.
                    (shown.own, shown.holding, shown.controlled) = (true, true, true);
                    shown.attach = true;
                    return (attach && own(i)).then_some(shown);
                }
                shown.can_hold = standing? == Standing::Hold;
                if shown.holding {
                    game.touch(&Seat {
                        game: id.into(),
                        seat: PlayerId(seat),
                        model: false,
                    });
                    shown.playing = Some(dominion_protocol::api::HeldDecision {
                        decision: table.view(PlayerId(seat)).decision,
                        version: *game.version.borrow(),
                    });
                }
                Some(shown)
            })
            .collect())
    }

    /// `who` directs the model at a seat of game `id`. `standing` is theirs toward the
    /// models' own seats; a seat a model is attached to is directed by its player alone.
    pub(crate) fn model_action(
        &self,
        id: &str,
        who: &str,
        standing: Option<Standing>,
        req: &dominion_protocol::api::ModelRequest,
    ) -> Result<(), HubError> {
        use dominion_protocol::api::ModelAction;
        let game = self.game(id)?;
        let mut table = self.timely_table(&game)?;
        let seat = PlayerId(req.seat);
        let standing = {
            let meta = lock(&game.meta);
            if req.game != id || table.is_over() || !model_seat(&meta, seat.index()) {
                return Err(HubError::Conflict(
                    "This model seat is no longer playing".into(),
                ));
            }
            let own = meta.owners.get(seat.index()).and_then(Option::as_deref) == Some(who);
            match attached(&meta, seat.index()) {
                true => own.then_some(Standing::Hold),
                false => standing,
            }
        };
        let standing = standing.ok_or_else(|| {
            HubError::Forbidden("Only the game host and admins can direct its models".into())
        })?;
        let mut shared = HubSeat {
            hub: self,
            id,
            game: &game,
            table: &mut table,
            i: seat.index(),
        };
        model_control::direct(&mut shared, who, standing, &req.action)?;
        if let ModelAction::Answer { answer } = &req.action {
            let (next, _) = self.attempt(&table, |next| next.answer_with(seat, answer, None))?;
            let ended = self.changed(&game, &mut table, next, |_| {})?;
            self.answered(&game, &table, seat);
            drop(table);
            self.ended(ended);
        }
        Ok(())
    }

    /// Attaches the agent `user` (named `name`) to seat `seat` of game `id`, which is
    /// `who`'s own: they go on holding it, and the model reads it with a token of its own.
    pub(crate) fn attach_model(
        &self,
        id: &str,
        seat: u8,
        who: &str,
        (user, name): (String, String),
        options: dominion_protocol::lobby::LaunchOptions,
    ) -> Result<(), HubError> {
        let game = self.game(id)?;
        let mut table = lock(&game.table);
        let i = usize::from(seat);
        let players = {
            let meta = lock(&game.meta);
            if table.is_over() {
                return Err(HubError::Conflict("The game is over".into()));
            }
            if meta.owners.get(i).and_then(Option::as_deref) != Some(who) || model_seat(&meta, i) {
                return Err(HubError::Forbidden(
                    "A model is attached to a seat of your own that you play yourself".into(),
                ));
            }
            meta.participants().cloned().collect()
        };
        let _slot = self.reserve_slot(Admission::Attach(id), players)?;
        let token = token();
        let change = format!("attached {name} to their seat");
        let mut shared = HubSeat {
            hub: self,
            id,
            game: &game,
            table: &mut table,
            i,
        };
        let mut control = shared.control().detached();
        control.attach(
            who,
            Attached {
                user,
                name,
                token: token.clone(),
                options,
            },
        );
        shared.keep(control)?;
        let model = Seat {
            game: id.into(),
            seat: PlayerId(seat),
            model: true,
        };
        lock(&self.index).seats.insert(token, model);
        model_control::log_change(id, seat, who, &change);
        Ok(())
    }

    /// Sends away the model attached to `who`'s seat `seat` of game `id`: the seat is
    /// theirs alone again.
    pub(crate) fn detach_model(&self, id: &str, seat: u8, who: &str) -> Result<(), HubError> {
        let game = self.game(id)?;
        let mut table = lock(&game.table);
        let i = usize::from(seat);
        let mut shared = HubSeat {
            hub: self,
            id,
            game: &game,
            table: &mut table,
            i,
        };
        let control = shared.control();
        let own = lock(&game.meta).owners.get(i).and_then(Option::as_deref) == Some(who);
        let Some(model) = control.attached.as_ref().filter(|_| own) else {
            return Err(HubError::Conflict(
                "No model is attached to that seat".into(),
            ));
        };
        shared.keep(control.detached())?;
        lock(&self.index).seats.remove(&model.token);
        model_control::log_change(id, seat, who, "sent their seat's model away");
        Ok(())
    }

    /// Every seat of a running game a model is attached to, with the model.
    pub(crate) fn attached(&self) -> Vec<(MyGame, Attached)> {
        let games: Vec<(String, Arc<Hosted>)> = {
            let index = lock(&self.index);
            (index.games.iter())
                .map(|(id, game)| (id.clone(), game.clone()))
                .collect()
        };
        let mut found = vec![];
        for (id, game) in games {
            let models: Vec<_> = (lock(&game.meta).model_controls.iter().enumerate())
                .filter_map(|(i, c)| Some((i, c.attached.clone()?)))
                .collect();
            if models.is_empty() {
                continue;
            }
            let table = lock(&game.table);
            if table.is_over() {
                continue;
            }
            for (i, model) in models {
                let seated = MyGame {
                    game_id: id.clone(),
                    seat: i as u8,
                    name: table.names()[i].clone(),
                    token: model.token.clone(),
                    running: true,
                    opponents: (table.names().iter().enumerate())
                        .filter(|&(other, _)| other != i)
                        .map(|(_, n)| n.clone())
                        .collect(),
                };
                found.push((seated, model));
            }
        }
        found
    }

    /// Keeps what `seat`'s model wrote for the person holding the seat.
    pub(crate) fn advise(
        &self,
        seat: &Seat,
        text: &str,
        seen_prompts: Option<usize>,
    ) -> Result<(), HubError> {
        self.write_note(seat, None, text, seen_prompts)
    }

    /// Keeps what `from`, an analyst working beside `seat`'s model, wrote.
    pub(crate) fn helper_note(&self, seat: &Seat, from: &str, text: &str) -> Result<(), HubError> {
        self.write_note(seat, Some(from), text, None)
    }

    /// What `seat`'s model was asked on the side and told at the table, for whatever runs it.
    pub(crate) fn asides(&self, seat: &Seat) -> Result<model_control::BesideState, HubError> {
        self.beside(seat, |shared| model_control::asides(shared))
    }

    /// Keeps the answer to question `id` put to `seat`'s model on the side.
    pub(crate) fn answer_aside(
        &self,
        seat: &Seat,
        id: u32,
        text: &str,
        suggestion: Option<&str>,
    ) -> Result<(), HubError> {
        self.beside(seat, |shared| {
            model_control::answer_aside(shared, id, text, suggestion)
        })
    }

    /// Does `f` with `seat` for whatever runs its model beside the game.
    fn beside<T>(
        &self,
        seat: &Seat,
        f: impl FnOnce(&mut HubSeat<'_>) -> Result<T, HubError>,
    ) -> Result<T, HubError> {
        let game = self.game(&seat.game)?;
        let mut table = lock(&game.table);
        if table.is_over() || game.party(seat) != model_control::Party::Model {
            return Err(HubError::Conflict(
                "Only the model of a seat in a running game is asked on the side".into(),
            ));
        }
        f(&mut HubSeat {
            hub: self,
            id: &seat.game,
            game: &game,
            table: &mut table,
            i: seat.seat.index(),
        })
    }

    fn write_note(
        &self,
        seat: &Seat,
        from: Option<&str>,
        text: &str,
        seen_prompts: Option<usize>,
    ) -> Result<(), HubError> {
        let game = self.game(&seat.game)?;
        let mut table = lock(&game.table);
        if table.is_over() || game.party(seat) != model_control::Party::Model {
            return Err(HubError::Conflict(
                "Only the model of a seat a person holds writes advice".into(),
            ));
        }
        let mut shared = HubSeat {
            hub: self,
            id: &seat.game,
            game: &game,
            table: &mut table,
            i: seat.seat.index(),
        };
        model_control::write(&mut shared, from, text, now_ms(), seen_prompts)
    }
}

/// Whether a model is attached to seat `i`, a person's own.
fn attached(meta: &Meta, i: usize) -> bool {
    (meta.model_controls.get(i)).is_some_and(|c| c.attached.is_some())
}

/// Whether a model is at seat `i`: an agent plays it (one of the server's, or one from
/// elsewhere), an admin has taken it over, or one is attached to its player.
fn model_seat(meta: &Meta, i: usize) -> bool {
    meta.agents.get(i) == Some(&true)
        || meta.remote_agents.get(i) == Some(&true)
        || (meta.model_controls.get(i))
            .is_some_and(|c| c.controller.is_some() || c.attached.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dominion_protocol::api::{ModelAction, ModelRequest};

    #[test]
    fn a_reopened_game_keeps_the_prompt_and_the_manual_seat() {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let (hub, loaded) = Hub::open(dir.path(), Duration::from_secs(3600)).unwrap();
            assert!(loaded.unreadable.is_empty(), "{loaded:?}");
            hub
        };
        let hub = open();
        let config = config(&NewGame {
            players: 2,
            kingdom: vec!["Village".into()],
            seed: Some(1),
            ..Default::default()
        })
        .unwrap();
        let created = hub
            .host(
                config,
                vec!["Model".into(), "Opponent".into()],
                Meta {
                    agents: vec![true, false],
                    ..Default::default()
                },
            )
            .unwrap();
        let id = created.game_id;
        let request = |action| ModelRequest {
            game: id.clone(),
            seat: 0,
            action,
        };
        hub.model_action(
            &id,
            "host",
            Some(Standing::Prompt),
            &request(ModelAction::Prompt {
                text: "Buy Village".into(),
            }),
        )
        .unwrap();
        hub.model_action(
            &id,
            "admin",
            Some(Standing::Hold),
            &request(ModelAction::Take),
        )
        .unwrap();
        drop(hub);

        let hub = open();
        let admin = Some(Standing::Hold);
        let seat = hub
            .model_seats(&id, "admin", admin, true)
            .unwrap()
            .remove(0);
        assert_eq!(seat.prompts, ["Buy Village"]);
        assert!(seat.controlled && seat.playing.unwrap().decision.is_some());
        let others = hub
            .model_seats(&id, "host", Some(Standing::Prompt), true)
            .unwrap();
        assert!(others[0].playing.is_none());
        hub.model_action(
            &id,
            "admin",
            Some(Standing::Hold),
            &request(ModelAction::Release),
        )
        .unwrap();
        assert!(!hub.model_seats(&id, "admin", admin, true).unwrap()[0].controlled);
    }

    #[tokio::test]
    async fn a_model_playing_its_seat_is_asked_on_the_side() {
        use crate::mcp::play::{AsideParams, Play, Presentation};
        let hub = Hub::default();
        let config = config(&NewGame {
            players: 2,
            kingdom: vec!["Village".into()],
            seed: Some(1),
            ..Default::default()
        })
        .unwrap();
        let meta = Meta {
            agents: vec![true, false],
            ..Default::default()
        };
        let created = hub.host(config, vec!["Model".into(), "Opponent".into()], meta);
        let created = created.unwrap();
        let id = created.game_id;
        let model = hub.claim(&id, &created.seats[0].token).unwrap();
        let host = Some(Standing::Prompt);
        let ask = |text: &str| {
            let action = ModelAction::Ask { text: text.into() };
            let request = ModelRequest {
                game: id.clone(),
                seat: 0,
                action,
            };
            hub.model_action(&id, "host", host, &request)
        };
        let shown = |who| hub.model_seats(&id, who, host, true).unwrap().remove(0);
        // Nothing runs the model that would answer.
        assert!(matches!(ask("Why Village?"), Err(HubError::Conflict(_))));
        assert!(!shown("host").aside);

        let seat = crate::mcp::ArenaSeat {
            hub: &hub,
            seat: model.clone(),
            max_wait: Duration::from_secs(1),
        };
        let presentation = std::sync::Mutex::new(Presentation::default());
        let play = Play {
            seat: &seat,
            shown: &presentation,
            clock_cues: false,
            note_cues: false,
            prompts_seen: None,
        };
        let listed = |result: rmcp::model::CallToolResult| -> Vec<dominion_protocol::api::Aside> {
            assert_ne!(result.is_error, Some(true), "{result:?}");
            let asides = result.structured_content.unwrap()["asides"].clone();
            serde_json::from_value(asides).unwrap()
        };
        let soon = || AsideParams {
            timeout_s: Some(0),
            ..Default::default()
        };
        assert!(listed(play.aside(&soon()).await).is_empty());
        assert!(shown("host").aside);

        ask("Why Village?").unwrap();
        let open = listed(play.aside(&AsideParams::default()).await);
        assert_eq!(open.len(), 1);
        assert_eq!(
            (open[0].question.as_str(), &open[0].answer),
            ("Why Village?", &None)
        );
        // The model at the table is told nothing of it.
        assert!(hub.model_prompts(&model).is_empty());
        let before = hub.view(&model).unwrap().0.decision.map(|d| d.id);

        let answer = AsideParams {
            id: Some(open[0].id),
            text: Some("It draws.".into()),
            suggest: Some("Buy Duchy at $5.".into()),
            timeout_s: Some(0),
            ..Default::default()
        };
        let answered = listed(play.aside(&answer).await);
        assert_eq!(answered[0].answer.as_deref(), Some("It draws."));
        // An answer is given once.
        assert_eq!(play.aside(&answer).await.is_error, Some(true));
        let seat = shown("host");
        assert_eq!(seat.asides, answered);
        assert_eq!(
            seat.asides[0].suggestion.as_deref(),
            Some("Buy Duchy at $5.")
        );
        assert_eq!(hub.view(&model).unwrap().0.decision.map(|d| d.id), before);
    }

    #[tokio::test]
    async fn an_admin_takes_over_a_seat_an_outside_agent_plays() {
        let hub = Hub::default();
        let config = config(&NewGame {
            players: 2,
            kingdom: vec!["Village".into()],
            seed: Some(1),
            ..Default::default()
        })
        .unwrap();
        let created = hub
            .host(config, vec!["A".into(), "B".into()], Meta::default())
            .unwrap();
        let id = created.game_id;
        let seats: Vec<Seat> = (created.seats.iter())
            .map(|s| hub.find(&s.token).unwrap())
            .collect();
        let seat = (seats.into_iter())
            .find(|s| hub.view(s).unwrap().0.decision.is_some())
            .unwrap();
        let host = Some(Standing::Prompt);
        assert!(hub.model_seats(&id, "host", host, true).unwrap().is_empty());

        hub.mark_remote_agent(&seat);
        let listed = hub.model_seats(&id, "host", host, true).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].seat, seat.seat.0);

        let request = |action| ModelRequest {
            game: id.clone(),
            seat: seat.seat.0,
            action,
        };
        hub.model_action(
            &id,
            "admin",
            Some(Standing::Hold),
            &request(ModelAction::Take),
        )
        .unwrap();
        let decision = hub.view(&seat).unwrap().0.decision.unwrap();
        let answer = Answer {
            decision: decision.id.clone(),
            indices: Some(vec![decision.options[0].index]),
            name: None,
        };
        assert!(hub.answer_with(&seat, &answer, None).is_err());
        assert!(!hub.wait(&seat, Duration::from_millis(20)).await.unwrap());
        // The admin plays from the seat's view, which carries no decision: that comes
        // with the seat, and the host may not hold it.
        assert_eq!(hub.held_seat(&id, "admin", None), Some(seat.seat.0));
        assert_eq!(hub.held_seat(&id, "host", None), None);
        let held = hub.held_view(&id, seat.seat.0, 0).unwrap().view;
        assert!(held.decision.is_none() && held.seat == Some(seat.seat.0));
        let admin = Some(Standing::Hold);
        let shown = hub
            .model_seats(&id, "admin", admin, true)
            .unwrap()
            .remove(0);
        let playing = shown.playing.unwrap().decision.unwrap();
        assert!(shown.can_hold && playing.id == decision.id);
        let hosts = hub.model_seats(&id, "host", host, true).unwrap().remove(0);
        assert!(!hosts.can_hold && hosts.playing.is_none());

        hub.model_action(
            &id,
            "admin",
            Some(Standing::Hold),
            &request(ModelAction::Release),
        )
        .unwrap();
        assert!(hub.wait(&seat, Duration::from_millis(20)).await.unwrap());
        hub.answer_with(&seat, &answer, None).unwrap();
    }

    #[tokio::test]
    async fn a_person_and_the_model_attached_to_their_seat_share_it() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Hub::open(dir.path(), Duration::from_secs(3600)).unwrap().0;
        let hub = open();
        let config = config(&NewGame {
            players: 2,
            kingdom: vec!["Village".into()],
            seed: Some(1),
            ..Default::default()
        })
        .unwrap();
        // Rated or not: the game's rating is its players' to keep.
        let meta = Meta {
            owners: vec![Some("ann".into()), Some("bo".into())],
            rated: true,
            ..Default::default()
        };
        let created = hub.host(config, vec!["Ann".into(), "Bo".into()], meta);
        let created = created.unwrap();
        let id = created.game_id;
        let person = (created.seats.iter())
            .map(|s| hub.find(&s.token).unwrap())
            .find(|s| hub.view(s).unwrap().0.decision.is_some())
            .unwrap();
        let (who, other) = match person.seat.0 {
            0 => ("ann", "bo"),
            _ => ("bo", "ann"),
        };
        let request = |action| ModelRequest {
            game: id.clone(),
            seat: person.seat.0,
            action,
        };
        let astra = || ("u-astra".to_string(), "Astra".to_string());
        let attach = |by| hub.attach_model(&id, person.seat.0, by, astra(), Default::default());
        assert!(attach(other).is_err());
        attach(who).unwrap();
        assert!(attach(who).is_err());
        let (job, attached) = hub.attached().remove(0);
        assert_eq!(attached.user, "u-astra");
        drop(hub);

        let hub = open();
        let model = hub.find(&job.token).unwrap();
        assert!(
            model.model
                && model.seat == person.seat
                && job.name == ["Ann", "Bo"][model.seat.index()]
        );
        let admin = Some(Standing::Hold);
        // The other player is offered a model for their own seat, and sees nothing of this one.
        let theirs = hub.model_seats(&id, other, admin, true).unwrap();
        assert!(theirs.len() == 1 && theirs[0].attach && theirs[0].seat != person.seat.0);
        assert!(
            hub.model_seats(&id, other, admin, false)
                .unwrap()
                .is_empty()
        );
        assert!(
            hub.model_action(&id, other, admin, &request(ModelAction::Take))
                .is_err()
        );
        let listed = hub.model_seats(&id, who, None, true).unwrap().remove(0);
        assert!(listed.own && listed.holding && listed.agent.as_deref() == Some("Astra"));
        // Their own view carries their decisions.
        assert!(listed.can_hold && !listed.attach && listed.playing.is_none());

        let decision = hub.view(&person).unwrap().0.decision.unwrap();
        let answer = Answer {
            decision: decision.id.clone(),
            indices: Some(vec![decision.options[0].index]),
            name: None,
        };
        let soon = Duration::from_millis(20);
        assert!(hub.answer_with(&model, &answer, None).is_err());
        assert!(!hub.wait(&model, soon).await.unwrap());
        let advising = |seat| hub.play_observation(seat).unwrap().advising;
        assert_eq!(advising(&model), Some(Advising { wanted: false }));
        assert_eq!(advising(&person), None);

        hub.model_action(&id, who, None, &request(ModelAction::Request))
            .unwrap();
        assert!(hub.wait(&model, soon).await.unwrap());
        assert_eq!(advising(&model), Some(Advising { wanted: true }));
        assert!(hub.advise(&person, "Buy Village.", None).is_err());
        hub.advise(&model, "Buy Village.", None).unwrap();
        let listed = hub.model_seats(&id, who, None, true).unwrap().remove(0);
        assert_eq!(listed.notes[0].text, "Buy Village.");
        assert_eq!(listed.notes[0].decision.as_ref(), Some(&decision.id));
        assert!(!hub.wait(&model, soon).await.unwrap());
        // What they ask is kept with what it writes back, in the order said.
        let ask = ModelAction::Prompt {
            text: "Why not Silver?".into(),
        };
        hub.model_action(&id, who, None, &request(ask)).unwrap();
        assert_eq!(advising(&model), Some(Advising { wanted: true }));
        hub.advise(&model, "Village draws.", None).unwrap();
        let said = hub
            .model_seats(&id, who, None, true)
            .unwrap()
            .remove(0)
            .notes;
        let said: Vec<_> = said.iter().map(|n| (n.text.as_str(), n.question)).collect();
        assert_eq!(
            said[1..],
            [("Why not Silver?", true), ("Village draws.", false)]
        );

        let at_seat = |playing| {
            let models = hub.seat_view(&person, None).unwrap().meta.models;
            let told = models[person.seat.index()].as_ref().unwrap();
            assert_eq!((told.agent.as_str(), told.playing), ("Astra", playing));
            assert_eq!(models.iter().flatten().count(), 1);
        };
        at_seat(false);
        hub.model_action(&id, who, None, &request(ModelAction::Release))
            .unwrap();
        at_seat(true);
        // While its model plays the seat, the model is who is there for it.
        hub.forget_last_call(&person);
        hub.find(&job.token).unwrap();
        assert!(hub.seat_view(&person, None).unwrap().meta.connected[person.seat.index()]);
        assert!(hub.answer_with(&person, &answer, None).is_err());
        assert!(hub.wait(&model, soon).await.unwrap());
        assert_eq!(advising(&model), None);
        hub.answer_with(&model, &answer, None).unwrap();
        hub.model_action(&id, who, None, &request(ModelAction::Take))
            .unwrap();
        assert!(hub.advise(&model, "Now play Village.", None).is_ok());

        hub.detach_model(&id, person.seat.0, who).unwrap();
        assert!(hub.find(&job.token).is_err() && hub.attached().is_empty());
        let left = hub.model_seats(&id, who, None, true).unwrap().remove(0);
        assert!(left.attach && left.own && left.agent.is_none());
    }

    #[tokio::test]
    async fn steers_intercept_step_and_advise_and_attach_to_lookups() {
        use crate::mcp::play::{AsideParams, LogParams, Play, Presentation, StepParams};
        use rmcp::model::ContentBlock;
        let hub = Hub::default();
        let config = config(&NewGame {
            players: 2,
            kingdom: vec!["Village".into()],
            seed: Some(1),
            ..Default::default()
        })
        .unwrap();
        let meta = Meta {
            agents: vec![true, false],
            ..Default::default()
        };
        let created = hub
            .host(config, vec!["Model".into(), "Opponent".into()], meta)
            .unwrap();
        let id = created.game_id;
        let model = hub.claim(&id, &created.seats[0].token).unwrap();
        let seat = crate::mcp::ArenaSeat {
            hub: &hub,
            seat: model.clone(),
            max_wait: Duration::from_secs(1),
        };
        let presentation = std::sync::Mutex::new(Presentation::default());
        let make_play = |prompts_seen| Play {
            seat: &seat,
            shown: &presentation,
            clock_cues: false,
            note_cues: false,
            prompts_seen,
        };
        let text_of = |r: &rmcp::model::CallToolResult| -> String {
            r.content
                .iter()
                .filter_map(|c| match c {
                    ContentBlock::Text(t) => Some(t.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let prompt = |text: &str| {
            hub.model_action(
                &id,
                "admin",
                Some(Standing::Hold),
                &ModelRequest {
                    game: id.clone(),
                    seat: 0,
                    action: ModelAction::Prompt { text: text.into() },
                },
            )
            .unwrap();
        };

        // 1. Model observes decision d1, then receives a steer before calling step.
        let initial = make_play(None).observation(true);
        assert_ne!(initial.is_error, Some(true));
        let d1 = hub.view(&model).unwrap().0.decision.unwrap();
        prompt("Do not play Copper yet.");
        let step_params = |decision: String, index: u32| StepParams {
            token: None,
            decision,
            indices: Some(vec![i64::from(index)]),
            name: None,
            expect: None,
            way: None,
            then_play: None,
            then: None,
            timeout_s: Some(0),
            why: None,
            plan: None,
            standing: None,
            read: None,
        };
        let steered = make_play(None)
            .step(step_params(d1.id.clone(), d1.options[0].index))
            .await;
        assert_eq!(steered.is_error, Some(true));
        let steered_text = text_of(&steered);
        assert!(steered_text.starts_with("STEER:"), "{steered_text}");
        assert!(
            steered_text.contains("Do not play Copper yet."),
            "{steered_text}"
        );
        // Decision was NOT applied.
        assert_eq!(hub.view(&model).unwrap().0.decision.unwrap().id, d1.id);

        // 2. Retrying step now succeeds because the prompt was delivered.
        let played = make_play(None)
            .step(step_params(d1.id.clone(), d1.options[0].index))
            .await;
        assert_ne!(played.is_error, Some(true), "{}", text_of(&played));

        // 3. When runner already delivered prompt #2 directly (`prompts_seen: Some(2)`),
        //    step is NOT intercepted.
        let d2 = hub.view(&model).unwrap().0.decision.unwrap();
        prompt("Already seen by direct runner.");
        let direct = make_play(Some(2))
            .step(step_params(d2.id.clone(), d2.options[0].index))
            .await;
        assert_ne!(direct.is_error, Some(true), "{}", text_of(&direct));

        // 4. Lookup tool (`log`) delivers a newly arrived prompt immediately.
        prompt("Check Village count.");
        let log = make_play(None).log(&LogParams {
            after: Some(0),
            limit: Some(5),
        });
        assert_ne!(log.is_error, Some(true));
        assert!(
            text_of(&log).contains("Check Village count."),
            "{}",
            text_of(&log)
        );
        // aside also reports prompts and wakes immediately when after_prompt < len.
        let aside = make_play(None)
            .aside(&AsideParams {
                after: Some(0),
                after_prompt: Some(2),
                timeout_s: Some(0),
                ..Default::default()
            })
            .await;
        let body = aside.structured_content.unwrap();
        assert_eq!(body["prompts"].as_array().unwrap().len(), 3);
        assert_eq!(body["advising"], false);

        // 5. Advising steer: person takes seat, asks M1, model observes M1, person sends M2
        //    before advise -> advise is intercepted with STEER and note is not posted.
        hub.model_action(
            &id,
            "admin",
            Some(Standing::Hold),
            &ModelRequest {
                game: id.clone(),
                seat: 0,
                action: ModelAction::Take,
            },
        )
        .unwrap();
        prompt("Should I buy Silver?");
        let _ = make_play(None).observation(false);
        prompt("Actually what about Village?");
        let stale = make_play(None).advise("Buy Silver.", Some(0)).await;
        assert_eq!(stale.is_error, Some(true));
        let stale_text = text_of(&stale);
        assert!(stale_text.starts_with("STEER:"), "{stale_text}");
        assert!(
            stale_text.contains("Actually what about Village?"),
            "{stale_text}"
        );
        // Only the two user questions are in notes; the stale answer was NOT posted.
        let seat_state = hub
            .model_seats(&id, "admin", Some(Standing::Hold), true)
            .unwrap()
            .remove(0);
        assert!(seat_state.notes.iter().all(|n| n.question));

        // Revised advise succeeds and settles asked.
        let ok = make_play(None)
            .advise("Silver now, Village next shuffle.", Some(0))
            .await;
        assert_ne!(ok.is_error, Some(true), "{}", text_of(&ok));
        let seat_state = hub
            .model_seats(&id, "admin", Some(Standing::Hold), true)
            .unwrap()
            .remove(0);
        assert_eq!(
            seat_state.notes.last().unwrap().text,
            "Silver now, Village next shuffle."
        );
        assert!(
            !hub.play_observation(&model)
                .unwrap()
                .advising
                .unwrap()
                .wanted
        );
    }
}
