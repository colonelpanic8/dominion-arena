//! The tools a coach is offered, as its model sees them. [`Arena::coach_tool`] runs them.
//!
//! [`Arena::coach_tool`]: crate::arena::Arena::coach_tool

use dominion_protocol::series::SeriesStage;
use serde_json::{Value, json};

/// Every coach's tool, of any stage.
pub(crate) const TOOLS: [&str; 10] = [
    "series",
    "series_game",
    "scout",
    "cards",
    "write_notebook",
    "save_draft",
    "submit_pick",
    "submit_brief",
    "watch",
    "finish",
];

/// The tool that turns in the work of `stage`.
pub(crate) fn submit(stage: SeriesStage) -> &'static str {
    match stage {
        SeriesStage::Pick => "submit_pick",
        SeriesStage::Respond => "submit_brief",
        // Between its picks a coach has nothing to turn in.
        _ => "finish",
    }
}

/// The tools a coach has between its picks, while games are played.
fn between_picks(tools: &mut Vec<Value>) {
    let set = |tools: &mut Vec<Value>, name: &str, to: Value| {
        if let Some(tool) = tools.iter_mut().find(|t| t["name"] == name) {
            tool["description"] = to;
        }
    };
    set(
        tools,
        "series",
        json!(
            "Where things stand: the games being played, the score, your next pick, the finished games, your notebook and your plan."
        ),
    );
    set(
        tools,
        "save_draft",
        json!(
            "Plan the kingdom of your next pick. It is checked as a pick is, and it is your draft when that pick begins."
        ),
    );
    tools.push(json!({"type": "function", "name": "watch",
        "description": "A game being played: the score, both decks and the log so far. Without `game`, the games you can watch.",
        "parameters": {"type": "object", "additionalProperties": false, "required": [], "properties": {
            "game": {"type": "string", "description": "The game's id."},
            "from_turn": {"type": "integer", "minimum": 1, "description": "Only the log from this turn on, such as the first you haven't read."},
        }}}));
    tools.push(json!({"type": "function", "name": "finish",
        "description": "End this session: you have nothing more to do now. You are woken when one of your player's games ends.",
        "parameters": {"type": "object", "additionalProperties": false, "required": [], "properties": {
            "wake_in_minutes": {"type": "integer", "minimum": 1, "maximum": 60, "description": "Be woken after this long too, if the games are still going on."},
        }}}));
}

/// The tools offered in `stage`, as function definitions: `name`, `description` and the
/// JSON schema of their `parameters`.
pub(crate) fn tools(stage: SeriesStage, round_robin: bool) -> Vec<Value> {
    let object = |properties: Value, required: Value| json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false});
    let tool = |name: &str, description: &str, parameters: Value| json!({"type": "function", "name": name, "description": description, "parameters": parameters});
    let names = |description: &str| json!({"type": "array", "items": {"type": "string"}, "description": description});
    let brief = json!({"type": "string", "description": "What your player is told before the game: the whole plan, in your own words."});
    let reason = json!({"type": "string", "description": "Your thinking in a sentence or two, for people following the series. Your opponent never sees it."});
    let (work, required, submit, what) = match stage {
        SeriesStage::Pick | SeriesStage::Play => (
            json!({
                "kingdom": names("Exactly 10 Kingdom piles, by name."),
                "landscapes": names("Up to 2 Events, Landmarks, Projects, Ways and Traits, and an Ally or a Prophecy if the kingdom needs one."),
                "colonies": {"type": "boolean", "description": "Play with Platinum and Colony. Left out, the kingdom decides at random."},
                "shelters": {"type": "boolean", "description": "Play with Shelters. Left out, the kingdom decides at random."},
                "setup": {"type": "object", "additionalProperties": {"type": "array", "items": {"type": "string"}},
                    "description": "The cards a card is set up with, by its name, such as {\"Young Witch\": [\"Moat\"]}. Left out, they are dealt at random."},
                "opening": names("The whole starting deck in the order it is drawn, the same for both players. Left out, it is shuffled."),
                "brief": brief,
                "reason": reason,
            }),
            json!(["kingdom", "brief", "reason"]),
            "submit_pick",
            "pick",
        ),
        _ => (
            json!({"brief": brief, "reason": reason}),
            json!(["brief", "reason"]),
            "submit_brief",
            "brief",
        ),
    };
    let mut tools = vec![
        tool(
            "series",
            "Where the series stands: your task and time left, the score, the finished games, your notebook and your draft.",
            object(json!({}), json!([])),
        ),
        tool(
            "series_game",
            "One finished game of this series: its board, result, final decks and log, and your own side's brief, player's notes and debrief.",
            object(
                json!({
                    "game": {"type": "string", "description": "The game's id, as `series` lists it."},
                    "log": {"type": "boolean", "description": "Include the whole log (default true)."},
                }),
                json!(["game"]),
            ),
        ),
        tool(
            "cards",
            "Card text. Give `names` for particular cards, or search what may be picked by any of the others together.",
            object(
                json!({
                    "names": names("Cards and landscapes, by exact name."),
                    "set": {"type": "string", "description": "A set, such as Prosperity."},
                    "type": {"type": "string", "description": "A type, such as Attack, Duration or Event."},
                    "text": {"type": "string", "description": "Words the name or text contains."},
                    "cost": {"type": "integer", "description": "The cost in coins."},
                }),
                json!([]),
            ),
        ),
        tool(
            "write_notebook",
            "Replace your notebook, the only thing you keep from one stage to the next.",
            object(json!({"text": {"type": "string"}}), json!(["text"])),
        ),
        tool(
            "save_draft",
            &format!(
                "Save an unfinished {what}. It is checked as a submission is, and it is what counts if your time runs out."
            ),
            object(
                work.clone(),
                match stage {
                    SeriesStage::Pick | SeriesStage::Play => json!(["kingdom"]),
                    _ => json!(["brief"]),
                },
            ),
        ),
        tool(
            submit,
            &format!("Turn in your {what}. It is final, and your work in this stage ends with it."),
            object(work, required),
        ),
    ];
    if stage == SeriesStage::Play {
        tools.pop();
        between_picks(&mut tools);
    }
    if round_robin {
        tools.push(tool(
            "scout",
            "Round-robin standings and games from completed event rounds. Defaults to your current opponent's games, newest rounds first. Give a game id for its kingdom, opening, result, final decks and log. No private coaching or player notes.",
            object(json!({
                "contestant": {"type": "integer", "minimum": 0, "description": "Contestant number in the standings (not rank). 0 for the whole field."},
                "round": {"type": "integer", "minimum": 1, "description": "Only this earlier event round."},
                "offset": {"type": "integer", "minimum": 0, "description": "How many matching games to skip."},
                "game": {"type": "string", "description": "A game id from the list. Use on its own or with log."},
                "log": {"type": "boolean", "description": "Include the full log of the requested game (default true)."}
            }), json!([])),
        ));
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_stage_offers_its_own_way_to_submit() {
        for (stage, submit) in [
            (SeriesStage::Pick, "submit_pick"),
            (SeriesStage::Respond, "submit_brief"),
            (SeriesStage::Play, "finish"),
        ] {
            let offered = tools(stage, true);
            assert!(offered.iter().any(|t| t["name"] == "scout"));
            assert!(!tools(stage, false).iter().any(|t| t["name"] == "scout"));
            let names: Vec<&str> = offered.iter().filter_map(|t| t["name"].as_str()).collect();
            assert!(names.iter().all(|n| TOOLS.contains(n)));
            let submits: Vec<&&str> = (names.iter())
                .filter(|n| n.starts_with("submit") || **n == "finish")
                .collect();
            assert_eq!(submits, [&submit]);
        }
    }
}
