//! Only Runepad's two keys are consumed. Database libraries can replay logs,
//! create locks or compact a DB, so operate on a second, disposable copy.
use super::super::valid_font;
use super::{Layout, preferences, read_optional, storage};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

const SETTINGS: &str = "runepad:settings";
const RECENT: &str = "runepad:recent-files";
const MAX_DATABASE: u64 = 32 * 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    editor_font_family: Option<String>,
    editor_font_size: Option<u32>,
    editor_syntax_theme: Option<String>,
    locale: Option<String>,
}

#[derive(Default)]
pub(super) struct Preferences {
    settings: Option<String>,
    recent: Option<String>,
}

#[derive(Default)]
pub(super) struct ImportStatus {
    pub damaged: bool,
    pub usable: bool,
}

impl Preferences {
    pub(super) fn from_export(bytes: &[u8]) -> Result<Self, String> {
        let obj: serde_json::Map<String, serde_json::Value> =
            serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        let get = |key| {
            obj.get(key).map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            })
        };
        Ok(Self {
            settings: get(SETTINGS),
            recent: get(RECENT),
        })
    }

    pub(super) fn apply(self, layout: &mut Layout) -> ImportStatus {
        let mut status = ImportStatus::default();
        if let Some(value) = self.settings {
            let (s, invalid) =
                preferences::<Settings>(serde_json::from_str(&value).unwrap_or_default());
            status.damaged |= invalid;
            if let Some(css) = s.editor_font_family {
                let mut fonts = css
                    .split(',')
                    .map(|s| s.trim().trim_matches(['"', '\'']))
                    .filter(|name| valid_font(name));
                if let Some(first) = fonts.next() {
                    layout.font_family = first.to_owned();
                    layout.font_fallbacks = fonts.take(16).map(str::to_owned).collect();
                    status.usable = true;
                } else {
                    status.damaged = true;
                }
            }
            if let Some(size) = s.editor_font_size {
                if (8..=72).contains(&size) {
                    layout.font_size = size;
                    status.usable = true;
                } else {
                    status.damaged = true;
                }
            }
            if let Some(theme) = s.editor_syntax_theme {
                status.usable |= super::super::SYNTAX_THEMES.contains(&theme.as_str());
                layout.syntax_theme = theme;
            }
            if let Some(locale) = s.locale {
                status.usable |= matches!(locale.as_str(), "zh-CN" | "en-US");
                layout.locale = locale;
            }
        }
        if let Some(value) = self.recent {
            let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(&value) else {
                status.damaged = true;
                return status;
            };
            layout.recent = items
                .into_iter()
                .filter_map(|item| match item.as_str() {
                    Some(path) if !path.trim().is_empty() && !path.contains('\0') => {
                        status.usable = true;
                        Some(PathBuf::from(path))
                    }
                    _ => {
                        status.damaged = true;
                        None
                    }
                })
                .collect();
        }
        status
    }
}

// Keep keys independent even when the browser stored one invalid byte string.
// Empty JSON input is invalid and triggers the same visible migration warning.
fn read_keys(
    mut get: impl FnMut(&str) -> Result<Option<String>, String>,
) -> Result<Preferences, String> {
    match (get(SETTINGS), get(RECENT)) {
        (Err(e), Err(_)) => Err(e),
        (settings, recent) => Ok(Preferences {
            settings: settings.unwrap_or_else(|_| Some(String::new())),
            recent: recent.unwrap_or_else(|_| Some(String::new())),
        }),
    }
}

fn utf16(data: &[u8]) -> Result<String, String> {
    let (pairs, remainder) = data.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err("Truncated UTF-16 local storage value.".into());
    }
    let units = pairs
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect::<Vec<_>>();
    String::from_utf16(&units).map_err(|e| e.to_string())
}

fn backup_file(file: &Path, dest: &Path, limit: &mut u64) -> Result<(), String> {
    let data = read_optional(file, *limit)?.ok_or("Legacy database changed during backup.")?;
    *limit -= data.len() as u64;
    storage::atomic_write(dest, &data)
}

#[cfg(windows)]
pub(super) fn locate(root: &Path) -> Result<Option<PathBuf>, String> {
    for prefix in ["EBWebView/Default", "Default"] {
        let db = root.join(prefix).join("Local Storage/leveldb");
        if db.join("CURRENT").try_exists().map_err(|e| e.to_string())? {
            return Ok(Some(db));
        }
    }
    Ok(None)
}

#[cfg(windows)]
fn level_file(name: &str) -> bool {
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    name == "CURRENT"
        || name.strip_prefix("MANIFEST-").is_some_and(numeric)
        || name
            .split_once('.')
            .is_some_and(|(n, ext)| numeric(n) && matches!(ext, "ldb" | "sst" | "log"))
}

#[cfg(windows)]
pub(super) fn read(db: &Path, backup: &Path) -> Result<Preferences, String> {
    let path = db.join("LOCK");
    let _lock = if path.try_exists().map_err(|e| e.to_string())? {
        let file = fs::File::open(&path).map_err(|e| e.to_string())?;
        file.try_lock()
            .map_err(|_| "Close the old Runepad before migrating its settings.")?;
        Some(file)
    } else {
        None
    };
    let copy = backup.join("leveldb");
    let scratch = tempfile::tempdir_in(backup).map_err(|e| e.to_string())?;
    let mut left = MAX_DATABASE;
    for entry in fs::read_dir(db).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !level_file(&name) {
            continue;
        }
        let dest = copy.join(&name);
        backup_file(&entry.path(), &dest, &mut left)?;
        fs::copy(&dest, scratch.path().join(name)).map_err(|e| e.to_string())?;
    }
    // Never let CURRENT direct a third-party parser outside the disposable DB.
    let manifest = fs::read_to_string(copy.join("CURRENT")).map_err(|e| e.to_string())?;
    let manifest = manifest
        .strip_suffix('\n')
        .ok_or("Invalid LevelDB CURRENT file.")?;
    if !manifest.starts_with("MANIFEST-") || !level_file(manifest) {
        return Err("Invalid LevelDB manifest file name.".into());
    }
    std::panic::catch_unwind(|| read_chromium(scratch.path()))
        .map_err(|_| "Cannot decode legacy WebView settings.")?
}

#[cfg(windows)]
fn read_chromium(dir: &Path) -> Result<Preferences, String> {
    let opts = rusty_leveldb::Options {
        create_if_missing: false,
        paranoid_checks: true,
        ..Default::default()
    };
    let mut db = rusty_leveldb::DB::open(dir, opts).map_err(|e| e.to_string())?;
    let snapshot = db.get_snapshot();
    let get = |name: &str| -> Result<Option<String>, String> {
        for origin in ["http://tauri.localhost", "https://tauri.localhost"] {
            let key = format!("_{origin}\0\x01{name}");
            if let Some(bytes) = db
                .get_at(&snapshot, key.as_bytes())
                .map_err(|e| e.to_string())?
            {
                return match bytes.as_ref() {
                    [0, rest @ ..] => utf16(rest).map(Some),
                    [1, rest @ ..] => Ok(Some(rest.iter().copied().map(char::from).collect())),
                    _ => Err(format!("Unsupported Chromium local storage value: {name}")),
                };
            }
        }
        Ok(None)
    };
    read_keys(get)
}

#[cfg(not(windows))]
pub(super) fn locate(root: &Path) -> Result<Option<PathBuf>, String> {
    // Only search the application-specific WebKit storage tree. WebKit
    // versions use either origin names or nested opaque origin hashes.
    let mut candidates = Vec::new();
    let mut dirs = vec![(root.to_owned(), 0)];
    while let Some((dir, depth)) = dirs.pop() {
        if !dir.try_exists().map_err(|e| e.to_string())? {
            continue;
        }
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let ty = entry.file_type().map_err(|e| e.to_string())?;
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if ty.is_dir()
                && depth < 7
                && (depth > 0
                    || matches!(
                        name.as_ref(),
                        "WebsiteData" | "LocalStorage" | "localstorage" | "storage" | "Default"
                    ))
            {
                dirs.push((path, depth + 1));
            } else if ty.is_file()
                && (name == "localstorage.sqlite3"
                    || (name.starts_with("tauri_localhost_") && name.ends_with(".localstorage")))
            {
                candidates.push(path);
            }
        }
    }
    if candidates.len() > 1 {
        return Err(
            "Multiple WebKit stores found. Supply a Runepad local-storage.json export.".into(),
        );
    }
    Ok(candidates.pop())
}

#[cfg(not(windows))]
pub(super) fn read(db: &Path, backup: &Path) -> Result<Preferences, String> {
    use rusqlite::{Connection, OpenFlags, OptionalExtension, types::Value};
    let mut left = MAX_DATABASE;
    let scratch = tempfile::tempdir_in(backup).map_err(|e| e.to_string())?;
    let name = db
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Invalid WebKit database name.")?;
    for suffix in ["", "-wal", "-shm"] {
        let name = format!("{name}{suffix}");
        let path = db.with_file_name(&name);
        if !suffix.is_empty() && !path.try_exists().map_err(|e| e.to_string())? {
            continue;
        }
        let dest = backup.join(&name);
        backup_file(&path, &dest, &mut left)?;
        fs::copy(&dest, scratch.path().join(&name)).map_err(|e| e.to_string())?;
    }
    let conn =
        Connection::open_with_flags(scratch.path().join(name), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
    let get = |key: &str| -> Result<Option<String>, String> {
        let raw = conn
            .query_row("SELECT value FROM ItemTable WHERE key = ?1", [key], |row| {
                row.get::<_, Value>(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        match raw {
            None => Ok(None),
            Some(Value::Blob(data)) => utf16(&data).map(Some),
            Some(Value::Text(value)) => Ok(Some(value)),
            _ => Err(format!("Invalid WebKit value: {key}")),
        }
    };
    read_keys(get)
}
