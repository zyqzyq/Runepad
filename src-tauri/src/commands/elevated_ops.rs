// Runepad | Module: elevated_ops | Depends on: serde, tauri, windows-sys

use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};

use crate::utils::path::validate_path_for_write;

pub const ELEVATED_EDIT_FLAG: &str = "--runepad-elevated-edit";
const HANDOFF_DIR: &str = "elevated-handoff";
const HANDOFF_MAX_CONTENT_BYTES: usize = 10 * 1024 * 1024;
const READY_TIMEOUT: Duration = Duration::from_secs(30);
static HANDOFF_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ElevatedDraft {
    pub path: String,
    pub content: String,
    pub encoding: String,
    pub line_ending: String,
    pub modified_ms: Option<u64>,
    pub fingerprint: Option<String>,
}

#[derive(Default)]
pub struct ElevatedModeState {
    draft: RwLock<Option<ElevatedDraft>>,
    allowed_path: RwLock<Option<PathBuf>>,
}

impl ElevatedModeState {
    fn activate(&self, draft: ElevatedDraft, allowed_path: PathBuf) -> Result<(), String> {
        *self
            .draft
            .write()
            .map_err(|_| "Elevated editor state is unavailable.".to_string())? = Some(draft);
        *self
            .allowed_path
            .write()
            .map_err(|_| "Elevated editor state is unavailable.".to_string())? = Some(allowed_path);
        Ok(())
    }

    pub fn allowed_path(&self) -> Result<Option<PathBuf>, String> {
        self.allowed_path
            .read()
            .map(|path| path.clone())
            .map_err(|_| "Elevated editor state is unavailable.".to_string())
    }
}

fn handoff_status_path(request_path: &Path, extension: &str) -> PathBuf {
    request_path.with_extension(extension)
}

fn elevated_request_from_args_iter<I>(args: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == ELEVATED_EDIT_FLAG {
            return args.next().map(PathBuf::from);
        }
    }
    None
}

pub fn elevated_request_from_args() -> Option<PathBuf> {
    elevated_request_from_args_iter(std::env::args_os().skip(1))
}

fn expected_handoff_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|path| path.join(HANDOFF_DIR))
        .map_err(|e| format!("Cannot resolve elevated handoff directory: {e}"))
}

fn unique_request_path(dir: &Path) -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let counter = HANDOFF_COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(
        "request-{}-{timestamp}-{counter}.json",
        std::process::id()
    ))
}

fn validate_handoff_path(app: &AppHandle, request_path: &Path) -> Result<PathBuf, String> {
    let expected_dir = expected_handoff_dir(app)?
        .canonicalize()
        .map_err(|e| format!("Elevated handoff directory is unavailable: {e}"))?;
    let canonical = request_path
        .canonicalize()
        .map_err(|e| format!("Elevated handoff request is unavailable: {e}"))?;

    if canonical.parent() != Some(expected_dir.as_path())
        || canonical.extension() != Some(OsStr::new("json"))
        || !canonical
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("request-"))
    {
        return Err("Elevated handoff request is invalid.".to_string());
    }
    Ok(canonical)
}

pub fn initialize_elevated_mode(app: &AppHandle, request_path: &Path) -> Result<(), String> {
    let error_path = handoff_status_path(request_path, "error");
    let result = (|| {
        let canonical_request = validate_handoff_path(app, request_path)?;
        let bytes = std::fs::read(&canonical_request)
            .map_err(|e| format!("Cannot read elevated handoff request: {e}"))?;
        let draft: ElevatedDraft = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Cannot parse elevated handoff request: {e}"))?;
        if draft.content.len() > HANDOFF_MAX_CONTENT_BYTES {
            return Err("Elevated handoff content is larger than 10MB.".to_string());
        }

        let allowed_path = validate_path_for_write(&draft.path)?;
        let state = app.state::<ElevatedModeState>();
        state.activate(draft, allowed_path)?;

        std::fs::remove_file(&canonical_request)
            .map_err(|e| format!("Cannot consume elevated handoff request: {e}"))?;
        std::fs::write(handoff_status_path(request_path, "ready"), b"ready")
            .map_err(|e| format!("Cannot acknowledge elevated handoff request: {e}"))?;
        Ok(())
    })();

    if let Err(message) = &result {
        let _ = std::fs::write(&error_path, message.as_bytes());
        let _ = std::fs::remove_file(request_path);
    }
    result
}

#[tauri::command]
pub fn get_elevated_launch(
    state: State<'_, ElevatedModeState>,
) -> Result<Option<ElevatedDraft>, String> {
    state
        .draft
        .read()
        .map(|draft| draft.clone())
        .map_err(|_| "Elevated editor state is unavailable.".to_string())
}

fn wait_for_handoff_ready(request_path: &Path) -> Result<(), String> {
    let ready_path = handoff_status_path(request_path, "ready");
    let error_path = handoff_status_path(request_path, "error");
    let started = std::time::Instant::now();
    while started.elapsed() < READY_TIMEOUT {
        if ready_path.exists() {
            let _ = std::fs::remove_file(&ready_path);
            return Ok(());
        }
        if error_path.exists() {
            let message = std::fs::read_to_string(&error_path)
                .unwrap_or_else(|_| "Elevated editor could not accept the file.".to_string());
            let _ = std::fs::remove_file(&error_path);
            return Err(message);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("Timed out waiting for the elevated editor to start.".to_string())
}

#[cfg(windows)]
fn quote_windows_arg(value: &OsStr) -> OsString {
    let text = value.to_string_lossy();
    let escaped = text.replace('"', "\\\"");
    OsString::from(format!("\"{escaped}\""))
}

#[cfg(windows)]
fn launch_elevated_process(exe: &Path, request_path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_CANCELLED};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NO_CONSOLE, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    let verb = wide(OsStr::new("runas"));
    let file = wide(exe.as_os_str());
    let mut parameter_value = OsString::from(ELEVATED_EDIT_FLAG);
    parameter_value.push(" ");
    parameter_value.push(quote_windows_arg(request_path.as_os_str()));
    let parameters = wide(parameter_value.as_os_str());
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NO_CONSOLE;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.nShow = SW_SHOWNORMAL;

    // SAFETY: All pointers reference NUL-terminated buffers that remain alive for the call,
    // and the structure size is initialized according to ShellExecuteExW's contract.
    let launched = unsafe { ShellExecuteExW(&mut info) };
    if launched == 0 {
        let code = unsafe { GetLastError() };
        if code == ERROR_CANCELLED {
            return Err("Administrator permission request was canceled.".to_string());
        }
        return Err(format!(
            "Failed to start elevated editor (Windows error {code})."
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch_elevated_process(_exe: &Path, _request_path: &Path) -> Result<(), String> {
    Err("Opening an administrator editor is only supported on Windows.".to_string())
}

#[tauri::command]
pub async fn launch_elevated_editor(
    app: AppHandle,
    path: String,
    content: String,
    encoding: String,
    line_ending: String,
    modified_ms: Option<u64>,
    fingerprint: Option<String>,
) -> Result<(), String> {
    if app.state::<ElevatedModeState>().allowed_path()?.is_some() {
        return Err("The editor is already running with administrator permission.".to_string());
    }
    if content.len() > HANDOFF_MAX_CONTENT_BYTES {
        return Err("Elevated handoff content is larger than 10MB.".to_string());
    }

    let validated = validate_path_for_write(&path)?;
    let draft = ElevatedDraft {
        path: validated.to_string_lossy().into_owned(),
        content,
        encoding,
        line_ending,
        modified_ms,
        fingerprint,
    };
    let dir = expected_handoff_dir(&app)?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Cannot create elevated handoff directory: {e}"))?;
    let request_path = unique_request_path(&dir);
    let payload = serde_json::to_vec(&draft)
        .map_err(|e| format!("Cannot serialize elevated handoff request: {e}"))?;
    let mut request = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&request_path)
        .map_err(|e| format!("Cannot create elevated handoff request: {e}"))?;
    use std::io::Write;
    request
        .write_all(&payload)
        .map_err(|e| format!("Cannot write elevated handoff request: {e}"))?;
    drop(request);

    let exe =
        std::env::current_exe().map_err(|e| format!("Cannot locate Runepad executable: {e}"))?;
    let wait_path = request_path.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        launch_elevated_process(&exe, &wait_path)?;
        wait_for_handoff_ready(&wait_path)
    })
    .await
    .map_err(|e| format!("Elevated editor launch task failed: {e}"))?;

    if result.is_err() {
        let _ = tokio::fs::remove_file(&request_path).await;
        let _ = tokio::fs::remove_file(handoff_status_path(&request_path, "ready")).await;
        let _ = tokio::fs::remove_file(handoff_status_path(&request_path, "error")).await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_elevated_request_argument() {
        let path = elevated_request_from_args_iter([
            OsString::from("--other"),
            OsString::from(ELEVATED_EDIT_FLAG),
            OsString::from("C:\\Temp\\request.json"),
        ]);
        assert_eq!(path, Some(PathBuf::from("C:\\Temp\\request.json")));
    }

    #[test]
    fn ignores_missing_elevated_request_value() {
        let path = elevated_request_from_args_iter([OsString::from(ELEVATED_EDIT_FLAG)]);
        assert_eq!(path, None);
    }
}
