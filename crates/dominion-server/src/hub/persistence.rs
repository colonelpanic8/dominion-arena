//! Snapshot publication, recovery and validation of the secondary event stream.
use super::*;

#[derive(Serialize)]
struct SavedRef<'a> {
    table: &'a Table,
    tokens: &'a [String],
    meta: &'a Meta,
}

#[derive(Deserialize)]
struct Saved {
    table: Table,
    tokens: Vec<String>,
    #[serde(default)]
    meta: SavedMeta,
}

pub(super) fn load(path: &Path, stem: &str) -> Result<(Table, Vec<String>, Meta), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    decode(&bytes, stem)
}

pub(super) fn decode(bytes: &[u8], stem: &str) -> Result<(Table, Vec<String>, Meta), String> {
    let saved: Saved = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let saved = (saved.table, saved.tokens, saved.meta.into_meta());
    let (table, tokens, mut meta) = saved;
    if table.id() != stem {
        return Err(format!("holds game {}, not {stem}", table.id()));
    }
    let seats = table.names().len();
    if tokens.len() != seats {
        return Err(format!(
            "has {} seat tokens for {seats} seats",
            tokens.len()
        ));
    }
    meta.owners.resize(seats, None);
    meta.agents.resize(seats, false);
    Ok((table, tokens, meta))
}

/// Where game `table`'s stream stands on disk in state directory `dir` (or its
/// `expired/`), checked against the table.
///
/// The stream is kept in step with the table's snapshot by [`Hub::commit`]: whenever the
/// server stopped, the stream's first [`Table::written`] events are the table's, and
/// anything after them is cut off by the next write. A stream whose header says it was
/// `reconstructed` is no recording's: it is checked as a whole ([`check_reconstructed`])
/// whatever the table's recording says, and never written to.
pub(crate) fn stream_state(dir: &Path, table: &Table) -> Result<Stream, StreamError> {
    let file = crate::store::stream_file(dir, table.id());
    if let Some((path, encoding)) = &file {
        let at = |e: String| format!("{}: {e}", path.display());
        let bytes = fs::read(path).map_err(|e| StreamError::Reconstructed(at(e.to_string())))?;
        if recording::read(*encoding, &bytes, Some(0))
            .is_ok_and(|r| r.header.reconstructed.is_some())
        {
            return check_reconstructed(*encoding, &bytes, table)
                .map(|_| Stream::Reconstructed(*encoding, bytes.len() as u64))
                .map_err(|e| match e {
                    Unfit::Stale(e) => StreamError::Stale(at(e)),
                    Unfit::Broken(e) => StreamError::Reconstructed(at(e)),
                });
        }
    }
    recorded_state(file, table).map_err(StreamError::Recorded)
}

/// [`stream_state`] of a stream the table recorded, in `file` if it has one.
pub(crate) fn recorded_state(
    file: Option<(PathBuf, Encoding)>,
    table: &Table,
) -> Result<Stream, String> {
    recorded_events(file, table).map(|(state, _)| state)
}

pub(super) fn recorded_events(
    file: Option<(PathBuf, Encoding)>,
    table: &Table,
) -> Result<(Stream, Vec<dominion_protocol::events::Event>), String> {
    if let Some(why) = table.recording_stopped() {
        return Err(format!("its recording stopped: {why}"));
    }
    let Some(written) = table.written() else {
        return Ok((Stream::Off, vec![]));
    };
    let Some((path, encoding)) = file else {
        return match written {
            0 => Ok((Stream::New, vec![])),
            _ => Err(format!("its event stream, of {written} events, is missing")),
        };
    };
    let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let read = recording::read(encoding, &bytes, Some(written as usize))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if read.header.game.as_deref() != Some(table.id()) {
        return Err(format!("{} is not its stream", path.display()));
    }
    let len = read.len_of(written as usize).ok_or_else(|| {
        format!(
            "{} holds {} of the {written} events written",
            path.display(),
            read.events.len()
        )
    })?;
    // Its events and those still to write must be the stream the table recorded.
    if !folds_to(read.events.iter().chain(table.unwritten()), table) {
        return Err(format!(
            "{}'s first {written} events are not the game's",
            path.display()
        ));
    }
    Ok((Stream::File(encoding, len as u64), read.events))
}

/// Whether `events` are a whole stream that folds to the table `table` recorded.
fn folds_to<'a>(
    events: impl Iterator<Item = &'a dominion_protocol::events::Event>,
    table: &Table,
) -> bool {
    let mut folded = dominion_protocol::events::Table::default();
    for event in events {
        if folded.apply(event).is_err() {
            return false;
        }
    }
    table.recorded_table() == Some(&folded)
}

/// Stops recording `table`'s stream at load, for `why`, and marks its file, if any,
/// incomplete. Its snapshot says so from its next change; until then loading it again
/// finds the same.
pub(super) fn stop_stream(store: &Store, table: &mut Table, why: &str) {
    table.stop_recording(why);
    if let Err(e) = store.mark_incomplete(table.id()) {
        eprintln!(
            "dominion: marking game {}'s stream incomplete: {e}",
            table.id()
        );
    }
}

/// The snapshot of `table`: when its recording state can't be written, without it (its
/// recording stops), so that recording never keeps a game from being saved.
fn snapshot(table: &mut Table, tokens: &[String], meta: &Meta) -> Result<Vec<u8>, String> {
    #[cfg(test)]
    let _serialize = crate::blocking::cost::Timer::start(|c| &mut c.serialize);
    let write = |table: &Table| {
        serde_json::to_vec(&SavedRef {
            table,
            tokens,
            meta,
        })
    };
    match write(table) {
        Ok(bytes) => Ok(bytes),
        Err(e) if table.records() => {
            eprintln!(
                "dominion: game {}'s recording can't be saved, so it stops: {e}",
                table.id()
            );
            table.stop_recording(format!("its recording can't be saved: {e}"));
            write(table).map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Checks that `bytes` are exactly the stream `table` recorded: its header, every event in
/// order and nothing after them, folding to the table its recorder keeps.
pub(super) fn check_stream(encoding: Encoding, bytes: &[u8], table: &Table) -> Result<(), String> {
    let read = recording::read(encoding, bytes, None)?;
    if read.header.game.as_deref() != Some(table.id()) {
        return Err("its header names another game".into());
    }
    let n = read.events.len();
    if Some(n as u64) != table.recorded() || read.len_of(n) != Some(bytes.len()) {
        return Err(format!(
            "it holds {n} events in {} bytes, not the {:?} recorded",
            bytes.len(),
            table.recorded()
        ));
    }
    if !folds_to(read.events.iter(), table) {
        return Err("its events are not the game's".into());
    }
    Ok(())
}

/// Checks that `bytes` are a whole stream `dominion games backfill` rebuilt for `table` as
/// it stands: its header says so, names the game and the history it was built from, which
/// is exactly the table's ([`Table::history`]: its answers and undos), every event folds in
/// order with nothing after them, its setup has the game's seats and seed, and it ends as
/// the game stands (its `game-end` the game's outcome, or none while the game is in
/// progress). The backfill checked it against the game event for event, and a game is
/// determined by its config and answers, so this needs no engine: it holds the file to
/// being that stream still. A stream of another history is [`Unfit::Stale`].
pub(super) fn check_reconstructed(
    encoding: Encoding,
    bytes: &[u8],
    table: &Table,
) -> Result<Vec<dominion_protocol::events::Event>, Unfit> {
    use dominion_protocol::events::What;
    let read = recording::read(encoding, bytes, None).map_err(Unfit::Broken)?;
    if read.header.game.as_deref() != Some(table.id()) {
        return Err(Unfit::Broken("its header names another game".into()));
    }
    let Some(reconstructed) = &read.header.reconstructed else {
        return Err(Unfit::Broken(
            "its header doesn't say it was reconstructed".into(),
        ));
    };
    let history = table.history();
    match &reconstructed.history {
        None => {
            return Err(Unfit::Stale(
                "its header doesn't say which history of the game it was built from".into(),
            ));
        }
        Some(built) if *built != history => {
            let counts = |h: &History| {
                format!(
                    "{} after {}",
                    dominion_engine::amount(h.answers as i64, "answer", "answers"),
                    dominion_engine::amount(h.undos as i64, "undo", "undos"),
                )
            };
            return Err(Unfit::Stale(match counts(built) == counts(&history) {
                true => format!(
                    "it was built from {}, as many as the game has, but other ones",
                    counts(built)
                ),
                false => format!(
                    "it was built from {}, and the game now has {}",
                    counts(built),
                    counts(&history)
                ),
            }));
        }
        Some(_) => {}
    }
    let broken = |why: &str| Err(Unfit::Broken(why.into()));
    if read.len_of(read.events.len()) != Some(bytes.len()) {
        return broken("its last record is cut short");
    }
    let mut folded = dominion_protocol::events::Table::default();
    for event in &read.events {
        folded
            .apply(event)
            .map_err(|e| Unfit::Broken(format!("event {}: {e}", event.seq)))?;
    }
    let config = table.game().config();
    match read.events.first().map(|e| &e.what) {
        Some(What::Setup(setup))
            if setup.seats == table.names()
                && setup.config.as_ref().and_then(|c| c.seed) == Some(config.seed) => {}
        _ => return broken("its setup is not the game's"),
    }
    let end = match read.events.last().map(|e| &e.what) {
        Some(What::GameEnd(end)) => Some(end),
        _ => None,
    };
    let same = match (table.game().outcome(), end) {
        (None, None) => true,
        (Some(o), Some(end)) => {
            (end.reason == "resigned") == (o.reason == dominion_engine::EndReason::Resigned)
                && end.result.len() == o.scores.len()
                && end.result.iter().all(|r| {
                    let i = r.seat as usize;
                    o.scores.get(i) == Some(&r.vp)
                        && o.turns.get(i) == Some(&r.turns)
                        && o.resigned.contains(&PlayerId(r.seat)) == r.resigned
                })
        }
        _ => false,
    };
    if !same {
        return broken("it doesn't end as the game stands");
    }
    Ok(read.events)
}

impl Hub {
    /// Commits a change to `game`, made with `table` locked: `next`, the table changed
    /// (none: the same table), with `edit` made to its meta given the table it goes with.
    ///
    /// Rename publishes the snapshot. Directory sync must succeed before acknowledging
    /// it or updating the stream, which an undo may replace in its entirety.
    pub(super) fn commit(
        &self,
        game: &Hosted,
        table: &mut Table,
        next: Option<Table>,
        edit: impl FnOnce(&mut Meta, &Table),
    ) -> Result<(), HubError> {
        self.commit_meta(game, table, next, edit, false)
    }

    /// [`Hub::commit`]; with `noted`, an edit to the meta that can't be saved is still made
    /// in memory.
    pub(super) fn commit_meta(
        &self,
        game: &Hosted,
        table: &mut Table,
        mut next: Option<Table>,
        edit: impl FnOnce(&mut Meta, &Table),
        noted: bool,
    ) -> Result<(), HubError> {
        game.require_durable(table)?;
        let mut meta = lock(&game.meta);
        let mut edited = meta.clone();
        let target = next.as_mut().unwrap_or(&mut *table);
        edit(&mut edited, target);
        if let Some(store) = &self.store {
            use crate::store::SaveError;
            let bytes = snapshot(target, &game.tokens, &edited).map_err(HubError::Unsaved)?;
            match store.save_snapshot(target.id(), &bytes) {
                Ok(()) => {}
                Err(SaveError::Before(e)) => {
                    if noted {
                        *meta = edited;
                    }
                    return Err(HubError::Unsaved(e.to_string()));
                }
                Err(SaveError::Published(e)) => {
                    eprintln!(
                        "dominion: game {} published but not synced: {e}",
                        target.id()
                    );
                    game.pending_sync.store(true, Ordering::Release);
                }
            }
        }
        *meta = edited;
        drop(meta);
        if let Some(next) = next {
            *table = next;
            game.running.store(!table.is_over(), Ordering::Relaxed);
        }
        game.changed.store(now_ms(), Ordering::Relaxed);
        if game.pending_sync.load(Ordering::Acquire) {
            game.version.send_modify(|v| *v += 1);
            return Err(HubError::Indeterminate(table.id().into()));
        }
        self.write_events(game, table);
        Ok(())
    }

    /// Re-publish the complete snapshot before touching its stream. A failed
    /// fsync may have discarded dirty data, so syncing the directory alone is
    /// insufficient after an I/O error.
    pub fn retry_snapshots(&self) {
        let Some(store) = &self.store else { return };
        let pending: Vec<_> = lock(&self.index)
            .games
            .values()
            .filter(|g| g.pending_sync.load(Ordering::Acquire))
            .cloned()
            .collect();
        for game in pending {
            let mut table = lock(&game.table);
            if !game.pending_sync.load(Ordering::Acquire) {
                continue;
            }
            let bytes = snapshot(&mut table, &game.tokens, &lock(&game.meta));
            if let Err(e) = bytes.and_then(|b| {
                store
                    .save_snapshot(table.id(), &b)
                    .map_err(|e| e.to_string())
            }) {
                eprintln!("dominion: retrying snapshot of {}: {e}", table.id());
                continue;
            }
            self.write_events(&game, &mut table);
            game.pending_sync.store(false, Ordering::Release);
            game.since.store(now_ms(), Ordering::Relaxed);
            game.version.send_modify(|v| *v += 1);
            let ended = self.end_record(&game, &table);
            drop(table);
            self.ended(ended);
        }
    }

    /// Writes the events `table` recorded since its last snapshot to its stream.
    ///
    /// The snapshot has gone first and carries those events ([`Table::unwritten`]); they
    /// are marked written only once the stream holding them is synced. So however the
    /// server stops, the stream on disk holds at least the events the last snapshot says
    /// were written, and they are the snapshot's: [`stream_state`] cuts it back to them,
    /// and the snapshot's unwritten events follow at the next write. After an undo the
    /// table's unwritten events are its whole stream again, which replaces the file. A
    /// write that fails is tried again with the next; after [`STREAM_FAILURES`] running,
    /// or once the table's recording has stopped, the stream stops for good: the file is
    /// marked incomplete and nothing more is written.
    fn write_events(&self, game: &Hosted, table: &mut Table) {
        let Some(store) = &self.store else {
            table.mark_written();
            return;
        };
        let mut stream = lock(&game.stream);
        if let Stream::Reconstructed(..) = stream.at {
            if stream.built.as_ref() == Some(&table.history()) {
                return;
            }
            // Undone: the file is no longer the game's history. It is never written to;
            // set aside, it leaves the game unrecorded, for a backfill to write afresh once
            // the game is over again. Until it is, a restart finds it stale.
            stream.at = Stream::Off;
            stream.built = None;
            if let Err(e) = store.mark_stale(table.id()) {
                eprintln!(
                    "dominion: setting game {}'s stale reconstructed stream aside: {e}",
                    table.id()
                );
            }
        }
        if let Some(why) = table.recording_stopped() {
            if stream.at != Stream::Off {
                eprintln!("dominion: game {}'s recording stopped: {why}", table.id());
                stream.at = Stream::Off;
                if let Err(e) = store.mark_incomplete(table.id()) {
                    eprintln!(
                        "dominion: marking game {}'s stream incomplete: {e}",
                        table.id()
                    );
                }
            }
            return;
        }
        if table.unwritten().is_empty() {
            return;
        }
        let (encoding, len) = match stream.at {
            Stream::Off | Stream::Reconstructed(..) => {
                table.mark_written();
                return;
            }
            Stream::New => (*lock(&self.encoding), 0),
            Stream::File(encoding, len) => (encoding, len),
        };
        match store.write_stream(table.id(), encoding, len, table.unwritten()) {
            Ok(len) => {
                stream.at = Stream::File(encoding, len);
                stream.failures = 0;
                table.mark_written();
            }
            Err(e) => {
                stream.failures += 1;
                eprintln!("dominion: writing game {}'s events: {e}", table.id());
                if stream.failures < STREAM_FAILURES {
                    return;
                }
                drop(stream);
                table.stop_recording(format!(
                    "its stream couldn't be written {STREAM_FAILURES} times running: {e}"
                ));
                let meta = lock(&game.meta);
                let saved = snapshot(table, &game.tokens, &meta)
                    .and_then(|b| store.save_bytes(table.id(), &b).map_err(|e| e.to_string()));
                if let Err(e) = saved {
                    eprintln!("dominion: saving game {}: {e}", table.id());
                }
                drop(meta);
                self.write_events(game, table);
            }
        }
    }
}
