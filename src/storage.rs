//! Blocking document I/O. Call on a worker, then commit the returned metadata
//! only to the document/revision that supplied the snapshot.

use same_file::Handle;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

mod encoding;
mod paths;
pub use encoding::ENCODINGS;
use encoding::encode_file_content as encode;
pub(super) use paths::{normalize_lines, path_key, same_entry};

pub fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        // Opening an untrusted path for an identity check could wait for a
        // FIFO writer. stat follows symlinks and also identifies hard links.
        use std::os::unix::fs::MetadataExt;
        let (Ok(a), Ok(b)) = (fs::metadata(a), fs::metadata(b)) else {
            return false;
        };
        (a.dev(), a.ino()) == (b.dev(), b.ino())
    }
    #[cfg(not(unix))]
    {
        same_file::is_same_file(a, b).unwrap_or(false)
    }
}

/// A legacy draft can only inherit a write permit when the exact original
/// bytes are still on disk. Never substitute today's hash on a mismatch.
pub fn legacy_fingerprint(path: &Path, sha: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut legacy = Sha256::new();
    let (hash, _) = hash_file(&canonical(path).ok()?, |chunk| legacy.update(chunk)).ok()?;
    format!("{:x}", legacy.finalize())
        .eq_ignore_ascii_case(sha)
        .then_some(hash)
}

pub const OPEN_LIMIT: u64 = 10 * 1024 * 1024;
const SIZE_ERROR: &str = "文件超过 10 MiB 打开上限。File exceeds the 10 MiB open limit.";
const CONFLICT: &str = "File changed or disappeared on disk. Save As to a different file.";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    /// Derived from the actual bytes at read/write or from metadata on draft
    /// recovery. This hint never authorizes a write and is not persisted.
    #[serde(skip)]
    pub large_on_disk: bool,
    #[serde(skip)]
    pub over_open_limit: bool,
    pub path: Option<PathBuf>,
    pub encoding: String,
    /// Only present while the next save would change the encoding of an
    /// existing file. The fingerprint still identifies the original bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source_encoding: Option<String>,
    pub eol: String,
    /// Hash of original bytes (including BOM and line endings), never of edits.
    pub fingerprint: Option<String>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            large_on_disk: false,
            over_open_limit: false,
            path: None,
            encoding: "UTF-8".into(),
            source_encoding: None,
            eol: "LF".into(),
            fingerprint: None,
        }
    }
}

impl Document {
    pub fn disk_encoding(&self) -> &str {
        self.source_encoding.as_deref().unwrap_or(&self.encoding)
    }

    pub fn set_save_encoding(&mut self, label: &str) {
        if self.path.is_some() && self.fingerprint.is_some() {
            if self.disk_encoding() == label {
                self.source_encoding = None;
            } else if self.source_encoding.is_none() {
                self.source_encoding = Some(self.encoding.clone());
            }
        }
        self.encoding = label.into();
    }
}

fn path_str(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| "Invalid Unicode path.".into())
}

pub fn canonical(path: &Path) -> Result<PathBuf, String> {
    paths::validate_user_path(path_str(path)?)
}

fn regular_file(path: &Path) -> io::Result<Handle> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::other("Expected a regular file."));
    }
    Handle::from_path(path)
}

// Size and mtime alone cannot distinguish a replacement that copied the
// original's timestamps. Keep the file open until the name is checked again.
type FileStamp = (u64, std::time::SystemTime);

fn stamp(file: &Handle) -> io::Result<FileStamp> {
    let meta = file.as_file().metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other(CONFLICT));
    }
    Ok((meta.len(), meta.modified()?))
}

fn unchanged(path: &Path, file: &Handle, before: FileStamp) -> io::Result<()> {
    if regular_file(path)? != *file || stamp(file)? != before {
        return Err(io::Error::other(CONFLICT));
    }
    Ok(())
}

fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let file = regular_file(path)?;
    let before = stamp(&file)?;
    if before.0 > OPEN_LIMIT {
        return Err(io::Error::other(SIZE_ERROR));
    }
    let mut bytes = Vec::with_capacity(before.0 as usize + 1);
    file.as_file().take(before.0 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != before.0 {
        return Err(io::Error::other(CONFLICT));
    }
    unchanged(path, &file, before)?;
    Ok(bytes)
}

fn fingerprint(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

// Comparing a previously saved version does not open it in the editor. Bound
// the read to the initial length, even if another process keeps appending.
fn hash_file(path: &Path, mut observe: impl FnMut(&[u8])) -> io::Result<(String, Handle)> {
    let file = regular_file(path)?;
    let initial = stamp(&file)?;
    let mut input = file.as_file().take(initial.0);
    let mut buffer = [0; 64 * 1024];
    let mut hash = blake3::Hasher::new();
    while input.limit() > 0 {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            return Err(io::Error::other(CONFLICT));
        }
        hash.update(&buffer[..n]);
        observe(&buffer[..n]);
    }
    unchanged(path, &file, initial)?;
    Ok((hash.finalize().to_hex().to_string(), file))
}

fn disk_fingerprint(path: &Path) -> io::Result<(String, Handle)> {
    hash_file(path, |_| {})
}

pub(super) fn validate_text(text: &str) -> Result<(), String> {
    // Console logs contain ANSI escape sequences, bell-terminated OSC
    // titles and backspace progress indicators. Keep these as literal text.
    if text.bytes().any(|b| matches!(b, 0..=6 | 14..=26 | 28..=31)) {
        return Err("Binary data or unsupported control characters.".into());
    }

    Ok(())
}

pub fn read(path: &Path) -> Result<(Document, String), String> {
    read_as(path, None)
}

pub fn read_as(path: &Path, label: Option<&str>) -> Result<(Document, String), String> {
    let path = canonical(path)?;
    let bytes = read_bytes(&path).map_err(|e| e.to_string())?;
    decode(&path, &bytes, label)
}

/// A saved encoding belongs to a particular version of the file. Keep a
/// manual override for those exact bytes, but re-detect external rewrites
/// just as we would on first open. A permissive single-byte decoder can
/// otherwise silently reinterpret an entirely valid UTF-8 replacement.
pub fn restore_clean(old: &Document) -> Result<(Document, String), String> {
    let saved = old.path.as_deref().ok_or("Missing path.")?;
    let path = canonical(saved)?;
    // An explicit open resolves links before storing the document path.
    // Restore must check the saved leaf itself in case it became a symlink.
    let bytes = read_bytes(saved).map_err(|e| e.to_string())?;
    if old
        .fingerprint
        .as_ref()
        .is_some_and(|hash| *hash == fingerprint(&bytes))
    {
        decode(&path, &bytes, Some(old.disk_encoding())).or_else(|_| decode(&path, &bytes, None))
    } else {
        decode_changed(&path, &bytes, old.disk_encoding())
    }
}

fn decode_changed(path: &Path, bytes: &[u8], previous: &str) -> Result<(Document, String), String> {
    // BOM-less UTF-16 is only supported via explicit selection. If auto
    // detection rejects the new bytes, try the user's last choice.
    decode(path, bytes, None).or_else(|error| {
        if previous.ends_with("(no BOM)") {
            decode(path, bytes, Some(previous))
        } else {
            Err(error)
        }
    })
}

/// Watchers also report our own saves, often multiple times. Check the
/// original bytes before allocating UTF-8 or computing line metadata.
pub fn read_changed(old: &Document) -> Result<Option<(Document, String)>, String> {
    let path = old.path.as_deref().ok_or("Missing path.")?;
    if canonical(path)? != path {
        return Err(CONFLICT.into());
    }
    if let Some(hash) = &old.fingerprint
        && fs::metadata(path).map_err(|e| e.to_string())?.len() > OPEN_LIMIT
    {
        return if *hash == disk_fingerprint(path).map_err(|e| e.to_string())?.0 {
            Ok(None)
        } else {
            Err(SIZE_ERROR.into())
        };
    }
    let bytes = read_bytes(path).map_err(|e| e.to_string())?;
    if old
        .fingerprint
        .as_ref()
        .is_some_and(|hash| *hash == fingerprint(&bytes))
    {
        return Ok(None);
    }
    decode_changed(path, &bytes, old.disk_encoding()).map(Some)
}

fn decode(path: &Path, bytes: &[u8], label: Option<&str>) -> Result<(Document, String), String> {
    let (text, encoding) = match label {
        Some(label) => encoding::decode_as(bytes, label)?,
        None => encoding::decode_file_content(bytes)?,
    };
    validate_text(&text)?;
    if encoding != "UTF-8" && encode(&text, &encoding)? != bytes {
        return Err("Cannot round-trip the detected encoding without data loss.".into());
    }
    let doc = Document {
        large_on_disk: bytes.len() >= crate::LARGE,
        over_open_limit: false,
        path: Some(path.to_owned()),
        encoding,
        source_encoding: None,
        eol: paths::detect_line_ending(&text),
        fingerprint: Some(fingerprint(bytes)),
    };
    let text = if doc.eol != "LF" {
        paths::normalize_line_endings(&text, Some("LF"))
    } else {
        text
    };
    Ok((doc, text))
}

enum Expected {
    Missing,
    // A normal save already knows the byte digest. The worker pins the
    // identity before staging. Save As pins it before asking for approval.
    Existing(String, Option<Handle>),
    Recovery,
}

pub struct Target {
    pub path: PathBuf,
    pub confirm: bool,
    expected: Expected,
}

// A retry keeps the picker path as well as the first resolved destination.
// Only an explicit in-place save may replace a file without a new prompt.
pub enum SaveDestination {
    Original(PathBuf),
    SaveAs {
        requested: PathBuf,
        resolved: Option<PathBuf>,
    },
}

impl SaveDestination {
    pub fn save_as(requested: PathBuf) -> Self {
        Self::SaveAs {
            requested,
            resolved: None,
        }
    }

    pub fn path(&self) -> &Path {
        match self {
            Self::Original(path)
            | Self::SaveAs {
                requested: path, ..
            } => path,
        }
    }

    pub fn select(&mut self, doc: &Document) -> Result<Target, SaveError> {
        match self {
            Self::Original(path) => {
                if doc.path.as_ref() != Some(path)
                    || paths::validate_path_for_write(path_str(path)?)? != *path
                {
                    return Err(SaveError::Failed(CONFLICT.into()));
                }
                Ok(Target {
                    path: path.clone(),
                    confirm: false,
                    expected: original_bytes(doc)?,
                })
            }
            Self::SaveAs {
                requested,
                resolved,
            } => {
                let target = select(doc, requested)?;
                if resolved.get_or_insert_with(|| target.path.clone()) != &target.path {
                    return Err(SaveError::Failed(CONFLICT.into()));
                }
                Ok(target)
            }
        }
    }
}

fn original_bytes(doc: &Document) -> Result<Expected, SaveError> {
    let hash = doc
        .fingerprint
        .clone()
        .ok_or_else(|| SaveError::Failed(CONFLICT.into()))?;
    Ok(Expected::Existing(hash, None))
}

/// A picker selection never inherits permission to replace the original.
/// If it names the original, require both its saved bytes and confirmation.
pub fn select(doc: &Document, target: &Path) -> Result<Target, SaveError> {
    let path = paths::validate_path_for_write(path_str(target)?)?;
    if doc.path.as_deref() == Some(target) && target != path {
        return Err(SaveError::Failed(CONFLICT.into())); // e.g. the original path became a symlink
    }
    let original = doc
        .path
        .as_deref()
        .is_some_and(|p| same_entry(p, &path) || same_file(p, &path));
    // An unverified restored path may itself be a link. Resolve it even if
    // opening a handle to compare file identities failed.
    if !original
        && doc.fingerprint.is_none()
        && let Some(source) = doc.path.as_deref()
        && paths::validate_path_for_write(path_str(source)?).is_ok_and(|p| p == path)
    {
        return Err(SaveError::Failed(CONFLICT.into()));
    }
    let expected = if original {
        original_bytes(doc)?
    } else {
        Expected::Missing
    };
    let confirm = original || path.try_exists()?;
    Ok(Target {
        path,
        confirm,
        expected,
    })
}

impl Target {
    pub fn inspect(mut self) -> Result<Self, SaveError> {
        if self.confirm {
            // Do not ask to replace a file we already know is read-only.
            // Recheck its permissions during staging and before replacement.
            let meta = fs::symlink_metadata(&self.path)?;
            if meta.is_file() {
                check_writable(&meta)?;
            }
            let (current, file) = disk_fingerprint(&self.path)?;
            if let Expected::Existing(hash, _) = &self.expected
                && *hash != current
            {
                return Err(SaveError::Failed(CONFLICT.into()));
            }
            self.expected = Expected::Existing(current, Some(file));
        } else if let Expected::Existing(_, identity) = &mut self.expected {
            *identity = Some(regular_file(&self.path)?);
        }
        Ok(self)
    }
}

// Keep OS errors typed through selection, inspection and the final rename.
// A retry always starts with a fresh selection and a new overwrite decision.
#[derive(Debug)]
pub enum SaveError {
    PermissionDenied,
    InUse,
    Failed(String),
}

impl From<io::Error> for SaveError {
    fn from(error: io::Error) -> Self {
        #[cfg(windows)]
        if matches!(error.raw_os_error(), Some(32 | 33)) {
            return Self::InUse;
        }
        match error.kind() {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => Self::PermissionDenied,
            ErrorKind::ResourceBusy => Self::InUse,
            _ => Self::Failed(error.to_string()),
        }
    }
}

impl From<String> for SaveError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

pub(super) fn encoded_document(doc: &Document, text: &str) -> Result<Vec<u8>, String> {
    validate_text(text)?;
    if doc.eol == "Mixed" {
        return Err("Mixed line endings. Choose LF, CRLF or CR before saving.".into());
    }
    if !matches!(doc.eol.as_str(), "LF" | "CRLF" | "CR") {
        return Err("Unsupported line ending.".into());
    }
    let normalized = paths::normalize_line_endings(text, Some(&doc.eol));
    let bytes = encode(&normalized, &doc.encoding)?;
    if encoding::decode_as(&bytes, &doc.encoding)?.0 != normalized {
        return Err("This text will not reopen losslessly. Try UTF-8.".into());
    }
    Ok(bytes)
}

#[cfg(test)]
pub fn write(doc: &Document, target: Target, text: &str) -> Result<Document, SaveError> {
    write_checked(doc, target, text, |_| false)
}

pub fn write_checked(
    doc: &Document,
    mut target: Target,
    text: &str,
    reserved: impl FnOnce(&Path) -> bool,
) -> Result<Document, SaveError> {
    if paths::validate_path_for_write(path_str(&target.path)?)? != target.path {
        return Err(SaveError::Failed(CONFLICT.into()));
    }
    let bytes = encoded_document(doc, text)?;
    // An unrelated target may have become a link to a session file or to
    // the original since selection. Refuse even if the bytes happen to match.
    let different = matches!(
        &target.expected,
        Expected::Existing(hash, _) if doc.fingerprint.as_ref() != Some(hash)
    );
    let verify = || {
        if reserved(&target.path) {
            return Err(CONFLICT.into());
        }
        if different
            && doc
                .path
                .as_deref()
                .is_some_and(|p| same_file(p, &target.path))
        {
            return Err(CONFLICT.into());
        }
        Ok(())
    };
    if let Err(error) = replace(&target.path, &bytes, &mut target.expected, verify) {
        #[cfg(windows)]
        if error.kind() == ErrorKind::PermissionDenied {
            // MoveFileEx can report access denied when another program still
            // holds the destination. Drop our own handle before probing.
            if let Expected::Existing(_, identity) = &mut target.expected {
                use std::os::windows::fs::OpenOptionsExt;
                drop(identity.take());
                if File::options()
                    .read(true)
                    .share_mode(0)
                    .open(&target.path)
                    .is_err_and(|e| matches!(e.raw_os_error(), Some(32 | 33)))
                {
                    return Err(SaveError::InUse);
                }
            }
        }
        return Err(error.into());
    }
    Ok(Document {
        large_on_disk: bytes.len() >= crate::LARGE,
        over_open_limit: bytes.len() as u64 > OPEN_LIMIT,
        path: Some(target.path),
        source_encoding: None,
        fingerprint: Some(fingerprint(&bytes)),
        ..doc.clone()
    })
}

/// Internal recovery data has its own size policy and no document path rules.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    atomic_write_checked(path, bytes, || Ok(()))
}

/// Revalidate the recovery target after the temporary file is durable. The
/// session layer supplies its own digest and size policy, including absence.
pub fn atomic_write_checked(
    path: &Path,
    bytes: &[u8],
    verify: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    atomic_stage_checked(path, |file| file.write_all(bytes), verify)
}

/// A recovery backup can come from a bounded stream instead of a second
/// in-memory copy. Keep the same staging, sync and replacement checks.
pub(super) fn atomic_stage_checked(
    path: &Path,
    stage: impl FnOnce(&mut File) -> io::Result<()>,
    verify: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    replace_with(path, &mut Expected::Recovery, stage, verify).map_err(|e| e.to_string())
}

fn replace(
    path: &Path,
    bytes: &[u8],
    expected: &mut Expected,
    verify: impl FnOnce() -> Result<(), String>,
) -> io::Result<()> {
    replace_with(path, expected, |file| file.write_all(bytes), verify)
}

#[cfg(windows)]
fn staging_file(parent: &Path) -> io::Result<NamedTempFile> {
    use std::os::windows::fs::OpenOptionsExt;
    // Allow readers and the final rename, but no writes through a second handle.
    const FILE_SHARE_READ_DELETE: u32 = 0x01 | 0x04;
    tempfile::Builder::new().make_in(parent, |path| {
        File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ_DELETE)
            .open(path)
    })
}

fn replace_with(
    path: &Path,
    expected: &mut Expected,
    stage: impl FnOnce(&mut File) -> io::Result<()>,
    verify: impl FnOnce() -> Result<(), String>,
) -> io::Result<()> {
    let previous = match fs::symlink_metadata(path) {
        Ok(_) if matches!(expected, Expected::Missing) => return Err(io::Error::other(CONFLICT)),
        Ok(meta) if meta.is_file() => {
            check_writable(&meta)?;
            Some(meta)
        }
        Ok(_) => return Err(io::Error::other("Expected a regular file.")),
        Err(e) if e.kind() == ErrorKind::NotFound && matches!(expected, Expected::Existing(..)) => {
            return Err(io::Error::other(CONFLICT));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Invalid destination."))?;
    let recovery = if previous.is_some() && matches!(expected, Expected::Recovery) {
        let file = regular_file(path)?;
        let before = stamp(&file)?;
        Some((file, before))
    } else {
        None
    };
    #[cfg(windows)]
    let mut temp = staging_file(parent)?;
    #[cfg(not(windows))]
    let mut temp = NamedTempFile::new_in(parent)?;
    stage(temp.as_file_mut())?;
    #[cfg(unix)]
    if let Some(meta) = &previous {
        temp.as_file().set_permissions(meta.permissions())?;
    }
    temp.as_file().sync_all()?;
    let staged = Handle::from_file(temp.as_file().try_clone()?)?;
    let before = stamp(&staged)?;
    let verified = verify()
        .map_err(io::Error::other)
        .and_then(|_| verify_target(path, expected, recovery));
    // Hashing the destination can take time. Check the staged name last,
    // including on error so cleanup cannot delete a substituted file.
    if !regular_file(temp.path()).is_ok_and(|file| file == staged) {
        // Cleanup by name would remove someone else's replacement.
        temp.disable_cleanup(true);
        return Err(io::Error::other(CONFLICT));
    }
    verified?;
    if stamp(&staged)? != before {
        return Err(io::Error::other(CONFLICT));
    }
    drop(staged);
    if previous.is_some() {
        temp.persist(path)
    } else {
        temp.persist_noclobber(path)
    }
    .map(|_| ())
    .map_err(|e| e.error)
}

fn check_writable(meta: &fs::Metadata) -> io::Result<()> {
    if meta.permissions().readonly() {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "Destination is read-only.",
        ));
    }
    Ok(())
}

fn verify_target(
    path: &Path,
    expected: &mut Expected,
    recovery: Option<(Handle, FileStamp)>,
) -> io::Result<()> {
    if !matches!(expected, Expected::Recovery)
        && paths::validate_path_for_write(path_str(path).map_err(io::Error::other)?)? != path
    {
        return Err(io::Error::other(CONFLICT));
    }
    // Reserved-path checks can perform more I/O. Check the approved file
    // afterwards to narrow the race between the last check and the rename.
    if let Expected::Existing(hash, identity) = expected {
        let (actual, file) = disk_fingerprint(path)?;
        // Windows cannot replace a destination while our read handles remain open.
        if actual != *hash || identity.take().is_some_and(|old| old != file) {
            return Err(io::Error::other(CONFLICT));
        }
        check_writable(&file.as_file().metadata()?)?;
    } else if let Some((file, before)) = recovery {
        unchanged(path, &file, before)?;
        check_writable(&file.as_file().metadata()?)?;
    }
    Ok(())
}

#[cfg(test)]
mod safety_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn comparing_fifo_aliases_never_opens_the_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("pipe");
        let alias = dir.path().join("alias");
        let other = dir.path().join("other");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        std::os::unix::fs::symlink(&pipe, &alias).unwrap();
        fs::write(&other, b"other").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send((same_file(&pipe, &alias), same_file(&other, &pipe)));
        });
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(),
            (true, false)
        );
    }

    fn save(doc: &Document, path: &Path, text: &str) -> Result<Document, SaveError> {
        write(doc, select(doc, path)?.inspect()?, text)
    }

    #[test]
    fn save_as_never_overwrites_a_file_that_appeared_after_selection() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("new.txt");
        let doc = Document::default();
        let target = select(&doc, &path).expect("select");
        assert!(!target.confirm);
        fs::write(&path, "other").expect("concurrent creation");
        assert!(write(&doc, target.inspect().expect("inspect"), "mine").is_err());
        assert_eq!(fs::read(&path).expect("preserved"), b"other");
    }

    #[test]
    fn save_as_checks_the_exact_bytes_approved_for_replacement() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("other.txt");
        let doc = Document::default();
        fs::write(&path, "old").expect("fixture");
        let target = select(&doc, &path)
            .expect("select")
            .inspect()
            .expect("inspect");
        assert!(target.confirm);
        fs::write(&path, "new").expect("external edit");
        assert!(write(&doc, target, "mine").is_err());
        assert_eq!(fs::read(&path).expect("preserved"), b"new");
        let target = select(&doc, &path)
            .expect("select")
            .inspect()
            .expect("inspect");
        fs::remove_file(&path).expect("external delete");
        assert!(write(&doc, target, "mine").is_err());
        assert!(!path.exists());
        fs::write(&path, "stable").expect("fixture");
        save(&doc, &path, "mine").expect("confirmed save as");
        assert_eq!(fs::read(&path).expect("confirmed"), b"mine");
    }

    #[test]
    fn preserves_encoding_byte_order_bom_and_newlines() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("文本.txt");
        for (label, bytes) in [
            ("UTF-8", &b"a\r\nb"[..]),
            ("UTF-8-BOM", b"\xef\xbb\xbfa\r\nb"),
            ("UTF-16 LE", b"\xff\xfea\0\r\0\n\0b\0"),
            ("UTF-16 BE", b"\xfe\xff\0a\0\r\0\n\0b"),
            ("GB18030", b"\xd6\xd0\xce\xc4\r\nb"),
        ] {
            fs::write(&path, bytes).expect("fixture");
            let (doc, text) = read(&path).expect("read");
            assert_eq!(doc.encoding, label);
            assert_eq!(doc.eol, "CRLF");
            assert!(!text.contains('\r'));
            save(&doc, &path, &text).expect("save");
            assert_eq!(fs::read(&path).expect("read bytes"), bytes);
        }
        assert_eq!(
            encode("😀", "UTF-16 LE").expect("encode"),
            b"\xff\xfe\x3d\xd8\x00\xde"
        );
    }

    #[test]
    fn rejects_stale_save_and_deleted_original_but_allows_save_as() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("a");
        let copy = dir.path().join("b");
        let doc = save(&Document::default(), &path, "aaa").expect("create");
        let updated = save(&doc, &path, "bbb").expect("save");
        assert!(save(&doc, &path, "ccc").is_err());
        assert_eq!(fs::read(&path).expect("preserved"), b"bbb");
        assert_eq!(fs::read_dir(dir.path()).expect("entries").count(), 1);
        fs::remove_file(&path).expect("simulate external deletion");
        assert!(save(&updated, &path, "ccc").is_err());
        assert!(!path.exists());
        save(&updated, &copy, "ccc").expect("save as");
        assert_eq!(fs::read(&copy).expect("copy"), b"ccc");
    }

    #[test]
    fn rejects_binary_and_lossy_writes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("a");
        for bytes in [&b"a\0b"[..], b"\xff\xfe\x00"] {
            fs::write(&path, bytes).expect("fixture");
            assert!(read(&path).is_err());
        }
        let mut doc = save(&Document::default(), &path, "keep").expect("fixture");
        doc.encoding = "GBK".into();
        assert!(save(&doc, &path, "😀").is_err());
        assert_eq!(fs::read(&path).expect("original"), b"keep");
    }

    #[test]
    fn ansi_console_control_sequences_are_preserved_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("console.log");
        let log = "\x1b]0;测试\x07\x1b[31mERROR\x1b[0m 0\x081\r\n";
        fs::write(&path, log).unwrap();
        let (doc, text) = read(&path).unwrap();
        assert_eq!(text, log.replace("\r\n", "\n"));
        save(&doc, &path, &text).unwrap();
        assert_eq!(fs::read(&path).unwrap(), log.as_bytes());
        assert!(save(&doc, &path, "\x1b[0m\0").is_err());
        assert_eq!(fs::read(&path).unwrap(), log.as_bytes());
    }

    #[test]
    fn disk_threshold_is_independent_of_decoded_text_and_updates_on_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.json");
        let doc = Document {
            encoding: "UTF-16 LE".into(),
            ..Document::default()
        };
        let text = " ".repeat(crate::LARGE / 2 - 1);
        assert!(save(&doc, &path, &text).unwrap().large_on_disk);
        let (old, body) = read(&path).unwrap();
        assert_eq!(body.len(), text.len());
        assert_eq!(crate::document_language(&old, None, body.len()), "text");
        let new = save(&old, &path, "{}").unwrap();
        assert!(!new.large_on_disk);
        assert_eq!(crate::document_language(&new, None, 2), "json");
    }

    #[test]
    fn open_limit_applies_to_encoded_bytes_but_allows_repeat_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("boundary");
        let mut doc = Document {
            encoding: "UTF-8-BOM".into(),
            eol: "CRLF".into(),
            ..Document::default()
        };
        let mut body = "a".repeat(OPEN_LIMIT as usize - 5);
        body.push('\n');
        doc = save(&doc, &path, &body).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), OPEN_LIMIT);
        assert!(!doc.over_open_limit);
        assert_eq!(read(&path).unwrap().1, body);
        body.push('x');
        doc = save(&doc, &path, &body).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), OPEN_LIMIT + 1);
        assert!(doc.over_open_limit);
        assert_eq!(read(&path).unwrap_err(), SIZE_ERROR);
        assert_eq!(restore_clean(&doc).unwrap_err(), SIZE_ERROR);
        assert_eq!(read_as(&path, Some("UTF-8")).unwrap_err(), SIZE_ERROR);
        assert!(read_changed(&doc).unwrap().is_none());

        doc.encoding = "UTF-16 LE".into();
        doc = save(&doc, &path, &"a".repeat(OPEN_LIMIT as usize / 2)).unwrap();
        assert!(doc.over_open_limit);
        assert_eq!(fs::metadata(&path).unwrap().len(), OPEN_LIMIT + 2);
        assert!(read_changed(&doc).unwrap().is_none());
        doc.encoding = "Windows-1252".into();
        let text = "€".repeat(OPEN_LIMIT as usize / 3 + 1);
        assert!(text.len() > OPEN_LIMIT as usize);
        let next = save(&doc, &path, &text).unwrap();
        assert!(!next.over_open_limit);
        assert_eq!(restore_clean(&next).unwrap().1, text);
    }

    #[test]
    fn oversize_save_as_rechecks_all_bytes_including_the_tail() {
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("over.txt");
        let mut text = "x".repeat(OPEN_LIMIT as usize + 1);
        let doc = save(&Document::default(), &path, &text).unwrap();
        let sha = format!("{:x}", Sha256::digest(text.as_bytes()));
        assert_eq!(legacy_fingerprint(&path, &sha), doc.fingerprint);
        let other = Document::default();
        let approved = select(&other, &path).unwrap().inspect().unwrap();
        assert!(approved.confirm);
        text.pop();
        text.push('y');
        fs::write(&path, &text).unwrap();
        assert!(legacy_fingerprint(&path, &sha).is_none());
        assert!(read_changed(&doc).is_err());
        assert!(save(&doc, &path, "local").is_err());
        assert!(write(&other, approved, "stale").is_err());
        assert_eq!(fs::read(&path).unwrap(), text.as_bytes());
        assert!(save(&other, &path, &text).unwrap().over_open_limit);
    }

    #[test]
    fn save_as_refuses_a_late_hard_link_to_reserved_or_unverified_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.txt");
        let other = dir.path().join("other.txt");
        fs::write(&path, "disk").unwrap();
        for draft in [false, true] {
            let doc = Document {
                path: draft.then(|| path.clone()),
                ..Document::default()
            };
            fs::write(&other, "disk").unwrap();
            let target = select(&doc, &other).unwrap().inspect().unwrap();
            fs::remove_file(&other).unwrap();
            fs::hard_link(&path, &other).unwrap();
            assert!(
                write_checked(&doc, target, "mine", |p| !draft && same_file(p, &path)).is_err()
            );
            assert!(same_file(&path, &other));
            assert_eq!(fs::read(&path).unwrap(), b"disk");
            fs::remove_file(&other).unwrap();
        }
    }

    #[test]
    fn verified_hard_link_requires_confirmation_and_replaces_only_the_selected_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.txt");
        let alias = dir.path().join("link.txt");
        let doc = save(&Document::default(), &path, "first").unwrap();
        fs::hard_link(&path, &alias).unwrap();
        let target = select(&doc, &alias).unwrap().inspect().unwrap();
        assert!(target.confirm);
        fs::write(&path, "external").unwrap();
        assert!(write(&doc, target, "new").is_err());
        assert!(save(&doc, &alias, "new").is_err());
        let current = read(&path).unwrap().0;
        let saved = save(&current, &alias, "new").unwrap();
        assert_eq!(saved.path, Some(alias.canonicalize().unwrap()));
        assert_eq!(fs::read(&alias).unwrap(), b"new");
        assert_eq!(fs::read(&path).unwrap(), b"external");
        assert!(!same_file(&path, &alias));
    }

    #[test]
    fn unverified_drafts_cannot_replace_originals_via_aliases() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original.txt");
        let alias = dir.path().join("alias.txt");
        let draft = Document {
            path: Some(path.clone()),
            ..Document::default()
        };
        assert!(select(&draft, &path).is_err());
        #[cfg(windows)]
        assert!(select(&draft, &dir.path().join("ORIGINAL.txt")).is_err());
        fs::write(&path, b"disk").unwrap();
        fs::hard_link(&path, &alias).unwrap();
        assert!(select(&draft, &path).is_err());
        assert!(select(&draft, &alias).is_err());
        save(&draft, &dir.path().join("safe.txt"), "draft").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"disk");
    }

    #[test]
    fn explicit_legacy_decode_survives_ambiguous_detection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test..data");
        let gbk = encode("中文", "GBK").unwrap();
        fs::write(&path, &gbk).unwrap();
        assert!(read_as(&path, Some("UTF-8")).is_err());
        let (doc, text) = read_as(&path, Some("GBK")).unwrap();
        assert_eq!(text, "中文");
        save(&doc, &path, &text).unwrap();
        assert_eq!(fs::read(&path).unwrap(), gbk);
        let mut doc = doc;
        doc.encoding = "Windows-1252".into();
        save(&doc, &path, "œâ").unwrap();
        assert_eq!(read_as(&path, Some("Windows-1252")).unwrap().1, "œâ");
    }

    #[test]
    fn mixed_endings_require_explicit_conversion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mixed.txt");
        fs::write(&path, b"a\rb\r\nc\n").unwrap();
        let (mut doc, text) = read(&path).unwrap();
        assert_eq!(text, "a\nb\nc\n");
        assert_eq!(doc.eol, "Mixed");
        assert!(save(&doc, &path, &text).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"a\rb\r\nc\n");
        doc.eol = "CR".into();
        save(&doc, &path, &text).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"a\rb\rc\r");
        assert_eq!(read(&path).unwrap().0.eol, "CR");
    }

    #[test]
    fn manual_utf16_respects_absent_or_incompatible_bom() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("utf16.txt");
        fs::write(&path, b"z\0").unwrap();
        let (doc, text) = read_as(&path, Some("UTF-16 LE")).unwrap();
        assert_eq!(text, "z");
        save(&doc, &path, &text).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"z\0");
        fs::write(&path, b"\xfe\xff\0z").unwrap();
        assert!(read_as(&path, Some("UTF-16 LE")).is_err());
    }

    #[test]
    fn monitor_ignores_unchanged_bytes_and_catches_bom_only_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        let doc = save(&Document::default(), &path, "aaa").unwrap();
        assert!(read_changed(&doc).unwrap().is_none());
        fs::write(&path, b"\xef\xbb\xbfaaa").unwrap();
        let (next, body) = read_changed(&doc).unwrap().unwrap();
        assert_eq!(next.encoding, "UTF-8-BOM");
        assert_eq!(body, "aaa");
        fs::remove_file(&path).unwrap();
        assert!(read_changed(&doc).is_err());
    }

    #[test]
    fn conversion_keeps_the_read_encoding_until_bytes_are_committed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("converted.txt");
        fs::write(&path, "é").unwrap();
        let (mut doc, body) = read(&path).unwrap();
        doc.set_save_encoding("Windows-1252");
        assert!(save(&doc, &path, "🙂").is_err());
        assert_eq!(restore_clean(&doc).unwrap().1, body);
        let written = save(&doc, &path, &body).unwrap();
        assert_eq!(fs::read(&path).unwrap(), [0xe9]);
        assert!(written.source_encoding.is_none());
        assert_eq!(written.disk_encoding(), "Windows-1252");
        assert_eq!(restore_clean(&written).unwrap().1, body);

        fs::write(&path, b"a\0").unwrap();
        let (mut manual, _) = read_as(&path, Some("UTF-16 LE")).unwrap();
        manual.set_save_encoding("UTF-8");
        fs::write(&path, b"b\0").unwrap();
        assert_eq!(read_changed(&manual).unwrap().unwrap().1, "b");
    }

    #[test]
    fn restore_and_watch_detect_encoding_changes_even_when_old_codec_can_decode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("external.txt");
        for (label, bytes) in [
            ("GBK", &b"\xd6\xd0\xce\xc4"[..]),
            ("Windows-1252", b"\xa3x"),
            ("UTF-16 LE", b"\xff\xfex\0"),
            ("UTF-16 BE", b"\0x"),
        ] {
            fs::write(&path, bytes).unwrap();
            let (old, original) = read_as(&path, Some(label)).unwrap();
            let (same, body) = restore_clean(&old).unwrap();
            assert_eq!(same.encoding, old.encoding);
            assert_eq!(body, original);
            fs::write(&path, "中文").unwrap();
            for (next, text) in [
                read_changed(&old).unwrap().unwrap(),
                restore_clean(&old).unwrap(),
            ] {
                assert_eq!(next.encoding, "UTF-8");
                assert_eq!(text, "中文");
                assert!(read_changed(&next).unwrap().is_none());
            }
        }
        fs::write(&path, b"a\0").unwrap();
        let old = read_as(&path, Some("UTF-16 LE")).unwrap().0;
        fs::write(&path, b"b\0").unwrap();
        assert_eq!(read_changed(&old).unwrap().unwrap().1, "b");
    }

    #[test]
    fn recovery_can_exceed_document_limit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("recovery").join("session.json");
        let text = "a".repeat(OPEN_LIMIT as usize + 1);
        atomic_write(&path, text.as_bytes()).expect("recovery");
        assert_eq!(read(&path).expect_err("size"), SIZE_ERROR);
        atomic_write(&path, b"new").expect("replace");
        assert_eq!(fs::read(&path).expect("recovery"), b"new");
    }
}
