//! What a series' coaches are told and what they can do: their instructions, where the
//! series stands, and the tools they work through.

use super::super::{Arena, Error, Result, bad};
use super::board::{self, outline};
use super::state::{Series, Side, other};
use super::tools::submit as submit_tool;
use super::{Response, points};
use crate::hub::lock;
use dominion_engine::Card;
use dominion_protocol::series::{Pick, SeriesSettings, SeriesStage};
use dominion_protocol::transcript::TranscriptKind;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::fmt::Write;

const RULES: &str = include_str!("coach.md");
const MAX_NOTEBOOK: usize = 16 * 1024;
/// How much of a player's notes on a game its coach is shown, in bytes.
const MAX_NOTES: usize = 16 * 1024;
/// How many cards a search shows in full.
const MAX_CARDS: usize = 40;

/// What a coach's tool call came to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoachReply {
    pub text: String,
    /// The coach's work in this stage is done: nothing more is asked of it.
    #[serde(default)]
    pub done: bool,
}

fn time(seconds: u32) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} seconds"),
        (1, 0) => "1 minute".into(),
        (m, 0) => format!("{m} minutes"),
        (m, s) => format!("{m}:{s:02}"),
    }
}

fn score(half: u32) -> String {
    points(half).to_string()
}

/// How a coach or player is to think of whoever it meets.
pub(super) fn opponent(series: &Series, side: Side) -> &str {
    &series.sides[other(side)].seat_name
}

/// What kingdoms are chosen from, and what is said of choosing openings.
pub(super) fn choices(s: &SeriesSettings) -> (String, &'static str) {
    let opening = if s.choose_opening {
        "- You may set the opening with `opening`: the whole starting deck in the order it is \
         drawn,\n  the first hand's five cards and then the second's. **Both players get the \
         same one.** Leave it\n  out for a normal shuffle. Every later shuffle is random.\n"
    } else {
        ""
    };
    let sets = match s.sets.is_empty() {
        true => "any set".into(),
        false => format!("these sets: {}", s.sets.join(", ")),
    };
    (sets, opening)
}

fn rules(series: &Series, side: Side) -> String {
    let s = &series.settings;
    let (sets, opening) = choices(s);
    let (goal, length, event) = if series.round_robin.is_some() {
        (
            "Maximize your total game points across the tournament.",
            format!(
                "This meeting lasts exactly {} games. Every game counts, even with the lead secured.",
                s.max_games
            ),
            concat!(include_str!("round_robin.md"), "\n"),
        )
    } else {
        (
            "Your goal is to win the series.",
            format!(
                "At least {} games are played. After that, the first side to lead by {} at\n  \
                 the end of a round wins. If nobody has by {} games, the series is a draw.",
                s.min_games, s.win_by, s.max_games
            ),
            "",
        )
    };
    RULES
        .replace("{player}", &series.sides[side].seat_name)
        .replace("{opponent}", opponent(series, side))
        .replace("{clock}", &s.clock.label())
        .replace("{goal}", goal)
        .replace("{length}", &length)
        .replace("{pick_time}", &time(series.pick_seconds()))
        .replace("{round_robin}", event)
        .replace("{respond_time}", &time(s.respond_seconds))
        .replace("{warning_time}", &time(s.warning_seconds))
        .replace("{sets}", &sets)
        .replace("{opening}", opening)
}

/// The score as `side` sees it: "you lead 3-1 after 4 games".
pub(super) fn standing(series: &Series, side: Side) -> String {
    let half = series.half_points();
    let (own, theirs) = (half[side], half[other(side)]);
    let played = series.played();
    let how = match own.cmp(&theirs) {
        _ if played == 0 => return "no games played yet".into(),
        std::cmp::Ordering::Greater => "you lead",
        std::cmp::Ordering::Equal => "it is tied",
        std::cmp::Ordering::Less => "you trail",
    };
    let games = dominion_engine::amount(played, "game", "games");
    format!("{how} {}-{} after {games}", score(own), score(theirs))
}

/// What `side`'s player is told before the game on `picker`'s kingdom.
pub(super) fn player_brief(series: &Series, picker: Side, side: Side) -> String {
    let slot = &series.round().slots[picker];
    let mut out = format!(
        "This is a game of a series against {} ({}): {}. A win is 1 point and a tie half of \
         one; the margin doesn't matter.\n",
        opponent(series, side),
        series.settings.label(),
        standing(series, side)
    );
    if let Some(meeting) = &series.round_robin {
        let _ = writeln!(
            out,
            "Round robin {}, round {} of {}. Every game point counts toward the tournament.",
            meeting.id, meeting.round, meeting.rounds
        );
    }
    out.push_str(match picker == side {
        true => "Your side chose this kingdom, so your opponent goes first.",
        false => "Your opponent's side chose this kingdom, so you go first.",
    });
    if let Some(opening) = slot.board.as_ref().and_then(|b| board::opening(&b.config)) {
        let _ = write!(
            out,
            " It also chose the opening, which is the same for both of you and known to both: \
             {opening}. Every later shuffle is random."
        );
    }
    if let Some(brief) = slot.brief(picker, side) {
        let _ = write!(out, "\n\nYour coach's brief:\n\n{brief}");
    }
    out
}

/// The games so far, a line each.
pub(super) fn games(series: &Series, side: Side) -> String {
    let mut out = String::new();
    for (i, round) in series.rounds.iter().enumerate() {
        for (picker, slot) in (round.slots.iter().enumerate()).filter(|(_, s)| s.settled) {
            let (Some(board), Some(o), Some(game)) =
                (&slot.board, &slot.outcome, slot.games.last())
            else {
                continue;
            };
            let result = match o.points[side] {
                2 => "won",
                1 => "tied",
                _ => "lost",
            };
            let whose = match picker == side {
                true => "your kingdom, you went second",
                false => "their kingdom, you went first",
            };
            let names: Vec<&str> = (board.config.kingdom.iter())
                .chain(&board.config.landscapes)
                .map(|c| c.name())
                .collect();
            let _ = write!(
                out,
                "\n- {game}, round {}: you {result} {}-{} in {} turns ({}); {whose}{}. {}",
                i + 1,
                o.vp[side],
                o.vp[other(side)],
                o.turns[side],
                o.reason,
                if board.dealt { ", dealt at random" } else { "" },
                names.join(", ")
            );
            if let Some(opening) = board::opening(&board.config) {
                let _ = write!(out, ". Opening: {opening}");
            }
        }
    }
    out
}

fn time_left(series: &Series, side: Side, now: u64) -> String {
    let turn = &series.turns[side];
    let left = time((turn.ends_at.saturating_sub(now) / 1000) as u32);
    let submit = submit_tool(series.stage);
    match turn.warned {
        true => format!(
            "TIME IS UP. This is your one warning: call `{submit}` now. You have {left}, and then \
             your last draft is used."
        ),
        false => format!("Time left: {left}."),
    }
}

/// Where the series stands, as `side`'s coach is told at the start of a stage and asks
/// for with `series`.
fn state(series: &Series, side: Side, now: u64) -> String {
    let round = series.rounds.len();
    let task = match series.stage {
        SeriesStage::Pick => format!(
            "Round {round}, pick: choose your kingdom and brief your player on it, then call \
             `submit_pick`. Your player goes second on it."
        ),
        _ => format!(
            "Round {round}, respond: brief your player on your opponent's kingdom, then call \
             `submit_brief`. Your player goes first on it."
        ),
    };
    let mut out = format!(
        "{task}\n{}\n\nScore: {} ({}).",
        time_left(series, side, now),
        standing(series, side),
        series.settings.label()
    );
    if let Some(meeting) = &series.round_robin {
        let [you, them] = [side, other(side)].map(|s| meeting.contestants[s] + 1);
        let _ = write!(
            out,
            "\n\nRound robin {}, event round {} of {}. You are contestant #{you} and your opponent is #{them}. ",
            meeting.id, meeting.round, meeting.rounds
        );
        if meeting.round > 1 {
            out.push_str("Call `scout` for the standings and this opponent's earlier games, or use contestant 0 for the field.");
            if series.stage == SeriesStage::Pick && round == 1 && meeting.scout_seconds > 0 {
                let _ = write!(
                    out,
                    " Your clock already includes {} for scouting.",
                    time(meeting.scout_seconds)
                );
            }
        } else {
            out.push_str("There are no earlier event rounds to scout yet.");
        }
    }
    let games = games(series, side);
    if !games.is_empty() {
        let _ = write!(
            out,
            "\n\nGames so far (`series_game` shows one in full):{games}"
        );
    }
    match series.sides[side].notebook.as_str() {
        "" => out.push_str("\n\nYour notebook is empty."),
        notebook => {
            let _ = write!(out, "\n\nYour notebook:\n\n{notebook}");
        }
    }
    let slots = &series.round().slots;
    match series.stage {
        SeriesStage::Pick => {
            if let Some(draft) = &slots[side].draft {
                let draft = serde_json::to_string_pretty(draft).unwrap_or_default();
                let _ = write!(out, "\n\nYour saved draft:\n{draft}");
            }
        }
        _ => {
            if let Some(board) = &slots[side].board {
                let names: Vec<&str> = (board.config.kingdom.iter())
                    .chain(&board.config.landscapes)
                    .map(|c| c.name())
                    .collect();
                let how = if board.dealt {
                    " (dealt at random)"
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "\n\nYour own kingdom this round{how}, already briefed: {}",
                    names.join(", ")
                );
            }
            let slot = &slots[other(side)];
            if let Some(draft) = &slot.response_draft {
                let _ = write!(out, "\n\nYour saved draft of the brief:\n\n{}", draft.brief);
            }
            if let Some(board) = &slot.board
                && let Ok(shown) = board::show(&board.config)
            {
                let how = if board.dealt {
                    " (dealt at random)"
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "\n\nYour opponent's kingdom{how}, on which your player goes first:\n{}\n\n{}",
                    outline(&board.config, &shown),
                    shown.reference
                );
            }
        }
    }
    out
}

pub(super) fn args<T: DeserializeOwned>(args: Value) -> Result<T> {
    let args = if args.is_null() {
        Value::Object(Default::default())
    } else {
        args
    };
    serde_json::from_value(args).map_err(|e| Error::BadRequest(format!("invalid arguments: {e}")))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GameArgs {
    game: String,
    #[serde(default = "yes")]
    log: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotebookArgs {
    text: String,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct CardArgs {
    names: Vec<String>,
    set: Option<String>,
    r#type: Option<String>,
    text: Option<String>,
    cost: Option<u8>,
}

fn card_text(card: Card) -> String {
    let entry = dominion_agent::glossary_entry(card);
    let cost = (entry.cost.as_ref())
        .map(|cost| format!(" | {}", dominion_agent::text::cost(cost)))
        .unwrap_or_default();
    format!(
        "{} | {}{cost} | {}\n  {}",
        entry.name,
        entry.types.join(" - "),
        card.set().name(),
        entry.text.replace('\n', "\n  ")
    )
}

pub(super) fn search(settings: &SeriesSettings, q: &CardArgs) -> Result<String> {
    if !q.names.is_empty() {
        let mut out = vec![];
        for name in &q.names {
            let Some(card) = Card::from_name(name) else {
                return bad(format!("no card is named {name:?}"));
            };
            out.push(card_text(card));
            // A pile of several cards is chosen by one name.
            out.extend(
                (card.pile_members().iter())
                    .filter(|c| **c != card)
                    .map(|&c| card_text(c)),
            );
        }
        return Ok(out.join("\n\n"));
    }
    let sets = board::sets(settings).map_err(Error::BadRequest)?;
    let set = match &q.set {
        Some(name) => Some(crate::hub::set(name)?),
        None => None,
    };
    let kind = q.r#type.as_deref().map(str::to_lowercase);
    let text = q.text.as_deref().map(str::to_lowercase);
    let found: Vec<Card> = (Card::ALL.iter().copied())
        .filter(|&c| board::offered(c, &sets))
        .filter(|c| set.is_none_or(|s| c.set() == s))
        .filter(|c| {
            kind.as_ref().is_none_or(|kind| {
                format!("{:?}", c.kind()).to_lowercase() == *kind
                    || (c.def().printed_types.iter()).any(|t| t.to_lowercase() == *kind)
            })
        })
        .filter(|c| {
            q.cost.is_none_or(|coins| {
                c.cost().is_some_and(|cost| {
                    cost.coins == coins && c.kind() == dominion_engine::Kind::Card
                })
            })
        })
        .filter(|c| {
            text.as_ref().is_none_or(|text| {
                c.name().to_lowercase().contains(text) || c.text().to_lowercase().contains(text)
            })
        })
        .collect();
    if found.is_empty() {
        return Ok("No card you may choose is like that.".into());
    }
    if found.len() > MAX_CARDS {
        let names: Vec<&str> = found.iter().map(|c| c.name()).collect();
        return Ok(format!(
            "{} cards; narrow the search, or give `names`, for their text: {}",
            found.len(),
            names.join(", ")
        ));
    }
    let texts: Vec<String> = found.into_iter().map(card_text).collect();
    Ok(texts.join("\n\n"))
}

/// The notebook a coach means to write.
pub(super) fn notebook(given: Value) -> Result<String> {
    let NotebookArgs { text } = args(given)?;
    let text = text.trim().to_string();
    if text.len() > MAX_NOTEBOOK {
        return bad(format!(
            "the notebook is {} bytes; at most {MAX_NOTEBOOK}",
            text.len()
        ));
    }
    Ok(text)
}

fn cut(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(super) fn decks(out: &mut String, report: &crate::hub::Report) {
    for (i, deck) in report.decks.iter().enumerate() {
        let cards: Vec<String> = deck.iter().map(|(c, n)| format!("{n} {c}")).collect();
        let _ = write!(
            out,
            "\n{}'s final deck: {}",
            report.names[i],
            cards.join(", ")
        );
    }
}

pub(super) fn log(out: &mut String, report: &crate::hub::Report) {
    out.push_str("\n\n## Log\n");
    for line in &report.log {
        let _ = write!(out, "\n{}", line.text);
    }
}

impl Arena {
    /// The series `token` coaches in now, and for which side.
    fn coached(&self, token: &str) -> Result<(Series, Side)> {
        let live = lock(&self.series);
        (live.running.values())
            .filter(|e| e.series.coaching())
            .find_map(|e| {
                let side = e.series.turns.iter().position(|t| t.token == token)?;
                Some((e.series.clone(), side))
            })
            .ok_or_else(|| Error::Forbidden("this stage of the series is over".into()))
    }

    /// Changes the series `token` coaches in, unless its coach has turned its work in, and
    /// saves it.
    fn coach_change<T>(
        &self,
        token: &str,
        now: u64,
        change: impl FnOnce(&mut Series, Side) -> Result<T>,
    ) -> Result<T> {
        let mut live = lock(&self.series);
        let found = (live.running.values_mut())
            .filter(|e| e.series.coaching())
            .find_map(|e| {
                let side = e.series.turns.iter().position(|t| t.token == token)?;
                Some((e, side))
            });
        let Some((entry, side)) = found else {
            return Err(Error::Forbidden("this stage of the series is over".into()));
        };
        let turn = &entry.series.turns[side];
        if turn.done {
            return Err(Error::Conflict(
                "you have already submitted, and that is final".into(),
            ));
        }
        if turn.warned && now >= turn.ends_at {
            return Err(Error::Conflict("your time has run out".into()));
        }
        let mut series = entry.series.clone();
        let out = change(&mut series, side)?;
        series.saved = now;
        self.db.save_series(&series)?;
        entry.series = series;
        Ok(out)
    }

    /// A coach's tool call, by the token of its stage. Besides the tools a coach is
    /// offered, `rules` gives its runner what to instruct it with.
    pub fn coach_tool(&self, token: &str, tool: &str, given: Value) -> Result<CoachReply> {
        let now = crate::hub::now_ms();
        if let Some(desk) = self.desk(token)? {
            return self.study_tool(&desk, tool, given, now);
        }
        let (series, side) = self.coached(token)?;
        let mut done = false;
        let mut text = match tool {
            "rules" => {
                return Ok(CoachReply {
                    text: rules(&series, side),
                    done: series.turns[side].done,
                });
            }
            "series" => {
                return Ok(CoachReply {
                    text: state(&series, side, now),
                    done: series.turns[side].done,
                });
            }
            "series_game" => self.coach_game(&series, side, &args(given)?)?,
            "scout" => self.scout_meeting(&series, side, args(given)?)?,
            "cards" => search(&series.settings, &args(given)?)?,
            "write_notebook" => {
                let text = notebook(given)?;
                self.coach_change(token, now, |s, side| {
                    s.sides[side].notebook = text;
                    Ok(())
                })?;
                "Your notebook is saved.".into()
            }
            "save_draft" | "submit_pick" | "submit_brief" => {
                let submit = tool != "save_draft";
                if submit && tool != submit_tool(series.stage) {
                    return bad(format!(
                        "this stage is finished with `{}`",
                        submit_tool(series.stage)
                    ));
                }
                done = submit;
                match series.stage {
                    SeriesStage::Pick => self.coach_pick(token, now, args(given)?, submit)?,
                    _ => self.coach_response(token, now, args(given)?, submit)?,
                }
            }
            _ => return Err(Error::NotFound(format!("a coach has no tool {tool:?}"))),
        };
        if done {
            self.series_changes.send_modify(|v| *v += 1);
        } else if series.turns[side].done {
            text.push_str("\n\nYou have submitted: your work in this stage is done.");
            done = true;
        } else {
            let _ = write!(text, "\n\n{}", time_left(&series, side, now));
        }
        Ok(CoachReply { text, done })
    }

    fn coach_pick(&self, token: &str, now: u64, pick: Pick, submit: bool) -> Result<String> {
        self.coach_change(token, now, |s, side| {
            let settings = s.settings.clone();
            let excluded = self.series_excluded(&s.sides);
            let slot = &mut s.round_mut().slots[side];
            let config =
                board::check(&pick, &settings, &excluded, slot.seed).map_err(Error::BadRequest)?;
            let shown = board::show(&config).map_err(Error::BadRequest)?;
            let outline = outline(&config, &shown);
            if !submit {
                slot.draft = Some(pick);
                return Ok(format!(
                    "Draft saved. As it stands this would be played:\n{outline}"
                ));
            }
            if pick.brief.trim().is_empty() {
                return bad("give your player a brief");
            }
            slot.board = Some(super::Board {
                config,
                dealt: false,
                brief: Some(pick.brief),
                reason: Some(pick.reason),
            });
            s.turns[side].done = true;
            Ok(format!("Your pick is in. You are done for now.\n{outline}"))
        })
    }

    fn coach_response(
        &self,
        token: &str,
        now: u64,
        response: Response,
        submit: bool,
    ) -> Result<String> {
        board::check_words(&response.brief, &response.reason).map_err(Error::BadRequest)?;
        if response.brief.trim().is_empty() {
            return bad("the brief is empty");
        }
        self.coach_change(token, now, |s, side| {
            let slot = &mut s.round_mut().slots[other(side)];
            if !submit {
                slot.response_draft = Some(response);
                return Ok("Draft saved.".into());
            }
            slot.response = Some(response);
            s.turns[side].done = true;
            Ok("Your brief is in. You are done for now.".into())
        })
    }

    /// One finished game of the series: how it went, and `side`'s own words about it.
    pub(super) fn coach_game(&self, series: &Series, side: Side, ask: &GameArgs) -> Result<String> {
        let found = (series.rounds.iter())
            .flat_map(|r| r.slots.iter().enumerate())
            .find(|(_, slot)| slot.settled && slot.games.last() == Some(&ask.game));
        let Some((picker, slot)) = found else {
            return bad(format!(
                "{:?} is not a finished game of this series; `series` lists them",
                ask.game
            ));
        };
        let report = self.hub.report(&ask.game)?;
        let seat = if picker == side { 1 } else { 0 };
        let mut out = format!(
            "{}: {} went first, {} second.",
            ask.game, report.names[0], report.names[1]
        );
        if let (Some(b), Some(o)) = (&slot.board, &slot.outcome) {
            if let Ok(shown) = board::show(&b.config) {
                let _ = write!(out, "\n{}", outline(&b.config, &shown));
            }
            let result = match o.points[side] {
                2 => "won",
                1 => "tied",
                _ => "lost",
            };
            let _ = write!(
                out,
                "\nYour player {result} {}-{} ({}).",
                o.vp[side],
                o.vp[other(side)],
                o.reason
            );
        }
        decks(&mut out, &report);
        if slot.games.len() > 1 {
            out.push_str("\nAn earlier game on it was broken off and played again.");
        }
        let own = [
            ("Your brief", slot.brief(picker, side)),
            ("Your player's debrief", slot.debriefs[side].as_deref()),
        ];
        for (what, text) in own {
            if let Some(text) = text {
                let _ = write!(out, "\n\n## {what}\n\n{text}");
            }
        }
        let notes = self.player_notes(&ask.game, seat)?;
        if !notes.is_empty() {
            let _ = write!(out, "\n\n## Your player's notes as it played\n\n{notes}");
        }
        if ask.log {
            log(&mut out, &report);
        }
        Ok(out)
    }

    /// The plans and judgements `seat`'s player wrote down, each as it changed.
    fn player_notes(&self, game: &str, seat: u8) -> Result<String> {
        let mut out = String::new();
        let mut last: std::collections::HashMap<String, String> = Default::default();
        let mut after = 0;
        loop {
            let page = self.db.transcript(game, after, true)?;
            for entry in page.entries.iter().filter(|e| e.seat == seat) {
                let what = match entry.activity.kind {
                    TranscriptKind::Plan => "Plan",
                    TranscriptKind::Read => "Read",
                    TranscriptKind::Standing => "Standing",
                    _ => continue,
                };
                let text = entry.activity.text.trim();
                if last.insert(what.into(), text.into()).as_deref() != Some(text) {
                    let _ = writeln!(out, "- {what}: {text}");
                }
            }
            if !page.more || out.len() > MAX_NOTES {
                break;
            }
            after = page.next;
        }
        Ok(cut(&out, MAX_NOTES).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_words() {
        assert_eq!(time(600), "10 minutes");
        assert_eq!(time(60), "1 minute");
        assert_eq!(time(45), "45 seconds");
        assert_eq!(time(90), "1:30");
    }
}
