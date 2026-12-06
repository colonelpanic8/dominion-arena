use super::*;
use crate::hub::HubError;
use crate::model_control::{self, Attached, ModelControl, Moment, Party, SharedSeat, Standing};

/// The account's seat in the game it plays, as a person and a model share it. The model
/// is whichever agent has the account's job; with none, nobody is at the seat but the
/// person holding it.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct OfficialModel {
    game: String,
    control: ModelControl,
    /// Counts the agents attached to the seat: an MCP session from before the last
    /// isn't the seat's model's.
    #[serde(skip)]
    generation: u64,
}

/// The account's seat in the running game `game`.
struct OfficialSeat<'a> {
    hosted: &'a Hosted,
    game: String,
    seat: u8,
    now: Moment,
}

impl SharedSeat for OfficialSeat<'_> {
    fn at(&self) -> (String, u8) {
        (self.game.clone(), self.seat)
    }

    fn control(&self) -> ModelControl {
        let model = crate::hub::lock(&self.hosted.model);
        match model.game == self.game {
            true => model.control.clone(),
            false => ModelControl::default(),
        }
    }

    fn moment(&self) -> Moment {
        self.now.clone()
    }

    fn keep(&mut self, control: ModelControl) -> Result<(), HubError> {
        let mut model = crate::hub::lock(&self.hosted.model);
        model.game = self.game.clone();
        model.control = control;
        self.hosted.save_model(&model);
        Ok(())
    }
}

/// What a finished game's record keeps of how its seat was shared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shared {
    /// The model the account's owner had attached to the seat they played.
    pub aided: Option<String>,
    /// The account that held the seat for the agent playing it.
    pub held_by: Option<String>,
}

impl Hosted {
    /// The account's seat in the running game `view` shows.
    fn seat(&self, view: &dominion_protocol::AgentView) -> Option<OfficialSeat<'_>> {
        Some(OfficialSeat {
            hosted: self,
            game: view.game.id.clone().filter(|_| view.game.running)?,
            seat: view.seat?,
            now: Moment::of(view),
        })
    }

    /// The seat's control as kept when the server last stopped.
    pub(super) fn load_model(&self) {
        let Some(text) = (self.model_file.as_ref()).and_then(|f| std::fs::read(f).ok()) else {
            return;
        };
        match serde_json::from_slice(&text) {
            Ok(kept) => *crate::hub::lock(&self.model) = kept,
            Err(e) => eprintln!(
                "dominion: official account {}: kept seat control: {e}",
                self.id
            ),
        }
    }

    fn save_model(&self, model: &OfficialModel) {
        let Some(file) = &self.model_file else { return };
        let bytes = serde_json::to_vec(model).expect("serializable");
        if let Err(e) = crate::harness::write_private(file, &bytes) {
            eprintln!(
                "dominion: official account {}: keeping its seat's control: {e}",
                self.id
            );
        }
    }

    pub(in crate::online) fn model_generation(&self) -> u64 {
        crate::hub::lock(&self.model).generation
    }

    pub(in crate::online) fn prompts(&self, game: &str) -> Vec<String> {
        let model = crate::hub::lock(&self.model);
        if model.game == game {
            model.control.prompts.clone()
        } else {
            vec![]
        }
    }

    /// Whether a person currently holds the account's seat in running game `game`.
    pub(super) fn held_by_person(&self, game: &str) -> bool {
        let model = crate::hub::lock(&self.model);
        model.game == game && model.control.controller.is_some()
    }

    /// How game `game`'s seat was shared, for its record.
    pub(super) fn shared(&self, game: &str) -> Shared {
        let model = crate::hub::lock(&self.model);
        match model.game == game {
            true => Shared {
                aided: model.control.aided.clone(),
                held_by: model.control.held_by.clone(),
            },
            false => Shared::default(),
        }
    }

    /// What the account's model is told while a person holds its seat in the game `view`
    /// shows.
    pub(in crate::online) fn advising(
        &self,
        view: &dominion_protocol::AgentView,
    ) -> Option<crate::hub::Advising> {
        let seat = self.seat(view)?;
        seat.control().advising(&seat.now)
    }

    /// Keeps what the account's model wrote for the person holding its seat, or with
    /// `from` what an analyst working beside it wrote, in the running game `view` shows.
    pub(in crate::online) fn write(
        &self,
        view: &dominion_protocol::AgentView,
        from: Option<&str>,
        text: &str,
        seen_prompts: Option<usize>,
    ) -> Result<(), String> {
        let mut seat = self.seat(view).ok_or("REFUSED: no game is running")?;
        model_control::write(&mut seat, from, text, crate::hub::now_ms(), seen_prompts)
            .map_err(|e| format!("REFUSED: {e}"))
    }

    /// What the account's model was asked on the side and told at the table in the running
    /// game `view` shows, for whatever runs it.
    pub(in crate::online) fn asides(
        &self,
        view: &dominion_protocol::AgentView,
    ) -> Result<model_control::BesideState, String> {
        let mut seat = self.seat(view).ok_or("REFUSED: no game is running")?;
        model_control::asides(&mut seat).map_err(|e| format!("REFUSED: {e}"))
    }

    /// Keeps the answer to question `id` put to the account's model on the side.
    pub(in crate::online) fn answer_aside(
        &self,
        view: &dominion_protocol::AgentView,
        id: u32,
        text: &str,
        suggestion: Option<&str>,
    ) -> Result<(), String> {
        let mut seat = self.seat(view).ok_or("REFUSED: no game is running")?;
        model_control::answer_aside(&mut seat, id, text, suggestion)
            .map_err(|e| format!("REFUSED: {e}"))
    }

    /// Whether the MCP session of `generation` is the seat's model's and may answer for
    /// the seat.
    pub(in crate::online) fn check_model(&self, generation: u64) -> Result<(), String> {
        let model = crate::hub::lock(&self.model);
        if generation != model.generation {
            return Err("Control of this seat has changed".into());
        }
        if self
            .client
            .current()
            .view()?
            .and_then(|v| v.game.id)
            .as_ref()
            == Some(&model.game)
        {
            (model.control.turn(Party::Model)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Makes `who`, the account's owner, the holder of the seat in the running game
    /// `view` shows, with `agent` attached to it.
    pub(super) fn attach(&self, view: &dominion_protocol::AgentView, who: &str, agent: Attached) {
        let Some(mut seat) = self.seat(view) else {
            return;
        };
        let change = format!("attached {} to their seat", agent.name);
        let mut control = seat.control();
        control.attach(who, agent);
        let _ = seat.keep(control);
        crate::hub::lock(&self.model).generation += 1;
        model_control::log_change(&seat.game, seat.seat, who, &change);
    }
}

/// Who directs the account's model: its owner, or an admin.
struct Director {
    user: String,
    /// The account is theirs: its seat is their own.
    owner: bool,
}

fn model_user(web: &Web, headers: &HeaderMap) -> Result<Director, crate::http::Error> {
    let token = crate::http::bearer(headers).or_else(|| crate::http::cookie(headers));
    let ident = token
        .and_then(|t| web.access.arena.identify(t))
        .ok_or_else(|| crate::http::Error::new(StatusCode::UNAUTHORIZED, "Sign in first"))?;
    let (name, admin) = web.access.arena.model_director(&ident)?;
    let owner = !ident.agent && name == web.hosted.owner;
    if !admin && !owner {
        return Err(crate::http::Error::new(
            StatusCode::FORBIDDEN,
            "Only the official account owner and admins can direct this model",
        ));
    }
    Ok(Director {
        user: ident.user,
        owner,
    })
}

/// The account's seat in its running game as `who` sees it: none when nobody is at it
/// and `who` may not attach a model to it.
fn model_status(web: &Web, who: &Director) -> Vec<dominion_protocol::api::ModelSeat> {
    let update = web.hosted.client.current();
    let version = update.reducer.revision;
    let Some(view) = update.view().ok().flatten() else {
        return vec![];
    };
    let Some(seat) = web.hosted.seat(&view) else {
        return vec![];
    };
    let control = seat.control();
    let job = web.job().filter(|j| j.game_id == seat.game);
    let present = job.is_some();
    if !present && control.controller.is_none() && !who.owner {
        return vec![];
    }
    // A seat with a model attached is named for its player; the agent's own, for it.
    let account = view.you.as_ref().map(|y| y.name.clone());
    let name = match (job, &control.attached) {
        (Some(job), None) => job.agent,
        _ => account.unwrap_or_else(|| web.hosted.account.clone()),
    };
    let mut shown = control.seat(&who.user, seat.seat, name);
    shown.can_hold = true;
    shown.attach = !present && who.owner;
    shown.own = who.owner && (shown.own || !present);
    if shown.holding {
        shown.playing = Some(dominion_protocol::api::HeldDecision {
            decision: view.decision,
            version,
        });
    }
    vec![shown]
}

pub(super) async fn model_seats(
    State(web): State<Web>,
    headers: HeaderMap,
) -> Result<axum::Json<Vec<dominion_protocol::api::ModelSeat>>, crate::http::Error> {
    let who = model_user(&web, &headers)?;
    let _guard = web.hosted.control.lock().await;
    Ok(axum::Json(model_status(&web, &who)))
}

pub(super) async fn model_action(
    State(web): State<Web>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<dominion_protocol::api::ModelRequest>,
) -> Response {
    use dominion_protocol::api::ModelAction;
    let who = match model_user(&web, &headers) {
        Ok(user) => user,
        Err(e) => return e.into_response(),
    };
    let _guard = web.hosted.control.lock().await;
    let Some(shown) = model_status(&web, &who).pop() else {
        return refused("This model is no longer playing");
    };
    let view = web.hosted.client.current().view().ok().flatten();
    let Some(mut seat) = view.as_ref().and_then(|v| web.hosted.seat(v)) else {
        return refused("The game has changed");
    };
    if seat.game != req.game || seat.seat != req.seat {
        return refused("The game has changed");
    }
    let present = web.job().is_some_and(|j| j.game_id == seat.game);
    let conflict = |why: &str| crate::http::Error::new(StatusCode::CONFLICT, why);
    let done = match &req.action {
        ModelAction::Attach { .. } if !shown.attach => Err(conflict(
            "A model is attached to a seat of your own that has none",
        )),
        ModelAction::Attach { agent, options } => (web.access.arena)
            .reserve_official(&web.hosted.owner, &web.hosted.id, agent, *options)
            .map_err(|e| conflict(&e.to_string()))
            .and_then(|reservation| {
                assign(&web, agent.clone(), *options, true).map_err(|e| conflict(&e))?;
                drop(reservation);
                Ok(())
            }),
        ModelAction::Detach if shown.own && present => {
            // Nobody else is at the seat: its player goes on playing it.
            let mut control = seat.control().detached();
            control.controller = Some(who.user.clone());
            web.set_job(None);
            let change = "sent their seat's model away";
            model_control::log_change(&seat.game, seat.seat, &who.user, change);
            seat.keep(control).map_err(crate::http::Error::from)
        }
        ModelAction::Detach => Err(conflict("No model is attached to this seat")),
        // A seat with no model at it is still its holder's to play.
        ModelAction::Prompt { .. }
        | ModelAction::Ask { .. }
        | ModelAction::Release
        | ModelAction::Advise { .. }
        | ModelAction::Request
            if !present =>
        {
            Err(conflict("No model is at this seat: attach one first"))
        }
        action => model_control::direct(&mut seat, &who.user, Standing::Hold, action)
            .map_err(crate::http::Error::from),
    };
    if let Err(e) = done {
        return e.into_response();
    }
    drop(seat);
    if let ModelAction::Answer { answer } = &req.action
        && let Err(e) = web.hosted.client.answer(answer.clone(), None).await
    {
        return refused(e);
    }
    if matches!(req.action, ModelAction::Release)
        && web.hosted.client.current().undo.incoming.is_some()
        && let Err(e) = web.hosted.client.answer_undo(true).await
    {
        eprintln!(
            "dominion: official account {}: allowing opponent undo on release: {e}",
            web.hosted.id
        );
    }
    axum::Json(model_status(&web, &who)).into_response()
}

enum HolderUndo {
    Ask,
    Cancel,
    Answer(bool),
}

/// Whoever holds the account's seat asks dominion.games to take back its last answer.
pub(super) async fn undo(State(web): State<Web>, headers: HeaderMap) -> Response {
    holder_undo(&web, &headers, HolderUndo::Ask).await
}

/// Whoever holds the account's seat withdraws its undo request.
pub(super) async fn cancel_undo(State(web): State<Web>, headers: HeaderMap) -> Response {
    holder_undo(&web, &headers, HolderUndo::Cancel).await
}

/// Whoever holds the account's seat allows an opponent's pending undo request.
pub(super) async fn allow_undo(State(web): State<Web>, headers: HeaderMap) -> Response {
    holder_undo(&web, &headers, HolderUndo::Answer(true)).await
}

/// Whoever holds the account's seat refuses an opponent's pending undo request.
pub(super) async fn refuse_undo(State(web): State<Web>, headers: HeaderMap) -> Response {
    holder_undo(&web, &headers, HolderUndo::Answer(false)).await
}

async fn holder_undo(web: &Web, headers: &HeaderMap, action: HolderUndo) -> Response {
    let who = match model_user(web, headers) {
        Ok(user) => user,
        Err(e) => return e.into_response(),
    };
    let _guard = web.hosted.control.lock().await;
    if !model_status(web, &who).iter().any(|s| s.holding) {
        return refused("Hold the seat to manage undos");
    }
    let done = match action {
        HolderUndo::Ask => web.hosted.client.undo().await,
        HolderUndo::Cancel => web.hosted.client.cancel_undo().await,
        HolderUndo::Answer(allow) => web.hosted.client.answer_undo(allow).await,
    };
    match done {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => refused(e),
    }
}
