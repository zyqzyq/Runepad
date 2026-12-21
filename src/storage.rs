//! Blocking document I/O. Call on a worker, then commit the returned metadata
//! only to the document/revision that supplied the snapshot.

use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

mod encoding;
mod paths;
pub use encoding::ENCODINGS;
use encoding::encode_file_content as encode;

pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b || same_file::is_same_file(a, b).unwrap_or(false)
}

/// A legacy draft can only inherit a write permit when the exact original
/// bytes are still on disk. Never substitute today's hash on a mismatch.
pub fn legacy_fingerprint(path: &Path, sha: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    let bytes = read_bytes(&canonical(path).ok()?).ok()?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    digest
        .eq_ignore_ascii_case(sha)
        .then(|| fingerprint(&bytes))
}

const MAX_BYTES: u64 = 10 * 1024 * 1024;
const SIZE_ERROR: &str = "File exceeds the 10 MiB limit.";
const CONFLICT: &str = "File changed or disappeared on disk. Save As to a different file.";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub path: Option<PathBuf>,
    pub encoding: String,
    pub eol: String,
    /// Hash of original bytes (including BOM and line endings), never of edits.
    pub fingerprint: Option<String>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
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
    if metadata.len() > MAX_BYTES {
        return Err(SIZE_ERROR.into());
    }
    // The file can grow between metadata and read.
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    File::open(path)
        .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(SIZE_ERROR.into());
    }
    Ok(bytes)
}

fn fingerprint(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn validate_text(text: &str) -> Result<(), String> {
    if text.bytes().any(|b| matches!(b, 0..=8 | 11 | 14..=31)) {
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

/// Watchers also report our own saves, often multiple times. Check the
/// original bytes before allocating UTF-8 or computing line metadata.
pub fn read_changed(old: &Document) -> Result<Option<(Document, String)>, String> {
    let path = old.path.as_deref().ok_or("Missing path.")?;
    if canonical(path)? != path {
        return Err(CONFLICT.into());
    }
    let bytes = read_bytes(path)?;
    if old
        .fingerprint
        .as_ref()
        .is_some_and(|hash| *hash == fingerprint(&bytes))
    {
        return Ok(None);
    }
    decode(path, &bytes, Some(&old.encoding))
        .or_else(|_| decode(path, &bytes, None))
        .map(Some)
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
    let expected = if original {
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
            self.expected = Expected::Existing(fingerprint(&read_bytes(&self.path)?));
        }
        Ok(self)
    }
}

pub fn write(doc: &Document, target: Target, text: &str) -> Result<Document, String> {
    let path = target.path;
    if paths::validate_path_for_write(path_str(&path)?)? != path {
        return Err(CONFLICT.into());
    }
    validate_text(text)?;
    if doc.eol == "Mixed" {
        return Err("Mixed line endings. Choose LF, CRLF or CR before saving.".into());
    }
    if !matches!(doc.eol.as_str(), "LF" | "CRLF" | "CR") {
        return Err("Unsupported line ending.".into());
    }
    let normalized = paths::normalize_line_endings(text, Some(&doc.eol));
    let bytes = encode(&normalized, &doc.encoding)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(SIZE_ERROR.into());
    }
    if encoding::decode_as(&bytes, &doc.encoding)?.0 != normalized {
        return Err("This text will not reopen losslessly. Try UTF-8.".into());
    }
    replace(&path, &bytes, target.expected, || Ok(()))?;
    Ok(Document {
        path: Some(path),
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
    replace(path, bytes, Expected::Recovery, verify)
}

fn replace(
    path: &Path,
    bytes: &[u8],
    expected: Expected,
    verify: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let previous = match fs::symlink_metadata(path) {
        Ok(_) if matches!(expected, Expected::Missing) => return Err(CONFLICT.into()),
        Ok(meta) if meta.is_file() && !meta.permissions().readonly() => Some(meta),
        Ok(_) => return Err("Destination is read-only or not a regular file.".into()),
        Err(e) if e.kind() == ErrorKind::NotFound && matches!(expected, Expected::Existing(_)) => {
            return Err(CONFLICT.into());
        }
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let parent = path.parent().ok_or("Invalid destination.")?;
    let mut temp = NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    if let Some(meta) = &previous {
        temp.as_file()
            .set_permissions(meta.permissions())
            .map_err(|e| e.to_string())?;
    }
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    // Check as late as possible. This narrows the race with external writers,
    // but a fingerprint check and a filesystem rename are not one transaction.
    if let Expected::Existing(expected) = expected
        && (fingerprint(&read_bytes(path)?) != expected || canonical(path)? != path)
    {
        return Err(CONFLICT.into());
    }
    verify()?;
    if previous.is_some() {
        temp.persist(path)
    } else {
        temp.persist_noclobber(path)
    }
    .map(|_| ())
    .map_err(|e| e.error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save(doc: &Document, path: &Path, text: &str) -> Result<Document, String> {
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
    fn recovery_can_exceed_document_limit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("recovery").join("session.json");
        let text = "a".repeat(MAX_BYTES as usize + 1);
        atomic_write(&path, text.as_bytes()).expect("recovery");
        assert_eq!(read(&path).expect_err("size"), SIZE_ERROR);
        assert_eq!(
            save(&Document::default(), &path, &text).expect_err("size"),
            SIZE_ERROR
        );
        atomic_write(&path, b"new").expect("replace");
        assert_eq!(fs::read(&path).expect("recovery"), b"new");
    }
}
