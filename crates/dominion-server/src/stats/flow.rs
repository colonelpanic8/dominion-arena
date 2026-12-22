use super::{
    Board, EndingKind, GameActivity, PastGame, StatsQuery, actions, classify_ending, is_decided,
    matches_game,
};
use dominion_protocol::{
    events::{CounterName, Event, What, Zone},
    stats::{GameFlow, SeatFlow},
};
use std::collections::HashSet;

/// Supplement public log counts from the validated event stream. Missing prompts
/// (for instance a resignation in the Action phase) are different from $0.
pub(crate) fn enrich(activity: &mut GameActivity, events: &[Event], supply: &HashSet<&str>) {
    let mut indices = vec![0; activity.seats.len()];
    let mut current = None;
    let mut balance = 0;
    for event in events {
        if let What::Turn(t) = &event.what {
            let Some(index) = indices.get_mut(t.player as usize) else {
                return;
            };
            current = Some((t.player, *index));
            *index += 1;
            balance = 0;
            let Some(turn) = activity.seats[t.player as usize].output.get_mut(*index - 1) else {
                return;
            };
            turn.purchased = Some(0);
            turn.net = Some(0);
            turn.supply_gains = Some(0);
        }
        let Some((seat, i)) = current else { continue };
        let t = &mut activity.seats[seat as usize].output[i];
        match &event.what {
            What::Counter(c) if c.counter.name == CounterName::Coins => {
                balance = c.value.max(0) as u32
            }
            What::Ask(a)
                if a.seat == seat && a.kind == "turn" && a.phase.as_deref() == Some("buy") =>
            {
                t.coins = Some(t.coins.unwrap_or(0).max(balance));
            }
            What::Gain(m) if m.player == Some(seat) => {
                if let Zone::Pile(name) = &m.from
                    && supply.contains(name.as_str())
                {
                    *t.supply_gains.get_or_insert(0) += m.cards.len() as u32;
                }
                if let Some(What::Buy { player, card }) = event
                    .by
                    .and_then(|j| events.get(j as usize))
                    .map(|e| &e.what)
                    && *player == seat
                    && m.cards.iter().any(|c| c.name() == Some(card.as_str()))
                {
                    *t.purchased.get_or_insert(0) += 1;
                }
            }
            _ => {}
        }
        if let Some((_, m)) = event.what.as_move() {
            let owned = |zone: &Zone| i32::from(matches!(zone,Zone::Seat(owner,_) if *owner==seat));
            *t.net.get_or_insert(0) += (owned(&m.to) - owned(&m.from)) * m.cards.len() as i32;
        }
    }
}

pub(crate) fn summarize(game: &PastGame, activity: Option<&GameActivity>) -> GameFlow {
    let activity = activity.filter(|a| a.watchable);
    let mut flow = GameFlow::default();
    let mut tags = vec![];
    let end = classify_ending(game);
    match end {
        EndingKind::Province | EndingKind::Colony => tags.push("province"),
        EndingKind::ThreePile => tags.push("piles"),
        EndingKind::Resign => tags.push("resigned"),
        _ => {}
    }
    if let Some(act) = activity {
        for p in &game.players {
            let Some(s) = act.seats.iter().find(|s| s.seat == p.seat) else {
                continue;
            };
            let Some(pattern) = actions::classify(&s.actions_by_turn) else {
                continue;
            };
            flow.seats.push(SeatFlow {
                seat: s.seat,
                pattern,
                actions: s.actions_by_turn.clone(),
                output: s.output.clone(),
                off_turn_gains: s.off_turn_gains,
                first_green: s.first_province_turn,
            });
        }
    }
    if let [a, b] = flow.seats.as_slice()
        && game.players.len() == 2
    {
        flow.matchup = Some(actions::matchup(&a.actions, &b.actions).0);
        if actions::sustained(&a.actions) && actions::sustained(&b.actions) {
            tags.push("duel");
        }
    }
    if flow
        .seats
        .iter()
        .any(|s| s.actions.iter().any(|&a| a >= 15))
    {
        tags.push("mega");
    }
    if flow
        .seats
        .iter()
        .any(|s| s.first_green.is_some_and(|t| t <= 8))
    {
        tags.push("early");
    }
    if flow
        .seats
        .iter()
        .flat_map(|s| &s.output)
        .any(|t| t.gained.len() >= 6)
    {
        tags.push("six-gains");
    }
    if flow
        .seats
        .iter()
        .flat_map(|s| &s.output)
        .any(|t| t.coins.is_some_and(|c| c >= 16))
    {
        tags.push("double");
    }
    if is_decided(end) {
        let mut scores: Vec<_> = game.players.iter().map(|p| p.vp).collect();
        scores.sort_unstable_by(|x, y| y.cmp(x));
        if scores.len() >= 2 && scores[0].abs_diff(scores[1]) <= 3 {
            tags.push("close");
        }
        if let [a, b] = flow.seats.as_slice()
            && let [x, y] = game.players.as_slice()
            && ((x.rank < y.rank
                && a.actions.iter().max() < b.actions.iter().max()
                && b.actions.iter().any(|&v| v >= 6))
                || (y.rank < x.rank
                    && b.actions.iter().max() < a.actions.iter().max()
                    && a.actions.iter().any(|&v| v >= 6)))
        {
            tags.push("engine-punished");
        }
        if let Some(act) = activity
            && let Some(w) = game.players.iter().find(|p| p.rank == 1)
            && game.players.iter().filter(|p| p.rank == 1).count() == 1
        {
            let base = |seat: u8| {
                act.seats
                    .iter()
                    .find(|s| s.seat == seat)
                    .map(|s| s.score() - s.alt_vp())
            };
            if let Some(win) = base(w.seat)
                && game
                    .players
                    .iter()
                    .any(|p| p.rank > 1 && p.vp < w.vp && base(p.seat).is_some_and(|v| v >= win))
            {
                tags.push("alt-vp");
            }
        }
    }
    flow.highlights = tags.into_iter().map(str::to_owned).collect();
    flow
}

pub(crate) fn matches(
    game: &PastGame,
    style: Option<&str>,
    user: Option<&str>,
    model: Option<&str>,
    boards: Option<&StatsQuery>,
) -> bool {
    if let Some(query) = boards
        && !(matches_game(game, query)
            && Board::new(game, &query.cards).is_some_and(|b| b.matches_tags(&query.tags, None)))
    {
        return false;
    }
    let seat = |id| {
        game.players.iter().any(|p| {
            p.seat == id
                && user.is_none_or(|u| {
                    p.account
                        .as_deref()
                        .unwrap_or(&p.name)
                        .eq_ignore_ascii_case(u)
                })
                && model.is_none_or(|m| p.model_key().unwrap_or_default() == m)
        })
    };
    if model.is_some() && !game.players.iter().any(|p| seat(p.seat)) {
        return false;
    }
    let Some(key) = style else { return true };
    game.flow.as_ref().is_some_and(|f| {
        f.highlights.iter().any(|t| t == key)
            || f.matchup.is_some_and(|m| m.key() == key)
            || f.seats
                .iter()
                .any(|s| s.pattern.key() == key && seat(s.seat))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::SeatActivity;
    use dominion_protocol::stats::TurnOutput;
    use serde_json::json;

    #[test]
    fn peak_at_decision_and_direct_purchases_are_distinct_from_bonus_gains() {
        let ask = json!({"type":"ask","seat":0,"kind":"turn","purpose":"turn","phase":"buy","prompt":"","min":1,"max":1,"options":[]});
        let events: Vec<Event> = [
            json!({"type":"turn","player":0,"number":1,"kind":"regular"}),
            json!({"type":"counter","counter":"coins","delta":8,"value":8}),
            ask.clone(),
            json!({"type":"buy","player":0,"card":"Province"}),
            json!({"type":"counter","counter":"coins","delta":-8,"value":0}),
            json!({"by":3,"type":"gain","player":0,"cards":["Province"],"from":"pile/Province","to":"0/discard"}),
            json!({"by":3,"type":"gain","player":0,"cards":["Gold"],"from":"pile/Gold","to":"0/discard"}),
            ask,
            json!({"type":"turn","player":0,"number":2,"kind":"regular"}),
            json!({"type":"counter","counter":"coins","delta":3,"value":3}),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, mut v)| {
            v["seq"] = json!(i);
            serde_json::from_value(v).unwrap()
        })
        .collect();
        let mut act = GameActivity {
            watchable: true,
            seats: vec![SeatActivity {
                output: vec![TurnOutput::default(); 2],
                ..Default::default()
            }],
        };
        enrich(&mut act, &events, &HashSet::from(["Province", "Gold"]));
        let turns = &act.seats[0].output;
        assert_eq!(turns[0].coins, Some(8));
        assert_eq!(turns[0].purchased, Some(1));
        assert_eq!(turns[0].supply_gains, Some(2));
        assert_eq!(turns[0].net, Some(2));
        assert_eq!(turns[1].coins, None);
    }
}
