//! A plan is published before any work. Rows are independent atomic commits.
//! A crashed run needs only the missing rows recomputed.
use crate::model::{FORMAT, Plan, Row};
use anyhow::{Context, Result, ensure};
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use tempfile::{Builder, NamedTempFile};

#[derive(Clone)]
pub struct Store(pub PathBuf);

fn valid(name: &str) -> bool {
    (1..=80).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

impl Store {
    pub fn dir(&self, name: &str) -> Result<PathBuf> {
        ensure!(
            valid(name),
            "use 1–80 ASCII letters, digits, hyphen or underscore for a run name"
        );
        Ok(self.0.join(name))
    }
    pub fn create(&self, name: &str, plan: &Plan) -> Result<()> {
        let dir = self.dir(name)?;
        ensure!(
            !dir.try_exists()?,
            "run {name} exists, use a new name or continue it"
        );
        fs::create_dir_all(&self.0)?;
        let temp = Builder::new().prefix(".creating-").tempdir_in(&self.0)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700))?;
        }
        let mut file = File::create_new(temp.path().join("plan.json"))?;
        serde_json::to_writer_pretty(&mut file, plan)?;
        file.sync_all()?;
        sync_dir(temp.path())?;
        fs::rename(temp.path(), dir).with_context(|| format!("could not publish {name}"))?;
        sync_dir(&self.0)
    }

    pub fn names(&self) -> Result<Vec<String>> {
        if !self.0.try_exists()? {
            return Ok(vec![]);
        }
        let mut names = vec![];
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if valid(&name)
                && entry.file_type()?.is_dir()
                && entry.path().join("plan.json").is_file()
            {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    fn open(&self, name: &str) -> Result<File> {
        File::open(self.dir(name)?.join("plan.json"))
            .with_context(|| format!("cannot open run {name}"))
    }
    pub fn plan(&self, name: &str) -> Result<Plan> {
        let plan: Plan = serde_json::from_reader(BufReader::new(self.open(name)?))?;
        ensure!(
            plan.format == FORMAT,
            "unsupported run format {}",
            plan.format
        );
        Ok(plan)
    }
    pub fn lock(&self, name: &str) -> Result<File> {
        let file = self.open(name)?;
        file.try_lock()
            .with_context(|| format!("run {name} already has a writer"))?;
        Ok(file)
    }
    pub fn is_paused(&self, name: &str) -> Result<bool> {
        Ok(self.dir(name)?.join("pause").try_exists()?)
    }
    pub fn pause(&self, name: &str) -> Result<()> {
        self.open(name)?;
        let dir = self.dir(name)?;
        File::create(dir.join("pause"))?.sync_all()?;
        sync_dir(&dir)
    }
    pub fn unpause(&self, name: &str) -> Result<()> {
        let dir = self.dir(name)?;
        if self.is_paused(name)? {
            fs::remove_file(dir.join("pause"))?;
            sync_dir(&dir)?;
        }
        Ok(())
    }

    fn path(&self, name: &str, n: usize) -> Result<PathBuf> {
        Ok(self.dir(name)?.join(format!("{n}.cbor")))
    }
    pub fn saved(&self, name: &str, n: usize) -> Result<bool> {
        Ok(self.path(name, n)?.try_exists()?)
    }
    pub fn read(&self, name: &str, n: usize) -> Result<Row> {
        let raw = fs::read(self.path(name, n)?)
            .with_context(|| format!("no saved case {n} in {name}"))?;
        Ok(ciborium::from_reader(&*raw)?)
    }
    pub fn save(&self, name: &str, n: usize, row: &Row) -> Result<()> {
        let dir = self.dir(name)?;
        let mut file = NamedTempFile::new_in(&dir)?;
        let mut bytes = Vec::new();
        ciborium::into_writer(row, &mut bytes)?;
        std::io::Write::write_all(file.as_file_mut(), &bytes)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(self.path(name, n)?)?;
        sync_dir(&dir)
    }
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> Result<()> {
    Ok(File::open(dir)?.sync_all()?)
}
#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> Result<()> {
    Ok(())
}
