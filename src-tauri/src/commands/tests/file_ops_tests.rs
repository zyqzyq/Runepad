use super::*;
use std::fs;

fn temp_file(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("runepad_file_ops_{}_{}", std::process::id(), name))
}

fn normal_scope(session_dir: PathBuf) -> WriteScope {
    WriteScope {
        session_dir,
        allowed_path: None,
    }
}

#[tokio::test]
async fn reads_utf8_file_with_line_ending_metadata() {
    let path = temp_file("read_crlf.txt");
    fs::write(&path, "a\r\nb").expect("write fixture");

    let result = read_document(temp_file("profile"), path.to_string_lossy().into_owned())
        .await
        .expect("read file");

    assert_eq!(result.content, "a\r\nb");
    assert_eq!(result.encoding, "UTF-8");
    assert_eq!(result.line_ending, "CRLF");
    assert!(result.modified_ms > 0);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn reads_file_metadata_modified_time() {
    let path = temp_file("metadata.txt");
    fs::write(&path, "metadata").expect("write fixture");

    let result = document_metadata(temp_file("profile"), path.to_string_lossy().into_owned())
        .await
        .expect("read metadata");

    assert!(result.modified_ms > 0);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn writes_file_with_requested_crlf_endings() {
    let path = temp_file("write_crlf.txt");

    write_document(
        normal_scope(temp_file("profile")),
        path.to_string_lossy().into_owned(),
        "a\nb".to_string(),
        Some("UTF-8".to_string()),
        Some("CRLF".to_string()),
        None,
        None,
    )
    .await
    .expect("write file");

    let bytes = fs::read(&path).expect("read written file");
    assert_eq!(String::from_utf8(bytes).expect("utf8"), "a\r\nb");
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn elevated_writer_rejects_a_different_target_path() {
    let allowed = temp_file("elevated_allowed.txt");
    let denied = temp_file("elevated_denied.txt");

    let error = write_document(
        WriteScope {
            session_dir: temp_file("profile"),
            allowed_path: Some(allowed),
        },
        denied.to_string_lossy().into_owned(),
        "blocked".to_string(),
        Some("UTF-8".to_string()),
        Some("LF".to_string()),
        None,
        None,
    )
    .await
    .expect_err("elevated editor must be restricted to its original path");

    assert_eq!(error.code, "elevated_path_denied");
    assert!(!denied.exists());
}

#[test]
fn classifies_permission_denied_write_errors() {
    let error = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    assert_eq!(FileCommandError::from(error).code, "permission_denied");
    let other = std::io::Error::other("Access denied");
    assert_eq!(FileCommandError::from(other).code, "write_failed");
}

#[tokio::test]
async fn elevated_writer_checks_the_original_disk_fingerprint() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("protected.txt");
    let path = file.to_string_lossy().into_owned();
    fs::write(&file, "original").expect("fixture");
    let original = read_document(temp_file("profile"), path.clone())
        .await
        .expect("read");
    fs::write(&file, "external").expect("external edit");
    let scope = WriteScope {
        session_dir: temp_file("profile"),
        allowed_path: Some(file.canonicalize().expect("target")),
    };
    let error = write_document(
        scope,
        path,
        "draft".into(),
        None,
        None,
        Some(original.fingerprint),
        None,
    )
    .await
    .expect_err("stale administrator draft");
    assert_eq!(error.message, CONFLICT);
    assert_eq!(fs::read(file).expect("unchanged"), b"external");
}

#[tokio::test]
async fn rejects_files_larger_than_ten_mb() {
    let path = temp_file("large.txt");
    fs::write(&path, vec![b'x'; (MAX_FILE_SIZE + 1) as usize]).expect("write large fixture");

    let err = read_document(temp_file("profile"), path.to_string_lossy().into_owned())
        .await
        .expect_err("large files should be rejected");

    assert!(err.contains("larger than 10MB"));
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn write_reports_raw_bytes_with_bom_and_returns_updated_version() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("test.txt");
    let path = file.to_string_lossy().into_owned();
    let written = write_document(
        normal_scope(temp_file("profile")),
        path.clone(),
        "中\n".into(),
        Some("UTF-16 BE".into()),
        Some("CRLF".into()),
        None,
        None,
    )
    .await
    .expect("save");
    assert_eq!(fs::read(&file).expect("bytes"), b"\xfe\xff\x4e\x2d\0\r\0\n");
    let read = read_document(temp_file("profile"), path.clone())
        .await
        .expect("read");
    assert_eq!(read.byte_length, 8);
    assert_eq!(written.byte_length, read.byte_length);
    assert_eq!(written.fingerprint, read.fingerprint);
    assert_eq!(written.modified_ms, read.modified_ms);
    let empty = write_document(
        normal_scope(temp_file("profile")),
        path,
        String::new(),
        None,
        None,
        Some(read.fingerprint),
        Some(0),
    )
    .await
    .expect("hash overrides stale mtime");
    assert_eq!(empty.byte_length, 0);
    assert_eq!(
        empty.fingerprint,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert!(fs::read(file).expect("bytes").is_empty());
}

#[tokio::test]
async fn protects_disk_edits_deletions_and_unrepresentable_characters() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("test.txt");
    let path = file.to_string_lossy().into_owned();
    fs::write(&file, "abc").expect("fixture");
    let old = read_document(temp_file("profile"), path.clone())
        .await
        .expect("read");
    fs::write(&file, "xyz").expect("external change");
    let new = read_document(temp_file("profile"), path.clone())
        .await
        .expect("read");
    // Even a matching timestamp and byte length must not mask a changed hash.
    assert!(write_document(
        normal_scope(temp_file("profile")),
        path.clone(),
        "draft".into(),
        None,
        None,
        Some(old.fingerprint),
        Some(new.modified_ms)
    )
    .await
    .is_err());
    assert!(write_document(
        normal_scope(temp_file("profile")),
        path.clone(),
        "draft".into(),
        None,
        None,
        None,
        Some(0)
    )
    .await
    .is_err());
    assert!(write_document(
        normal_scope(temp_file("profile")),
        path.clone(),
        "😀".into(),
        Some("GBK".into()),
        None,
        None,
        None
    )
    .await
    .is_err());
    assert_eq!(fs::read(&file).expect("bytes"), b"xyz");
    assert_eq!(fs::read_dir(dir.path()).expect("entries").count(), 1);
    fs::remove_file(&file).expect("external deletion");
    assert!(write_document(
        normal_scope(temp_file("profile")),
        path,
        "draft".into(),
        None,
        None,
        Some(new.fingerprint),
        None
    )
    .await
    .is_err());
    assert!(!file.exists());
}

#[tokio::test]
async fn concurrent_writers_cannot_commit_the_same_base_twice() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("test.txt");
    let path = file.to_string_lossy().into_owned();
    fs::write(&file, "before").expect("fixture");
    let hash = read_document(temp_file("profile"), path.clone())
        .await
        .expect("read")
        .fingerprint;
    let (first, second) = tokio::join!(biased;
        write_document(normal_scope(temp_file("profile")), path.clone(), "first".into(), None, None, Some(hash.clone()), None),
        write_document(normal_scope(temp_file("profile")), path, "second".into(), None, None, Some(hash), None)
    );
    first.expect("first saved");
    assert!(second.is_err());
    assert_eq!(fs::read(file).expect("bytes"), b"first");
}

#[tokio::test]
async fn new_destination_is_never_clobbered_during_commit() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("test.txt");
    let staged = StagedFile::prepare(&file, b"ours").await.expect("stage");
    fs::write(&file, "theirs").expect("concurrent create");
    assert!(staged.commit().is_err());
    assert_eq!(fs::read(file).expect("bytes"), b"theirs");
}

#[tokio::test]
async fn recovery_names_are_private_only_in_the_actual_app_directory() {
    let temp = tempfile::tempdir().expect("dir");
    let dir = temp.path().join("custom-app-id");
    fs::create_dir(&dir).expect("app data");
    for name in [SESSION_FILE, SESSION_PREVIEW_FILE] {
        let path = dir.join(name);
        // Protect the very first session write even under a different spelling.
        for spelling in [name.to_owned(), name.to_ascii_uppercase()] {
            let input = dir.join(spelling).to_string_lossy().into_owned();
            let err = write_document(
                normal_scope(dir.clone()),
                input,
                "x".into(),
                None,
                None,
                None,
                None,
            )
            .await
            .expect_err("reserved");
            assert_eq!(err.message, RESERVED);
        }
        assert!(!path.exists());
        fs::write(&path, b"private").expect("session");
        let alias = temp.path().join(format!("alias-{name}"));
        fs::hard_link(&path, &alias).expect("hard link");
        for target in [&path, &alias] {
            let input = target.to_string_lossy().into_owned();
            assert_eq!(
                read_document(dir.clone(), input.clone())
                    .await
                    .expect_err("read"),
                RESERVED
            );
            assert_eq!(
                document_metadata(dir.clone(), input.clone())
                    .await
                    .expect_err("metadata"),
                RESERVED
            );
            assert_eq!(
                write_document(
                    normal_scope(dir.clone()),
                    input,
                    "x".into(),
                    None,
                    None,
                    None,
                    None
                )
                .await
                .expect_err("overwrite")
                .message,
                RESERVED
            );
            assert_eq!(fs::read(target).expect("untouched"), b"private");
        }
        let ordinary = temp.path().join(name).to_string_lossy().into_owned();
        write_document(
            normal_scope(dir.clone()),
            ordinary.clone(),
            "ok".into(),
            None,
            None,
            None,
            None,
        )
        .await
        .expect("unrelated document");
        assert_eq!(
            read_document(dir.clone(), ordinary)
                .await
                .expect("read")
                .content,
            "ok"
        );
    }
}

#[cfg(windows)]
#[test]
fn recovery_names_reject_windows_streams_and_trailing_dots() {
    let temp = tempfile::tempdir().expect("dir");
    for name in [
        "Session.Json. ",
        "session.preview.json:stream",
        "SESSION.JSON::$DATA",
    ] {
        assert_eq!(
            protect_session(temp.path(), &temp.path().join(name)).expect_err("reserved"),
            RESERVED
        );
    }
}
