//! Query answers as the acting seat saw them, including any hidden-world forks.
use crate::{
    Lab,
    policy::AuditProgram,
    spec::{Audit, Rewind},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

impl Lab {
    pub fn audit(&self, request: Audit) -> Result<Value> {
        let plan = self.store.plan(&request.name)?;
        let from = request.from.unwrap_or(0);
        let count = request.count.unwrap_or(20);
        ensure!(
            from < plan.cases.len() && (1..=100).contains(&count),
            "use an existing starting case and count 1–100"
        );
        ensure!(request.role.is_none_or(|r| r < 2), "role must be 0 or 1");
        let end = plan.cases.len().min(from + count);
        let query = AuditProgram::compile(&request.when)?;
        let mut answers = 0usize;
        let mut matches = 0usize;
        let mut positions = Vec::new();
        for case in from..end {
            let row = self.store.read(&request.name, case)?;
            let mut history = Default::default();
            let mut first = None;
            row.observe(&plan.config, row.history.len(), |at, table, answer| {
                let seat = table.deciding().context("answer after game end")?;
                let role = row.summary.seat(seat.index());
                if request.role.is_some_and(|r| r as usize != role) {
                    return Ok(());
                }
                answers += 1;
                if query
                    .matches(table, seat, role, answer, &mut history)
                    .with_context(|| format!("audit case {case}, answer {at}"))?
                {
                    first.get_or_insert(at);
                    matches += 1;
                }
                Ok(())
            })?;
            if let Some(at) = first {
                positions.push(Rewind { case, at });
            }
        }
        Ok(
            json!({"name":request.name, "role":request.role, "from":from,
            "cases":end-from,"answers":answers,"matches":matches,
            "matched_cases":positions.len(),"positions":positions,
            "next_from":(end<plan.cases.len()).then_some(end)}),
        )
    }
}
