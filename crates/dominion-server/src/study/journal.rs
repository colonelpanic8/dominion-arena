//! Immutable study artifacts. Each rename commits one operation, including an intent
//! before a remote call. Readers need no lock and can inspect a running study.
use crate::store::Store;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub struct Journal {
    store: Option<Store>,
    pub records: BTreeMap<String, Value>,
}

impl Journal {
    pub fn open(dir: &Path, write: bool) -> Result<Self, String> {
        let store = write
            .then(|| Store::open(dir))
            .transpose()
            .map_err(|e| e.to_string())?;
        let mut records = BTreeMap::new();
        for file in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let path = file.map_err(|e| e.to_string())?.path();
            if path.extension().is_some_and(|x| x == "json") {
                let key = path.file_stem().unwrap().to_string_lossy().to_string();
                let data = fs::read(&path).map_err(|e| e.to_string())?;
                records.insert(
                    key,
                    serde_json::from_slice(&data)
                        .map_err(|e| format!("{}: {e}", path.display()))?,
                );
            }
        }
        Ok(Self { store, records })
    }
    pub fn has(&self, key: &str) -> bool {
        self.records.contains_key(key)
    }
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<T, String> {
        let data = self
            .records
            .get(key)
            .ok_or_else(|| format!("missing study record {key}"))?;
        serde_json::from_value(data.clone()).map_err(|e| format!("{key}: {e}"))
    }
    pub fn put(&mut self, key: &str, value: &impl Serialize) -> Result<(), String> {
        if self.has(key) {
            return Err(format!("study record {key} already saved"));
        }
        let data = serde_json::to_value(value).map_err(|e| e.to_string())?;
        self.store
            .as_ref()
            .ok_or("read-only study")?
            .save(key, &data)
            .map_err(|e| e.to_string())?;
        self.records.insert(key.into(), data);
        Ok(())
    }
    pub fn count(&self, prefix: &str) -> usize {
        self.records
            .keys()
            .filter(|k| k.starts_with(prefix))
            .count()
    }
}
