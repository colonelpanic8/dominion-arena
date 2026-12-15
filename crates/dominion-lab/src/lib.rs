//! A local two-player simulation laboratory, independent of the Arena server.
mod audit;
mod model;
mod policy;
mod report;
pub mod spec;
mod store;

use anyhow::{Context, Result, ensure};
use model::{Case, Plan, Start};
use serde_json::{Value, json};
use spec::{Fork, MAX_CASES, Resume, Simulate};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use store::Store;

pub use model::{FORMAT, REVISION};

#[derive(Clone)]
pub struct Lab {
    store: Store,
    workers: usize,
    seconds: Option<u64>,
}

impl Lab {
    pub fn new(root: PathBuf, workers: usize, seconds: Option<u64>) -> Result<Self> {
        ensure!((1..=32).contains(&workers), "give 1–32 workers");
        Ok(Self {
            store: Store(root),
            workers,
            seconds,
        })
    }

    pub fn simulate(&self, s: Simulate) -> Result<Value> {
        let count = s.count.unwrap_or(1);
        ensure!(
            (1..=MAX_CASES / (1 + usize::from(s.swap))).contains(&count),
            "expected 1–{MAX_CASES} cases including swaps"
        );
        let mut cases = vec![];
        for i in 0..count {
            let seed = s
                .seed
                .unwrap_or(1)
                .checked_add(i as u64)
                .context("deal seed overflow")?;
            cases.push(Case {
                seed,
                swapped: false,
                start: Start::Initial,
            });
            if s.swap {
                cases.push(Case {
                    seed,
                    swapped: true,
                    start: Start::Initial,
                });
            }
        }
        let plan = Plan::new(s.board.resolve()?, None, s.play, None, cases)?;
        self.start(&s.name, plan)
    }

    fn parent(&self, name: &str) -> Result<Plan> {
        let plan = self.store.plan(name)?;
        for i in 0..plan.cases.len() {
            ensure!(
                self.store.saved(name, i)?,
                "batch incomplete, continue {name} first"
            );
        }
        Ok(plan)
    }

    pub fn resume(&self, s: Resume) -> Result<Value> {
        let parent = self.parent(&s.parent)?;
        let mut cases = parent.cases.clone();
        let mut selected = 0;
        for (i, c) in cases.iter_mut().enumerate() {
            let summary = self.store.read(&s.parent, i)?.summary;
            c.start = if summary.deciding.is_some()
                && s.group.as_ref().is_none_or(|g| g == &summary.group)
            {
                selected += 1;
                Start::Resume(i)
            } else {
                Start::Copy(i)
            };
        }
        ensure!(selected > 0, "no open cases match");
        let plan = Plan::new(
            parent.config.clone(),
            Some((s.parent, &parent)),
            s.play,
            None,
            cases,
        )?;
        self.start(&s.name, plan)
    }

    pub fn fork(&self, s: Fork) -> Result<Value> {
        let parent = self.parent(&s.parent)?;
        ensure!(s.case.is_some() || s.at.is_none(), "at needs a single case");
        let mut targets = std::collections::BTreeMap::new();
        if let Some(wanted) = &s.positions {
            ensure!(
                s.case.is_none() && s.at.is_none() && s.group.is_none(),
                "positions cannot be combined with case, at or group"
            );
            ensure!(!wanted.is_empty(), "positions cannot be empty");
            for p in wanted {
                ensure!(p.case < parent.cases.len(), "unknown case {}", p.case);
                ensure!(
                    targets.insert(p.case, p.at).is_none(),
                    "duplicate case {}",
                    p.case
                );
            }
        }
        ensure!(
            s.sample_seed.is_none() || s.samples.is_some(),
            "sample_seed needs samples"
        );
        let copies = s.samples.unwrap_or(1);
        ensure!(
            (1..=MAX_CASES).contains(&copies),
            "give 1–{MAX_CASES} samples"
        );
        let mut cases = vec![];
        for (i, c) in parent.cases.iter().enumerate() {
            if s.case.is_some_and(|n| n != i) || (!targets.is_empty() && !targets.contains_key(&i))
            {
                continue;
            }
            let summary = self.store.read(&s.parent, i)?.summary;
            if s.group.as_ref().is_some_and(|g| g != &summary.group) {
                continue;
            }
            let at = targets.get(&i).copied().or(s.at).unwrap_or(summary.answers);
            ensure!(
                at <= summary.answers,
                "at exceeds {} answers in case {i}",
                summary.answers
            );
            if at == summary.answers && summary.deciding.is_none() {
                ensure!(s.positions.is_none(), "case {i} already ended at {at}");
                continue;
            }
            ensure!(
                cases.len() + copies <= MAX_CASES,
                "fork exceeds {MAX_CASES} cases"
            );
            for j in 0..copies {
                let sample = if s.samples.is_some() {
                    Some(
                        s.sample_seed
                            .unwrap_or(1)
                            .checked_add(j as u64)
                            .context("sample seed overflow")?,
                    )
                } else {
                    None
                };
                cases.push(Case {
                    seed: c.seed,
                    swapped: c.swapped,
                    start: Start::Fork {
                        case: i,
                        at,
                        sample,
                    },
                });
            }
        }
        ensure!(
            !cases.is_empty(),
            "no open decision matches, use case and at to rewind a finished game"
        );
        let plan = Plan::new(
            parent.config.clone(),
            Some((s.parent, &parent)),
            s.play,
            s.first,
            cases,
        )?;
        self.start(&s.name, plan)
    }

    fn start(&self, name: &str, plan: Plan) -> Result<Value> {
        self.store.create(name, &plan)?;
        self.execute(name, &plan, false)
    }

    pub fn continue_run(&self, name: &str) -> Result<Value> {
        self.execute(name, &self.store.plan(name)?, true)
    }

    fn execute(&self, name: &str, plan: &Plan, resuming: bool) -> Result<Value> {
        let _lock = self.store.lock(name)?;
        if resuming {
            self.store.unpause(name)?;
        }
        let start = Instant::now();
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| -> Result<()> {
            let mut workers = vec![];
            for _ in 0..self.workers.min(plan.cases.len()) {
                workers.push(scope.spawn(|| -> Result<()> {
                    let programs = plan.compile()?;
                    while !self.store.is_paused(name)?
                        && self.seconds.is_none_or(|s| start.elapsed().as_secs() < s)
                    {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(job) = plan.cases.get(i) else {
                            break;
                        };
                        if self.store.saved(name, i)? {
                            continue;
                        }
                        let row = job
                            .run(plan, &programs, |n| {
                                self.store
                                    .read(plan.parent.as_deref().context("missing parent")?, n)
                            })
                            .with_context(|| format!("case {i} in {name}"))?;
                        self.store.save(name, i, &row)?;
                    }
                    Ok(())
                }));
            }
            for worker in workers {
                worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("simulation worker panicked"))??;
            }
            Ok(())
        })?;
        self.pending(name)
    }

    pub fn pause(&self, name: &str) -> Result<Value> {
        self.store.pause(name)?;
        Ok(json!({"name":name,"pause_requested":true,"effective":"between cases"}))
    }
    pub fn list(&self) -> Result<Value> {
        let mut runs = vec![];
        for name in self.store.names()? {
            let plan = self.store.plan(&name)?;
            let saved = std::fs::read_dir(self.store.dir(&name)?)?
                .filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "cbor"))
                .count();
            runs.push(json!({"name":name,"parent":plan.parent,"cases":plan.cases.len(),"saved":saved,"paused":self.store.is_paused(&name)?}));
        }
        Ok(json!({"runs":runs}))
    }
}
