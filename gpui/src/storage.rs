//! Blocking document I/O. Call on a worker, then commit the returned metadata
//! only to the document/revision that supplied the snapshot.

use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

// Share Runepad's existing path policy and encoding labels without linking Tauri.
#[path = "../../src-tauri/src/utils/encoding.rs"]
mod encoding;
#[path = "../../src-tauri/src/utils/path.rs"]
mod paths;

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
    if text.contains('\r') && text.split("\r\n").any(|s| s.contains(['\r', '\n'])) {
        return Err("Mixed line endings or bare CR. Convert to LF or CRLF first.".into());
    }
    Ok(())
}

fn encode(text: &str, label: &str) -> Result<Vec<u8>, String> {
    // encoding_rs uses UTF-8 as the output encoding for UTF-16. Emit the BOM
    // and the original byte order explicitly, including for an empty file.
    match label {
        "UTF-16 LE" | "UTF-16LE" | "UTF-16 BE" | "UTF-16BE" => {
            let order = if label.ends_with("LE") {
                u16::to_le_bytes
            } else {
                u16::to_be_bytes
            };
            Ok(std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(order)
                .collect())
        }
        "GBK" => {
            let (bytes, _, errors) = encoding_rs::GBK.encode(text);
            if errors {
                return Err("Character cannot be represented in GBK.".into());
            }
            Ok(bytes.into_owned())
        }
        _ => encoding::encode_file_content(text, label),
    }
}

pub fn read(path: &Path) -> Result<(Document, String), String> {
    let path = canonical(path)?;
    let bytes = read_bytes(&path)?;
    let (text, encoding) = encoding::decode_file_content(&bytes)?;
    validate_text(&text)?;
    if encoding != "UTF-8" && encode(&text, &encoding)? != bytes {
        return Err("Cannot round-trip the detected encoding without data loss.".into());
    }
    let doc = Document {
        path: Some(path),
        encoding,
        eol: paths::detect_line_ending(&text),
        fingerprint: Some(fingerprint(&bytes)),
    };
    let text = if doc.eol == "CRLF" {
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
    if !matches!(doc.eol.as_str(), "LF" | "CRLF") {
        return Err("Unsupported line ending.".into());
    }
    let normalized = paths::normalize_line_endings(text, Some(&doc.eol));
    let bytes = encode(&normalized, &doc.encoding)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(SIZE_ERROR.into());
    }
    if encoding::decode_file_content(&bytes)?.0 != normalized {
        return Err("This text will not reopen losslessly. Try UTF-8.".into());
    }
    replace(&path, &bytes, target.expected)?;
    Ok(Document {
        path: Some(path),
        fingerprint: Some(fingerprint(&bytes)),
        ..doc.clone()
    })
}

/// Internal recovery data has its own size policy and no document path rules.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    replace(path, bytes, Expected::Recovery)
}

fn replace(path: &Path, bytes: &[u8], expected: Expected) -> Result<(), String> {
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
    if let Expected::Existing(expected) = expected {
        if fingerprint(&read_bytes(path)?) != expected {
            return Err(CONFLICT.into());
        }
    }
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
    fn rejects_binary_mixed_endings_and_lossy_writes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("a");
        for bytes in [&b"a\0b"[..], b"x\r\ny\nz", b"x\ry", b"\xff\xfe\x00"] {
            fs::write(&path, bytes).expect("fixture");
            assert!(read(&path).is_err());
        }
        let mut doc = save(&Document::default(), &path, "keep").expect("fixture");
        doc.encoding = "GBK".into();
        assert!(save(&doc, &path, "😀").is_err());
        assert_eq!(fs::read(&path).expect("original"), b"keep");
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
