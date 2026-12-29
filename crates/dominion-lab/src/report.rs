//! Keep the denominator when a policy needs help. Only real endings score.
use crate::{
    Lab,
    model::{Status, Summary},
    spec::{Compare, Inspect},
};
use anyhow::{Result, ensure};
use dominion_engine::PlayerId;
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Write};

#[derive(Default, Serialize)]
struct Group {
    count: usize,
    examples: Vec<usize>,
    error: Option<String>,
}

#[derive(Default)]
struct Scores {
    wins: usize,
    ties: usize,
    losses: usize,
    unknown: usize,
}
impl Scores {
    fn push(&mut self, v: Option<f64>) {
        match v {
            Some(1.) => self.wins += 1,
            Some(0.) => self.losses += 1,
            Some(_) => self.ties += 1,
            None => self.unknown += 1,
        }
    }
    fn report(&self) -> Value {
        let scored = self.wins + self.ties + self.losses;
        let total = (scored + self.unknown) as f64;
        let points = self.wins as f64 + 0.5 * self.ties as f64;
        json!({"wins":self.wins,"ties":self.ties,"losses":self.losses,"unknown":self.unknown,
               "score_bounds":[points/total,(points+self.unknown as f64)/total]})
    }
}

impl Lab {
    pub fn pending(&self, name: &str) -> Result<Value> {
        let plan = self.store.plan(name)?;
        let mut groups = BTreeMap::<(Status, String), Group>::new();
        let mut status = BTreeMap::<Status, usize>::new();
        let mut scores = [Scores::default(), Scores::default()];
        let mut saved = 0;
        let mut answers = 0;
        for i in 0..plan.cases.len() {
            if !self.store.saved(name, i)? {
                for score in &mut scores {
                    score.push(None);
                }
                continue;
            }
            let s = self.store.read(name, i)?.summary;
            saved += 1;
            answers += s.answers;
            *status.entry(s.status).or_default() += 1;
            for (role, score) in scores.iter_mut().enumerate() {
                score.push(s.score(role));
            }
            if s.deciding.is_some() {
                let g = groups.entry((s.status, s.group)).or_default();
                g.count += 1;
                if g.examples.len() < 3 {
                    g.examples.push(i);
                }
                if g.error.is_none() {
                    g.error = s.error;
                }
            }
        }
        let mut groups = groups.into_iter().collect::<Vec<_>>();
        groups.sort_by_key(|(_, g)| std::cmp::Reverse(g.count));
        let count = groups.len();
        let groups=groups.into_iter().take(100).map(|((status,name),g)|json!({
            "status":status,"group":name,"count":g.count,"examples":g.examples,"error":g.error
        })).collect::<Vec<_>>();
        Ok(
            json!({"name":name,"revision":plan.revision,"parent":plan.parent,"total":plan.cases.len(),"saved":saved,
            "complete":saved==plan.cases.len(),"pause_requested": self.store.is_paused(name)?,
            "answers":answers,"statuses":status,"role0":scores[0].report(),"role1":scores[1].report(),"pending_groups":count,"groups":groups}),
        )
    }
    pub fn inspect(&self, s: Inspect) -> Result<Value> {
        let plan = self.store.plan(&s.name)?;
        let i = s.case.unwrap_or(0);
        let row = self.store.read(&s.name, i)?;
        let at = s.at.unwrap_or(row.history.len());
        let table = row.replay(&plan.config, at)?;
        let seat = s
            .seat
            .map(PlayerId)
            .or(table.deciding())
            .unwrap_or(PlayerId(0));
        ensure!(seat.0 < 2, "seat must be 0 or 1");
        let log = s.log.unwrap_or(20);
        ensure!(log <= 500, "log limit is 500");
        let view = table.view_from(seat, table.game().log().len().saturating_sub(log));
        let mut v = json!({"name":s.name,"case":i,"at":at,"answers":row.history.len(),
            "role":row.summary.seat(seat.index()),"seat":seat,"deciding":table.deciding(),
            "turn":view.turn,"hand":view.you.as_ref().map(|p|&p.hand.known),
            "decision":view.decision,"log":view.since_last_decision,
            "recorded_answer":row.history.get(at).filter(|_|table.deciding()==Some(seat))});
        if at == row.history.len() {
            v["status"] = json!(row.summary.status);
            v["group"] = json!(row.summary.group);
            v["error"] = json!(row.summary.error);
        }
        if s.full {
            v["view"] = serde_json::to_value(view)?;
        }
        Ok(v)
    }

    fn summaries(&self, name: &str) -> Result<Vec<Summary>> {
        let plan = self.parent(name)?;
        (0..plan.cases.len())
            .map(|i| Ok(self.store.read(name, i)?.summary))
            .collect()
    }
    pub fn compare(&self, s: Compare) -> Result<Value> {
        let role = s.role.unwrap_or(0) as usize;
        ensure!(role < 2, "role must be 0 or 1");
        let left = self.summaries(&s.left)?;
        let right = self.summaries(&s.right)?;
        ensure!(left.len() == right.len(), "different case counts");
        let mut a = Scores::default();
        let mut b = Scores::default();
        let mut effects = Scores::default();
        let mut lower = 0.;
        let mut upper = 0.;
        let mut margin = 0;
        for (matched, (x, y)) in left.iter().zip(&right).enumerate() {
            ensure!(
                x.pairing == y.pairing,
                "unmatched board, deals, seat order or fork prefix at case {matched}"
            );
            let (xs, ys) = (x.score(role), y.score(role));
            a.push(xs);
            b.push(ys);
            lower += xs.unwrap_or(0.) - ys.unwrap_or(1.);
            upper += xs.unwrap_or(1.) - ys.unwrap_or(0.);
            effects.push(xs.zip(ys).map(|(l, r)| {
                let diff = |row: &Summary| row.vp[row.seat(role)] - row.vp[row.seat(1 - role)];
                margin += diff(x) - diff(y);
                if l == r {
                    0.5
                } else if l > r {
                    1.
                } else {
                    0.
                }
            }));
        }
        let n = left.len() as f64;
        let finished = left.len() - effects.unknown;
        Ok(
            json!({"left":s.left,"right":s.right,"role":role,"matched":left.len(),
            "left_score":a.report(),"right_score":b.report(),"left_better":effects.wins,
            "right_better":effects.losses,"unchanged":effects.ties,"unknown":effects.unknown,
            "left_minus_right_score_bounds":[lower/n,upper/n],
            "mean_vp_margin_change_finished":(finished>0).then(||margin as f64/finished as f64)}),
        )
    }

    pub fn export(
        &self,
        name: &str,
        events: bool,
        answers: bool,
        log: bool,
        mut out: impl Write,
    ) -> Result<()> {
        let plan = self.parent(name)?;
        for i in 0..plan.cases.len() {
            let row = self.store.read(name, i)?;
            let mut v = serde_json::to_value(&row.summary)?;
            v["case"] = json!(i);
            v["role_seats"] = json!([row.summary.seat(0), row.summary.seat(1)]);
            v["role_points"] = json!([row.summary.score(0), row.summary.score(1)]);
            if events || log {
                let table = row.replay(&plan.config, row.history.len())?;
                if events {
                    v["events"] = serde_json::to_value(table.game().log())?;
                }
                if log {
                    v["log"] =
                        serde_json::to_value(table.view_from(PlayerId(0), 0).since_last_decision)?;
                }
            }
            if answers {
                v["history"] = serde_json::to_value(&row.history)?;
            }
            serde_json::to_writer(&mut out, &v)?;
            writeln!(out)?;
        }
        Ok(())
    }
    pub fn plan(&self, name: &str) -> Result<Value> {
        Ok(serde_json::to_value(self.store.plan(name)?)?)
    }
}
impl Lab {
    pub fn timeline(&self, s: crate::spec::Timeline) -> Result<Value> {
        let plan = self.store.plan(&s.name)?;
        let case = s.case.unwrap_or(0);
        let row = self.store.read(&s.name, case)?;
        let from = s.from.unwrap_or(0);
        let count = s.count.unwrap_or(25);
        ensure!(s.seat.is_none_or(|v| v <= 1), "seat must be 0 or 1");
        ensure!((1..=100).contains(&count), "return 1–100 entries");
        let find = s.find.unwrap_or_default().to_lowercase();
        let mut entries = vec![];
        let mut next = None;
        row.observe(&plan.config, row.history.len(), |at, table, answer| {
            let seat = table.deciding().expect("checked just before visiting");
            if at < from || next.is_some() || s.seat.is_some_and(|p| p != seat.0) {
                return Ok(());
            }
            let v = table.view_from(seat, table.game().log().len());
            if s.turn.is_some() && s.turn != v.turn.number {
                return Ok(());
            }
            let d = v.decision.expect("the deciding seat sees the offer");
            let mut choices = vec![];
            for i in answer.indices.iter().flatten() {
                if let Some(o) = d.options.iter().find(|o| o.index == *i) {
                    choices.push(o.label.clone());
                }
            }
            choices.extend(answer.name.clone());
            if !find.is_empty()
                && !choices
                    .iter()
                    .chain(d.source.iter())
                    .chain([&d.prompt])
                    .any(|v| v.to_lowercase().contains(&find))
            {
                return Ok(());
            }
            if entries.len() == count {
                next = Some(at);
                return Ok(());
            }
            entries.push(json!({
                "at":at, "turn":v.turn.number, "active":v.turn.player, "seat":seat,
                "role":row.summary.seat(seat.index()), "prompt":d.prompt,
                "choices":choices, "source":d.source, "purpose":d.purpose
            }));
            Ok(())
        })?;
        Ok(
            json!({"name":s.name,"case":case,"answers":row.history.len(),"entries":entries,"next_from":next}),
        )
    }

    pub fn results(&self, s: crate::spec::Results) -> Result<Value> {
        let plan = self.store.plan(&s.name)?;
        let from = s.from.unwrap_or(0);
        let count = s.count.unwrap_or(20);
        ensure!(
            from < plan.cases.len() && (1..=100).contains(&count),
            "use an existing starting case and count 1–100"
        );
        let end = plan.cases.len().min(from + count);
        let mut entries = vec![];
        for (i, c) in plan.cases.iter().enumerate().take(end).skip(from) {
            let summary = if self.store.saved(&s.name, i)? {
                Some(self.store.read(&s.name, i)?.summary)
            } else {
                None
            };
            entries.push(json!({"case":i,"start":c.start,"result":summary}));
        }
        Ok(
            json!({"name":s.name,"entries":entries,"next_from":(end<plan.cases.len()).then_some(end)}),
        )
    }

    pub fn run_spec(&self, name: &str) -> Result<Value> {
        let mut v = self.plan(name)?;
        v.as_object_mut()
            .expect("plan is an object")
            .remove("cases");
        Ok(v)
    }
}
