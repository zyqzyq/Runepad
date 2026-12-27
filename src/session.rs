//! The writer serializes immutable snapshots, never live editor entities.
pub(super) use crate::storage::path_key as recent_key;
use crate::storage::{self, Document};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use std::{
    fmt::Display,
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
mod folders;
pub use folders::FolderRoot;
#[path = "legacy.rs"]
mod legacy;
mod recovery;

const CURRENT: &str = "session.json";
const PREVIOUS: &str = "session.previous.json";
const BACKUPS: &str = "legacy-backups";
const MAX_SESSION_BYTES: u64 = 256 * 1024 * 1024;
pub const RECENT_LIMIT: usize = 15;
pub const SYNTAX_THEMES: &[&str] = &[
    "default",
    "vscode-dark",
    "github-light",
    "dracula",
    "nord",
    "tokyo-night",
    "xcode-light",
];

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

/// Presentation only. An imported draft label must never become a file path
/// or grant a write to the original (especially after alias deduplication).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scratch {
    pub name: String,
    pub language: String,
}

impl Scratch {
    pub fn valid(&self) -> bool {
        self.name.len() <= 1024
            && !self.name.trim().is_empty()
            && !matches!(self.name.as_str(), "." | "..")
            && !self.name.contains(['/', '\\', ':'])
            && !self.name.contains(char::is_control)
            && self.language.len() <= 32
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub scratch: std::collections::BTreeMap<usize, Scratch>,
    pub views: Vec<ViewState>,
    pub active: usize,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub tab_tools: std::collections::BTreeMap<usize, crate::desk::SavedTools>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_folders: Vec<PathBuf>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub whitespace: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub roots: Vec<FolderRoot>,
    // Older native clients read the first folder through root and expanded.
    pub root: Option<PathBuf>,
    pub collapsed: bool,
    pub mode: Mode,
    pub wrap: bool,
    pub recent: Vec<PathBuf>,
    // Commit the user's explicit Clear with the empty history. A missing flag
    // in an older snapshot means no such request was recorded.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_legacy_recent: bool,
    pub font_family: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub font_fallbacks: Vec<String>,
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
            scratch: Default::default(),
            views: vec![],
            active: 0,
            tab_tools: Default::default(),
            recent_folders: vec![],
            whitespace: false,
            roots: Vec::new(),
            root: None,
            collapsed: false,
            mode: Mode::System,
            wrap: false,
            recent: Vec::new(),
            skip_legacy_recent: false,
            font_family: if cfg!(windows) {
                "Cascadia Mono"
            } else if cfg!(target_os = "macos") {
                "Menlo"
            } else {
                "monospace"
            }
            .into(),
            font_fallbacks: if cfg!(windows) {
                vec!["Consolas".into(), "Courier New".into(), "monospace".into()]
            } else {
                vec![]
            },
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
    fn sanitize(&mut self) -> bool {
        let mut repaired = self.sanitize_folders();
        self.scratch.retain(|_, meta| {
            let valid = meta.valid();
            repaired |= !valid;
            valid
        });
        if !SYNTAX_THEMES.contains(&self.syntax_theme.as_str()) {
            self.syntax_theme = "default".into();
            repaired = true;
        }
        if !valid_font(&self.font_family) {
            self.font_family = Layout::default().font_family;
            repaired = true;
        }
        let fallback_count = self.font_fallbacks.len();
        self.font_fallbacks.retain(|name| valid_font(name));
        self.font_fallbacks.truncate(16);
        repaired |= fallback_count != self.font_fallbacks.len();
        let before = self.recent_folders.len();
        let mut roots = std::collections::HashSet::new();
        self.recent_folders.retain(|p| {
            p.is_absolute() && !p.to_string_lossy().contains('\0') && roots.insert(recent_key(p))
        });
        self.recent_folders.truncate(RECENT_LIMIT);
        repaired |= before != self.recent_folders.len();
        let recent_count = self.recent.len();
        let mut seen = std::collections::HashSet::new();
        self.recent.retain(|p| {
            !p.as_os_str().is_empty()
                && !p.to_string_lossy().contains('\0')
                && seen.insert(recent_key(p))
        });
        self.recent.truncate(RECENT_LIMIT);
        repaired |= recent_count != self.recent.len();
        let sizes = (self.sidebar_width, self.font_size, self.tab_size);
        self.sidebar_width = self.sidebar_width.clamp(180, 420);
        self.font_size = self.font_size.clamp(8, 72);
        self.tab_size = self.tab_size.map(|n| n.clamp(1, 16));
        repaired |= sizes != (self.sidebar_width, self.font_size, self.tab_size);
        if !matches!(self.locale.as_str(), "zh-CN" | "en-US") {
            self.locale = Layout::default().locale;
            repaired = true;
        }
        self.window = self.window.filter(|w| {
            let valid = (1..=32768).contains(&w.width)
                && (1..=32768).contains(&w.height)
                && w.x.unsigned_abs() <= 131072
                && w.y.unsigned_abs() <= 131072;
            repaired |= !valid;
            valid
        });
        repaired
    }
}

fn valid_font(name: &str) -> bool {
    !name.trim().is_empty() && name.len() < 256 && !name.contains(char::is_control)
}

// Layout and WebView preferences are optional. Decode invalid keys separately
// so one bad value cannot hide a draft or discard every other preference.
// Never use this fallback for a document, version, or the session envelope.
fn preferences<T: DeserializeOwned + Default>(value: serde_json::Value) -> (T, bool) {
    if let Some(fields) = value.as_object() {
        if let Ok(prefs) = serde_json::from_value(value.clone()) {
            return (prefs, false);
        }
        let mut good = serde_json::Map::new();
        for (key, field) in fields {
            if serde_json::from_value::<T>(serde_json::json!({key: field})).is_ok() {
                good.insert(key.clone(), field.clone());
            }
        }
        return (
            serde_json::from_value(serde_json::Value::Object(good)).unwrap_or_default(),
            true,
        );
    }
    (T::default(), true)
}

#[derive(Serialize, Deserialize)]
#[serde(bound(serialize = "T: Display, L: Serialize"))]
pub struct Snapshot<T, L = Layout> {
    pub version: u32,
    // Store::load uses Value here. A missing layout becomes Null, triggering
    // the same backup and visible warning as an invalid preferences object.
    #[serde(default)]
    pub layout: L,
    pub tabs: Vec<Saved<T>>,
}

#[derive(Serialize, Deserialize)]
#[serde(bound(serialize = "T: Display", deserialize = "T: Deserialize<'de>"))]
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

fn serialize_draft<S: Serializer, T: Display>(draft: &Option<T>, s: S) -> Result<S::Ok, S::Error> {
    // Rope's Display writes chunks. serde_json escapes them directly into
    // the bounded writer, preserving a single v1 string without flattening.
    match draft {
        Some(text) => s.collect_str(text),
        None => s.serialize_none(),
    }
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

fn encode<T: Display>(snapshot: &Snapshot<T>) -> Result<Vec<u8>, String> {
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
    previous: Option<blake3::Hash>,
    notice: Option<String>,
}

pub struct Store {
    home: PathBuf,
    file: PathBuf,
    lock: File,
    committed: Mutex<State>,
    legacy: Option<legacy::Source>,
}

impl Drop for Store {
    fn drop(&mut self) {
        // A concurrent fork may still hold a duplicate until exec. Release
        // ownership now so an immediate restart can acquire the same profile.
        let _ = self.lock.unlock();
    }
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

fn checkpoint_digest(file: &Path) -> Result<Option<blake3::Hash>, String> {
    stream_checkpoint(file, io::sink()).map_err(|e| e.to_string())
}

const COPY_BLOCK: usize = 64 * 1024;

// Hash the same chunks we stage. Never rotate bytes read after a different
// verification, or chase a concurrently growing file past its initial length.
fn stream_checkpoint(file: &Path, mut out: impl Write) -> io::Result<Option<blake3::Hash>> {
    let size = match fs::symlink_metadata(file) {
        Ok(m) if m.is_file() && m.len() <= MAX_SESSION_BYTES => m.len(),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        _ => return Err(io::Error::other("Invalid recovery file or size.")),
    };
    let mut hash = blake3::Hasher::new();
    let mut input = File::open(file)?;
    let mut remaining = size as usize;
    let mut block = vec![0; COPY_BLOCK.min(remaining)];
    while remaining > 0 {
        let n = block.len().min(remaining);
        input.read_exact(&mut block[..n])?;
        hash.update(&block[..n]);
        out.write_all(&block[..n])?;
        remaining -= n;
    }
    if input.read(&mut [0])? != 0 {
        return Err(io::Error::other("Recovery file changed while reading."));
    }
    Ok(Some(hash.finalize()))
}

fn reserved(home: &Path, legacy: Option<&legacy::Source>, path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let Ok(parent) = fs::canonicalize(parent) else {
        return false;
    };
    let names = [
        CURRENT,
        PREVIOUS,
        "session.lock",
        "instance.lock",
        legacy::PENDING,
        BACKUPS,
        "forward",
        crate::local_history::DIR,
    ];
    if parent == home
        && path
            .file_name()
            .is_some_and(|name| names.iter().any(|&n| name.eq_ignore_ascii_case(n)))
    {
        return true;
    }
    if let Ok(relative) = parent.strip_prefix(home)
        && let Some(first) = relative.iter().next()
        && (first.eq_ignore_ascii_case(BACKUPS)
            || first.eq_ignore_ascii_case("forward")
            || first.eq_ignore_ascii_case(crate::local_history::DIR))
    {
        return true;
    }
    // On Windows same_file opens both paths. Pin the candidate once per
    // check, keeping it alive while probing each current reserved identity.
    // Never cache handles across checks: a checkpoint may replace a file.
    #[cfg(windows)]
    let candidate = same_file::Handle::from_path(path).ok();
    names.iter().any(|name| {
        let target = home.join(name);
        #[cfg(windows)]
        if let Some(source) = &candidate {
            return path == target
                || same_file::Handle::from_path(target).is_ok_and(|other| *source == other);
        }
        storage::same_file(path, &target)
    }) || legacy.is_some_and(|source| source.reserved(path))
}

fn stage_backup(home: &Path, prefix: &str) -> Result<tempfile::TempDir, String> {
    let backups = home.join(BACKUPS);
    fs::create_dir_all(&backups).map_err(|e| e.to_string())?;
    if !backups
        .symlink_metadata()
        .map_err(|e| e.to_string())?
        .is_dir()
        || backups.canonicalize().map_err(|e| e.to_string())?.parent() != Some(home)
    {
        return Err("Invalid migration backup directory.".into());
    }
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(backups)
        .map_err(|e| e.to_string())
}

pub(super) fn new_backup(home: &Path, prefix: &str) -> Result<PathBuf, String> {
    stage_backup(home, prefix).map(tempfile::TempDir::keep)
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
            lock,
            committed: Mutex::default(),
        })
    }

    pub(super) fn data_dir(&self) -> &Path {
        &self.home
    }
    pub fn is_internal(&self, path: &Path) -> bool {
        reserved(&self.home, self.legacy.as_ref(), path)
    }

    pub fn load(&self) -> Result<Snapshot<String>, String> {
        let mut state = self.committed.lock().map_err(|_| "Session lock failed")?;
        if let Some(bytes) = read_optional(&self.file, MAX_SESSION_BYTES)? {
            let s: Snapshot<String, serde_json::Value> = serde_json::from_slice(&bytes)
                .map_err(|e| format!("{e}. Check {PREVIOUS} before continuing."))?;
            if s.version != 1 {
                return Err("Unsupported recovery file version".into());
            }
            let (mut layout, damaged) = Layout::decode(s.layout);
            let repaired = layout.sanitize() || damaged;
            if repaired {
                let backup = new_backup(&self.home, "gpui-")?;
                storage::atomic_write(&backup.join(CURRENT), &bytes)?;
                state.notice = Some(format!(
                    "部分偏好设置缺失或无效，已修复。原会话备份位置\nMissing or invalid settings were repaired. Original session backed up in\n{}",
                    backup.display()
                ));
            }
            state.digest = Some(blake3::hash(&bytes));
            // An unreadable backup cannot veto opening a good primary.
            // Treat it as absent for authorization, so it cannot be replaced.
            state.previous = checkpoint_digest(&self.home.join(PREVIOUS)).ok().flatten();
            let mut snapshot = Snapshot {
                version: s.version,
                layout,
                tabs: s.tabs,
            };
            if !repaired && let Some(source) = &self.legacy {
                state.notice = self.retry_preferences(source, &mut state, &mut snapshot)
                    .unwrap_or_else(|e| Some(format!(
                        "暂时无法补读旧版偏好，保留当前设置。\nCould not recover legacy preferences yet. Current settings kept.\n{e}"
                    )));
            }
            return Ok(snapshot);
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
            && let Some(legacy::Imported {
                snapshot,
                mut notice,
                retry_preferences,
            }) = source.import(&self.home)?
        {
            let data = encode(&snapshot)?;
            self.persist(&mut state, &data)?;
            if retry_preferences {
                match source.queue_retry(&self.home) {
                    Ok(()) => notice.push_str("\n下次启动时会重试读取旧版偏好。\nLegacy preferences will be retried at next startup."),
                    Err(e) => notice.push_str(&format!("\n无法安排偏好补导。Could not schedule a preferences retry.\n{e}")),
                }
            }
            state.notice = Some(notice);
            return Ok(snapshot);
        }
        Ok(Snapshot {
            version: 1,
            // Only a fresh profile starts without an empty Explorer. Leave
            // saved layouts, including the fallback for old samples, alone.
            layout: Layout {
                collapsed: true,
                ..Layout::default()
            },
            tabs: Vec::new(),
        })
    }

    pub fn take_notice(&self) -> Option<String> {
        self.committed.lock().ok()?.notice.take()
    }

    fn retry_preferences(
        &self,
        source: &legacy::Source,
        state: &mut State,
        snapshot: &mut Snapshot<String>,
    ) -> Result<Option<String>, String> {
        let Some((layout, backup, repaired)) =
            source.retry_preferences(&self.home, &snapshot.layout)?
        else {
            return Ok(None);
        };
        // Retire the marker only after the merged preferences and the exact
        // native drafts have been durably committed.
        let previous = std::mem::replace(&mut snapshot.layout, layout);
        if let Err(e) = encode(snapshot).and_then(|data| self.persist(state, &data)) {
            snapshot.layout = previous;
            return Err(e);
        }
        let mut notice = format!(
            "已补读旧版偏好，保留新版已更改的设置。备份位置\nRecovered legacy preferences without replacing changed settings. Backup location\n{}",
            backup.display()
        );
        if repaired {
            notice.push_str("\n部分旧版设置或最近记录已修复。\nSome legacy preferences or recent entries were repaired.");
        }
        if let Err(e) = source.finish_retry(&self.home) {
            notice.push_str(&format!(
                "\n补导标记未清除。Could not clear the retry marker.\n{e}"
            ));
        }
        Ok(Some(notice))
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

    fn verify_primary(&self, expected: Option<blake3::Hash>) -> Result<(), String> {
        if checkpoint_digest(&self.file)? != expected {
            return Err("Recovery file changed externally. Save your drafts separately.".into());
        }
        Ok(())
    }

    fn persist(&self, state: &mut State, data: &[u8]) -> Result<(), String> {
        let digest = blake3::hash(data);
        let expected = state.digest;
        if Some(digest) == expected {
            // Even an unchanged exit snapshot must detect an external edit.
            return self.verify_primary(expected);
        }
        // Stage and sync the new primary *before* rotating anything. A
        // read-only primary, a short write or a failed sync must leave both
        // generations intact. The two renames are not one transaction.
        storage::atomic_write_checked(&self.file, data, || {
            let previous = self.home.join(PREVIOUS);
            if expected.is_some() {
                let verify_backup = || {
                    if checkpoint_digest(&previous)? != state.previous {
                        return Err(
                            "Previous checkpoint changed externally. Keep both copies.".to_string()
                        );
                    }
                    self.verify_primary(expected)
                };
                if state.previous == expected {
                    return verify_backup();
                }
                storage::atomic_stage_checked(
                    &previous,
                    |temp| {
                        if stream_checkpoint(&self.file, temp)? != expected {
                            return Err(io::Error::other(
                                "Recovery file changed externally. Save your drafts separately.",
                            ));
                        }
                        Ok(())
                    },
                    verify_backup,
                )?;
                // A failed primary rename can be retried with this backup.
                state.previous = expected;
            } else if checkpoint_digest(&previous)?.is_some() {
                return Err("A previous checkpoint appeared. Keep both copies.".into());
            }
            self.verify_primary(expected)
        })?;
        state.digest = Some(digest);
        Ok(())
    }

    pub fn commit<T: Display>(&self, generation: u64, snapshot: Snapshot<T>) -> Result<(), String> {
        let mut last = self.committed.lock().map_err(|_| "Session lock failed")?;
        if generation > last.generation {
            let data = encode(&snapshot)?;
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
    fn v1_draft_remembers_the_source_encoding_until_save() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let path = dir.path().join("note.txt");
        // Ambiguous bytes: preserve an explicit Windows-1252 read even
        // though this is also a valid UTF-8 file.
        fs::write(&path, "é").unwrap();
        let (doc, text) = storage::read_as(&path, Some("Windows-1252")).unwrap();
        assert_eq!(text, "Ã©");
        let mut old = snap(&text);
        old.tabs[0].doc = doc;
        let original = serde_json::to_string(&old).unwrap();
        assert!(!original.contains("source_encoding"));
        fs::write(&store.file, &original).unwrap();
        let mut state = store.load().unwrap();
        let doc = &mut state.tabs[0].doc;
        assert_eq!(doc.disk_encoding(), "Windows-1252");
        doc.set_save_encoding("UTF-16 LE");
        doc.set_save_encoding("UTF-8");
        store.commit(1, state).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(PREVIOUS)).unwrap(),
            original
        );
        let state = store.load().unwrap();
        assert_eq!(state.version, 1);
        assert_eq!(state.tabs[0].draft.as_deref(), Some(text.as_str()));
        let mut doc = state.tabs[0].doc.clone();
        assert_eq!(doc.encoding, "UTF-8");
        assert_eq!(storage::restore_clean(&doc).unwrap().1, text);
        doc.set_save_encoding("Windows-1252");
        assert!(doc.source_encoding.is_none());
    }

    #[test]
    fn single_root_v1_round_trips_as_ordered_independent_folders() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let parent = dir.path().join("项目");
        let nested = parent.join("src");
        let child = nested.join("lib");
        let mut old = serde_json::to_value(snap("draft")).unwrap();
        old["layout"] = serde_json::json!({
            "root": parent, "expanded": [nested], "collapsed": true
        });
        let original = old.to_string();
        fs::write(&store.file, &original).unwrap();
        let mut state = store.load().unwrap();
        assert!(store.take_notice().is_none());
        assert_eq!(fs::read_to_string(&store.file).unwrap(), original);
        assert!(state.layout.collapsed);
        assert!(state.layout.root_paths().eq([parent.as_path()]));
        let mut roots = state.layout.folder_roots();
        assert_eq!(
            roots,
            [FolderRoot {
                path: parent.clone(),
                expanded: vec![nested.clone()],
                collapsed: false,
            }]
        );
        roots.insert(
            0,
            FolderRoot {
                path: nested.clone(),
                expanded: vec![child.clone()],
                collapsed: true,
            },
        );
        state.layout.set_folder_roots(roots.clone());
        store.commit(1, state).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(PREVIOUS)).unwrap(),
            original
        );
        let mut state = store.load().unwrap();
        assert_eq!(state.version, 1);
        assert!(store.take_notice().is_none());
        assert_eq!(state.layout.folder_roots(), roots);
        assert!(
            state
                .layout
                .root_paths()
                .eq([nested.as_path(), parent.as_path()])
        );
        assert_eq!(state.layout.root.as_ref(), Some(&nested));
        assert_eq!(state.layout.expanded, [child]);
        state.layout.set_folder_roots(Vec::new());
        store.commit(2, state).unwrap();
        let state = store.load().unwrap();
        assert!(state.layout.folder_roots().is_empty());
        assert!(state.layout.root.is_none());
        assert!(state.layout.expanded.is_empty());
        assert!(
            serde_json::to_value(state.layout)
                .unwrap()
                .get("roots")
                .is_none()
        );
        assert_eq!(state.tabs[0].draft.as_deref(), Some("draft"));
    }

    #[test]
    fn folder_roots_round_trip_independently_of_recent_folders_and_tab_tools() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let [a, b] = ["A", "B"].map(|name| dir.path().join(name));
        let tools = serde_json::json!({"0": {"pinned": true, "language": "sql", "marks": [0]}});
        let mut old = serde_json::to_value(snap("draft")).unwrap();
        old["layout"] = serde_json::json!({
            "root": a, "recent_folders": [a, b], "tab_tools": tools, "whitespace": true
        });
        fs::write(&store.file, old.to_string()).unwrap();
        let mut state = store.load().unwrap();
        assert!(store.take_notice().is_none());
        let mut roots = state.layout.folder_roots();
        roots.insert(
            0,
            FolderRoot {
                path: b.clone(),
                ..Default::default()
            },
        );
        state.layout.set_folder_roots(roots);
        store.commit(1, state).unwrap();
        let state = store.load().unwrap();
        assert!(store.take_notice().is_none());
        assert!(state.layout.root_paths().eq([b.as_path(), a.as_path()]));
        assert_eq!(state.layout.recent_folders, [a, b]);
        assert_eq!(serde_json::to_value(state.layout.tab_tools).unwrap(), tools);
        assert!(state.layout.whitespace);
        assert_eq!(state.tabs[0].draft.as_deref(), Some("draft"));
    }

    #[test]
    fn damaged_folders_are_recovered_individually_with_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let a = dir.path().join("offline");
        let b = dir.path().join("more");
        let mut value = serde_json::to_value(snap("draft")).unwrap();
        value["layout"]["roots"] = serde_json::json!([
            {"path": a, "expanded": [a.join("src"), "../other"], "collapsed": true},
            {"path": a},
            {"path": ""},
            {"path": 12},
            {"path": b, "collapsed": "yes"},
            null
        ]);
        let original = value.to_string();
        fs::write(&store.file, &original).unwrap();
        let state = store.load().unwrap();
        assert!(store.take_notice().is_some());
        assert!(state.layout.root_paths().eq([a.as_path(), b.as_path()]));
        assert!(state.layout.roots[0].collapsed);
        assert!(!state.layout.roots[1].collapsed);
        assert_eq!(state.layout.expanded, [a.join("src")]);
        assert_eq!(state.tabs[0].draft.as_deref(), Some("draft"));
        assert_eq!(state.tabs[1].draft.as_deref(), Some(""));
        let backup = fs::read_dir(dir.path().join(BACKUPS))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read_to_string(backup.join(CURRENT)).unwrap(), original);
        store.commit(1, state).unwrap();
        let layout = store.load().unwrap().layout;
        assert!(store.take_notice().is_none());
        assert!(layout.root_paths().eq([a.as_path(), b.as_path()]));
    }

    #[test]
    fn invalid_root_list_falls_back_to_the_mirror_only_after_backup() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let path = dir.path().join("offline");
        let mut value = serde_json::to_value(snap("keep")).unwrap();
        value["layout"] = serde_json::json!({
            "roots": 2, "root": path, "expanded": [path.join("src")]
        });
        let original = value.to_string();
        fs::write(&store.file, &original).unwrap();
        let backups = dir.path().join(BACKUPS);
        fs::write(&backups, "blocked").unwrap();
        assert!(store.load().is_err());
        assert_eq!(fs::read_to_string(&store.file).unwrap(), original);
        fs::remove_file(backups).unwrap();
        let state = store.load().unwrap();
        assert!(store.take_notice().is_some());
        assert!(state.layout.root_paths().eq([path.as_path()]));
        assert_eq!(state.layout.folder_roots()[0].expanded, [path.join("src")]);
        assert_eq!(state.tabs[0].draft.as_deref(), Some("keep"));
    }

    #[test]
    fn session_lock_lasts_until_drop_even_with_a_duplicate_descriptor() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::open(home.path()).unwrap();
        let duplicate = store.lock.try_clone().unwrap();
        assert!(Store::open(home.path()).is_err());
        drop(store);
        let reopened = Store::open(home.path()).unwrap();
        drop(duplicate);
        assert!(Store::open(home.path()).is_err());
        drop(reopened);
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
        // Checkpoints rotate. A previous generation remains reserved only
        // as long as a reserved name still refers to that identity.
        store.commit(2, snap("second")).unwrap();
        assert!(!store.is_internal(&alias));
        let backup_alias = dir.path().join("backup-alias.txt");
        fs::hard_link(home.join(PREVIOUS), &backup_alias).unwrap();
        assert!(store.is_internal(&backup_alias));
        store.commit(3, snap("third")).unwrap();
        assert!(!store.is_internal(&alias));
        assert!(!store.is_internal(&backup_alias));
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
    fn unchanged_checkpoint_still_rejects_a_same_size_external_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        store.commit(1, snap("alpha")).unwrap();
        let original = fs::read(&store.file).unwrap();
        let external = encode(&snap("omega")).unwrap();
        assert_eq!(external.len(), original.len());
        fs::write(&store.file, &external).unwrap();
        assert!(store.commit(2, snap("alpha")).is_err());
        assert_eq!(store.committed.lock().unwrap().generation, 1);
        assert_eq!(fs::read(&store.file).unwrap(), external);
        assert!(!tmp.path().join(PREVIOUS).exists());
        fs::write(&store.file, &original).unwrap();
        store.commit(2, snap("alpha")).unwrap();
        assert_eq!(store.committed.lock().unwrap().generation, 2);
        assert!(!tmp.path().join(PREVIOUS).exists());
    }

    #[test]
    fn layout_change_rotates_large_draft_in_bounded_blocks() {
        #[derive(Default)]
        struct Counter {
            bytes: usize,
            largest: usize,
        }
        impl Write for Counter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.largest = self.largest.max(buf.len());
                self.bytes += buf.len();
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        let large = "文🙂\n\t".repeat(128 * 1024);
        let sample = |active| {
            let mut snapshot = snap(&large);
            snapshot.layout.active = active;
            snapshot.tabs.truncate(1);
            snapshot.tabs.extend((0..32).map(|_| Saved {
                doc: Document::default(),
                draft: Some("short"),
                position: (0, 0),
            }));
            snapshot
        };
        store.commit(1, sample(0)).unwrap();
        let before = fs::read(&store.file).unwrap();
        let mut counter = Counter::default();
        assert_eq!(
            stream_checkpoint(&store.file, &mut counter).unwrap(),
            Some(blake3::hash(&before))
        );
        assert_eq!(counter.bytes, before.len());
        assert_eq!(counter.largest, COPY_BLOCK);
        assert!(counter.bytes > 1024 * 1024);
        store.commit(2, sample(32)).unwrap();
        let previous = tmp.path().join(PREVIOUS);
        assert_eq!(fs::read(&previous).unwrap(), before);
        assert_eq!(fs::read(&store.file).unwrap(), encode(&sample(32)).unwrap());
        store.commit(3, sample(32)).unwrap();
        assert_eq!(fs::read(previous).unwrap(), before);
    }

    #[test]
    fn previous_checkpoint_recovery_is_opt_in_and_preserves_both_inputs() {
        for original in [None, Some(br#"{"version":1,"tabs":["#.as_slice())] {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(dir.path()).unwrap();
            let previous = dir.path().join(PREVIOUS);
            let good = encode(&snap("恢复🙂")).unwrap();
            fs::write(&previous, &good).unwrap();
            if let Some(bytes) = original {
                fs::write(&store.file, bytes).unwrap();
            }
            assert!(store.load_for_launch(|_, _| false).unwrap().is_none());
            assert!(!dir.path().join(BACKUPS).exists());
            assert_eq!(fs::read(&store.file).ok().as_deref(), original);
            let restored = store
                .load_for_launch(|path, count| {
                    assert!(storage::same_file(&previous, path));
                    assert_eq!(count, 2);
                    true
                })
                .unwrap()
                .unwrap();
            assert!(store.take_notice().is_some());
            assert_eq!(restored.tabs[0].draft.as_deref(), Some("恢复🙂"));
            assert_eq!(restored.tabs[1].draft.as_deref(), Some(""));
            assert_eq!(fs::read(&store.file).unwrap(), good);
            let backup = fs::read_dir(dir.path().join(BACKUPS))
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            assert_eq!(fs::read(backup.join(CURRENT)).ok().as_deref(), original);
            assert_eq!(fs::read(backup.join(PREVIOUS)).unwrap(), good);
            store.commit(1, snap("继续编辑")).unwrap();
            assert_eq!(fs::read(previous).unwrap(), good);
            assert_eq!(fs::read(backup.join(CURRENT)).ok().as_deref(), original);
        }
    }

    #[test]
    fn previous_checkpoint_recovery_stops_on_unsupported_invalid_or_changed_data() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let previous = dir.path().join(PREVIOUS);
        let good = encode(&snap("keep")).unwrap();
        for (main, old) in [
            (br#"{"version":66,"tabs":[]}"#.as_slice(), good.as_slice()),
            (br#"{"version":2,"tabs":["bad"]}"#, &good),
            (b"{", br#"{"version":2,"tabs":[]}"#),
            (b"{", br#"{"version":1,"tabs":[{}]}"#),
        ] {
            fs::write(&store.file, main).unwrap();
            fs::write(&previous, old).unwrap();
            assert!(
                store
                    .load_for_launch(|_, _| panic!("unexpected repair"))
                    .is_err()
            );
            assert_eq!(fs::read(&store.file).unwrap(), main);
            assert_eq!(fs::read(&previous).unwrap(), old);
        }
        for target in [&store.file, &previous] {
            fs::write(&store.file, b"{").unwrap();
            fs::write(&previous, &good).unwrap();
            assert!(
                store
                    .load_for_launch(|_, _| {
                        fs::write(target, b"changed").unwrap();
                        true
                    })
                    .is_err()
            );
            assert_eq!(fs::read(target).unwrap(), b"changed");
            assert!(!dir.path().join(BACKUPS).exists());
        }
        fs::write(&store.file, b"{").unwrap();
        fs::write(&previous, &good).unwrap();
        fs::write(dir.path().join(BACKUPS), b"blocked").unwrap();
        assert!(store.load_for_launch(|_, _| true).is_err());
        assert_eq!(fs::read(&store.file).unwrap(), b"{");
        assert_eq!(fs::read(&previous).unwrap(), good);
    }

    #[test]
    fn failed_primary_staging_preserves_both_last_good_generations() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.commit(1, snap("A")).unwrap();
        store.commit(2, snap("B")).unwrap();
        let previous = dir.path().join(PREVIOUS);
        let before = fs::read(&previous).unwrap();
        let current = fs::read(&store.file).unwrap();
        let original = fs::metadata(&store.file).unwrap().permissions();
        let mut locked = original.clone();
        locked.set_readonly(true);
        fs::set_permissions(&store.file, locked).unwrap();
        let write = store.commit(3, snap("C"));
        fs::set_permissions(&store.file, original).unwrap();
        assert!(write.is_err());
        assert_eq!(fs::read(&store.file).unwrap(), current);
        assert!(
            fs::read(&previous).unwrap() == before,
            "previous draft changed on failure"
        );
        store.commit(3, snap("C")).unwrap();
        assert_eq!(fs::read(previous).unwrap(), current);
    }

    #[test]
    fn external_previous_checkpoint_is_never_overwritten_by_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.commit(1, snap("A")).unwrap();
        store.commit(2, snap("B")).unwrap();
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        let previous = dir.path().join(PREVIOUS);
        store.load().unwrap();
        let current = fs::read(&store.file).unwrap();
        let original = fs::read(&previous).unwrap();
        let external = encode(&snap("X")).unwrap();
        assert_eq!(external.len(), original.len());
        fs::write(&previous, &external).unwrap();
        assert!(store.commit(1, snap("C")).is_err());
        assert_eq!(fs::read(&previous).unwrap(), external);
        assert_eq!(fs::read(&store.file).unwrap(), current);
        fs::write(&previous, original).unwrap();
        store.commit(1, snap("C")).unwrap();
        assert_eq!(fs::read(previous).unwrap(), current);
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
            store.verify_primary(expected).unwrap();
            let result = storage::atomic_write_checked(&store.file, b"ours", || {
                // The original is still visible and the staged file exists.
                store.verify_primary(expected)?;
                assert_eq!(
                    fs::read_dir(&store.home).unwrap().count(),
                    2 + usize::from(original.is_some())
                );
                fs::write(&store.file, b"external").unwrap();
                store.verify_primary(expected)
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
    fn streaming_rope_keeps_v1_escapes_and_empty_drafts() {
        let text = "汉字🙂\t\r\n\"\\\0".repeat(2048);
        let expected = snap(&text);
        let rope = Snapshot {
            version: expected.version,
            layout: expected.layout.clone(),
            tabs: expected
                .tabs
                .iter()
                .map(|t| Saved {
                    doc: t.doc.clone(),
                    draft: t.draft.map(crate::Rope::from),
                    position: t.position,
                })
                .collect(),
        };
        let bytes = encode(&rope).unwrap();
        assert_eq!(bytes, encode(&expected).unwrap());
        let decoded: Snapshot<String> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded.tabs[0].draft.as_deref(), Some(text.as_str()));
        assert_eq!(decoded.tabs[1].draft.as_deref(), Some(""));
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
    fn bad_layout_values_are_backed_up_without_weakening_document_validation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut value = serde_json::to_value(snap("draft")).unwrap();
        value["layout"]["font_size"] = "huge".into();
        value["layout"]["locale"] = "en-US".into();
        value["layout"]["mode"] = "Blue".into();
        value["layout"]["syntax_theme"] = "dracula".into();
        value["layout"]["recent"] = serde_json::json!(["a", "a", "", "b"]);
        let original = value.to_string();
        fs::write(&store.file, &original).unwrap();
        let s = store.load().unwrap();
        assert_eq!(s.layout.active, 1);
        assert_eq!(s.layout.mode, Mode::System);
        assert_eq!(s.layout.font_size, 14);
        assert_eq!(s.layout.locale, "en-US");
        assert_eq!(s.layout.syntax_theme, "dracula");
        assert_eq!(s.layout.recent, [PathBuf::from("a"), PathBuf::from("b")]);
        assert_eq!(s.tabs[0].draft.as_deref(), Some("draft"));
        assert!(store.take_notice().is_some());
        store.commit(1, s).unwrap();
        let backup = fs::read_dir(dir.path().join(BACKUPS))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read_to_string(backup.join(CURRENT)).unwrap(), original);
        value["tabs"][0].as_object_mut().unwrap().remove("draft");
        fs::write(&store.file, value.to_string()).unwrap();
        assert!(store.load().is_err());
    }

    #[test]
    fn missing_layout_recovers_drafts_but_missing_version_or_tabs_is_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut value = serde_json::to_value(snap("keep")).unwrap();
        value.as_object_mut().unwrap().remove("layout");
        let original = value.to_string();
        fs::write(&store.file, &original).unwrap();
        let s = store.load().unwrap();
        assert_eq!(s.layout.active, Layout::default().active);
        assert_eq!(s.tabs[0].draft.as_deref(), Some("keep"));
        assert_eq!(s.tabs[1].draft.as_deref(), Some(""));
        assert!(store.take_notice().is_some());
        let backup = fs::read_dir(dir.path().join(BACKUPS))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read_to_string(backup.join(CURRENT)).unwrap(), original);
        for key in ["version", "tabs"] {
            let mut invalid = value.clone();
            invalid.as_object_mut().unwrap().remove(key);
            fs::write(&store.file, invalid.to_string()).unwrap();
            assert!(store.load().is_err());
        }
    }

    #[test]
    fn each_sanitized_preference_triggers_a_backup_and_notice() {
        use serde_json::json;
        for (key, bad, expected) in [
            ("font_fallbacks", json!(["", "Mono", "\n"]), json!(["Mono"])),
            ("font_size", json!(400), json!(72)),
            ("sidebar_width", json!(1), json!(180)),
            ("tab_size", json!(0), json!(1)),
            ("recent", json!(["a", "a", "b"]), json!(["a", "b"])),
            (
                "window",
                json!({"x":0,"y":0,"width":0,"height":1200,"maximized":false}),
                json!(null),
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(dir.path()).unwrap();
            let mut value = serde_json::to_value(snap("keep")).unwrap();
            value["layout"][key] = bad;
            let original = value.to_string();
            fs::write(&store.file, &original).unwrap();
            let s = store.load().unwrap();
            assert_eq!(serde_json::to_value(&s.layout).unwrap()[key], expected);
            assert!(store.take_notice().is_some(), "{key}");
            let backup = fs::read_dir(dir.path().join(BACKUPS))
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            assert_eq!(fs::read_to_string(backup.join(CURRENT)).unwrap(), original);
            store.commit(1, s).unwrap();
            assert_eq!(store.load().unwrap().tabs[0].draft.as_deref(), Some("keep"));
            assert!(store.take_notice().is_none());
        }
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
