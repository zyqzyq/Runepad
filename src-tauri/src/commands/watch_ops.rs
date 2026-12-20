// Runepad | Module: watch_ops | Depends on: notify, utils::path, tauri

use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, State};

use crate::utils::path::{validate_path_for_write, validate_user_path};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirChangedPayload {
    pub kind: String,
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct WatchTarget {
    pub path: String,
    pub recursive: bool,
    #[serde(default)]
    pub is_file: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct WatchSpec {
    path: PathBuf,
    is_file: bool,
    recursive: bool,
}

pub struct WatchState {
    inner: Mutex<WatchInner>,
}

struct WatchInner {
    watcher: Option<RecommendedWatcher>,
    active: Vec<WatchSpec>,
}

impl Default for WatchState {
    fn default() -> Self {
        Self {
            inner: Mutex::new(WatchInner {
                watcher: None,
                active: Vec::new(),
            }),
        }
    }
}

fn event_kind_label(kind: &EventKind) -> &'static str {
    match kind {
        EventKind::Create(_) => "create",
        EventKind::Modify(_) => "modify",
        EventKind::Remove(_) => "remove",
        EventKind::Any => "modify",
        EventKind::Access(_) => "modify",
        EventKind::Other => "rename",
    }
}

fn should_emit_event(kind: &EventKind) -> bool {
    !matches!(kind, EventKind::Access(_) | EventKind::Any)
}

fn stop_watching(inner: &mut WatchInner) {
    inner.watcher = None;
    inner.active.clear();
}

fn resolve_watch_spec(target: &WatchTarget) -> Result<WatchSpec, String> {
    // A restored document may have been moved while Runepad was closed.
    // Keep watching its directory for recreation instead of aborting the
    // setup of every other file watch.
    if target.is_file {
        let path = validate_path_for_write(&target.path)?;
        if path.exists() && !path.is_file() {
            return Err(format!("{} is not a file.", target.path));
        }
        return Ok(WatchSpec {
            path,
            is_file: true,
            recursive: false,
        });
    }
    let validated = validate_user_path(&target.path)?;
    let metadata =
        std::fs::metadata(&validated).map_err(|e| format!("Cannot read path metadata: {e}"))?;

    if metadata.is_file() {
        return Ok(WatchSpec {
            path: validated,
            is_file: true,
            recursive: false,
        });
    }

    if metadata.is_dir() {
        return Ok(WatchSpec {
            path: validated,
            is_file: false,
            recursive: target.recursive,
        });
    }

    Err(format!("{} is not a file or directory.", target.path))
}

// A rename replaces the file identity. Watching a file handle directly can
// stop notifications after the first atomic save. Never forward sibling names
// unless the containing folder itself was selected in the explorer.
#[derive(Default)]
struct WatchPlan {
    roots: HashMap<PathBuf, bool>,
    files: HashSet<PathBuf>,
    folders: Vec<(PathBuf, bool)>,
}

impl WatchPlan {
    fn new(specs: &[WatchSpec]) -> Self {
        let mut plan = Self::default();
        for spec in specs {
            if spec.is_file {
                if let Some(parent) = spec.path.parent() {
                    plan.roots.entry(parent.to_owned()).or_insert(false);
                    plan.files.insert(spec.path.clone());
                }
            } else {
                plan.roots.insert(spec.path.clone(), spec.recursive);
                plan.folders.push((spec.path.clone(), spec.recursive));
            }
        }
        plan
    }

    fn includes(&self, path: &Path) -> bool {
        self.files.contains(path)
            || self.folders.iter().any(|(root, recursive)| {
                path == root
                    || path.parent() == Some(root)
                    || (*recursive && path.starts_with(root))
            })
    }
}

fn start_watcher(specs: &[WatchSpec], app: &AppHandle) -> Result<RecommendedWatcher, String> {
    let app_handle = app.clone();
    let mut plan = WatchPlan::new(specs);
    let roots = std::mem::take(&mut plan.roots);
    let mut watcher = RecommendedWatcher::new(
        move |res: Result<Event, notify::Error>| {
            let event = match res {
                Ok(e) => e,
                Err(_) => return,
            };
            if !should_emit_event(&event.kind) {
                return;
            }
            let kind = event_kind_label(&event.kind).to_string();
            for changed in event.paths {
                if !plan.includes(&changed) {
                    continue;
                }
                let path_str = changed.to_string_lossy().into_owned();
                let payload = DirChangedPayload {
                    kind: kind.clone(),
                    path: path_str,
                };
                let _ = app_handle.emit("dir-changed", payload);
            }
        },
        Config::default(),
    )
    .map_err(|e| format!("Failed to start directory watcher: {e}"))?;

    for (root, recursive) in roots {
        let mode = if recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        watcher
            .watch(&root, mode)
            .map_err(|e| format!("Failed to watch {}: {e}", root.display()))?;
    }

    Ok(watcher)
}

#[tauri::command]
pub async fn sync_watched_dirs(
    targets: Vec<WatchTarget>,
    app: AppHandle,
    state: State<'_, WatchState>,
) -> Result<(), String> {
    let mut desired: Vec<WatchSpec> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for target in targets {
        let spec = resolve_watch_spec(&target)?;
        let key = (
            spec.path.to_string_lossy().into_owned(),
            spec.is_file,
            spec.recursive,
        );
        if seen.insert(key) {
            desired.push(spec);
        }
    }

    desired.sort_by(|a, b| a.path.cmp(&b.path));

    let mut inner = state
        .inner
        .lock()
        .map_err(|_| "Directory watcher is busy.".to_string())?;

    let mut current = inner.active.clone();
    current.sort_by(|a, b| a.path.cmp(&b.path));

    if desired == current {
        return Ok(());
    }

    if desired.is_empty() {
        stop_watching(&mut inner);
        return Ok(());
    }

    let watcher = start_watcher(&desired, &app)?;
    inner.active = desired;
    inner.watcher = Some(watcher);
    Ok(())
}

#[tauri::command]
pub async fn unwatch_dir(state: State<'_, WatchState>) -> Result<(), String> {
    let mut inner = state
        .inner
        .lock()
        .map_err(|_| "Directory watcher is busy.".to_string())?;
    stop_watching(&mut inner);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_watches_survive_replacement_without_reporting_siblings() {
        let dir = tempfile::tempdir().expect("directory");
        let root = dir.path().canonicalize().expect("canonical");
        let file = root.join("work.txt");
        let spec = resolve_watch_spec(&WatchTarget {
            path: file.to_string_lossy().into_owned(),
            is_file: true,
            recursive: false,
        })
        .expect("missing target");
        let plan = WatchPlan::new(&[spec]);
        assert_eq!(plan.roots.get(&root), Some(&false));
        assert!(plan.includes(&file));
        assert!(!plan.includes(&root.join("sibling.txt")));
        std::fs::write(&file, "created").expect("create");
        assert!(plan.includes(&file));
    }
}
