use super::*;

fn snapshot_with_content() -> SessionSnapshot {
    SessionSnapshot {
        version: 2,
        active_index: 0,
        tabs: vec![SessionTab {
            filepath: None,
            filename: "scratch.txt".to_string(),
            is_new: true,
            encoding: "UTF-8".to_string(),
            line_ending: "LF".to_string(),
            language: "plaintext".to_string(),
            content: Some("unsaved text".to_string()),
            is_dirty: true,
            disk_modified_ms: Some(1000),
            disk_fingerprint: Some("f".repeat(64)),
            byte_length: Some(20),
        }],
        explorer_root: Some("C:/work".to_string()),
        expanded_paths: vec!["C:/work/src".to_string()],
        theme: Some("dark".to_string()),
        sidebar_collapsed: true,
        sidebar_width: Some(320),
        window_state: Some(SessionWindowState {
            x: 80,
            y: 60,
            width: 1200,
            height: 820,
            maximized: false,
        }),
    }
}

#[test]
fn session_preview_strips_tab_content() {
    let snapshot = snapshot_with_content();
    let preview = SessionPreview::from(&snapshot);
    let json = serde_json::to_string(&preview).expect("serialize preview");

    assert!(!json.contains("content"));
    assert!(json.contains("scratch.txt"));
    assert!(json.contains("isDirty"));
    assert!(json.contains("diskModifiedMs"));
}

#[test]
fn session_preview_roundtrips_to_snapshot_without_content() {
    let snapshot = snapshot_with_content();
    let preview = SessionPreview::from(&snapshot);
    let restored = SessionSnapshot::from(preview);

    assert_eq!(restored.tabs.len(), 1);
    assert_eq!(restored.tabs[0].filename, "scratch.txt");
    assert_eq!(restored.tabs[0].content, None);
    assert!(restored.tabs[0].is_dirty);
    assert_eq!(restored.tabs[0].disk_modified_ms, Some(1000));
    assert_eq!(restored.tabs[0].disk_fingerprint, Some("f".repeat(64)));
    assert_eq!(restored.tabs[0].byte_length, Some(20));
    assert_eq!(restored.theme, Some("dark".to_string()));
    assert!(restored.sidebar_collapsed);
    assert_eq!(restored.sidebar_width, Some(320));
    assert_eq!(
        restored.window_state,
        Some(SessionWindowState {
            x: 80,
            y: 60,
            width: 1200,
            height: 820,
            maximized: false,
        })
    );
}

#[tokio::test]
async fn serializes_competing_saves_and_preserves_intentional_empty_text() {
    let dir = tempfile::tempdir().expect("dir");
    let store = SessionStore::default();
    assert!(store.load(dir.path()).await.expect("empty").is_none());
    let first = snapshot_with_content();
    let mut latest = first.clone();
    latest.tabs[0].content = Some(String::new());
    let (first, second) = tokio::join!(biased;
        store.save(dir.path(), first),
        store.save(dir.path(), latest)
    );
    first.expect("first saved");
    second.expect("newer saved");
    let restored = store
        .load(dir.path())
        .await
        .expect("load")
        .expect("session");
    assert_eq!(restored.tabs[0].content.as_deref(), Some(""));
    let mut invalid = snapshot_with_content();
    invalid.tabs[0].content = None;
    assert!(store.save(dir.path(), invalid).await.is_err());
    let restored = store
        .load(dir.path())
        .await
        .expect("load")
        .expect("session");
    assert_eq!(restored.tabs[0].content.as_deref(), Some(""));
    store.clear(dir.path()).await.expect("clear");
    assert!(store.load(dir.path()).await.expect("load").is_none());
    assert!(preview(dir.path()).is_none());
}

#[tokio::test]
async fn restores_two_ten_mib_drafts_and_skips_corrupt_preview() {
    let dir = tempfile::tempdir().expect("dir");
    let store = SessionStore::default();
    store.load(dir.path()).await.expect("init");
    let mut snapshot = snapshot_with_content();
    let text = "x".repeat(10 * 1024 * 1024 + 21);
    snapshot.tabs[0].content = Some(text.clone());
    snapshot.tabs.push(snapshot.tabs[0].clone());
    store.save(dir.path(), snapshot).await.expect("save");
    assert_eq!(preview(dir.path()).expect("preview").tabs.len(), 2);
    std::fs::write(dir.path().join(SESSION_PREVIEW_FILE), b"{").expect("corrupt preview");
    assert!(preview(dir.path()).is_none());
    let saved = store.load(dir.path()).await.expect("load").expect("full");
    assert_eq!(saved.tabs.len(), 2);
    assert!(saved.tabs.iter().all(|t| t.content.as_ref() == Some(&text)));
}

#[tokio::test]
async fn failed_recovery_does_not_allow_overwriting_the_original() {
    let dir = tempfile::tempdir().expect("dir");
    let store = SessionStore::default();
    let file = dir.path().join(SESSION_FILE);
    let header = dir.path().join(SESSION_PREVIEW_FILE);
    std::fs::write(&header, b"preview only").expect("orphan preview");
    assert!(store.load(dir.path()).await.is_err());
    assert!(store
        .save(dir.path(), snapshot_with_content())
        .await
        .is_err());
    assert!(!file.exists());
    assert_eq!(std::fs::read(header).expect("preserved"), b"preview only");
    for bytes in [b"{".to_vec(), {
        let mut snapshot = snapshot_with_content();
        snapshot.version = 999;
        serde_json::to_vec(&snapshot).expect("fixture")
    }] {
        std::fs::write(&file, &bytes).expect("fixture");
        assert!(store.load(dir.path()).await.is_err());
        assert!(store
            .save(dir.path(), snapshot_with_content())
            .await
            .is_err());
        assert_eq!(std::fs::read(&file).expect("original"), bytes);
    }
    std::fs::File::create(&file)
        .expect("create")
        .set_len(MAX_SESSION_BYTES as u64 + 1)
        .expect("oversize");
    assert!(store.load(dir.path()).await.is_err());
    assert!(store
        .save(dir.path(), snapshot_with_content())
        .await
        .is_err());
    assert_eq!(
        std::fs::metadata(file).expect("original").len(),
        MAX_SESSION_BYTES as u64 + 1
    );
}

#[tokio::test]
async fn rejects_external_session_changes_after_successful_restore() {
    let dir = tempfile::tempdir().expect("dir");
    let store = SessionStore::default();
    store.load(dir.path()).await.expect("init");
    store
        .save(dir.path(), snapshot_with_content())
        .await
        .expect("save");
    store.load(dir.path()).await.expect("restore");
    let file = dir.path().join(SESSION_FILE);
    std::fs::write(&file, b"externally replaced").expect("replace");
    assert!(store
        .save(dir.path(), snapshot_with_content())
        .await
        .is_err());
    assert_eq!(
        std::fs::read(file).expect("preserved"),
        b"externally replaced"
    );
}

#[tokio::test]
async fn failed_preview_staging_does_not_block_checkpoints_and_can_retry() {
    let dir = tempfile::tempdir().expect("dir");
    let store = SessionStore::default();
    store.load(dir.path()).await.expect("init");
    let mut snapshot = snapshot_with_content();
    store
        .save(dir.path(), snapshot.clone())
        .await
        .expect("save");
    let header = dir.path().join(SESSION_PREVIEW_FILE);
    std::fs::remove_file(&header).expect("remove preview");
    std::fs::create_dir(&header).expect("block preview staging");
    snapshot.tabs[0].content = Some("later".into());
    store
        .save(dir.path(), snapshot.clone())
        .await
        .expect("checkpoint");
    let restored = store.load(dir.path()).await.expect("load").expect("saved");
    assert_eq!(restored.tabs[0].content.as_deref(), Some("later"));
    assert!(preview(dir.path()).is_none());
    std::fs::remove_dir(header).expect("enable preview");
    store.save(dir.path(), snapshot).await.expect("retry");
    assert!(preview(dir.path()).is_some());
    let restored = store.load(dir.path()).await.expect("load").expect("saved");
    assert_eq!(restored.tabs[0].content.as_deref(), Some("later"));
}

#[test]
fn limit_includes_json_escaping_and_legacy_metadata_is_optional() {
    let escaped = "\n".repeat(32);
    assert!(serialize(&escaped, 64).is_err());
    assert_eq!(serialize(&escaped, 66).expect("size").len(), 66);
    let mut value = serde_json::to_value(snapshot_with_content()).expect("fixture");
    let tab = value["tabs"][0].as_object_mut().expect("tab");
    tab.remove("diskFingerprint");
    tab.remove("byteLength");
    let legacy: SessionSnapshot = serde_json::from_value(value).expect("legacy");
    assert!(legacy.tabs[0].disk_fingerprint.is_none());
    assert!(legacy.tabs[0].byte_length.is_none());
}
