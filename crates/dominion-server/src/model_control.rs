//! A seat a person and a model share: which of them holds it, what the person tells the
//! model, what the model writes for the person holding it, and what is asked of the model
//! on the side while it plays (`Aside`: answered beside the game by whatever runs it). A
//! model's own seat taken over and a person's seat with a model attached are the same
//! thing from either side, and so are Arena's seats and an official account's: each
//! backend keeps the seat (`SharedSeat`), and what is done with it is written here once.
use crate::hub::HubError;
use dominion_protocol::api::{AdviseMode, Aside, ModelAction, ModelNote, ModelSeat};
use dominion_protocol::lobby::LaunchOptions;
use dominion_protocol::view::AgentView;
use serde::{Deserialize, Serialize};

/// The most notes kept for a seat.
const MAX_NOTES: usize = 40;
const MAX_NOTE_CHARS: usize = 4000;
const MAX_FROM_CHARS: usize = 60;
/// The most questions on the side kept for a seat, and the most waiting for an answer.
const MAX_ASIDES: usize = 40;
const MAX_OPEN_ASIDES: usize = 10;
const MAX_SUGGESTION_CHARS: usize = 600;

/// What someone may do with the model at a seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Tell it things, never play: a game's host.
    Prompt,
    /// Hold its seat as well: an admin, the seat's own player.
    Hold,
}

/// Which of a shared seat's two a caller is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Party {
    Person,
    Model,
}

/// What a seat's model is told while a person holds the seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Advising {
    /// It owes the person a note now.
    pub wanted: bool,
}

/// A model attached to a person's seat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attached {
    /// The agent's account id.
    pub user: String,
    pub name: String,
    /// What the model reaches the seat with, where the seat's own token is its player's.
    pub token: String,
    #[serde(default)]
    pub options: LaunchOptions,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelControl {
    /// The account holding the seat; none: its model does.
    pub controller: Option<String>,
    pub prompts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached: Option<Attached>,
    /// The model the seat's player had attached at some point of the game, for its
    /// record: kept once the model is sent away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aided: Option<String>,
    /// The account that held the seat, a model's own, at some point of the game, for
    /// its record: kept once the seat is handed back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_by: Option<String>,
    #[serde(default)]
    pub advise: AdviseMode,
    /// The holder asked for a note on the seat's next decision.
    #[serde(default)]
    pub requested: bool,
    /// The holder said something the model hasn't written back about.
    #[serde(default)]
    pub asked: bool,
    /// The decision the model last wrote about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advised: Option<String>,
    /// The turn of the last note [`AdviseMode::Buys`] asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advised_turn: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<ModelNote>,
    /// Whatever runs the seat's model has asked for the questions put to it on the side.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub listening: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asides: Vec<Aside>,
    /// How many questions the seat has been asked on the side: the last one's id.
    #[serde(default)]
    pub asked_aside: u32,
}

/// A seat a person and a model share, as its backend keeps it: Arena's hub in a game's
/// `Meta`, an official account beside its job.
pub(crate) trait SharedSeat {
    /// The game and the seat, for the server's log.
    fn at(&self) -> (String, u8);
    fn control(&self) -> ModelControl;
    /// Where the game stands, as the seat sees it.
    fn moment(&self) -> Moment;
    /// Keeps `control` as the seat's, and tells whoever follows the seat.
    fn keep(&mut self, control: ModelControl) -> Result<(), HubError>;
}

/// `who` does `action` to `seat`'s model, with `standing` toward it. An answer is only
/// checked: its backend gives it to the game.
pub(crate) fn direct(
    seat: &mut impl SharedSeat,
    who: &str,
    standing: Standing,
    action: &ModelAction,
) -> Result<(), HubError> {
    let mut control = seat.control();
    control.update(who, standing, action)?;
    if let ModelAction::Prompt { text } = action
        && control.controller.as_deref() == Some(who)
    {
        control.question(&seat.moment(), text, crate::hub::now_ms());
    }
    if let ModelAction::Ask { text } = action {
        control.ask(&seat.moment(), text, crate::hub::now_ms());
    }
    if !matches!(action, ModelAction::Answer { .. }) {
        seat.keep(control)?;
    }
    if let Some(change) = holding_change(action) {
        let (game, at) = seat.at();
        log_change(&game, at, who, change);
    }
    Ok(())
}

/// Keeps what `seat`'s model wrote for the person holding it, or with `from` what an
/// analyst working beside the model wrote.
pub(crate) fn write(
    seat: &mut impl SharedSeat,
    from: Option<&str>,
    text: &str,
    at: u64,
    seen_prompts: Option<usize>,
) -> Result<(), HubError> {
    let (mut control, now) = (seat.control(), seat.moment());
    match from {
        Some(from) => control.helper_note(&now, from, text, at)?,
        None => control.note(&now, text, at, seen_prompts)?,
    }
    seat.keep(control)
}

/// What whatever runs a seat's model beside the game needs to know: questions on the side,
/// prompts directed at the seat, and whether a person currently holds the seat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BesideState {
    pub asides: Vec<Aside>,
    pub prompts: Vec<String>,
    pub advising: bool,
}

/// What `seat`'s model was asked on the side and told at the table, for whatever runs it:
/// asking for them says it answers side questions.
pub(crate) fn asides(seat: &mut impl SharedSeat) -> Result<BesideState, HubError> {
    let mut control = seat.control();
    if !control.listening {
        control.listening = true;
        seat.keep(control.clone())?;
    }
    Ok(BesideState {
        asides: control.asides,
        prompts: control.prompts,
        advising: control.controller.is_some(),
    })
}

/// Keeps the answer to question `id` put to `seat`'s model on the side.
pub(crate) fn answer_aside(
    seat: &mut impl SharedSeat,
    id: u32,
    text: &str,
    suggestion: Option<&str>,
) -> Result<(), HubError> {
    let mut control = seat.control();
    control.answer_aside(id, text, suggestion)?;
    seat.keep(control)
}

/// Says in the server's log that who holds a seat changed: nothing else keeps when.
pub fn log_change(game: &str, seat: u8, who: &str, change: &str) {
    eprintln!("dominion: {game} seat {seat}: {who} {change}");
}

/// What `action` changes about who holds a seat, if it does.
pub fn holding_change(action: &ModelAction) -> Option<&'static str> {
    match action {
        ModelAction::Take => Some("took the seat from its model"),
        ModelAction::Release => Some("handed the seat to its model"),
        _ => None,
    }
}

/// What of a seat's view decides whether its model owes a note.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moment {
    /// The seat's open decision.
    pub decision: Option<String>,
    /// That decision offers a buy.
    pub buying: bool,
    pub turn: Option<u32>,
}

impl Moment {
    pub fn of(view: &AgentView) -> Moment {
        Moment {
            decision: view.decision.as_ref().map(|d| d.id.clone()),
            buying: (view.decision.iter().flat_map(|d| &d.options)).any(|o| o.action == "buy"),
            turn: view.turn.number,
        }
    }
}

impl ModelControl {
    pub fn update(
        &mut self,
        who: &str,
        standing: Standing,
        action: &ModelAction,
    ) -> Result<(), HubError> {
        let holding = self.controller.as_deref() == Some(who);
        let changed = || HubError::Conflict("Control of this seat has changed".into());
        match action {
            ModelAction::Prompt { text } => {
                let text = text.trim();
                if text.is_empty() || text.chars().count() > 2000 {
                    return Err(HubError::BadRequest(
                        "Enter a prompt of 1–2000 characters".into(),
                    ));
                }
                self.prompts.push(text.into());
                self.asked = self.controller.is_some();
            }
            ModelAction::Ask { text } => {
                let text = text.trim();
                if text.is_empty() || text.chars().count() > 2000 {
                    return Err(HubError::BadRequest(
                        "Enter a question of 1–2000 characters".into(),
                    ));
                }
                if !self.listening {
                    return Err(HubError::Conflict(
                        "This seat's model takes no questions on the side".into(),
                    ));
                }
                let open = self.asides.iter().filter(|a| a.is_open()).count();
                if open >= MAX_OPEN_ASIDES {
                    return Err(HubError::Conflict(
                        "It is still answering what you asked: wait for it".into(),
                    ));
                }
            }
            _ if standing == Standing::Prompt => {
                return Err(HubError::Forbidden(
                    "Only an admin can play a model seat".into(),
                ));
            }
            ModelAction::Take if self.controller.is_none() => {
                self.controller = Some(who.into());
                if self.attached.is_none() {
                    self.held_by = Some(who.into());
                }
            }
            ModelAction::Release if holding => {
                self.controller = None;
                (self.requested, self.asked) = (false, false);
            }
            ModelAction::Answer { .. } if holding => {}
            ModelAction::Advise { mode } if holding => self.advise = *mode,
            ModelAction::Request if holding => self.requested = true,
            ModelAction::Attach { .. } | ModelAction::Detach => {
                return Err(HubError::BadRequest(
                    "a model is attached and sent away by the seat's backend".into(),
                ));
            }
            _ => return Err(changed()),
        }
        Ok(())
    }

    /// `who` attaches `model` to the seat, their own, and holds it.
    pub fn attach(&mut self, who: &str, model: Attached) {
        self.controller = Some(who.into());
        self.aided = Some(model.name.clone());
        self.attached = Some(model);
    }

    /// The seat with its model sent away: what the game's record keeps of it.
    pub fn detached(&self) -> ModelControl {
        ModelControl {
            aided: self.aided.clone(),
            held_by: self.held_by.clone(),
            ..ModelControl::default()
        }
    }

    /// The seat as `who` sees it. What only its backend knows (what they may do with
    /// it, its decision for a holder whose view carries none) is the backend's to add.
    pub fn seat(&self, who: &str, seat: u8, name: String) -> ModelSeat {
        let holding = self.controller.as_deref() == Some(who);
        ModelSeat {
            seat,
            name,
            controlled: self.controller.is_some(),
            playing: None,
            prompts: self.prompts.clone(),
            agent: self.attached.as_ref().map(|a| a.name.clone()),
            own: self.attached.is_some(),
            holding,
            can_hold: false,
            attach: false,
            advise: self.advise,
            requested: holding && self.requested,
            notes: if holding { self.notes.clone() } else { vec![] },
            aside: self.listening,
            asides: self.asides.clone(),
        }
    }

    /// Whether `party` may answer for the seat: whichever of the two holds it.
    pub fn turn(&self, party: Party) -> Result<(), HubError> {
        match (party, &self.controller, &self.attached) {
            (Party::Model, Some(_), _) => Err(HubError::Conflict(
                "A person is playing this seat and you are advising them: answer nothing; \
                 call wait until you are asked for advice or the seat is handed back"
                    .into(),
            )),
            (Party::Person, None, Some(model)) => Err(HubError::Conflict(format!(
                "{} is playing your seat: take it back first",
                model.name
            ))),
            _ => Ok(()),
        }
    }

    /// What the seat's model is told at `now` while a person holds the seat.
    pub fn advising(&self, now: &Moment) -> Option<Advising> {
        self.controller.as_ref().map(|_| Advising {
            wanted: self.wants_advice(now),
        })
    }

    /// Whether the seat's model owes its holder a note at `now`.
    pub fn wants_advice(&self, now: &Moment) -> bool {
        if self.controller.is_none() {
            return false;
        }
        if self.asked {
            return true;
        }
        if now.decision.is_none() || self.advised == now.decision {
            return false;
        }
        self.requested
            || match self.advise {
                AdviseMode::Off => false,
                AdviseMode::Always => true,
                AdviseMode::Buys => now.buying && self.advised_turn != now.turn,
            }
    }

    /// Whether anything could make the model owe a note without the holder asking again:
    /// what [`ModelControl::wants_advice`] needs the seat's view to settle.
    pub fn may_want_advice(&self) -> bool {
        self.controller.is_some()
            && (self.asked || self.requested || self.advise != AdviseMode::Off)
    }

    /// Keeps what the model wrote, as about the decision open at `now`. With `seen_prompts`,
    /// keeps `asked` set if another message arrived after the prompts the model had seen.
    pub fn note(
        &mut self,
        now: &Moment,
        text: &str,
        at: u64,
        seen_prompts: Option<usize>,
    ) -> Result<(), HubError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(HubError::BadRequest("advise needs text".into()));
        }
        if self.controller.is_none() {
            return Err(HubError::Conflict(
                "You hold this seat: nobody is reading advice. Play it".into(),
            ));
        }
        if now.buying {
            self.advised_turn = now.turn;
        }
        self.advised = now.decision.clone();
        self.requested = false;
        self.asked = seen_prompts.is_some_and(|seen| seen < self.prompts.len());
        self.keep(ModelNote {
            question: false,
            from: None,
            decision: now.decision.clone(),
            turn: now.turn,
            text: text.into(),
            at,
        });
        Ok(())
    }

    /// Keeps what `from`, an analyst working beside the seat's model, wrote: whoever
    /// holds the seat, and settling nothing its holder asked of the model.
    pub fn helper_note(
        &mut self,
        now: &Moment,
        from: &str,
        text: &str,
        at: u64,
    ) -> Result<(), HubError> {
        let (from, text) = (from.trim(), text.trim());
        if text.is_empty() || from.is_empty() || from.chars().count() > MAX_FROM_CHARS {
            return Err(HubError::BadRequest(
                "note needs text and who it is from, in at most 60 characters".into(),
            ));
        }
        self.keep(ModelNote {
            question: false,
            from: Some(from.into()),
            decision: None,
            turn: now.turn,
            text: text.into(),
            at,
        });
        Ok(())
    }

    /// Keeps what the seat's holder asked its model at `now`, among what it writes back.
    pub fn question(&mut self, now: &Moment, text: &str, at: u64) {
        self.keep(ModelNote {
            question: true,
            from: None,
            decision: now.decision.clone(),
            turn: now.turn,
            text: text.trim().into(),
            at,
        });
    }

    /// Keeps a question put to the seat's model on the side at `now`, for whatever runs
    /// the model to answer.
    fn ask(&mut self, now: &Moment, text: &str, at: u64) {
        self.asked_aside += 1;
        self.asides.push(Aside {
            id: self.asked_aside,
            question: text.trim().into(),
            answer: None,
            suggestion: None,
            steered: false,
            turn: now.turn,
            at,
        });
        let extra = self.asides.len().saturating_sub(MAX_ASIDES);
        self.asides.drain(..extra);
    }

    /// Keeps the answer to question `id`, and what it offers to tell the seat's player.
    /// Earlier still-open questions are marked steered (folded into this answer).
    pub fn answer_aside(
        &mut self,
        id: u32,
        text: &str,
        suggestion: Option<&str>,
    ) -> Result<(), HubError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(HubError::BadRequest("an answer needs text".into()));
        }
        let Some(pos) = self.asides.iter().position(|a| a.id == id && a.is_open()) else {
            return Err(HubError::Conflict(format!(
                "no question {id} waits for an answer"
            )));
        };
        for earlier in &mut self.asides[..pos] {
            if earlier.is_open() {
                earlier.steered = true;
            }
        }
        let aside = &mut self.asides[pos];
        aside.answer = Some(text.chars().take(MAX_NOTE_CHARS).collect());
        aside.suggestion = suggestion
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(MAX_SUGGESTION_CHARS).collect());
        Ok(())
    }

    fn keep(&mut self, mut note: ModelNote) {
        note.text = note.text.chars().take(MAX_NOTE_CHARS).collect();
        self.notes.push(note);
        let extra = self.notes.len().saturating_sub(MAX_NOTES);
        self.notes.drain(..extra);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(decision: Option<(&str, &str)>, turn: u32) -> Moment {
        Moment {
            decision: decision.map(|(id, _)| id.into()),
            buying: decision.is_some_and(|(_, action)| action == "buy"),
            turn: Some(turn),
        }
    }

    fn held() -> ModelControl {
        ModelControl {
            controller: Some("ann".into()),
            ..ModelControl::default()
        }
    }

    #[test]
    fn a_model_holding_the_seat_owes_no_advice() {
        let mut control = ModelControl {
            advise: AdviseMode::Always,
            ..ModelControl::default()
        };
        assert!(!control.wants_advice(&view(Some(("d1", "buy")), 1)));
        assert!(control.note(&view(None, 1), "Buy Gold", 0, None).is_err());
        assert!(control.turn(Party::Model).is_ok());
    }

    #[test]
    fn a_request_is_for_the_next_decision_and_one_note_settles_it() {
        let mut control = held();
        let d1 = view(Some(("d1", "play")), 3);
        assert!(!control.wants_advice(&d1));
        (control.update("ann", Standing::Hold, &ModelAction::Request)).unwrap();
        assert!(!control.wants_advice(&view(None, 3)));
        assert!(control.wants_advice(&d1));
        control.note(&d1, " Play Village first. ", 7, None).unwrap();
        assert!(!control.wants_advice(&d1));
        assert!(!control.wants_advice(&view(Some(("d2", "play")), 3)));
        assert_eq!(control.notes[0].text, "Play Village first.");
        assert_eq!(control.notes[0].decision.as_deref(), Some("d1"));
    }

    #[test]
    fn an_analysts_note_is_kept_whoever_holds_the_seat_and_settles_nothing() {
        let mut models = ModelControl::default();
        let d1 = view(Some(("d1", "buy")), 2);
        (models.helper_note(&d1, "Opening analyst", "Open Militia.", 5)).unwrap();
        assert!(models.helper_note(&d1, " ", "Open Militia.", 5).is_err());
        let mut control = held();
        (control.update("ann", Standing::Hold, &ModelAction::Request)).unwrap();
        (control.helper_note(&d1, "Strategy analyst", "Green now.", 5)).unwrap();
        assert!(control.wants_advice(&d1));
        let note = &control.notes[0];
        assert_eq!(note.from.as_deref(), Some("Strategy analyst"));
        assert_eq!((note.decision.as_deref(), note.turn), (None, Some(2)));
    }

    #[test]
    fn buys_are_written_about_once_a_turn() {
        let mut control = held();
        let set = ModelAction::Advise {
            mode: AdviseMode::Buys,
        };
        control.update("ann", Standing::Hold, &set).unwrap();
        assert!(!control.wants_advice(&view(Some(("d1", "play")), 2)));
        let buying = view(Some(("d2", "buy")), 2);
        assert!(control.wants_advice(&buying));
        control.note(&buying, "Gold", 0, None).unwrap();
        assert!(!control.wants_advice(&view(Some(("d3", "buy")), 2)));
        assert!(control.wants_advice(&view(Some(("d9", "buy")), 3)));
    }

    #[test]
    fn a_question_is_owed_an_answer_with_no_decision_open() {
        let mut control = held();
        let ask = ModelAction::Prompt {
            text: "Can they end it next turn?".into(),
        };
        control.update("ann", Standing::Hold, &ask).unwrap();
        assert!(control.wants_advice(&view(None, 4)));
        control
            .note(&view(None, 4), "Not before turn 12.", 0, None)
            .unwrap();
        assert!(!control.wants_advice(&view(None, 4)));
    }

    #[test]
    fn only_its_holder_changes_how_a_seat_is_advised_and_a_host_never_plays() {
        let mut control = held();
        let request = ModelAction::Request;
        assert!(control.update("bob", Standing::Hold, &request).is_err());
        assert!(
            control
                .update("bob", Standing::Hold, &ModelAction::Take)
                .is_err()
        );
        let mut models = ModelControl::default();
        assert!(
            models
                .update("hal", Standing::Prompt, &ModelAction::Take)
                .is_err()
        );
        (models.update("bob", Standing::Hold, &ModelAction::Take)).unwrap();
        assert!(models.turn(Party::Model).is_err());
    }

    #[test]
    fn a_person_whose_model_holds_their_seat_takes_it_back_to_play() {
        let mut control = ModelControl {
            attached: Some(Attached {
                user: "u1".into(),
                name: "Astra".into(),
                token: "t".into(),
                options: LaunchOptions::default(),
            }),
            ..held()
        };
        assert!(control.turn(Party::Person).is_ok() && control.turn(Party::Model).is_err());
        (control.update("ann", Standing::Hold, &ModelAction::Release)).unwrap();
        assert!(control.turn(Party::Person).is_err() && control.turn(Party::Model).is_ok());
        let seat = control.seat("ann", 0, "Ann".into());
        assert!(seat.own && !seat.holding && seat.notes.is_empty());
    }

    #[test]
    fn answering_a_later_aside_marks_earlier_open_ones_steered() {
        let mut control = ModelControl {
            listening: true,
            ..ModelControl::default()
        };
        let now = view(None, 3);
        control.ask(&now, "Why Militia?", 1);
        control.ask(&now, "Also why not Chapel?", 2);
        control.ask(&now, "And next turn?", 3);
        control
            .answer_aside(2, "Militia slows them down; Chapel wasn't needed.", None)
            .unwrap();
        assert!(control.asides[0].steered && !control.asides[0].is_open());
        assert!(control.asides[0].answer.is_none());
        assert!(!control.asides[1].steered && !control.asides[1].is_open());
        assert_eq!(
            control.asides[1].answer.as_deref(),
            Some("Militia slows them down; Chapel wasn't needed.")
        );
        assert!(control.asides[2].is_open());
        assert!(control.answer_aside(1, "too late", None).is_err());
    }

    #[test]
    fn a_note_written_before_seeing_a_followup_keeps_asked_set() {
        let mut control = held();
        let d1 = view(Some(("d1", "buy")), 4);
        control
            .update(
                "ann",
                Standing::Hold,
                &ModelAction::Prompt {
                    text: "Buy Duchy?".into(),
                },
            )
            .unwrap();
        control
            .update(
                "ann",
                Standing::Hold,
                &ModelAction::Prompt {
                    text: "Wait, what about Gold?".into(),
                },
            )
            .unwrap();
        // Model only saw prompt #1 when it called advise: asked stays true for prompt #2.
        control.note(&d1, "Duchy is fine.", 10, Some(1)).unwrap();
        assert!(control.wants_advice(&view(None, 4)));
        // Once it has seen both prompts, asked clears.
        control.note(&d1, "Actually Gold.", 20, Some(2)).unwrap();
        assert!(!control.wants_advice(&view(None, 4)));
    }
}
