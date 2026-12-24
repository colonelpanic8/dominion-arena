//! The settings admins change while the server runs, each a TOML file of its own.

use serde::{Serialize, de::DeserializeOwned};
use std::io::{Error, ErrorKind, Result, Write};
use std::path::Path;

/// What the file at `path` holds; nothing if there is none yet.
pub(super) fn load<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text)
            .map(Some)
            .map_err(|e| Error::other(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Replaces the file at `path`, all or nothing.
pub(super) fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(toml::to_string(value).map_err(Error::other)?.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}
