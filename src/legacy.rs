//! One-way Tauri import. The only files ever written are private copies under
//! the new profile. Never open a live WebView database with a writable library.
use super::{
    CURRENT, Document, Layout, Mode, Saved, Snapshot, WindowState, new_backup, preferences,
    read_optional, storage,
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[path = "local_storage.rs"]
mod local_storage;

const ID: &str = "com.zyqzyq.runepad";
const PREVIEW: &str = "session.preview.json";
const EXPORT: &str = "local-storage.json";
const LIMIT: u64 = 128 * 1024 * 1024;
pub(super) const PENDING: &str = ".legacy-preferences.pending";

enum PreferenceInput {
    Export(Vec<u8>),
    Database(PathBuf),
}

impl PreferenceInput {
    fn read(self, backup: &Path) -> Result<local_storage::Preferences, String> {
        match self {
            Self::Export(bytes) => {
                storage::atomic_write(&backup.join(EXPORT), &bytes)?;
                local_storage::Preferences::from_export(&bytes)
            }
            Self::Database(path) => local_storage::read(&path, backup),
        }
    }
}

pub(super) struct Imported {
    pub snapshot: Snapshot<String>,
    pub notice: String,
    pub retry_preferences: bool,
}

pub(super) struct Source {
    data: PathBuf,
    web: PathBuf,
}

impl Source {
    pub(super) fn discover(home: &Path) -> Option<Self> {
        // Library tests supply fixtures directly. Benchmarks and isolated
        // profiles must never accidentally read the current user's session.
        if cfg!(test) || cfg!(feature = "bench") {
            return None;
        }
        if let Some(dir) = std::env::var_os("RUNEPAD_LEGACY_DIR") {
            let data = PathBuf::from(dir);
            return data.is_absolute().then(|| Self {
                web: data.clone(),
                data,
            });
        }
        if std::env::var_os("RUNEPAD_GPUI_HOME").is_some()
            || std::env::var_os("RUNEPAD_HOME").is_some()
        {
            return None;
        }
        let base = directories::BaseDirs::new()?;
        if base.data_local_dir().join("Runepad").canonicalize().ok()? != home {
            return None;
        }
        #[cfg(target_os = "macos")]
        let web = base.home_dir().join("Library/WebKit").join(ID);
        #[cfg(not(target_os = "macos"))]
        let web = base.data_local_dir().join(ID);
        Some(Self {
            data: base.data_dir().join(ID),
            web,
        })
    }

    pub(super) fn reserved(&self, path: &Path) -> bool {
        Self::reserved_in(&self.data, path)
    }

    #[cfg(windows)]
    pub(super) fn reserved_default(roaming: &Path, path: &Path) -> bool {
        Self::reserved_in(&roaming.join(ID), path)
    }

    fn reserved_in(data: &Path, path: &Path) -> bool {
        [CURRENT, PREVIEW, EXPORT].iter().any(|name| {
            let old = data.join(name);
            storage::same_file(path, &old)
                || (path
                    .file_name()
                    .is_some_and(|file| file.eq_ignore_ascii_case(name))
                    && path
                        .parent()
                        .is_some_and(|dir| storage::same_file(dir, data)))
        })
    }

    fn preference_input(&self) -> Result<Option<PreferenceInput>, String> {
        if let Some(bytes) = read_optional(&self.data.join(EXPORT), 2 * 1024 * 1024)? {
            return Ok(Some(PreferenceInput::Export(bytes)));
        }
        Ok(local_storage::locate(&self.web)?.map(PreferenceInput::Database))
    }

    // A failed read leaves all five WebView fields at their original defaults.
    // Bind the retry to this profile and those defaults, without storing paths,
    // history or settings outside the session. No marker means no second import.
    fn retry_key(&self) -> Result<String, String> {
        let defaults = Layout::default();
        let key = serde_json::to_vec(&(
            "Runepad WebView retry v1",
            &self.data,
            &self.web,
            &defaults.font_family,
            &defaults.font_fallbacks,
            defaults.font_size,
            &defaults.syntax_theme,
            &defaults.locale,
        ))
        .map_err(|e| e.to_string())?;
        Ok(blake3::hash(&key).to_hex().to_string())
    }

    fn retry_pending(&self, home: &Path) -> Result<bool, String> {
        let Some(marker) = read_optional(&home.join(PENDING), 64)? else {
            return Ok(false);
        };
        if marker != self.retry_key()?.as_bytes() {
            return Err("The legacy source or preference defaults changed.".into());
        }
        Ok(true)
    }

    pub(super) fn queue_retry(&self, home: &Path) -> Result<(), String> {
        let path = home.join(PENDING);
        if self.retry_pending(home)? {
            return Ok(());
        }
        let key = self.retry_key()?;
        storage::atomic_write_checked(&path, key.as_bytes(), || {
            if read_optional(&path, 64)?.is_some() {
                return Err("Preferences marker changed.".into());
            }
            Ok(())
        })
    }

    pub(super) fn retry_preferences(
        &self,
        home: &Path,
        layout: &Layout,
    ) -> Result<Option<(Layout, PathBuf, bool)>, String> {
        if !self.retry_pending(home)? {
            return Ok(None);
        }
        let defaults = Layout::default();
        let input = self
            .preference_input()?
            .ok_or("Legacy preferences not found.")?;
        // Never accumulate a fresh full database backup on every failed launch.
        // Only a successful retry is promoted from a private staging directory.
        let stage = super::stage_backup(home, "preferences-")?;
        let prefs = input.read(stage.path())?;
        let mut recovered = defaults.clone();
        let status = prefs.apply(&mut recovered);
        // Keep the retry marker if nothing could be decoded. A bad field
        // must not block the other settings or an independent recent list.
        let repaired = recovered.sanitize() || status.damaged;
        if repaired && !status.usable {
            return Err("Invalid legacy preferences.".into());
        }
        let mut merged = layout.clone();
        if layout.font_family == defaults.font_family
            && layout.font_fallbacks == defaults.font_fallbacks
        {
            merged.font_family = recovered.font_family;
            merged.font_fallbacks = recovered.font_fallbacks;
        }
        if layout.font_size == defaults.font_size {
            merged.font_size = recovered.font_size;
        }
        if layout.syntax_theme == defaults.syntax_theme {
            merged.syntax_theme = recovered.syntax_theme;
        }
        if layout.locale == defaults.locale {
            merged.locale = recovered.locale;
        }
        if !layout.skip_legacy_recent && layout.recent.is_empty() {
            merged.recent = recovered.recent;
        }
        Ok(Some((merged, stage.keep(), repaired)))
    }

    pub(super) fn finish_retry(&self, home: &Path) -> Result<(), String> {
        let path = home.join(PENDING);
        if !self.retry_pending(home)? {
            return Err("Preferences marker changed.".into());
        }
        std::fs::remove_file(path).map_err(|e| e.to_string())
    }

    pub(super) fn import(&self, home: &Path) -> Result<Option<Imported>, String> {
        if storage::same_file(home, &self.data) {
            return Err("Choose a separate destination for migration.".into());
        }
        let main = self.data.join(CURRENT);
        let original = read_optional(&main, LIMIT)?;
        let (preview, preview_error) =
            match read_optional(&self.data.join(PREVIEW), 4 * 1024 * 1024) {
                Ok(preview) => (preview, None),
                // A Tauri preview never contains drafts. It is optional only when
                // an authoritative main session exists and passes validation below.
                Err(e) if original.is_some() => (None, Some(e)),
                Err(e) => return Err(e),
            };
        let input = self.preference_input();
        if original.is_none() && preview.is_none() && matches!(input, Ok(None)) {
            return Ok(None);
        }

        let backup = new_backup(home, "tauri-")?;
        for (name, contents) in [(CURRENT, &original), (PREVIEW, &preview)] {
            if let Some(bytes) = contents {
                storage::atomic_write(&backup.join(name), bytes)?;
            }
        }
        if original.is_none() && preview.is_some() {
            return Err(format!(
                "Only the old preview remains. It cannot restore drafts. Backup: {}",
                backup.display()
            ));
        }
        let (mut snapshot, mut damaged) = match &original {
            Some(bytes) => serde_json::from_slice::<OldSession>(bytes)
                .map_err(|e| format!("{}: {e}", main.display()))?
                .convert()?,
            None => (
                Snapshot {
                    version: 1,
                    layout: Layout::default(),
                    tabs: vec![],
                },
                false,
            ),
        };
        let warning = match input.and_then(|v| v.map(|i| i.read(&backup)).transpose()) {
            Ok(prefs) => {
                if let Some(prefs) = prefs {
                    damaged |= prefs.apply(&mut snapshot.layout).damaged;
                }
                None
            }
            Err(e) => Some(e),
        };
        damaged |= snapshot.layout.sanitize();
        if read_optional(&main, LIMIT)? != original {
            return Err(
                "The old session changed during import. Close the old editor and retry.".into(),
            );
        }
        let protected = snapshot
            .tabs
            .iter()
            .filter(|tab| {
                tab.doc.path.is_some() && tab.draft.is_some() && tab.doc.fingerprint.is_none()
            })
            .count();
        let mut notice = format!(
            "已导入旧版数据，原文件保持不变。备份位置\nImported legacy data. Original files preserved. Backup location\n{}",
            backup.display(),
        );
        if protected > 0 {
            notice.push_str(&format!("\n有 {protected} 份草稿无法验证原文件，请另存。\nUse Save As for {protected} draft(s) with unverified originals."));
        }
        if let Some(error) = preview_error {
            notice.push_str(&format!("\n旧版预览无法备份，已从完整会话恢复。预览原件保留。\nCould not back up the legacy preview. Restored the full session and left the preview in place.\n{error}"));
        }
        let retry_preferences = warning.is_some();
        if damaged || warning.is_some() {
            notice.push_str("\n部分旧版设置或最近记录无法读取，已跳过。\nSome legacy preferences or recent files could not be read and were skipped.");
            if let Some(error) = warning {
                notice.push_str(&format!("\n{error}"));
            }
        }
        Ok(Some(Imported {
            snapshot,
            notice,
            retry_preferences,
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldSession {
    version: u32,
    tabs: Vec<OldTab>,
    #[serde(flatten)]
    layout: serde_json::Map<String, serde_json::Value>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct OldLayout {
    #[serde(default)]
    active_index: usize,
    explorer_root: Option<PathBuf>,
    #[serde(default)]
    expanded_paths: Vec<PathBuf>,
    theme: Option<String>,
    #[serde(default)]
    sidebar_collapsed: bool,
    sidebar_width: Option<u32>,
    window_state: Option<WindowState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldTab {
    filepath: Option<PathBuf>,
    #[serde(default)]
    filename: serde_json::Value,
    #[serde(default)]
    language: serde_json::Value,
    #[serde(default)]
    is_new: bool,
    encoding: String,
    line_ending: String,
    content: Option<String>,
    #[serde(default)]
    is_dirty: bool,
    disk_fingerprint: Option<String>,
}

#[cfg(unix)]
type FileIdentity = (u64, u64);
#[cfg(not(unix))]
type FileIdentity = same_file::Handle;

fn verified_file(path: &Path) -> Option<(PathBuf, FileIdentity)> {
    let resolved = storage::canonical(path).ok()?;
    let metadata = resolved.symlink_metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    // Never open a FIFO or device to deduplicate an untrusted session path.
    // POSIX metadata already contains the hard-link identity.
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        (metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let identity = same_file::Handle::from_path(&resolved).ok()?;
    Some((resolved, identity))
}

impl OldSession {
    fn convert(self) -> Result<(Snapshot<String>, bool), String> {
        if !matches!(self.version, 1 | 2) {
            return Err(format!(
                "Unsupported legacy session version: {}",
                self.version
            ));
        }
        let (old, damaged) = preferences::<OldLayout>(self.layout.into());
        let mut layout = Layout {
            root: old.explorer_root,
            expanded: old.expanded_paths,
            collapsed: old.sidebar_collapsed,
            sidebar_width: old.sidebar_width.unwrap_or(250),
            mode: match old.theme.as_deref() {
                Some("dark") => Mode::Dark,
                Some("light") => Mode::Light,
                _ => Mode::System,
            },
            window: old.window_state.map(|w| WindowState {
                physical: true,
                ..w
            }),
            ..Layout::default()
        };
        let mut paths = HashMap::new();
        let mut identities = HashMap::new();
        let mut tabs = Vec::new();
        for (index, t) in self.tabs.into_iter().enumerate() {
            if t.content.is_none() && (t.is_dirty || (!t.is_new && t.filepath.is_none())) {
                return Err(format!(
                    "Missing draft in legacy tab {}. Originals preserved.",
                    index + 1
                ));
            }
            let (mut path, identity) = match t.filepath.as_deref().and_then(verified_file) {
                Some((resolved, identity)) => (Some(resolved), Some(identity)),
                None => (t.filepath, None),
            };
            let label = t
                .filename
                .as_str()
                .or_else(|| path.as_deref()?.file_name()?.to_str())
                .map(str::to_owned);
            // v1 can carry text without a dirty flag. In particular, an empty
            // body with a disk path may be a deliberate deletion.
            let draft = t
                .content
                .filter(|s| t.is_dirty || path.is_some() || !s.is_empty());
            let mut fingerprint = None;
            if let Some(p) = &path {
                let previous = paths
                    .get(p)
                    .or_else(|| identity.as_ref().and_then(|id| identities.get(id)));
                if let Some(&owner) = previous {
                    if draft.is_none() {
                        if index == old.active_index {
                            layout.active = owner;
                        }
                        continue;
                    }
                    path = None;
                } else {
                    paths.insert(p.clone(), tabs.len());
                    if let Some(identity) = identity {
                        identities.insert(identity, tabs.len());
                        if let Some(sha) = t.disk_fingerprint {
                            fingerprint = storage::legacy_fingerprint(p, &sha);
                        }
                    }
                }
            }
            if path.is_none()
                && let Some(name) = label
            {
                let meta = super::Scratch {
                    name,
                    language: t.language.as_str().unwrap_or_default().to_owned(),
                };
                if meta.valid() {
                    layout.scratch.insert(tabs.len(), meta);
                }
            }
            if index == old.active_index {
                layout.active = tabs.len();
            }
            tabs.push(Saved {
                doc: Document {
                    large_on_disk: false,
                    over_open_limit: false,
                    path,
                    encoding: t.encoding,
                    eol: if t.line_ending == "CRLF" {
                        "CRLF"
                    } else {
                        "LF"
                    }
                    .into(),
                    fingerprint,
                },
                draft,
                position: (0, 0),
            });
        }
        Ok((
            Snapshot {
                version: 1,
                layout,
                tabs,
            },
            damaged,
        ))
    }
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
