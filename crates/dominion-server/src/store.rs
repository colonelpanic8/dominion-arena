//! The state directory: one `<game id>.json` per game, rewritten whole and atomically
//! after every change, and beside it the game's recorded event stream,
//! `<game id>.events.<jsonl|cbor>` ([`dominion_agent::recording`]), appended to. The
//! accounts' database lies beside them (`arena::db`). Games the server stops hosting are
//! moved to `expired/`, never deleted, and are still read from there to be looked at.

use dominion_agent::recording::{self, Encoding};
use dominion_protocol::events::Event;
use serde::Serialize;
use std::fs;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The subdirectory of the state directory holding games no longer hosted.
pub const EXPIRED: &str = "expired";

/// Reserve the last range of exact JavaScript integers for immutable views.
pub(crate) const ARCHIVED_VERSION: u64 = (1 << 53) - 1;
const CHANGE_BITS: u32 = 32;

/// A published snapshot must remain the live position even when its durability is unknown.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SaveError {
    #[error("{0}")]
    Before(#[from] io::Error),
    #[error("directory sync after rename: {0}")]
    Published(io::Error),
}

pub struct Store {
    dir: PathBuf,
    /// Held locked while the directory is in use, so two servers never share it.
    _lock: fs::File,
    /// Whether the directory and the games' snapshots are readable by its group.
    shared: bool,
    /// Test hooks: how many of the next snapshot and stream writes fail.
    #[cfg(test)]
    pub(crate) pause_save: std::sync::Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            std::sync::mpsc::Receiver<()>,
        )>,
    >,
    #[cfg(test)]
    pub(crate) fail_saves: std::sync::atomic::AtomicU32,
    #[cfg(test)]
    pub(crate) fail_syncs: std::sync::atomic::AtomicU32,
    #[cfg(test)]
    pub(crate) fail_streams: std::sync::atomic::AtomicU32,
}

/// Takes one of the failures a test hook has waiting.
#[cfg(test)]
fn injected(count: &std::sync::atomic::AtomicU32) -> io::Result<()> {
    use std::sync::atomic::Ordering;
    match count.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)) {
        Ok(_) => Err(io::Error::other("a write failure injected for a test")),
        Err(_) => Ok(()),
    }
}

impl Store {
    pub fn open(dir: &Path) -> io::Result<Store> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(dir)?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(".lock"))?;
        // The lock belongs to the open file, which a child process being spawned holds
        // until it execs: a lock let go of in this process may stay held for a moment.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(fs::TryLockError::WouldBlock) => {
                    return Err(io::Error::new(
                        io::ErrorKind::ResourceBusy,
                        "another dominion server is using this directory",
                    ));
                }
                Err(fs::TryLockError::Error(e)) => return Err(e),
            }
        }
        // Fail now rather than at the first save.
        let probe = dir.join(".probe.tmp");
        fs::write(&probe, b"")?;
        fs::remove_file(&probe)?;
        Ok(Store {
            dir: dir.to_path_buf(),
            _lock: lock,
            shared: false,
            #[cfg(test)]
            pause_save: Default::default(),
            #[cfg(test)]
            fail_saves: Default::default(),
            #[cfg(test)]
            fail_syncs: Default::default(),
            #[cfg(test)]
            fail_streams: Default::default(),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Reserve a range of change counters for restored games before serving any of
    /// them. The directory lock serializes restarts. Keep JSON integers exact in JS.
    pub(crate) fn next_game_version(&self) -> io::Result<u64> {
        let previous: u64 = match fs::read(self.dir.join(".game-epoch.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                io::Error::new(io::ErrorKind::InvalidData, format!(".game-epoch.json: {e}"))
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        let epoch = previous
            .checked_add(1)
            .filter(|n| *n < ARCHIVED_VERSION >> CHANGE_BITS)
            .ok_or_else(|| io::Error::other("game version epochs exhausted"))?;
        self.save(".game-epoch", &epoch)?;
        Ok(epoch << CHANGE_BITS)
    }

    /// Lets the directory's group read the games' snapshots (the directory 0750, each
    /// `<key>.json` 0640 from its next save): for an external agent that searches the
    /// game it plays. Streams and the accounts' database stay the owner's.
    pub fn share_with_group(&mut self) -> io::Result<()> {
        #[cfg(unix)]
        fs::set_permissions(
            &self.dir,
            std::os::unix::fs::PermissionsExt::from_mode(0o750),
        )?;
        self.shared = true;
        Ok(())
    }

    /// Writes `<key>.json`.
    pub fn save(&self, key: &str, value: &impl Serialize) -> io::Result<()> {
        self.save_bytes(key, &serde_json::to_vec(value)?)
    }

    /// Writes `<key>.json` holding `bytes`, atomically and durably: once it returns, the
    /// new file survives a power loss.
    pub fn save_bytes(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        self.save_snapshot(key, bytes).map_err(|e| match e {
            SaveError::Before(e) | SaveError::Published(e) => e,
        })
    }

    pub(crate) fn save_snapshot(&self, key: &str, bytes: &[u8]) -> Result<(), SaveError> {
        match self.publish(key, bytes) {
            // Recreate and sync both files after a failed directory sync.
            // Even a failure before the second rename leaves the first visible.
            Err(first @ SaveError::Published(_)) => self.publish(key, bytes).map_err(|_| first),
            result => result,
        }
    }

    fn publish(&self, key: &str, bytes: &[u8]) -> Result<(), SaveError> {
        #[cfg(unix)]
        let dir = fs::File::open(&self.dir)?;
        let tmp = self.dir.join(format!(".{key}.json.tmp"));
        let file = private_file(&tmp)?;
        let mut out = BufWriter::new(&file);
        out.write_all(bytes)?;
        out.flush()?;
        drop(out);
        // The creation mode is filtered by the server's umask.
        #[cfg(unix)]
        if self.shared {
            file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o640))?;
        }
        #[cfg(test)]
        {
            let pause = self.pause_save.lock().unwrap().take();
            if let Some((entered, release)) = pause {
                entered.send(()).unwrap();
                release
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .unwrap();
            }
        }
        {
            #[cfg(test)]
            let _sync = crate::blocking::cost::Timer::start(|c| &mut c.sync);
            file.sync_all()?;
        }
        #[cfg(test)]
        injected(&self.fail_saves)?;
        fs::rename(&tmp, self.dir.join(format!("{key}.json")))?;
        #[cfg(unix)]
        {
            #[cfg(test)]
            let _sync = crate::blocking::cost::Timer::start(|c| &mut c.sync);
            #[cfg(test)]
            injected(&self.fail_syncs).map_err(SaveError::Published)?;
            dir.sync_all().map_err(SaveError::Published)?;
        }
        Ok(())
    }

    /// Deletes `<key>.json`. Never used for a game: see [`Store::retire`].
    pub fn remove(&self, key: &str) -> io::Result<()> {
        match fs::remove_file(self.dir.join(format!("{key}.json"))) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Where games the server no longer hosts are kept.
    pub fn expired_dir(&self) -> PathBuf {
        self.dir.join(EXPIRED)
    }

    /// Moves `<key>.json` and its event stream into `expired/`, replacing older copies
    /// there.
    pub fn retire(&self, key: &str) -> io::Result<()> {
        self.retire_snapshot(key)?;
        self.retire_streams(key)
    }

    /// Once the snapshot moves, the hub must stop accepting writes even if the
    /// stream move or directory sync fails.
    pub(crate) fn retire_snapshot(&self, key: &str) -> io::Result<()> {
        let expired = self.expired_dir();
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&expired)?;
        let name = format!("{key}.json");
        fs::rename(self.dir.join(&name), expired.join(name))
    }

    pub(crate) fn retire_streams(&self, key: &str) -> io::Result<()> {
        let expired = self.expired_dir();
        let names = Encoding::ALL.map(|e| format!("{key}{}", e.suffix()));
        let incomplete = Encoding::ALL.map(|e| incomplete_name(key, e));
        let stale = Encoding::ALL.map(|e| stale_name(key, e));
        for name in names.iter().chain(&incomplete).chain(&stale) {
            match fs::rename(self.dir.join(name), expired.join(name)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        sync_dir(&expired)?;
        sync_dir(&self.dir)
    }

    /// Marks game `key`'s stream, here or in `expired/`, as incomplete: renames it to
    /// `<key>.incomplete.events.<jsonl|cbor>`, as it is, so that nothing reads it as the
    /// game's stream or writes to it again. Where it was, if there was one.
    pub fn mark_incomplete(&self, key: &str) -> io::Result<Option<PathBuf>> {
        self.set_aside(key, incomplete_name)
    }

    /// Sets game `key`'s reconstructed stream, here or in `expired/`, aside as stale:
    /// renames it to `<key>.stale.events.<jsonl|cbor>`, as it is (over an older one), so
    /// that nothing reads it as the game's stream and a backfill can write the game's
    /// afresh. For a stream built from a history the game no longer has. Where it was, if
    /// there was one.
    pub fn mark_stale(&self, key: &str) -> io::Result<Option<PathBuf>> {
        self.set_aside(key, stale_name)
    }

    fn set_aside(
        &self,
        key: &str,
        name: fn(&str, Encoding) -> String,
    ) -> io::Result<Option<PathBuf>> {
        let Some((path, encoding)) = self.stream_file(key) else {
            return Ok(None);
        };
        let dir = path.parent().unwrap_or(&self.dir).to_path_buf();
        let to = dir.join(name(key, encoding));
        fs::rename(&path, &to)?;
        sync_dir(&dir)?;
        Ok(Some(to))
    }

    /// Game `key`'s event stream, here or in `expired/`, with its encoding: the first
    /// found.
    pub fn stream_file(&self, key: &str) -> Option<(PathBuf, Encoding)> {
        stream_file(&self.dir, key)
    }

    /// Writes `events` to game `key`'s stream in `encoding`, after its first `len` bytes,
    /// which hold the events before them; whatever followed those (a write cut short) is
    /// dropped. A stream that begins at event 0 replaces the file, atomically. Synced
    /// before it returns. The stream's new length.
    pub fn write_stream(
        &self,
        key: &str,
        encoding: Encoding,
        len: u64,
        events: &[Event],
    ) -> io::Result<u64> {
        #[cfg(test)]
        injected(&self.fail_streams)?;
        let path = self.dir.join(format!("{key}{}", encoding.suffix()));
        if events.first().is_some_and(|e| e.seq == 0) {
            let tmp = self.dir.join(format!(".{key}{}.tmp", encoding.suffix()));
            let file = private_file(&tmp)?;
            let mut out = BufWriter::new(&file);
            encoding.write(&mut out, &recording::header(key))?;
            for event in events {
                encoding.write(&mut out, event)?;
            }
            out.flush()?;
            drop(out);
            file.sync_all()?;
            fs::rename(&tmp, &path)?;
            sync_dir(&self.dir)?;
            return file.metadata().map(|m| m.len());
        }
        let mut file = fs::OpenOptions::new().write(true).open(&path)?;
        file.set_len(len)?;
        file.seek(SeekFrom::Start(len))?;
        let mut out = BufWriter::new(&file);
        for event in events {
            encoding.write(&mut out, event)?;
        }
        out.flush()?;
        drop(out);
        file.sync_data()?;
        file.stream_position()
    }
}

/// Game `key`'s event stream in state directory `dir` or its `expired/`, with its
/// encoding: the first found. Never an incomplete or stale one.
pub fn stream_file(dir: &Path, key: &str) -> Option<(PathBuf, Encoding)> {
    [dir.to_path_buf(), dir.join(EXPIRED)]
        .iter()
        .flat_map(|dir| Encoding::ALL.map(|e| (dir.join(format!("{key}{}", e.suffix())), e)))
        .find(|(path, _)| path.exists())
}

/// The name an incomplete stream is kept under.
fn incomplete_name(key: &str, encoding: Encoding) -> String {
    format!("{key}.incomplete{}", encoding.suffix())
}

/// The name a stale reconstructed stream is kept under.
pub fn stale_name(key: &str, encoding: Encoding) -> String {
    format!("{key}.stale{}", encoding.suffix())
}

/// Makes the entries of `dir` (a rename into it) durable.
pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn private_file(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(path) {
        // An interrupted save may have different permissions and readers.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            fs::remove_file(path)?;
            options.open(path)
        }
        result => result,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::Store;
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &std::path::Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn snapshots_are_the_owners_unless_shared_with_the_group() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("games");
        let mut store = Store::open(&dir).unwrap();
        store.save_bytes("g1", b"{}").unwrap();
        assert_eq!((mode(&dir), mode(&dir.join("g1.json"))), (0o700, 0o600));
        store.share_with_group().unwrap();
        store.save_bytes("g1", b"{}").unwrap();
        assert_eq!((mode(&dir), mode(&dir.join("g1.json"))), (0o750, 0o640));
    }

    #[test]
    fn retrying_a_snapshot_uses_the_current_sharing_policy() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("games");
        let mut store = Store::open(&dir).unwrap();
        let interrupt = |store: &Store| {
            store
                .fail_saves
                .store(1, std::sync::atomic::Ordering::Relaxed);
            assert!(store.save_bytes("g1", b"interrupted").is_err());
            std::fs::File::open(dir.join(".g1.json.tmp")).unwrap()
        };
        let snapshot = dir.join("g1.json");
        interrupt(&store);
        store.share_with_group().unwrap();
        store.save_bytes("g1", b"shared").unwrap();
        assert_eq!(mode(&snapshot), 0o640);

        let previous = interrupt(&store);
        drop(store);
        let store = Store::open(&dir).unwrap();
        store.save_bytes("g1", b"private").unwrap();
        assert_eq!(mode(&snapshot), 0o600);
        assert_eq!(std::io::read_to_string(previous).unwrap(), "interrupted");
    }
}
