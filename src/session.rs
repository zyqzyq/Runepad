//! The writer serializes immutable snapshots, never live editor entities.
use crate::storage::{self, Document};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
#[path = "legacy.rs"]
mod legacy;

const CURRENT: &str = "session.json";
const PREVIOUS: &str = "session.previous.json";
const BACKUPS: &str = "legacy-backups";
const MAX_SESSION_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq)]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct WindowState {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
    #[serde(default)]
    pub physical: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ViewState {
    pub selections: Vec<(std::ops::Range<usize>, bool)>,
    pub scroll: (f32, f64),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub views: Vec<ViewState>,
    pub active: usize,
    pub root: Option<PathBuf>,
    pub collapsed: bool,
    pub mode: Mode,
    pub wrap: bool,
    pub recent: Vec<PathBuf>,
    pub font_family: String,
    pub font_size: u32,
    pub syntax_theme: String,
    pub locale: String,
    pub sidebar_width: u32,
    pub expanded: Vec<PathBuf>,
    pub window: Option<WindowState>,
    pub line_numbers: Option<bool>,
    pub tab_size: Option<usize>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            views: vec![],
            active: 0,
            root: None,
            collapsed: false,
            mode: Mode::System,
            wrap: false,
            recent: Vec::new(),
            font_family: if cfg!(windows) {
                "Consolas"
            } else if cfg!(target_os = "macos") {
                "Menlo"
            } else {
                "monospace"
            }
            .into(),
            font_size: 14,
            syntax_theme: "default".into(),
            locale: if sys_locale::get_locale()
                .is_some_and(|name| !name.to_ascii_lowercase().starts_with("zh"))
            {
                "en-US"
            } else {
                "zh-CN"
            }
            .into(),
            sidebar_width: 250,
            expanded: Vec::new(),
            window: None,
            line_numbers: None,
            tab_size: None,
        }
    }
}

impl Layout {
    fn sanitize(&mut self) {
        self.sidebar_width = self.sidebar_width.clamp(180, 420);
        self.font_size = self.font_size.clamp(8, 72);
        self.tab_size = self.tab_size.map(|n| n.clamp(1, 16));
        if !matches!(self.locale.as_str(), "zh-CN" | "en-US") {
            self.locale = Layout::default().locale;
        }
        self.window = self.window.filter(|w| {
            (1..=32768).contains(&w.width)
                && (1..=32768).contains(&w.height)
                && w.x.unsigned_abs() <= 131072
                && w.y.unsigned_abs() <= 131072
        });
    }
}

#[derive(Serialize, Deserialize)]
#[serde(bound(serialize = "T: ToString"))]
pub struct Snapshot<T> {
    pub version: u32,
    pub layout: Layout,
    pub tabs: Vec<Saved<T>>,
}

#[derive(Serialize, Deserialize)]
#[serde(bound(serialize = "T: ToString", deserialize = "T: Deserialize<'de>"))]
pub struct Saved<T> {
    pub doc: Document,
    // Some("") is an intentional deletion, not an invitation to reread disk.
    #[serde(serialize_with = "serialize_draft", deserialize_with = "require_draft")]
    pub draft: Option<T>,
    pub position: (u32, u32),
}

// Explicit JSON null is the only way to mark a clean document. Do not
// interpret a damaged snapshot missing its draft field as a clean document.
fn require_draft<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(d)
}

fn serialize_draft<S: Serializer, T: ToString>(draft: &Option<T>, s: S) -> Result<S::Ok, S::Error> {
    draft.as_ref().map(ToString::to_string).serialize(s)
}

// Serialize one rope at a time, enforcing the aggregate limit as JSON is
// escaped. A failure must not leave a snapshot that load() cannot read.
struct Json(Vec<u8>);

impl Write for Json {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > MAX_SESSION_BYTES as usize - self.0.len() {
            return Err(io::Error::other(
                "Recovery data exceeds 256 MiB. Save large drafts before closing.",
            ));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode<T: ToString>(snapshot: &Snapshot<T>) -> Result<Vec<u8>, String> {
    let mut json = Json(Vec::new());
    serde_json::to_writer(&mut json, snapshot).map_err(|e| e.to_string())?;
    Ok(json.0)
}

#[cfg(feature = "bench")]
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

#[derive(Default)]
struct State {
    generation: u64,
    digest: Option<blake3::Hash>,
    notice: Option<String>,
}

pub struct Store {
    home: PathBuf,
    file: PathBuf,
    _lock: File,
    committed: Mutex<State>,
    legacy: Option<legacy::Source>,
}

fn read_optional(file: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let meta = match fs::symlink_metadata(file) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Err(format!("Not a regular file: {}", file.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let too_large = || format!("Recovery file exceeds {limit} bytes: {}", file.display());
    if meta.len() > limit {
        return Err(too_large());
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    File::open(file)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut data))
        .map_err(|e| format!("{}: {e}", file.display()))?;
    if data.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(Some(data))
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
            file: home.join(CURRENT),
            legacy: legacy::Source::discover(&home),
            home,
            _lock: lock,
            committed: Mutex::default(),
        })
    }

    pub fn is_internal(&self, path: &Path) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        let Ok(parent) = fs::canonicalize(parent) else {
            return false;
        };
        let names = [CURRENT, PREVIOUS, "session.lock", "instance.lock"];
        if parent == self.home
            && path
                .file_name()
                .is_some_and(|name| names.iter().any(|&n| name.eq_ignore_ascii_case(n)))
        {
            return true;
        }
        if let Ok(relative) = parent.strip_prefix(&self.home)
            && let Some(first) = relative.iter().next()
            && (first.eq_ignore_ascii_case(BACKUPS)
                || first.eq_ignore_ascii_case("forward")
                || first.eq_ignore_ascii_case("handoff"))
        {
            return true;
        }
        names
            .iter()
            .any(|n| same_file::is_same_file(path, self.home.join(n)).unwrap_or(false))
            || self
                .legacy
                .as_ref()
                .is_some_and(|source| source.reserved(path))
    }

    pub fn load(&self) -> Result<Snapshot<String>, String> {
        let mut state = self.committed.lock().map_err(|_| "Session lock failed")?;
        if let Some(bytes) = read_optional(&self.file, MAX_SESSION_BYTES)? {
            let mut s: Snapshot<String> = serde_json::from_slice(&bytes)
                .map_err(|e| format!("{e}. Check {PREVIOUS} before continuing."))?;
            if s.version != 1 {
                return Err("Unsupported recovery file version".into());
            }
            s.layout.sanitize();
            state.digest = Some(blake3::hash(&bytes));
            return Ok(s);
        }
        if self
            .home
            .join(PREVIOUS)
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            return Err(format!(
                "Missing {CURRENT}. Check {PREVIOUS} before continuing."
            ));
        }
        if let Some(source) = &self.legacy
            && let Some((mut snapshot, notice)) = source.import(&self.home)?
        {
            snapshot.layout.sanitize();
            let data = encode(&snapshot)?;
            self.persist(&mut state, &data)?;
            state.notice = Some(notice);
            return Ok(snapshot);
        }
        Ok(Snapshot {
            version: 1,
            layout: Layout::default(),
            tabs: Vec::new(),
        })
    }

    pub fn take_notice(&self) -> Option<String> {
        self.committed.lock().ok()?.notice.take()
    }

    // Never block an instrumented frame on the writer. A busy writer leaves
    // the sample unknown, distinct from a confirmed zero commits.
    #[cfg(feature = "bench")]
    pub fn checkpoint_committed(&self) -> Option<bool> {
        self.committed
            .try_lock()
            .ok()
            .map(|state| state.generation > 0)
    }

    fn verified_bytes(&self, expected: Option<blake3::Hash>) -> Result<Option<Vec<u8>>, String> {
        let old = read_optional(&self.file, MAX_SESSION_BYTES)?;
        if old.as_deref().map(blake3::hash) != expected {
            return Err("Recovery file changed externally. Save your drafts separately.".into());
        }
        Ok(old)
    }

    fn persist(&self, state: &mut State, data: &[u8]) -> Result<(), String> {
        if let Some(old) = self.verified_bytes(state.digest)? {
            if old == data {
                return Ok(());
            }
            storage::atomic_write(&self.home.join(PREVIOUS), &old)?;
        }
        // Another writer can change the main file during either the backup
        // or the new checkpoint's sync. Recheck immediately before rename.
        storage::atomic_write_checked(&self.file, data, || {
            self.verified_bytes(state.digest).map(drop)
        })?;
        state.digest = Some(blake3::hash(data));
        Ok(())
    }

    pub fn commit<T: ToString>(
        &self,
        generation: u64,
        snapshot: Snapshot<T>,
    ) -> Result<(), String> {
        let data = encode(&snapshot)?;
        let mut last = self.committed.lock().map_err(|_| "Session lock failed")?;
        if generation > last.generation {
            self.persist(&mut last, &data)?;
            last.generation = generation;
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
        assert!(store.is_internal(&home.join("instance.lock")));
        assert!(store.is_internal(&home.join(PREVIOUS)));
        fs::create_dir(home.join("forward")).unwrap();
        assert!(store.is_internal(&home.join("forward/request.json")));
        let alias = dir.path().join("different.txt");
        store.commit(1, snap("secret")).unwrap();
        fs::hard_link(&store.file, &alias).unwrap();
        assert!(store.is_internal(&alias));
        assert!(!store.is_internal(&home.join("notes.txt")));
        assert!(!store.is_internal(&dir.path().join("session.json")));
    }

    #[test]
    fn interrupted_and_repeated_writes_preserve_last_good_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.commit(1, snap("before")).unwrap();
        let first = fs::read(&store.file).unwrap();
        let previous = dir.path().join(PREVIOUS);
        fs::create_dir(&previous).unwrap();
        assert!(store.commit(2, snap("after")).is_err());
        assert_eq!(fs::read(&store.file).unwrap(), first);
        fs::remove_dir(&previous).unwrap();
        store.commit(2, snap("after")).unwrap();
        store.commit(3, snap("after")).unwrap();
        assert_eq!(fs::read(&previous).unwrap(), first);
        fs::write(&store.file, "external").unwrap();
        assert!(store.commit(4, snap("blocked")).is_err());
        assert_eq!(fs::read(&store.file).unwrap(), b"external");
        fs::remove_file(&store.file).unwrap();
        assert!(store.load().is_err());
        assert!(store.commit(5, snap("blocked")).is_err());
        assert_eq!(fs::read(&previous).unwrap(), first);
    }

    #[test]
    fn external_changes_during_staging_block_the_final_rename() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        for original in [None, Some(b"before".as_slice())] {
            if let Some(bytes) = original {
                fs::write(&store.file, bytes).unwrap();
            }
            let expected = original.map(blake3::hash);
            assert_eq!(store.verified_bytes(expected).unwrap().as_deref(), original);
            let result = storage::atomic_write_checked(&store.file, b"ours", || {
                // The original is still visible and the staged file exists.
                assert_eq!(store.verified_bytes(expected)?.as_deref(), original);
                assert_eq!(
                    fs::read_dir(&store.home).unwrap().count(),
                    2 + usize::from(original.is_some())
                );
                fs::write(&store.file, b"external").unwrap();
                store.verified_bytes(expected).map(drop)
            });
            assert!(result.is_err());
            assert_eq!(fs::read(&store.file).unwrap(), b"external");
            assert_eq!(fs::read_dir(&store.home).unwrap().count(), 2);
        }
    }

    #[test]
    fn missing_draft_field_is_not_json_null() {
        let mut value = serde_json::to_value(snap("recover me")).unwrap();
        value["tabs"][0].as_object_mut().unwrap().remove("draft");
        assert!(serde_json::from_value::<Snapshot<String>>(value).is_err());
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
        s.commit(2, snap("smaller")).unwrap();
        assert_eq!(s.load().unwrap().tabs[0].draft.as_deref(), Some("smaller"));
    }
}
