//! One-way Tauri import. The only files ever written are private copies under
//! the new profile. Never open a live WebView database with a writable library.
use super::{
    BACKUPS, CURRENT, Document, Layout, Mode, Saved, Snapshot, WindowState, read_optional, storage,
};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

#[path = "local_storage.rs"]
mod local_storage;

const ID: &str = "com.zyqzyq.runepad";
const PREVIEW: &str = "session.preview.json";
const EXPORT: &str = "local-storage.json";
const LIMIT: u64 = 128 * 1024 * 1024;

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
        [CURRENT, PREVIEW, EXPORT].iter().any(|name| {
            let old = self.data.join(name);
            same_file::is_same_file(path, &old).unwrap_or(false)
                || (path
                    .file_name()
                    .is_some_and(|file| file.eq_ignore_ascii_case(name))
                    && path.parent().is_some_and(|dir| {
                        same_file::is_same_file(dir, &self.data).unwrap_or(false)
                    }))
        })
    }

    pub(super) fn import(&self, home: &Path) -> Result<Option<(Snapshot<String>, String)>, String> {
        if same_file::is_same_file(home, &self.data).unwrap_or(false) {
            return Err("Choose a separate destination for migration.".into());
        }
        let main = self.data.join(CURRENT);
        let original = read_optional(&main, LIMIT)?;
        let preview = read_optional(&self.data.join(PREVIEW), 4 * 1024 * 1024)?;
        let export = read_optional(&self.data.join(EXPORT), 2 * 1024 * 1024)?;
        let database = if export.is_none() {
            local_storage::locate(&self.web)?
        } else {
            None
        };
        if original.is_none() && preview.is_none() && database.is_none() && export.is_none() {
            return Ok(None);
        }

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
        let backup = tempfile::Builder::new()
            .prefix("tauri-")
            .tempdir_in(backups)
            .map_err(|e| e.to_string())?
            .keep();
        for (name, contents) in [(CURRENT, &original), (PREVIEW, &preview), (EXPORT, &export)] {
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
        let mut snapshot = match &original {
            Some(bytes) => serde_json::from_slice::<OldSession>(bytes)
                .map_err(|e| format!("{}: {e}", main.display()))?
                .convert()?,
            None => Snapshot {
                version: 1,
                layout: Layout::default(),
                tabs: vec![],
            },
        };
        let prefs = match (export, database) {
            (Some(bytes), _) => local_storage::Preferences::from_export(&bytes)?,
            (_, Some(path)) => local_storage::read(&path, &backup)?,
            _ => local_storage::Preferences::default(),
        };
        prefs.apply(&mut snapshot.layout)?;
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
        Ok(Some((snapshot, notice)))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldSession {
    version: u32,
    #[serde(default)]
    active_index: usize,
    tabs: Vec<OldTab>,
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
    is_new: bool,
    encoding: String,
    line_ending: String,
    content: Option<String>,
    #[serde(default)]
    is_dirty: bool,
    disk_fingerprint: Option<String>,
}

impl OldSession {
    fn convert(self) -> Result<Snapshot<String>, String> {
        if !matches!(self.version, 1 | 2) {
            return Err(format!(
                "Unsupported legacy session version: {}",
                self.version
            ));
        }
        let mut layout = Layout {
            root: self.explorer_root,
            expanded: self.expanded_paths,
            collapsed: self.sidebar_collapsed,
            sidebar_width: self.sidebar_width.unwrap_or(250),
            mode: match self.theme.as_deref() {
                Some("dark") => Mode::Dark,
                Some("light") => Mode::Light,
                _ => Mode::System,
            },
            window: self.window_state.map(|w| WindowState {
                physical: true,
                ..w
            }),
            ..Layout::default()
        };
        let mut paths = HashSet::new();
        let mut tabs = Vec::new();
        for (index, t) in self.tabs.into_iter().enumerate() {
            if t.content.is_none() && (t.is_dirty || (!t.is_new && t.filepath.is_none())) {
                return Err(format!(
                    "Missing draft in legacy tab {}. Originals preserved.",
                    index + 1
                ));
            }
            let mut path = t.filepath.map(|p| storage::canonical(&p).unwrap_or(p));
            // v1 can carry text without a dirty flag. In particular, an empty
            // body with a disk path may be a deliberate deletion.
            let draft = t
                .content
                .filter(|s| t.is_dirty || path.is_some() || !s.is_empty());
            if let Some(p) = &path
                && !paths.insert(p.clone())
            {
                if draft.is_none() {
                    continue;
                }
                path = None;
            }
            let fingerprint = match (&path, &draft, t.disk_fingerprint) {
                (Some(p), Some(_), Some(sha)) => storage::legacy_fingerprint(p, &sha),
                _ => None,
            };
            if index == self.active_index {
                layout.active = tabs.len();
            }
            tabs.push(Saved {
                doc: Document {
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
        Ok(Snapshot {
            version: 1,
            layout,
            tabs,
        })
    }
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
