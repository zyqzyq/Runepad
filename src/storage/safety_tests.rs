use super::*;

#[test]
fn only_an_in_place_save_can_replace_the_original_without_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("original");
    fs::write(&path, b"before").unwrap();
    let (doc, _) = read(&path).unwrap();
    let source = doc.path.clone().unwrap();
    let mut direct = SaveDestination::Original(source.clone());
    assert!(!direct.select(&doc).unwrap().confirm);
    let mut picked = SaveDestination::save_as(source);
    assert!(picked.select(&doc).unwrap().inspect().unwrap().confirm);
    // Retrying the same selection must not grant permission or adopt new bytes.
    fs::write(&path, b"external").unwrap();
    let retry = picked.select(&doc).unwrap();
    assert!(retry.confirm);
    assert!(matches!(retry.inspect(), Err(SaveError::Failed(_))));
    let other = root.path().join("other");
    fs::write(&other, b"before").unwrap();
    assert!(direct.select(&read(&other).unwrap().0).is_err());
    assert_eq!(fs::read(path).unwrap(), b"external");
}

#[test]
fn retry_rechecks_an_existing_copy_and_requires_fresh_approval() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("copy");
    fs::write(&path, b"first").unwrap();
    let doc = Document::default();
    let mut picked = SaveDestination::save_as(path.clone());
    let target = picked.select(&doc).unwrap().inspect().unwrap();
    assert!(target.confirm);
    let permissions = fs::metadata(&path).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    let result = write(&doc, target, "draft");
    fs::set_permissions(&path, permissions).unwrap();
    assert!(matches!(result, Err(SaveError::PermissionDenied)));
    fs::write(&path, b"second").unwrap();
    let retry = picked.select(&doc).unwrap().inspect().unwrap();
    assert!(retry.confirm);
    fs::write(&path, b"third").unwrap();
    assert!(write(&doc, retry, "draft").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"third");
}

#[cfg(unix)]
#[test]
fn retry_rechecks_the_selected_symlink_even_if_its_old_target_is_still_writable() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("original");
    let copy = root.path().join("copy");
    let link = root.path().join("picked");
    fs::write(&source, b"original").unwrap();
    fs::write(&copy, b"copy").unwrap();
    symlink(&copy, &link).unwrap();
    let (doc, _) = read(&source).unwrap();
    let mut picked = SaveDestination::save_as(link.clone());
    assert_eq!(
        picked.select(&doc).unwrap().path,
        copy.canonicalize().unwrap()
    );
    fs::remove_file(&link).unwrap();
    symlink(&source, &link).unwrap();
    assert!(matches!(picked.select(&doc), Err(SaveError::Failed(_))));
    // Only a fresh selection can ask to overwrite the resolved original.
    let mut fresh = SaveDestination::save_as(link);
    let target = fresh.select(&doc).unwrap();
    assert!(target.confirm);
    fs::write(&source, b"external").unwrap();
    assert!(target.inspect().is_err());
    assert_eq!(fs::read(&source).unwrap(), b"external");
    assert_eq!(fs::read(&copy).unwrap(), b"copy");
}

#[cfg(any(unix, windows))]
#[cfg_attr(
    windows,
    ignore = "requires Windows Developer Mode or symlink creation privileges"
)]
#[test]
fn restore_refuses_a_redirected_leaf_but_an_explicit_link_open_still_works() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("original");
    let other = root.path().join("other");
    fs::write(&path, b"before").unwrap();
    fs::write(&other, b"separate").unwrap();
    let (saved, _) = read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other, &path).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&other, &path).unwrap();
    assert!(restore_clean(&saved).is_err());
    assert!(read_changed(&saved).is_err());
    assert!(select(&saved, saved.path.as_ref().unwrap()).is_err());
    let (opened, body) = read(&path).unwrap();
    assert_eq!(body, "separate");
    assert_eq!(opened.path, Some(other.canonicalize().unwrap()));
    assert_eq!(restore_clean(&opened).unwrap().1, body);
}

#[test]
fn external_rewrite_during_reservation_check_cannot_be_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    fs::write(&path, b"before").unwrap();
    let (doc, _) = read(&path).unwrap();
    let target = select(&doc, &path).unwrap().inspect().unwrap();
    let result = write_checked(&doc, target, "mine", |p| {
        fs::write(p, b"theirs").unwrap();
        false
    });
    assert!(matches!(result, Err(SaveError::Failed(_))));
    assert_eq!(fs::read(&path).unwrap(), b"theirs");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn equal_bytes_on_a_different_file_do_not_inherit_overwrite_approval() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("destination");
    let previous = root.path().join("previous");
    fs::write(&path, b"same").unwrap();
    let doc = Document::default();
    let target = select(&doc, &path).unwrap().inspect().unwrap();
    assert!(target.confirm);
    fs::rename(&path, &previous).unwrap();
    fs::write(&path, b"same").unwrap();
    assert!(!same_file(&path, &previous));
    assert!(write(&doc, target, "mine").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"same");
    assert_eq!(fs::read(&previous).unwrap(), b"same");
}

#[test]
fn recovery_rejects_a_replaced_destination_even_if_its_digest_matches() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("checkpoint");
    let previous = root.path().join("previous");
    fs::write(&path, b"same").unwrap();
    let result = atomic_write_checked(&path, b"mine", || {
        fs::rename(&path, &previous).unwrap();
        fs::write(&path, b"same").unwrap();
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"same");
    assert_eq!(fs::read(&previous).unwrap(), b"same");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
}

#[test]
fn replacing_a_file_mid_hash_with_the_same_size_and_mtime_is_detected() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    let previous = root.path().join("previous");
    fs::write(&path, b"before").unwrap();
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    let result = hash_file(&path, |_| {
        fs::rename(&path, &previous).unwrap();
        let mut replacement = File::create(&path).unwrap();
        replacement.write_all(b"theirs").unwrap();
        replacement.set_modified(time).unwrap();
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"theirs");
}

#[test]
fn partial_write_failure_preserves_the_original_and_cleans_up() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    for original in [None, Some(b"before".as_slice())] {
        if let Some(content) = original {
            fs::write(&path, content).unwrap();
        }
        let error = replace_with(
            &path,
            &mut Expected::Recovery,
            |temp| {
                temp.write_all(b"partial")?;
                Err(ErrorKind::StorageFull.into())
            },
            || panic!("must not commit an incomplete write"),
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::StorageFull);
        assert_eq!(fs::read(&path).ok().as_deref(), original);
        assert_eq!(
            fs::read_dir(root.path()).unwrap().count(),
            usize::from(original.is_some())
        );
    }
}

#[test]
fn a_substituted_staging_name_is_neither_installed_nor_deleted() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    let moved = root.path().join("moved");
    fs::write(&path, b"before").unwrap();
    let mut replaced = None;
    let result = atomic_write_checked(&path, b"mine", || {
        let stage = fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| *p != path)
            .unwrap();
        fs::rename(&stage, &moved).unwrap();
        fs::write(&stage, b"fake").unwrap();
        replaced = Some(stage);
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"before");
    assert_eq!(fs::read(&moved).unwrap(), b"mine");
    assert_eq!(fs::read(replaced.unwrap()).unwrap(), b"fake");
}

#[cfg(windows)]
#[test]
fn windows_staged_data_cannot_be_changed_by_a_second_writer() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    atomic_write_checked(&path, b"mine", || {
        let stage = fs::read_dir(root.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(fs::write(stage, b"fake").is_err());
        Ok(())
    })
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"mine");
}

#[test]
fn read_only_destination_is_a_recoverable_permission_error() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    fs::write(&path, b"before").unwrap();
    let (doc, _) = read(&path).unwrap();
    let target = select(&doc, &path).unwrap().inspect().unwrap();
    let original = fs::metadata(&path).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    let result = write(&doc, target, "mine");
    let recovery = atomic_write(&path, b"mine");
    fs::set_permissions(&path, original).unwrap();
    assert!(matches!(result, Err(SaveError::PermissionDenied)));
    assert!(recovery.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"before");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn windows_sharing_violation_preserves_bytes_and_allows_retry() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    fs::write(&path, b"before").unwrap();
    let (doc, _) = read(&path).unwrap();
    let target = select(&doc, &path).unwrap().inspect().unwrap();
    // Allow reads but block a competing rename.
    let held = File::options()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    assert!(matches!(write(&doc, target, "mine"), Err(SaveError::InUse)));
    assert_eq!(fs::read(&path).unwrap(), b"before");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    drop(held);
    let retry = select(&doc, &path).unwrap().inspect().unwrap();
    write(&doc, retry, "mine").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"mine");
}

#[test]
fn late_read_only_change_stops_atomic_replace_and_preserves_the_original() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    fs::write(&path, b"before").unwrap();
    let (doc, _) = read(&path).unwrap();
    let target = select(&doc, &path).unwrap().inspect().unwrap();
    let original = fs::metadata(&path).unwrap().permissions();
    let result = write_checked(&doc, target, "mine", |p| {
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(p, readonly).unwrap();
        false
    });
    fs::set_permissions(&path, original).unwrap();
    assert!(matches!(result, Err(SaveError::PermissionDenied)));
    assert_eq!(fs::read(&path).unwrap(), b"before");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn save_errors_distinguish_permissions_from_other_io_failures() {
    for kind in [ErrorKind::PermissionDenied, ErrorKind::ReadOnlyFilesystem] {
        assert!(matches!(
            SaveError::from(io::Error::from(kind)),
            SaveError::PermissionDenied
        ));
    }
    for kind in [
        ErrorKind::StorageFull,
        ErrorKind::NotFound,
        ErrorKind::AlreadyExists,
    ] {
        assert!(matches!(
            SaveError::from(io::Error::from(kind)),
            SaveError::Failed(_)
        ));
    }
}

#[test]
fn explicit_encodings_round_trip_all_line_endings_and_empty_documents() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("文本");
    for (label, text) in [
        ("UTF-8", "中文😀"),
        ("UTF-8-BOM", "\u{feff}中文😀"),
        ("UTF-16 LE", "中文😀"),
        ("UTF-16 BE", "中文😀"),
        ("UTF-16LE", "中文😀"),
        ("UTF-16BE", "中文😀"),
        ("UTF-16 LE (no BOM)", "中文😀"),
        ("UTF-16 BE (no BOM)", "中文😀"),
        ("GB18030", "中文😀"),
        ("GBK", "中文"),
        ("Big5", "中文"),
        ("Shift_JIS", "日本語"),
        ("EUC-KR", "한글"),
        ("Windows-1252", "café €"),
    ] {
        for (eol, newline) in [("CR", "\r"), ("CRLF", "\r\n"), ("LF", "\n")] {
            let mut doc = Document {
                encoding: label.into(),
                eol: eol.into(),
                ..Default::default()
            };
            for body in [format!("{text}\n\nend\n"), String::new()] {
                let expected = encode(&body.replace('\n', newline), label).unwrap();
                let target = select(&doc, &path).unwrap().inspect().unwrap();
                doc = write(&doc, target, &body).unwrap();
                assert_eq!(fs::read(&path).unwrap(), expected);
                assert_eq!(doc.fingerprint, Some(fingerprint(&expected)));
                assert_eq!(restore_clean(&doc).unwrap().1, body);
            }
            fs::remove_file(&path).unwrap();
        }
    }
}
