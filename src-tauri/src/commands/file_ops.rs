// Runepad | Module: file_ops | Depends on: same-file, sha2, tokio, elevated_ops, session_ops, utils

use super::elevated_ops::ElevatedModeState;
use super::session_ops::{session_dir, SESSION_FILE, SESSION_PREVIEW_FILE};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};
use tokio::{fs, io::AsyncReadExt, sync::Mutex, task::spawn_blocking};

use crate::utils::atomic::StagedFile;
use crate::utils::encoding::{decode_file_content, encode_file_content};
use crate::utils::path::{
    detect_line_ending, normalize_line_endings, validate_path_for_write, validate_user_path,
};

const MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;
const TOO_LARGE: &str = "File is larger than 10MB and cannot be opened.";
const CONFLICT: &str = "File changed or disappeared on disk. Save As to a different file.";
const RESERVED: &str = "This file is reserved for Runepad session recovery.";

// Order the entire transaction, including validation and replacement. A second
// write against the same base version must observe the first write's result.
static WRITE_ORDER: Mutex<()> = Mutex::const_new(());

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadFileResult {
    pub content: String,
    pub encoding: String,
    pub line_ending: String,
    pub modified_ms: u64,
    pub fingerprint: String,
    pub byte_length: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteFileResult {
    pub modified_ms: u64,
    pub fingerprint: String,
    pub byte_length: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMetadataResult {
    pub modified_ms: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCommandError {
    pub code: &'static str,
    pub message: String,
}

impl FileCommandError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<String> for FileCommandError {
    fn from(message: String) -> Self {
        Self::new("write_failed", message)
    }
}

impl From<std::io::Error> for FileCommandError {
    fn from(error: std::io::Error) -> Self {
        let code = if error.kind() == ErrorKind::PermissionDenied {
            "permission_denied"
        } else {
            "write_failed"
        };
        Self::new(code, error.to_string())
    }
}

fn modified_ms(metadata: &std::fs::Metadata) -> Result<u64, String> {
    let modified = metadata
        .modified()
        .map_err(|e| format!("Cannot read file modified time: {e}"))?;
    let duration = modified
        .duration_since(UNIX_EPOCH)
        .map_err(|e| format!("Invalid file modified time: {e}"))?;
    Ok(duration.as_millis().min(u128::from(u64::MAX)) as u64)
}

fn same_file_if_present(left: &Path, right: &Path) -> Result<bool, String> {
    match same_file::is_same_file(left, right) {
        Ok(same) => Ok(same),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("Cannot check file identity: {e}")),
    }
}

// The session writer has a separate lock. User documents must never address
// either of its destinations, even before the first snapshot has been created.
fn protect_session(dir: &Path, resolved: &Path) -> Result<(), String> {
    let parent = resolved.parent().ok_or("Invalid document path.")?;
    let name = resolved
        .file_name()
        .ok_or("Invalid document name.")?
        .to_string_lossy();
    #[cfg(windows)]
    let name = name
        .split(':')
        .next()
        .unwrap_or_default()
        .trim_end_matches(['.', ' ']);
    let names = [SESSION_FILE, SESSION_PREVIEW_FILE];
    if names
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
        && same_file_if_present(parent, dir)?
    {
        return Err(RESERVED.into());
    }
    // Canonical paths alone do not identify hard links or all filesystem aliases.
    if resolved.is_file() {
        for reserved in names {
            if same_file_if_present(resolved, &dir.join(reserved))? {
                return Err(RESERVED.into());
            }
        }
    }
    Ok(())
}

async fn document_path(dir: PathBuf, path: String) -> Result<PathBuf, String> {
    spawn_blocking(move || {
        let resolved = validate_user_path(&path)?;
        protect_session(&dir, &resolved)?;
        if !resolved.is_file() {
            return Err("Expected a regular file.".into());
        }
        Ok(resolved)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn read_file(app: AppHandle, path: String) -> Result<ReadFileResult, String> {
    read_document(session_dir(&app)?, path).await
}

async fn read_document(dir: PathBuf, path: String) -> Result<ReadFileResult, String> {
    let validated = document_path(dir, path).await?;
    let file = fs::File::open(&validated)
        .await
        .map_err(|e| format!("Cannot open file: {e}"))?;
    let metadata = file
        .metadata()
        .await
        .map_err(|e| format!("Cannot read file metadata: {e}"))?;
    if metadata.len() > MAX_FILE_SIZE {
        return Err(TOO_LARGE.into());
    }
    // A size check alone cannot bound reads when the file is growing.
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    file.take(MAX_FILE_SIZE + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|e| format!("Failed to read file: {e}"))?;
    if bytes.len() as u64 > MAX_FILE_SIZE {
        return Err(TOO_LARGE.into());
    }
    spawn_blocking(move || {
        let (content, encoding) = decode_file_content(&bytes)?;
        let line_ending = detect_line_ending(&content);
        Ok(ReadFileResult {
            content,
            encoding,
            line_ending,
            modified_ms: modified_ms(&metadata)?,
            fingerprint: format!("{:x}", Sha256::digest(&bytes)),
            byte_length: bytes.len() as u64,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_file_metadata(app: AppHandle, path: String) -> Result<FileMetadataResult, String> {
    document_metadata(session_dir(&app)?, path).await
}

async fn document_metadata(dir: PathBuf, path: String) -> Result<FileMetadataResult, String> {
    let validated = document_path(dir, path).await?;
    let metadata = tokio::fs::metadata(&validated)
        .await
        .map_err(|e| format!("Cannot read file metadata: {e}"))?;

    Ok(FileMetadataResult {
        modified_ms: modified_ms(&metadata)?,
    })
}

fn stamp(meta: &Metadata) -> Result<(u64, SystemTime), String> {
    Ok((meta.len(), meta.modified().map_err(|e| e.to_string())?))
}

fn destination_stamp(path: &Path) -> Result<Option<(u64, SystemTime)>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => stamp(&meta).map(Some),
        Ok(_) => Err("Destination is not a regular file.".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot inspect destination: {e}")),
    }
}

// Check the original raw bytes, including BOM and line endings, after syncing
// the temporary file. A non-cooperating writer can still race the final rename.
fn verify_destination(
    path: &Path,
    fingerprint: Option<&str>,
    modified: Option<u64>,
    initial: Option<(u64, SystemTime)>,
) -> Result<(), String> {
    if let Some(expected) = fingerprint {
        let file = File::open(path).map_err(|_| CONFLICT)?;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err(CONFLICT.into());
        }
        // Files edited past the open limit may still be saved. Never allocate
        // their full size or chase an indefinitely growing external file.
        let mut input = file.take(meta.len());
        let mut hash = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = input.read(&mut buffer).map_err(|e| e.to_string())?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
        if format!("{:x}", hash.finalize()) != expected
            || destination_stamp(path)? != Some(stamp(&meta)?)
        {
            return Err(CONFLICT.into());
        }
    } else if let Some(expected) = modified {
        let meta = std::fs::symlink_metadata(path).map_err(|_| CONFLICT)?;
        if !meta.is_file() || modified_ms(&meta)? != expected {
            return Err(CONFLICT.into());
        }
    } else if destination_stamp(path)? != initial {
        // Save As: the native dialog already confirmed any replacement.
        return Err(CONFLICT.into());
    }
    Ok(())
}

struct WriteScope {
    session_dir: PathBuf,
    allowed_path: Option<PathBuf>,
}

#[tauri::command]
pub async fn write_file(
    app: AppHandle,
    path: String,
    content: String,
    encoding: Option<String>,
    line_ending: Option<String>,
    expected_fingerprint: Option<String>,
    expected_modified_ms: Option<u64>,
) -> Result<WriteFileResult, FileCommandError> {
    let allowed_path = app
        .state::<ElevatedModeState>()
        .allowed_path()
        .map_err(|e| FileCommandError::new("state_unavailable", e))?;
    write_document(
        WriteScope {
            session_dir: session_dir(&app)?,
            allowed_path,
        },
        path,
        content,
        encoding,
        line_ending,
        expected_fingerprint,
        expected_modified_ms,
    )
    .await
}

async fn write_document(
    scope: WriteScope,
    path: String,
    content: String,
    encoding: Option<String>,
    line_ending: Option<String>,
    expected_fingerprint: Option<String>,
    expected_modified_ms: Option<u64>,
) -> Result<WriteFileResult, FileCommandError> {
    let guard = WRITE_ORDER.lock().await;
    let enc = encoding.unwrap_or_else(|| "UTF-8".to_string());
    let (dir, validated, initial, bytes, fingerprint) = spawn_blocking(move || {
        let validated =
            validate_path_for_write(&path).map_err(|e| FileCommandError::new("invalid_path", e))?;
        if scope
            .allowed_path
            .is_some_and(|allowed| allowed != validated)
        {
            return Err(FileCommandError::new(
                "elevated_path_denied",
                "The administrator editor can only save its original file.",
            ));
        }
        let dir = scope.session_dir;
        protect_session(&dir, &validated)?;
        let initial = destination_stamp(&validated)?;
        let normalized = normalize_line_endings(&content, line_ending.as_deref());
        let bytes = encode_file_content(&normalized, &enc)
            .map_err(|e| FileCommandError::new("encoding_failed", e))?;
        let fingerprint = format!("{:x}", Sha256::digest(&bytes));
        Ok((dir, validated, initial, bytes, fingerprint))
    })
    .await
    .map_err(|e| e.to_string())??;
    let byte_length = bytes.len() as u64;
    let pending = StagedFile::prepare(&validated, &bytes).await?;
    spawn_blocking(move || {
        let _guard = guard;
        verify_destination(
            &validated,
            expected_fingerprint.as_deref(),
            expected_modified_ms,
            initial,
        )?;
        protect_session(&dir, &validated)?;
        pending.commit()?;
        let metadata = std::fs::metadata(&validated)
            .map_err(|e| format!("Saved, but cannot read metadata: {e}"))?;
        Ok(WriteFileResult {
            modified_ms: modified_ms(&metadata)?,
            fingerprint,
            byte_length,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
#[path = "tests/file_ops_tests.rs"]
mod tests;
