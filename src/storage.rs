//! Blocking document I/O. Call on a worker, then commit the returned metadata
//! only to the document/revision that supplied the snapshot.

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
    let hash = hash_file(&canonical(path).ok()?, |chunk| legacy.update(chunk)).ok()?;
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
            eol: "LF".into(),
            fingerprint: None,
        }
    }
}

fn path_str(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| "Invalid Unicode path.".into())
}

pub fn canonical(path: &Path) -> Result<PathBuf, String> {
    paths::validate_user_path(path_str(path)?)
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("Expected a regular file.".into());
    }
    if metadata.len() > OPEN_LIMIT {
        return Err(SIZE_ERROR.into());
    }
    // The file can grow between metadata and read.
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    File::open(path)
        .and_then(|f| f.take(OPEN_LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > OPEN_LIMIT {
        return Err(SIZE_ERROR.into());
    }
    Ok(bytes)
}

fn fingerprint(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

// Comparing a previously saved version does not open it in the editor. Bound
// the read to the initial length, even if another process keeps appending.
fn hash_file(path: &Path, mut observe: impl FnMut(&[u8])) -> Result<String, String> {
    fn stamp(meta: fs::Metadata) -> Result<(u64, std::time::SystemTime), String> {
        if !meta.is_file() {
            return Err(CONFLICT.into());
        }
        Ok((meta.len(), meta.modified().map_err(|e| e.to_string())?))
    }
    let initial = stamp(fs::symlink_metadata(path).map_err(|e| e.to_string())?)?;
    let file = File::open(path).map_err(|e| e.to_string())?;
    if stamp(file.metadata().map_err(|e| e.to_string())?)? != initial {
        return Err(CONFLICT.into());
    }
    let mut input = file.take(initial.0);
    let mut buffer = [0; 64 * 1024];
    let mut hash = blake3::Hasher::new();
    while input.limit() > 0 {
        let n = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err(CONFLICT.into());
        }
        hash.update(&buffer[..n]);
        observe(&buffer[..n]);
    }
    if stamp(fs::symlink_metadata(path).map_err(|e| e.to_string())?)? != initial {
        return Err(CONFLICT.into());
    }
    Ok(hash.finalize().to_hex().to_string())
}

fn disk_fingerprint(path: &Path) -> Result<String, String> {
    hash_file(path, |_| {})
}

fn validate_text(text: &str) -> Result<(), String> {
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
    let bytes = read_bytes(&path)?;
    decode(&path, &bytes, label)
}

/// A saved encoding belongs to a particular version of the file. Keep a
/// manual override for those exact bytes, but re-detect external rewrites
/// just as we would on first open. A permissive single-byte decoder can
/// otherwise silently reinterpret an entirely valid UTF-8 replacement.
pub fn restore_clean(old: &Document) -> Result<(Document, String), String> {
    let path = canonical(old.path.as_deref().ok_or("Missing path.")?)?;
    let bytes = read_bytes(&path)?;
    if old
        .fingerprint
        .as_ref()
        .is_some_and(|hash| *hash == fingerprint(&bytes))
    {
        decode(&path, &bytes, Some(&old.encoding)).or_else(|_| decode(&path, &bytes, None))
    } else {
        decode_changed(&path, &bytes, &old.encoding)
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
        return if *hash == disk_fingerprint(path)? {
            Ok(None)
        } else {
            Err(SIZE_ERROR.into())
        };
    }
    let bytes = read_bytes(path)?;
    if old
        .fingerprint
        .as_ref()
        .is_some_and(|hash| *hash == fingerprint(&bytes))
    {
        return Ok(None);
    }
    decode_changed(path, &bytes, &old.encoding).map(Some)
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
    Existing(String),
    Recovery,
}

pub struct Target {
    pub path: PathBuf,
    pub confirm: bool,
    expected: Expected,
}

/// Reserve a new name immediately. Capture the bytes of a different, existing
/// file on a worker *before* asking for the final overwrite confirmation.
pub fn select(doc: &Document, target: &Path) -> Result<Target, String> {
    let path = paths::validate_path_for_write(path_str(target)?)?;
    if doc.path.as_deref() == Some(target) && target != path {
        return Err(CONFLICT.into()); // e.g. the original path became a symlink
    }
    let original = doc.path.as_ref() == Some(&path);
    let alias = !original && doc.path.as_deref().is_some_and(|p| same_file(p, &path));
    if !original
        && doc.fingerprint.is_none()
        && let Some(source) = doc.path.as_deref()
        && paths::validate_path_for_write(path_str(source)?).as_deref() == Ok(&path)
    {
        // Save As to a hard link or a previously missing legacy path must
        // not sidestep the original's byte-level write permit.
        return Err(CONFLICT.into());
    }
    // Replacing a verified hard link must use the original fingerprint, never
    // a new permit derived from bytes written by another process.
    let expected = if original || alias {
        Expected::Existing(doc.fingerprint.clone().ok_or(CONFLICT)?)
    } else {
        Expected::Missing
    };
    let confirm = !original && path.try_exists().map_err(|e| e.to_string())?;
    Ok(Target {
        path,
        confirm,
        expected,
    })
}

impl Target {
    pub fn inspect(mut self) -> Result<Self, String> {
        if self.confirm {
            let current = disk_fingerprint(&self.path)?;
            if let Expected::Existing(hash) = &self.expected
                && *hash != current
            {
                return Err(CONFLICT.into());
            }
            self.expected = Expected::Existing(current);
        }
        Ok(self)
    }

    #[cfg(windows)]
    fn approved_document(&self, doc: &Document) -> Document {
        Document {
            path: Some(self.path.clone()),
            fingerprint: match &self.expected {
                Expected::Existing(hash) => Some(hash.clone()),
                _ => None,
            },
            ..doc.clone()
        }
    }

    /// Reconstruct only the target approved before elevation. Absence is a
    /// create-only requirement, never permission to inspect and overwrite.
    #[cfg(windows)]
    pub fn from_handoff(doc: &Document) -> Result<Self, String> {
        let path = doc.path.as_deref().ok_or("Missing target")?;
        if !path.is_absolute() || paths::validate_path_for_write(path_str(path)?)? != path {
            return Err(CONFLICT.into());
        }
        let expected = match &doc.fingerprint {
            Some(hash) if disk_fingerprint(path)? == *hash => Expected::Existing(hash.clone()),
            None if !path.try_exists().map_err(|e| e.to_string())? => Expected::Missing,
            _ => return Err(CONFLICT.into()),
        };
        Ok(Self {
            path: path.to_owned(),
            confirm: false,
            expected,
        })
    }
}

#[derive(Debug)]
pub enum SaveError {
    Failed(String),
    #[cfg(windows)]
    PermissionDenied(Document),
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
    target: Target,
    text: &str,
    reserved: impl FnOnce(&Path) -> bool,
) -> Result<Document, SaveError> {
    if paths::validate_path_for_write(path_str(&target.path)?)? != target.path {
        return Err(SaveError::Failed(CONFLICT.into()));
    }
    let bytes = encoded_document(doc, text)?;
    // An unrelated target may have become a link to a session file or to
    // the original since selection. Refuse even if the bytes happen to match.
    let verify = || {
        if reserved(&target.path) {
            return Err(CONFLICT.into());
        }
        if let Expected::Existing(hash) = &target.expected
            && doc.fingerprint.as_ref() != Some(hash)
            && doc
                .path
                .as_deref()
                .is_some_and(|p| same_file(p, &target.path))
        {
            return Err(CONFLICT.into());
        }
        Ok(())
    };
    if let Err(error) = replace(&target.path, &bytes, &target.expected, verify) {
        #[cfg(windows)]
        if error.kind() == ErrorKind::PermissionDenied {
            return Err(SaveError::PermissionDenied(target.approved_document(doc)));
        }
        return Err(SaveError::Failed(error.to_string()));
    }
    Ok(Document {
        large_on_disk: bytes.len() >= crate::LARGE,
        over_open_limit: bytes.len() as u64 > OPEN_LIMIT,
        path: Some(target.path),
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
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    replace(path, bytes, &Expected::Recovery, verify).map_err(|e| e.to_string())
}

fn replace(
    path: &Path,
    bytes: &[u8],
    expected: &Expected,
    verify: impl FnOnce() -> Result<(), String>,
) -> io::Result<()> {
    let previous = match fs::symlink_metadata(path) {
        Ok(_) if matches!(expected, Expected::Missing) => return Err(io::Error::other(CONFLICT)),
        Ok(meta) if meta.is_file() && !meta.permissions().readonly() => Some(meta),
        Ok(_) => {
            return Err(io::Error::other(
                "Destination is read-only or not a regular file.",
            ));
        }
        Err(e) if e.kind() == ErrorKind::NotFound && matches!(expected, Expected::Existing(_)) => {
            return Err(io::Error::other(CONFLICT));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Invalid destination."))?;
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    #[cfg(unix)]
    if let Some(meta) = &previous {
        temp.as_file().set_permissions(meta.permissions())?;
    }
    temp.as_file().sync_all()?;
    // Check as late as possible. This narrows the race with external writers,
    // but a fingerprint check and a filesystem rename are not one transaction.
    if let Expected::Existing(hash) = expected
        && disk_fingerprint(path).map_err(io::Error::other)? != *hash
    {
        return Err(io::Error::other(CONFLICT));
    }
    if !matches!(expected, Expected::Recovery)
        && paths::validate_path_for_write(path_str(path).map_err(io::Error::other)?)
            .map_err(io::Error::other)?
            != path
    {
        return Err(io::Error::other(CONFLICT));
    }
    verify().map_err(io::Error::other)?;
    if previous.is_some() {
        temp.persist(path)
    } else {
        temp.persist_noclobber(path)
    }
    .map(|_| ())
    .map_err(|e| e.error)
}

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

    fn save(doc: &Document, path: &Path, text: &str) -> Result<Document, String> {
        write(doc, select(doc, path)?.inspect()?, text).map_err(|error| match error {
            SaveError::Failed(message) => message,
            #[cfg(windows)]
            SaveError::PermissionDenied(_) => "Access denied".into(),
        })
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
        #[cfg(windows)]
        assert!(Target::from_handoff(&doc).is_ok());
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
