//! The writer serializes immutable snapshots, never live editor entities.
use crate::storage::{self, Document};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq)]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub active: usize,
    pub root: Option<PathBuf>,
    pub collapsed: bool,
    pub mode: Mode,
    pub wrap: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Snapshot<T> {
    pub version: u32,
    pub layout: Layout,
    pub tabs: Vec<Saved<T>>,
}

#[derive(Serialize, Deserialize)]
pub struct Saved<T> {
    pub doc: Document,
    // Some("") is an intentional deletion, not an invitation to reread disk.
    pub draft: Option<T>,
    pub position: (u32, u32),
}

impl<T: ToString> Snapshot<T> {
    pub fn materialize(self) -> Snapshot<String> {
        Snapshot {
            version: self.version,
            layout: self.layout,
            tabs: self
                .tabs
                .into_iter()
                .map(|s| Saved {
                    doc: s.doc,
                    draft: s.draft.map(|v| v.to_string()),
                    position: s.position,
                })
                .collect(),
        }
    }
}

pub struct Store {
    file: PathBuf,
    _lock: File,
    committed: Mutex<u64>,
}

impl Store {
    pub fn open(home: &Path) -> Result<Self, String> {
        fs::create_dir_all(home).map_err(|e| e.to_string())?;
        let home = fs::canonicalize(home).map_err(|e| e.to_string())?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(home.join("session.lock"))
            .map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| {
            format!("Cannot lock Runepad session. Check for another GPUI window. {e}")
        })?;
        Ok(Self {
            file: home.join("session.json"),
            _lock: lock,
            committed: Mutex::new(0),
        })
    }

    pub fn is_internal(&self, path: &Path) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        let Ok(parent) = fs::canonicalize(parent) else {
            return false;
        };
        if self.file.parent() != Some(&parent) {
            return false;
        }
        path.file_name().is_some_and(|name| {
            name.eq_ignore_ascii_case("session.json") || name.eq_ignore_ascii_case("session.lock")
        })
    }

    pub fn load(&self) -> Result<Snapshot<String>, String> {
        let bytes = match fs::read(&self.file) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Snapshot {
                    version: 1,
                    layout: Layout::default(),
                    tabs: vec![],
                });
            }
            Err(e) => return Err(e.to_string()),
        };
        let s: Snapshot<String> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if s.version != 1 {
            return Err("Unsupported recovery file version".into());
        }
        Ok(s)
    }

    pub fn commit<T: ToString>(
        &self,
        generation: u64,
        snapshot: Snapshot<T>,
    ) -> Result<(), String> {
        let data = serde_json::to_vec(&snapshot.materialize()).map_err(|e| e.to_string())?;
        let mut last = self.committed.lock().map_err(|_| "Session lock failed")?;
        if generation > *last {
            storage::atomic_write(&self.file, &data)?;
            *last = generation;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(s: &str) -> Snapshot<&str> {
        Snapshot {
            version: 1,
            layout: Layout {
                active: 1,
                ..Default::default()
            },
            tabs: vec![
                Saved {
                    doc: Document::default(),
                    draft: Some(s),
                    position: (2, 3),
                },
                Saved {
                    doc: Document::default(),
                    draft: Some(""),
                    position: (0, 0),
                },
            ],
        }
    }

    #[test]
    fn internal_targets_are_reserved_even_before_first_write() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("state");
        let store = Store::open(&home).unwrap();
        assert!(store.is_internal(&home.join("SESSION.JSON")));
        assert!(store.is_internal(&home.join("session.lock")));
        assert!(!store.is_internal(&home.join("notes.txt")));
        assert!(!store.is_internal(&dir.path().join("session.json")));
    }

    #[test]
    fn stale_worker_cannot_overwrite_exit_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        assert!(Store::open(dir.path()).is_err());
        s.commit(2, snap("草稿📝")).unwrap();
        s.commit(1, snap("old")).unwrap();
        drop(s);
        let state = Store::open(dir.path()).unwrap().load().unwrap();
        assert_eq!(state.layout.active, 1);
        assert_eq!(state.tabs[0].position, (2, 3));
        assert_eq!(state.tabs[0].draft.as_deref(), Some("草稿📝"));
        assert_eq!(state.tabs[1].draft.as_deref(), Some(""));
    }

    #[test]
    fn corrupt_session_is_never_silently_reset() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        fs::write(&s.file, "{").unwrap();
        assert!(s.load().is_err());
        assert_eq!(fs::read(&s.file).unwrap(), b"{");
    }

    #[test]
    fn recovery_can_exceed_a_single_file() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        let text = "x".repeat(10 * 1024 * 1024 + 1);
        s.commit(1, snap(&text)).unwrap();
        assert_eq!(s.load().unwrap().tabs[0].draft.as_ref(), Some(&text));
    }
}
