use super::{super::Store, *};
use serde_json::json;
use sha2::{Digest, Sha256};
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
            {"isNew":true,"content":"草稿🌲","encoding":"UTF-16 BE","lineEnding":"LF"},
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
    let window = imported.layout.window.unwrap();
    assert!(window.physical && window.maximized);
    assert_eq!(window.x, -42);
    assert_eq!(imported.layout.locale, "en-US");
    assert_eq!(imported.layout.font_family, "Fira Code");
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
