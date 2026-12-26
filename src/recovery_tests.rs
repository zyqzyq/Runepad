use super::{
    super::{BACKUPS, FolderRoot, Store},
    *,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use tempfile::TempDir;

fn fixture() -> (TempDir, TempDir, Store) {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut store = Store::open(dest.path()).unwrap();
    store.legacy = Some(Source {
        data: src.path().to_owned(),
        web: src.path().to_owned(),
    });
    (src, dest, store)
}

fn only_backup(dest: &TempDir) -> PathBuf {
    let mut backups = fs::read_dir(dest.path().join(BACKUPS)).unwrap();
    let dir = backups.next().unwrap().unwrap().path();
    assert!(backups.next().is_none());
    dir
}

#[test]
fn migrates_primary_drafts_not_preview_and_preserves_source() {
    let (src, dest, store) = fixture();
    let file = src.path().join("example.txt");
    fs::write(&file, b"original").unwrap();
    let body = json!({
        "version":2, "activeIndex":1, "theme":"dark", "sidebarWidth": 277,
        "sidebarCollapsed":true, "explorerRoot":src.path(), "expandedPaths":[src.path()],
        "windowState": {"x":-42,"y":71,"width":1600,"height":1200,"maximized":true},
        "tabs":[
            {"filepath":file,"isDirty":true,"content":"","encoding":"UTF-8","lineEnding":"CRLF",
                "diskFingerprint":format!("{:x}",Sha256::digest(b"original"))},
            {"isNew":true,"filename":"未命名-7","language":"python","content":"草稿🌲","encoding":"UTF-16 BE","lineEnding":"LF"},
            {"isNew":true,"content":"","encoding":"UTF-8","lineEnding":"LF"},
            {"filepath":file,"content":"第二份","encoding":"UTF-8","lineEnding":"LF"}
        ]
    })
    .to_string();
    let export = json!({
        "runepad:settings":json!({"editorFontFamily":"\"Fira Code\", monospace","locale":"en-US",
            "editorFontSize":18,"editorSyntaxTheme":"nord"}).to_string(),
        "runepad:recent-files":[file]
    })
    .to_string();
    fs::write(src.path().join(CURRENT), &body).unwrap();
    fs::write(src.path().join(PREVIEW), "broken preview").unwrap();
    fs::write(src.path().join(EXPORT), &export).unwrap();
    let imported = store.load().unwrap();
    assert!(store.take_notice().is_some());
    assert!(store.take_notice().is_none());
    let backup = only_backup(&dest);
    for (name, value) in [
        (CURRENT, body.as_str()),
        (PREVIEW, "broken preview"),
        (EXPORT, &export),
    ] {
        for root in [src.path(), backup.as_path()] {
            let path = root.join(name);
            assert_eq!(fs::read_to_string(&path).unwrap(), value);
            assert!(store.is_internal(&path));
        }
    }
    assert_eq!(imported.layout.active, 1);
    assert_eq!(imported.layout.mode, Mode::Dark);
    assert!(imported.layout.collapsed);
    assert_eq!(imported.layout.sidebar_width, 277);
    assert_eq!(imported.layout.root.as_deref(), Some(src.path()));
    assert_eq!(imported.layout.expanded, [src.path().to_owned()]);
    assert!(imported.layout.root_paths().eq([src.path()]));
    assert_eq!(
        imported.layout.folder_roots(),
        [FolderRoot {
            path: src.path().to_owned(),
            expanded: vec![src.path().to_owned()],
            collapsed: false,
        }]
    );
    let window = imported.layout.window.unwrap();
    assert!(window.physical && window.maximized);
    assert_eq!(window.x, -42);
    assert_eq!(imported.layout.locale, "en-US");
    assert_eq!(imported.layout.font_family, "Fira Code");
    assert_eq!(imported.layout.font_fallbacks, ["monospace"]);
    assert_eq!(imported.layout.scratch[&1].name, "未命名-7");
    assert_eq!(imported.layout.scratch[&1].language, "python");
    assert_eq!(imported.layout.scratch[&3].name, "example.txt");
    assert!(imported.tabs[3].doc.path.is_none());
    let reopened = store.load().unwrap();
    assert_eq!(reopened.layout.scratch[&1].name, "未命名-7");
    assert!(reopened.tabs[3].doc.path.is_none());
    assert_eq!(imported.layout.font_size, 18);
    assert_eq!(imported.layout.syntax_theme, "nord");
    assert_eq!(imported.layout.recent, [file]);
    assert_eq!(imported.tabs.len(), 4);
    assert_eq!(imported.tabs[0].draft.as_deref(), Some(""));
    assert_eq!(imported.tabs[0].doc.eol, "CRLF");
    assert_eq!(
        imported.tabs[0].doc.fingerprint,
        Some(blake3::hash(b"original").to_hex().to_string())
    );
    assert_eq!(imported.tabs[1].draft.as_deref(), Some("草稿🌲"));
    assert_eq!(imported.tabs[1].doc.encoding, "UTF-16 BE");
    assert!(imported.tabs[2].draft.is_none());
    assert!(imported.tabs[3].doc.path.is_none());
    assert_eq!(imported.tabs[3].draft.as_deref(), Some("第二份"));
    fs::write(src.path().join(CURRENT), b"invalid").unwrap();
    assert_eq!(store.load().unwrap().tabs.len(), 4);
    assert_eq!(only_backup(&dest), backup);
}

#[test]
fn v064_mtime_is_not_a_save_permit_and_bad_preferences_are_independent() {
    let (src, dest, store) = fixture();
    let file = src.path().join("notes.txt");
    fs::write(&file, "disk").unwrap();
    let mtime = fs::metadata(&file)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let body = json!({
        "version":2, "theme":"dark", "windowState":{"width":"broken"}, "tabs":[
            {"filename":"notes.txt", "filepath":file, "isNew":false, "isDirty":true,
             "encoding":"UTF-8","lineEnding":"LF","content":"unsaved", "diskModifiedMs":mtime}
        ]
    });
    fs::write(src.path().join(CURRENT), body.to_string()).unwrap();
    let export = json!({
        "runepad:settings": {"editorFontSize":"invalid", "editorSyntaxTheme":"nord", "locale":"en-US"},
        "runepad:recent-files":[null, file, false, file, "", "second.txt"]
    }).to_string();
    fs::write(src.path().join(EXPORT), &export).unwrap();
    let s = store.load().unwrap();
    assert_eq!(s.layout.mode, Mode::Dark);
    assert!(s.layout.window.is_none());
    assert_eq!(s.layout.font_size, 14);
    assert_eq!(s.layout.locale, "en-US");
    assert_eq!(s.layout.syntax_theme, "nord");
    assert_eq!(s.layout.recent, [file.clone(), PathBuf::from("second.txt")]);
    assert_eq!(s.tabs[0].draft.as_deref(), Some("unsaved"));
    assert!(s.tabs[0].doc.fingerprint.is_none());
    assert!(storage::select(&s.tabs[0].doc, &file).is_err());
    assert_eq!(
        fs::read_to_string(only_backup(&dest).join(EXPORT)).unwrap(),
        export
    );
    assert!(store.take_notice().unwrap().contains("skipped"));
    assert_eq!(
        store.load().unwrap().tabs[0].draft.as_deref(),
        Some("unsaved")
    );
}

#[test]
fn malformed_exports_or_preferences_do_not_block_recovery() {
    for export in [
        "{",
        r#"{"runepad:settings":"not json","runepad:recent-files":["keep"]}"#,
        r#"{"runepad:settings":{"editorFontSize":18},"runepad:recent-files":"bad"}"#,
    ] {
        let (src, dest, store) = fixture();
        fs::write(src.path().join(CURRENT), json!({
            "version": 1, "tabs":[{"isNew":true,"content":"keep","encoding":"UTF-8","lineEnding":"LF"}]
        }).to_string()).unwrap();
        fs::write(src.path().join(EXPORT), export).unwrap();
        let s = store.load().unwrap();
        assert_eq!(s.tabs[0].draft.as_deref(), Some("keep"));
        if export.contains("keep") {
            assert_eq!(s.layout.recent, [PathBuf::from("keep")]);
        }
        if export.contains("18") {
            assert_eq!(s.layout.font_size, 18);
        }
        assert!(store.take_notice().unwrap().contains("skipped"));
        assert_eq!(
            fs::read_to_string(only_backup(&dest).join(EXPORT)).unwrap(),
            export
        );
    }
}

#[cfg(windows)]
#[test]
fn locked_leveldb_is_retried_on_a_copy_after_the_lock_is_released() {
    let (src, dest, store) = fixture();
    let path = src.path().join("EBWebView/Default/Local Storage/leveldb");
    fs::create_dir_all(&path).unwrap();
    let mut db = rusty_leveldb::DB::open(&path, Default::default()).unwrap();
    db.put(
        b"_http://tauri.localhost\0\x01runepad:settings",
        b"\x01{\"editorFontSize\":18}",
    )
    .unwrap();
    db.close().unwrap();
    let original = fs::read(path.join("CURRENT")).unwrap();
    let lock = fs::File::create(path.join("LOCK")).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(
        store.load().unwrap().layout.font_size,
        Layout::default().font_size
    );
    assert!(dest.path().join(PENDING).exists());
    drop(lock);
    assert_eq!(store.load().unwrap().layout.font_size, 18);
    assert!(!dest.path().join(PENDING).exists());
    assert_eq!(fs::read(path.join("CURRENT")).unwrap(), original);
}

#[cfg(windows)]
#[test]
fn damaged_database_is_preserved_and_does_not_prevent_startup() {
    let (src, dest, store) = fixture();
    let db = src.path().join("EBWebView/Default/Local Storage/leveldb");
    fs::create_dir_all(&db).unwrap();
    fs::write(db.join("CURRENT"), "bad").unwrap();
    let s = store.load().unwrap();
    assert!(s.tabs.is_empty());
    assert!(store.take_notice().unwrap().contains("skipped"));
    assert_eq!(
        fs::read_to_string(only_backup(&dest).join("leveldb/CURRENT")).unwrap(),
        "bad"
    );
    assert_eq!(fs::read_to_string(db.join("CURRENT")).unwrap(), "bad");
}

#[test]
fn v1_body_survives_missing_flag_and_unverifiable_original() {
    let (src, _dest, store) = fixture();
    let file = src.path().join("changed.txt");
    fs::write(&file, b"new").unwrap();
    let body = json!({
        "version":1,"tabs":[
            {"filepath":file,"content":"","diskFingerprint":"old","encoding":"GBK","lineEnding":"LF"}
        ]
    });
    fs::write(src.path().join(CURRENT), body.to_string()).unwrap();
    let imported = store.load().unwrap();
    let tab = &imported.tabs[0];
    assert_eq!(tab.draft.as_deref(), Some(""));
    assert!(tab.doc.fingerprint.is_none());
    assert!(storage::select(&tab.doc, &file).is_err());
}

#[test]
fn rejected_and_non_regular_paths_never_supply_identity_or_write_permits() {
    let (src, _dest, store) = fixture();
    let original = src.path().join("notes.txt");
    let dir = src.path().join("child");
    fs::create_dir(&dir).unwrap();
    fs::write(&original, "disk").unwrap();
    let rejected = dir.join("..").join("notes.txt");
    assert!(verified_file(&dir).is_none());
    assert!(verified_file(&rejected).is_none());
    let tab = |path: &Path| {
        json!({
            "filepath":path, "encoding":"UTF-8", "lineEnding":"LF", "content":"draft",
            "diskFingerprint":format!("{:x}", Sha256::digest(b"disk"))
        })
    };
    fs::write(
        src.path().join(CURRENT),
        json!({
            "version": 2, "tabs":[tab(&original), tab(&rejected), tab(&dir)]
        })
        .to_string(),
    )
    .unwrap();
    let imported = store.load().unwrap();
    assert_eq!(imported.tabs.len(), 3);
    assert!(imported.tabs[0].doc.fingerprint.is_some());
    for tab in &imported.tabs[1..] {
        assert_eq!(tab.draft.as_deref(), Some("draft"));
        assert!(tab.doc.fingerprint.is_none());
        assert!(storage::select(&tab.doc, tab.doc.path.as_deref().unwrap()).is_err());
    }
}

#[cfg(unix)]
#[test]
fn legacy_fifo_does_not_wait_for_a_writer() {
    let (src, _dest, store) = fixture();
    let fifo = src.path().join("events");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        src.path().join(CURRENT),
        json!({
            "version": 2, "tabs":[{
                "filepath":fifo, "encoding":"UTF-8", "lineEnding":"LF", "content":"draft",
                "diskFingerprint":format!("{:x}", Sha256::digest(b""))
            }]
        })
        .to_string(),
    )
    .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(store.load());
    });
    let restored = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert_eq!(restored.tabs[0].draft.as_deref(), Some("draft"));
    assert!(restored.tabs[0].doc.fingerprint.is_none());
}

#[test]
fn never_replaces_unknown_or_incomplete_legacy_data() {
    for body in [
        None,
        Some("bad json"),
        Some(r#"{"version":3,"tabs":[]}"#),
        Some(r#"{"version":2,"tabs":[{"isDirty":true,"encoding":"UTF-8","lineEnding":"LF"}]}"#),
    ] {
        let (src, dest, store) = fixture();
        fs::write(src.path().join(PREVIEW), r#"{"version":2,"tabs":[]}"#).unwrap();
        if let Some(body) = body {
            fs::write(src.path().join(CURRENT), body).unwrap();
        }
        assert!(store.load().is_err());
        assert!(!dest.path().join(CURRENT).exists());
        assert_eq!(
            fs::read_to_string(only_backup(&dest).join(CURRENT))
                .ok()
                .as_deref(),
            body
        );
    }
}

#[test]
fn an_unreadable_or_oversized_preview_is_optional_only_with_a_valid_session() {
    for oversized in [false, true] {
        let (src, dest, store) = fixture();
        let preview = src.path().join(PREVIEW);
        if oversized {
            fs::File::create(&preview)
                .unwrap()
                .set_len(4 * 1024 * 1024 + 1)
                .unwrap();
        } else {
            fs::create_dir(&preview).unwrap();
        }
        assert!(store.load().is_err());
        assert!(!dest.path().join(CURRENT).exists());
        let body = json!({
            "version": 2, "tabs":[{"isNew":true,"content":"keep","encoding":"UTF-8","lineEnding":"LF"}]
        }).to_string();
        fs::write(src.path().join(CURRENT), &body).unwrap();
        assert_eq!(store.load().unwrap().tabs[0].draft.as_deref(), Some("keep"));
        assert!(store.take_notice().unwrap().contains("preview"));
        assert_eq!(
            fs::read_to_string(only_backup(&dest).join(CURRENT)).unwrap(),
            body
        );
        assert!(preview.exists());
    }
}

#[test]
fn retry_preserves_newer_drafts_changed_settings_and_recent_files() {
    let (src, dest, store) = fixture();
    fs::write(src.path().join(CURRENT), json!({
        "version": 2, "tabs":[{"isNew":true,"content":"old","encoding":"UTF-8","lineEnding":"LF"}]
    }).to_string()).unwrap();
    let export = src.path().join(EXPORT);
    fs::write(&export, "{").unwrap();
    let mut current = store.load().unwrap();
    let marker = dest.path().join(PENDING);
    assert!(marker.exists() && store.is_internal(&marker));
    current.tabs[0].draft = Some("updated".into());
    current.layout.font_size = 24;
    current.layout.recent = vec!["new.txt".into()];
    store.commit(1, current).unwrap();
    let before = fs::read(dest.path().join(CURRENT)).unwrap();
    assert_eq!(store.load().unwrap().layout.font_size, 24);
    assert!(marker.exists());
    assert_eq!(fs::read(only_backup(&dest).join(EXPORT)).unwrap(), b"{");
    fs::write(src.path().join(CURRENT), "never load this again").unwrap();
    fs::write(
        &export,
        json!({
            "runepad:settings":{"editorFontSize":18,"editorSyntaxTheme":"nord"},
            "runepad:recent-files":["old.txt"]
        })
        .to_string(),
    )
    .unwrap();
    let recovered = store.load().unwrap();
    assert_eq!(recovered.tabs[0].draft.as_deref(), Some("updated"));
    assert_eq!(recovered.layout.font_size, 24);
    assert_eq!(recovered.layout.syntax_theme, "nord");
    assert_eq!(recovered.layout.recent, [PathBuf::from("new.txt")]);
    assert_eq!(
        fs::read(dest.path().join(super::super::PREVIOUS)).unwrap(),
        before
    );
    assert!(!marker.exists());
    fs::write(&export, "{}").unwrap();
    assert_eq!(store.load().unwrap().layout.syntax_theme, "nord");
}

#[test]
fn retry_recovers_valid_fields_independently_and_keeps_a_backup() {
    let (src, dest, store) = fixture();
    let export = src.path().join(EXPORT);
    let marker = dest.path().join(PENDING);
    fs::write(&export, "{").unwrap();
    let mut current = store.load().unwrap();
    current.layout.font_family = "New font".into();
    store.commit(1, current).unwrap();
    fs::write(&export, r#"{"runepad:settings":"broken"}"#).unwrap();
    assert_eq!(store.load().unwrap().layout.font_family, "New font");
    assert!(marker.exists());

    let mixed = json!({
        "runepad:settings": {"editorFontSize":99,"editorSyntaxTheme":"nord","editorFontFamily":"Old font"},
        "runepad:recent-files":[null,"notes.txt","notes.txt"]
    }).to_string();
    fs::write(&export, &mixed).unwrap();
    let layout = store.load().unwrap().layout;
    assert_eq!(layout.font_family, "New font");
    assert_eq!(layout.font_size, Layout::default().font_size);
    assert_eq!(layout.syntax_theme, "nord");
    assert_eq!(layout.recent, [PathBuf::from("notes.txt")]);
    assert!(store.take_notice().unwrap().contains("repaired"));
    assert!(!marker.exists());
    assert_eq!(fs::read_to_string(&export).unwrap(), mixed);
    assert!(fs::read_dir(dest.path().join(BACKUPS)).unwrap().any(|dir| {
        fs::read_to_string(dir.unwrap().path().join(EXPORT)).is_ok_and(|data| data == mixed)
    }));
    assert_eq!(store.load().unwrap().layout.syntax_theme, "nord");
}

#[test]
fn clearing_recent_while_preferences_are_pending_survives_a_restart() {
    let (src, dest, store) = fixture();
    let export = src.path().join(EXPORT);
    fs::write(&export, "{").unwrap();
    let mut initial = store.load().unwrap();
    let old: serde_json::Value = serde_json::from_slice(&fs::read(&store.file).unwrap()).unwrap();
    assert!(old["layout"].get("skip_legacy_recent").is_none());
    assert!(!store.load().unwrap().layout.skip_legacy_recent);
    let marker = dest.path().join(PENDING);
    let valid = fs::read(&marker).unwrap();
    fs::write(&marker, "corrupt").unwrap();
    initial.layout.skip_legacy_recent = true;
    initial.layout.recent.clear();
    store.commit(1, initial).unwrap();
    let next = store.load().unwrap();
    assert!(next.layout.skip_legacy_recent);
    fs::write(&marker, &valid).unwrap();
    let original = fs::metadata(&marker).unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&marker, read_only).unwrap();
    store.commit(2, next).unwrap();
    fs::set_permissions(&marker, original).unwrap();
    assert_eq!(fs::read(&marker).unwrap(), valid);
    drop(store);
    fs::write(
        &export,
        json!({
            "runepad:settings":{"editorFontSize":20},
            "runepad:recent-files":["old.txt"]
        })
        .to_string(),
    )
    .unwrap();
    let mut reopened = Store::open(dest.path()).unwrap();
    reopened.legacy = Some(Source {
        data: src.path().to_owned(),
        web: src.path().to_owned(),
    });
    let restored = reopened.load().unwrap();
    assert_eq!(restored.layout.font_size, 20);
    assert!(restored.layout.recent.is_empty());
    assert!(restored.layout.skip_legacy_recent);
    assert!(!dest.path().join(PENDING).exists());
}

#[test]
fn retry_requires_the_original_profile_and_a_durable_checkpoint() {
    let (src, dest, mut store) = fixture();
    fs::write(src.path().join(EXPORT), "{").unwrap();
    let defaults = store.load().unwrap().layout;
    let marker = dest.path().join(PENDING);
    let previous = dest.path().join(super::super::PREVIOUS);
    let other = tempfile::tempdir().unwrap();
    for home in [&src, &other] {
        fs::write(
            home.path().join(EXPORT),
            json!({
                "runepad:settings":{"editorFontSize":20},
                "runepad:recent-files":["old.txt", "old.txt"]
            })
            .to_string(),
        )
        .unwrap();
    }
    store.legacy.as_mut().unwrap().data = other.path().to_owned();
    assert_eq!(store.load().unwrap().layout.font_size, defaults.font_size);
    assert!(marker.exists());
    store.legacy.as_mut().unwrap().data = src.path().to_owned();
    fs::create_dir(&previous).unwrap();
    assert_eq!(store.load().unwrap().layout.font_size, defaults.font_size);
    assert!(marker.exists());
    fs::remove_dir(&previous).unwrap();
    let recovered = store.load().unwrap();
    assert_eq!(recovered.layout.font_size, 20);
    assert_eq!(recovered.layout.recent, [PathBuf::from("old.txt")]);
    assert!(!marker.exists());
}

#[test]
fn old_web_storage_is_read_from_a_copy() {
    let (src, dest, store) = fixture();
    let prefs = r#"{"editorFontSize":16,"locale":"en-US"}"#;
    let recent = r#"["中文🌲.txt","hello.txt"]"#;
    #[cfg(windows)]
    let db_file = {
        let path = src.path().join("EBWebView/Default/Local Storage/leveldb");
        fs::create_dir_all(&path).unwrap();
        let mut db = rusty_leveldb::DB::open(&path, Default::default()).unwrap();
        db.put(
            b"_http://tauri.localhost\0\x01runepad:settings",
            format!("\x01{prefs}").as_bytes(),
        )
        .unwrap();
        let mut data = vec![0];
        data.extend(recent.encode_utf16().flat_map(u16::to_le_bytes));
        db.put(b"_http://tauri.localhost\0\x01runepad:recent-files", &data)
            .unwrap();
        db.close().unwrap();
        path.join("CURRENT")
    };
    #[cfg(not(windows))]
    let db_file = {
        let path = src
            .path()
            .join("WebsiteData/Default/abcd/efgh/LocalStorage");
        fs::create_dir_all(&path).unwrap();
        let file = path.join("localstorage.sqlite3");
        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute(
            "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value BLOB)",
            [],
        )
        .unwrap();
        for (key, value) in [
            ("runepad:settings", prefs),
            ("runepad:recent-files", recent),
        ] {
            let bytes = value
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();
            db.execute(
                "INSERT INTO ItemTable VALUES (?1, ?2)",
                rusqlite::params![key, bytes],
            )
            .unwrap();
        }
        file
    };
    let before = fs::read(&db_file).unwrap();
    let layout = store.load().unwrap().layout;
    assert_eq!(layout.font_size, 16);
    assert_eq!(layout.locale, "en-US");
    assert_eq!(
        layout.recent,
        [PathBuf::from("中文🌲.txt"), PathBuf::from("hello.txt")]
    );
    assert_eq!(fs::read(&db_file).unwrap(), before);
    assert!(only_backup(&dest).is_dir());
}
