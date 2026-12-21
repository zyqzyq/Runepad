// Runepad | Module: session_ops | Depends on: serde, tauri::Manager, tokio, utils::atomic

use crate::utils::atomic::StagedFile;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};
use tauri::{AppHandle, Manager};
use tokio::{fs, io::AsyncReadExt, sync::Mutex, task::spawn_blocking};

pub(super) const SESSION_FILE: &str = "session.json";
pub(super) const SESSION_PREVIEW_FILE: &str = "session.preview.json";
const MAX_SESSION_BYTES: usize = 128 * 1024 * 1024;
const MAX_PREVIEW_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTab {
    pub filepath: Option<String>,
    pub filename: String,
    pub is_new: bool,
    pub encoding: String,
    pub line_ending: String,
    pub language: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default)]
    pub is_dirty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_modified_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byte_length: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionWindowState {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub version: u32,
    pub active_index: usize,
    pub tabs: Vec<SessionTab>,
    pub explorer_root: Option<String>,
    pub expanded_paths: Vec<String>,
    pub theme: Option<String>,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    pub sidebar_width: Option<u32>,
    pub window_state: Option<SessionWindowState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionTabPreview {
    pub filepath: Option<String>,
    pub filename: String,
    pub is_new: bool,
    pub encoding: String,
    pub line_ending: String,
    pub language: String,
    #[serde(default)]
    pub is_dirty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_modified_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byte_length: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionPreview {
    pub version: u32,
    pub active_index: usize,
    pub tabs: Vec<SessionTabPreview>,
    pub explorer_root: Option<String>,
    pub expanded_paths: Vec<String>,
    pub theme: Option<String>,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    pub sidebar_width: Option<u32>,
    pub window_state: Option<SessionWindowState>,
}

impl From<SessionTabPreview> for SessionTab {
    fn from(tab: SessionTabPreview) -> Self {
        Self {
            filepath: tab.filepath,
            filename: tab.filename,
            is_new: tab.is_new,
            encoding: tab.encoding,
            line_ending: tab.line_ending,
            language: tab.language,
            content: None,
            is_dirty: tab.is_dirty,
            disk_modified_ms: tab.disk_modified_ms,
            disk_fingerprint: tab.disk_fingerprint,
            byte_length: tab.byte_length,
        }
    }
}

impl From<SessionPreview> for SessionSnapshot {
    fn from(session: SessionPreview) -> Self {
        Self {
            version: session.version,
            active_index: session.active_index,
            tabs: session.tabs.into_iter().map(SessionTab::from).collect(),
            explorer_root: session.explorer_root,
            expanded_paths: session.expanded_paths,
            theme: session.theme,
            sidebar_collapsed: session.sidebar_collapsed,
            sidebar_width: session.sidebar_width,
            window_state: session.window_state,
        }
    }
}

impl From<&SessionTab> for SessionTabPreview {
    fn from(tab: &SessionTab) -> Self {
        Self {
            filepath: tab.filepath.clone(),
            filename: tab.filename.clone(),
            is_new: tab.is_new,
            encoding: tab.encoding.clone(),
            line_ending: tab.line_ending.clone(),
            language: tab.language.clone(),
            is_dirty: tab.is_dirty,
            disk_modified_ms: tab.disk_modified_ms,
            disk_fingerprint: tab.disk_fingerprint.clone(),
            byte_length: tab.byte_length,
        }
    }
}

impl From<&SessionSnapshot> for SessionPreview {
    fn from(session: &SessionSnapshot) -> Self {
        Self {
            version: session.version,
            active_index: session.active_index,
            tabs: session.tabs.iter().map(SessionTabPreview::from).collect(),
            explorer_root: session.explorer_root.clone(),
            expanded_paths: session.expanded_paths.clone(),
            theme: session.theme.clone(),
            sidebar_collapsed: session.sidebar_collapsed,
            sidebar_width: session.sidebar_width,
            window_state: session.window_state.clone(),
        }
    }
}

// The frontend issues snapshots in order. Keep the FIFO lock across staging
// and both renames, and never retain or replay an old document body on exit.
#[derive(Default)]
pub struct SessionStore(Arc<Mutex<DiskState>>);

#[derive(Default)]
enum DiskState {
    #[default]
    Unread,
    Ready(Option<(u64, SystemTime)>),
}

pub(super) fn session_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map_err(|e| format!("Cannot resolve app data directory: {e}"))
}

fn disk_state(path: &Path) -> Result<Option<(u64, SystemTime)>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some((
            meta.len(),
            meta.modified().map_err(|e| e.to_string())?,
        ))),
        Ok(_) => Err("Session path is not a regular file.".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot inspect session: {e}")),
    }
}

fn validate(session: &SessionSnapshot) -> Result<(), String> {
    if !matches!(session.version, 1 | 2) {
        return Err(format!("Unsupported session version: {}", session.version));
    }
    if session
        .tabs
        .iter()
        .any(|tab| tab.is_dirty && tab.content.is_none())
    {
        return Err("Session is missing an unsaved document. Original file preserved.".into());
    }
    Ok(())
}

// Enforce the limit as JSON is escaped, not after allocating an arbitrarily
// large serialization. The maximum applies to the complete compact document.
struct LimitedJson {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for LimitedJson {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other(format!(
                "Session exceeds {} MiB. Save large drafts to disk first.",
                self.limit / (1024 * 1024)
            )));
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn serialize(value: &impl Serialize, limit: usize) -> Result<Vec<u8>, String> {
    let mut out = LimitedJson {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut out, value)
        .map_err(|e| format!("Failed to serialize session: {e}"))?;
    Ok(out.bytes)
}

// A preview is only a hint. Never restore stale metadata after a failed pair
// of renames, and never let a bad preview prevent loading the canonical file.
fn preview(dir: &Path) -> Option<SessionPreview> {
    let (_, full_time) = disk_state(&dir.join(SESSION_FILE)).ok()??;
    let path = dir.join(SESSION_PREVIEW_FILE);
    let (size, preview_time) = disk_state(&path).ok()??;
    if size > MAX_PREVIEW_BYTES as u64 || preview_time < full_time {
        return None;
    }
    let mut bytes = Vec::with_capacity(size as usize + 1);
    std::fs::File::open(path)
        .ok()?
        .take(MAX_PREVIEW_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_PREVIEW_BYTES {
        return None;
    }
    let preview: SessionPreview = serde_json::from_slice(&bytes).ok()?;
    matches!(preview.version, 1 | 2).then_some(preview)
}

pub fn load_session_preview_window_state(app: &AppHandle) -> Option<SessionWindowState> {
    preview(&session_dir(app).ok()?)?.window_state
}

impl SessionStore {
    async fn load(&self, dir: &Path) -> Result<Option<SessionSnapshot>, String> {
        let mut state = self.0.lock().await;
        // Failed loads leave the original file in place and inhibit saves.
        *state = DiskState::Unread;
        let path = dir.join(SESSION_FILE);
        let stamp = disk_state(&path)?;
        let Some((size, _)) = stamp else {
            if disk_state(&dir.join(SESSION_PREVIEW_FILE))?.is_some() {
                return Err(
                    "Only the session preview remains. It cannot recover unsaved content.".into(),
                );
            }
            *state = DiskState::Ready(None);
            return Ok(None);
        };
        if size > MAX_SESSION_BYTES as u64 {
            return Err("Session exceeds 128 MiB. Original file preserved.".into());
        }
        let mut bytes = Vec::with_capacity(size as usize + 1);
        fs::File::open(&path)
            .await
            .map_err(|e| format!("Cannot open session: {e}"))?
            .take(MAX_SESSION_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| format!("Failed to read session: {e}"))?;
        if bytes.len() as u64 != size || disk_state(&path)? != stamp {
            return Err("Session changed during recovery. Original file preserved.".into());
        }
        let snapshot = spawn_blocking(move || {
            let snapshot = serde_json::from_slice(&bytes)
                .map_err(|e| format!("Failed to parse session. Original file preserved: {e}"))?;
            validate(&snapshot)?;
            Ok::<_, String>(snapshot)
        })
        .await
        .map_err(|e| e.to_string())??;
        *state = DiskState::Ready(stamp);
        Ok(Some(snapshot))
    }

    async fn save(&self, dir: &Path, session: SessionSnapshot) -> Result<(), String> {
        let mut state = self.0.clone().lock_owned().await;
        let DiskState::Ready(expected) = *state else {
            return Err("Session was not loaded successfully. Original file preserved.".into());
        };
        let (body, header) = spawn_blocking(move || {
            validate(&session)?;
            let body = serialize(&session, MAX_SESSION_BYTES)?;
            let header = serialize(&SessionPreview::from(&session), MAX_PREVIEW_BYTES);
            Ok::<_, String>((body, header))
        })
        .await
        .map_err(|e| e.to_string())??;
        fs::create_dir_all(dir)
            .await
            .map_err(|e| format!("Cannot create session directory: {e}"))?;
        let path = dir.join(SESSION_FILE);
        let full = StagedFile::prepare(&path, &body)
            .await
            .map_err(|e| e.to_string())?;
        // Commit the recovery data first. An unavailable or oversized layout
        // cache must never disable checkpoints for unsaved documents.
        let _state = spawn_blocking(move || {
            if disk_state(&path)? != expected {
                return Err("Session changed on disk. Original file preserved.".into());
            }
            full.commit().map_err(|e| e.to_string())?;
            *state = DiskState::Ready(disk_state(&path)?);
            Ok::<_, String>(state)
        })
        .await
        .map_err(|e| e.to_string())??;
        if let Ok(header) = header {
            if let Ok(preview) = StagedFile::prepare(&dir.join(SESSION_PREVIEW_FILE), &header).await
            {
                let _ = spawn_blocking(move || preview.commit()).await;
            }
        }
        Ok(())
    }

    async fn clear(&self, dir: &Path) -> Result<(), String> {
        let mut state = self.0.lock().await;
        for name in [SESSION_PREVIEW_FILE, SESSION_FILE] {
            match fs::remove_file(dir.join(name)).await {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(format!("Cannot clear session: {e}")),
            }
        }
        *state = DiskState::Ready(None);
        Ok(())
    }
}

#[tauri::command]
pub async fn save_session(
    app: AppHandle,
    store: tauri::State<'_, SessionStore>,
    session: SessionSnapshot,
) -> Result<(), String> {
    store.save(&session_dir(&app)?, session).await
}

#[tauri::command]
pub async fn load_session(
    app: AppHandle,
    store: tauri::State<'_, SessionStore>,
) -> Result<Option<SessionSnapshot>, String> {
    store.load(&session_dir(&app)?).await
}

#[tauri::command]
pub async fn load_session_preview(
    app: AppHandle,
    store: tauri::State<'_, SessionStore>,
) -> Result<Option<SessionSnapshot>, String> {
    let dir = session_dir(&app)?;
    let _guard = store.inner().0.lock().await;
    spawn_blocking(move || preview(&dir).map(SessionSnapshot::from))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn clear_session(
    app: AppHandle,
    store: tauri::State<'_, SessionStore>,
) -> Result<(), String> {
    store.clear(&session_dir(&app)?).await
}

#[cfg(test)]
#[path = "tests/session_ops_tests.rs"]
mod tests;
