use super::{Study, remote::Remote};
use crate::{client::CallError, hub::NewGame};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pair {
    pub seed: u64,
    pub player: String,
    pub games: [String; 2],
    /// Half-points for the first plan, in each seat.
    pub points: [u8; 2],
}

pub fn points(report: &Value, seat: usize) -> Option<u8> {
    if !matches!(
        report["reason"].as_str()?,
        "provinces-gone" | "colonies-gone" | "piles-empty"
    ) || report["settled"] != true
        || report["running"] != false
    {
        return None;
    }
    let ranks = |i: usize| {
        let result: dominion_protocol::view::ResultPlayer =
            serde_json::from_value(report["seats"][i]["result"].clone()).ok()?;
        (result.index as usize == i && !result.resigned).then_some(result.rank)
    };
    match (ranks(seat)?, ranks(1 - seat)?) {
        (1, 2) => Some(2),
        (1, 1) => Some(1),
        (2, 1) => Some(0),
        _ => None,
    }
}

pub fn slot(seed: u64, seat: usize) -> String {
    format!("{seed}-{seat}")
}

fn verify(req: &NewGame, report: &Value) -> Result<(), String> {
    let setup = &report["setup"];
    if setup["seed"] != json!(req.seed)
        || setup["kingdom"] != json!(req.kingdom)
        || setup["landscapes"] != json!(req.landscapes)
        || setup["setup"] != json!(req.setup)
        || setup["colonies"] != json!(req.colonies)
        || setup["shelters"] != json!(req.shelters)
        || (0..2).any(|i| {
            report["seats"][i]["name"] != req.names[i]
                || (report["running"] == false
                    && report["seats"][i]["brief"] != json!(req.briefs[i]))
        })
    {
        return Err("Arena game does not match the saved study request".into());
    }
    Ok(())
}

impl<R: Remote> Study<'_, R> {
    async fn create(&mut self, key: &str, mut req: NewGame) -> Result<String, String> {
        let created = format!("created-{key}");
        if self.log.has(&created) {
            return self.log.get(&created);
        }
        let attempt = self.log.count(&format!("rejected-{key}."));
        let intent = format!("creating-{key}.{attempt}");
        let mut found = None;
        if self.log.has(&intent) {
            req = self.log.get(&intent)?;
            let listed = self
                .remote
                .call("list_games", json!({}))
                .await
                .map_err(|e| e.to_string())?;
            let matches: Vec<_> = listed["games"]
                .as_array()
                .ok_or("invalid Arena list")?
                .iter()
                .filter(|g| g["names"] == json!(req.names))
                .collect();
            match matches.as_slice() {
                [game] => {
                    let id = game["game_id"].as_str().ok_or("missing game ID")?;
                    let report = self
                        .remote
                        .call("game_report", json!({"game":id}))
                        .await
                        .map_err(|e| e.to_string())?;
                    verify(&req, &report)?;
                    found = Some(id.to_owned());
                }
                [] if self.confirm_missing.as_deref() == Some(&req.names[0]) => {
                    self.confirm_missing = None;
                }
                [] => {
                    return Err(format!(
                        "uncertain creation for {}. Verify no game was created before resuming with --confirm-missing {}",
                        req.names[0], req.names[0]
                    ));
                }
                _ => return Err("multiple games match the study request".into()),
            }
        } else {
            let tag = rand::random::<u64>();
            req.names = vec![format!("North-{tag:016x}"), format!("South-{tag:016x}")];
            self.log.put(&intent, &req)?;
        }
        let id = if let Some(id) = found {
            id
        } else {
            match self.remote.call("create_game", json!(req)).await {
                Ok(reply) => reply["game_id"]
                    .as_str()
                    .ok_or("uncertain game creation")?
                    .to_owned(),
                Err(CallError::Lost(e)) => {
                    return Err(format!("uncertain creation, resume to reconcile: {e}"));
                }
                Err(CallError::Refused(e)) => {
                    self.log.put(&format!("rejected-{key}.{attempt}"), &e)?;
                    return Err(format!(
                        "Arena refused the game, resume when available: {e}"
                    ));
                }
            }
        };
        self.log.put(&created, &id)?;
        println!("Game {id} — {}", self.game_link(&id));
        Ok(id)
    }

    async fn game(
        &mut self,
        seed: u64,
        seat: usize,
        player: &str,
        briefs: [&str; 2],
    ) -> Result<Value, String> {
        let key = slot(seed, seat);
        let result = format!("report-{key}");
        if self.log.has(&result) {
            return self.log.get(&result);
        }
        let question = "Give three short labeled lines. What plan did you play? Did the opponent signal appear, on what turn, and did you pivot? What other deviation or decisive turn mattered and why?";
        let req = NewGame {
            agents: vec![Some(player.into()); 2],
            seed: Some(seed),
            briefs: vec![Some(briefs[seat].into()), Some(briefs[1 - seat].into())],
            debrief: Some(question.into()),
            ..self.plan.game.clone()
        };
        let id = self.create(&key, req).await?;
        let attempt = self.log.count(&format!("rejected-{key}."));
        let saved: NewGame = self.log.get(&format!("creating-{key}.{attempt}"))?;
        loop {
            let report = self
                .remote
                .call("game_report", json!({"game":id,"wait_s":30}))
                .await
                .map_err(|e| e.to_string())?;
            verify(&saved, &report)?;
            if report["settled"] == true {
                // Fetch the full log once, outside the polling loop's regular payload.
                let report = self
                    .remote
                    .call("game_report", json!({"game":id,"detail":true}))
                    .await
                    .map_err(|e| e.to_string())?;
                verify(&saved, &report)?;
                if report["settled"] != true {
                    continue;
                }
                self.log.put(&result, &report)?;
                return Ok(report);
            }
        }
    }

    pub async fn pair(
        &mut self,
        mut seed: u64,
        player: &str,
        briefs: [&str; 2],
        validation: bool,
    ) -> Result<Pair, String> {
        loop {
            let replacement = format!("replace-{seed}");
            if self.log.has(&replacement) {
                seed = self.log.get(&replacement)?;
                continue;
            }
            let mut pair = Pair {
                seed,
                player: player.into(),
                games: Default::default(),
                points: [0; 2],
            };
            let mut complete = true;
            for seat in 0..2 {
                let key = slot(seed, seat);
                let limit = self.plan.spec.budget.max_games
                    - if validation {
                        0
                    } else {
                        2 * self.plan.validation.len()
                    };
                if !self.log.has(&format!("created-{key}")) && self.log.count("created-") >= limit {
                    return Err("game cap reached, remaining validation games are reserved".into());
                }
                let report = self.game(seed, seat, player, briefs).await?;
                let Some(score) = points(&report, seat) else {
                    complete = false;
                    break;
                };
                pair.points[seat] = score;
                pair.games[seat] = self.log.get(&format!("created-{key}"))?;
            }
            if complete {
                return Ok(pair);
            }
            let replacements = self.log.count("replace-");
            let Some(&next) = self.plan.replacements.get(replacements) else {
                return Err("incomplete pair, no replacement budget".into());
            };
            // Reserve both games of every remaining scheduled pair before replacing a failed one.
            let used = self.log.count("created-");
            let completed = self.log.count("pair-");
            let required =
                2 * (self.plan.exploration.len() + self.plan.validation.len() - completed);
            if used + required > self.plan.spec.budget.max_games {
                return Err("incomplete pair, replacement would consume reserved games".into());
            }
            self.log.put(&replacement, &next)?;
        }
    }

    pub fn digest(&self, pairs: &[Pair]) -> Value {
        let mut games = vec![];
        for pair in pairs {
            for i in 0..2 {
                let report = &self.log.records[&format!("report-{}", slot(pair.seed, i))];
                let mut seats = vec![];
                for s in 0..2 {
                    let seat = &report["seats"][s];
                    seats.push(json!({"result":seat["result"],"deck":seat["deck"],
                        "debrief":seat["debrief"].as_str().map(|t|t.chars().take(800).collect::<String>())}));
                }
                let turns = report["turns"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let highlights: Vec<_> = turns.iter().enumerate()
                    .filter(|(i,_)| *i < 4 || i+4 >= turns.len())
                    .map(|(_,t)|json!({"turn":t["turn"],"player":t["player"],
                        "summary": t["summary"].as_str().map(|s|s.chars().take(300).collect::<String>())}))
                    .collect();
                games.push(json!({"game":pair.games[i],"first_plan_seat":i,"seats":seats,"opening_and_closing_turns":highlights}));
            }
        }
        json!(games)
    }
}
