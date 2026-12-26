//! Local text history is opt-in for one path in the current process. Store
//! immutable, normalized UTF-8 snapshots in the private profile directory.
//! Restoring always creates a new unsaved tab, preserving the current buffer.
use super::*;
use component::{
    Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use std::{
    collections::HashSet,
    fs,
    io::{self, Read, Write},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) const DIR: &str = "text-history-v1";
const LIMIT: usize = 1024 * 1024;
const KEEP: usize = 10;
const MAX_ENTRIES: usize = 1024;
const BUDGET: u64 = 32 * 1024 * 1024;
#[derive(Default)]
pub(super) struct History {
    enabled: HashSet<PathBuf>,
    request: u64,
}

#[derive(Clone)]
struct Entry {
    file: PathBuf,
    stamp: u128,
    size: u64,
    key: String,
    digest: String,
}

fn key(path: &Path) -> String {
    blake3::hash(path.as_os_str().as_encoded_bytes())
        .to_hex()
        .to_string()
}
fn root(home: &Path, create: bool) -> io::Result<Option<PathBuf>> {
    let root = home.join(DIR);
    if create {
        let dir = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        if let Err(e) = dir.create(&root)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
    }
    match fs::symlink_metadata(&root) {
        Ok(meta) if meta.is_dir() && root.canonicalize()? == root => Ok(Some(root)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        _ => Err(io::Error::other("Invalid history directory")),
    }
}
fn inventory(home: &Path) -> io::Result<Vec<Entry>> {
    let Some(root) = root(home, false)? else {
        return Ok(vec![]);
    };
    let mut list = vec![];
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let mut fields = name.split('.');
        let (Some(key), Some(stamp), Some(digest), Some("txt"), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            continue;
        };
        if ![key, digest]
            .iter()
            .all(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            continue;
        }
        let Ok(stamp) = stamp.parse::<u128>() else {
            continue;
        };
        list.push(Entry {
            file: entry.path(),
            stamp,
            size: entry.metadata()?.len(),
            key: key.into(),
            digest: digest.into(),
        });
    }
    list.sort_by_key(|r| std::cmp::Reverse(r.stamp));
    Ok(list)
}

fn record(home: &Path, path: &Path, body: &str) -> io::Result<()> {
    if body.len() > LIMIT {
        return Err(io::Error::other("History limit: 1 MiB"));
    }
    let key = key(path);
    let digest = blake3::hash(body.as_bytes()).to_hex().to_string();
    let mut previous = inventory(home)?;
    if previous
        .iter()
        .find(|x| x.key == key)
        .is_some_and(|x| x.digest == digest && x.read(home).is_ok())
    {
        return Ok(());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .max(previous.first().map_or(0, |r| r.stamp.saturating_add(1)));
    let dir = root(home, true)?.ok_or_else(|| io::Error::other("No history directory"))?;
    let mut pending = tempfile::NamedTempFile::new_in(&dir)?;
    pending.write_all(body.as_bytes())?;
    pending.as_file().sync_all()?;
    pending
        .persist_noclobber(dir.join(format!("{key}.{stamp}.{digest}.txt")))
        .map_err(|e| e.error)?;
    let mut bytes = body.len() as u64;
    let mut count = 1;
    let mut total = 1;
    for old in previous.drain(..) {
        if old.key == key {
            count += 1;
        }
        if total >= MAX_ENTRIES
            || (old.key == key && count > KEEP)
            || bytes.saturating_add(old.size) > BUDGET
        {
            fs::remove_file(old.file)?;
        } else {
            total += 1;
            bytes += old.size;
        }
    }
    Ok(())
}

impl Entry {
    fn read(&self, home: &Path) -> io::Result<String> {
        if root(home, false)?.as_deref() != self.file.parent()
            || !fs::symlink_metadata(&self.file)?.is_file()
            || self.size > LIMIT as u64
        {
            return Err(io::Error::other("History unavailable"));
        }
        let mut body = String::new();
        fs::File::open(&self.file)?
            .take(LIMIT as u64 + 1)
            .read_to_string(&mut body)?;
        if body.len() as u64 != self.size
            || blake3::hash(body.as_bytes()).to_hex().as_str() != self.digest
        {
            return Err(io::Error::other("History changed"));
        }
        Ok(body)
    }
}

#[derive(Default)]
struct Versions {
    rows: Vec<(Entry, Arc<String>)>,
    skipped: usize,
}

fn versions(home: &Path, hash: &str) -> io::Result<Versions> {
    let mut versions = Versions::default();
    for entry in inventory(home)?
        .into_iter()
        .filter(|e| e.key == hash)
        .take(KEEP)
    {
        match entry.read(home) {
            Ok(body) => versions.rows.push((entry, Arc::new(body))),
            Err(_) => versions.skipped += 1,
        }
    }
    Ok(versions)
}

impl History {
    pub fn enabled(&self, path: &Path) -> bool {
        self.enabled.contains(path)
    }
}

// This runs only on a successful explicit write, on its background thread.
// Failure to keep an optional copy must not turn a successful save into a retry.
pub(super) fn capture(
    home: &Path,
    path: &Path,
    before: Option<&Rope>,
    after: &str,
) -> io::Result<()> {
    if let Some(before) = before.filter(|r| r.len() <= LIMIT) {
        record(home, path, &before.to_string())?;
    }
    record(home, path, after)
}

impl Workspace {
    pub(super) fn show_history(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) || self.native_dialog || w.has_active_dialog(cx) {
            return;
        }
        if self.file_action || self.tabs.iter().any(|t| t.saving) {
            return self.warn(
                self.tr("请等待当前操作完成。", "Wait for the current operation.")
                    .into(),
                cx,
            );
        }
        let Some(tab) = self.tabs.get(self.layout.active) else {
            return;
        };
        let Some(path) = tab.doc.path.clone() else {
            return self.warn(
                self.tr(
                    "请先保存文件，再使用本地历史。",
                    "Save this file before using local history.",
                )
                .into(),
                cx,
            );
        };
        let id = tab.id;
        let home = self.store.data_dir().to_owned();
        let hash = key(&path);
        self.history.request += 1;
        let request = self.history.request;
        let work = cx.background_spawn(async move { versions(&home, &hash) });
        cx.spawn_in(w, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if request != s.history.request
                    || s.file_action
                    || s.composing(cx)
                    || s.native_dialog
                    || w.has_active_dialog(cx)
                    || !s.history_source(id, &path)
                {
                    return;
                }
                match result {
                    Ok(items) => s.history_dialog(id, path, items, w, cx),
                    Err(e) => {
                        s.history.enabled.remove(&path);
                        s.warn(
                            format!(
                                "{} · {e}",
                                s.tr(
                                    "读取历史失败，已停止记录",
                                    "History unavailable. Recording stopped."
                                )
                            ),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    fn history_source(&self, id: usize, path: &Path) -> bool {
        self.tabs
            .get(self.layout.active)
            .is_some_and(|t| t.id == id && t.doc.path.as_deref() == Some(path) && !t.saving)
    }

    fn history_dialog(
        &self,
        id: usize,
        path: PathBuf,
        items: Versions,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let owner = cx.weak_entity();
        let title = self.tr("本地历史", "Local History");
        let info = self.tr(
            "仅本次运行对该路径生效。保存时保留明文文本副本，每份至多 1 MiB，最多 10 份。敏感文件请勿开启。",
            "For this path until exit. Saves plain text copies up to 1 MiB each, up to 10 per file. Keep off for sensitive files."
        );
        let toggle = if self.history.enabled(&path) {
            self.tr("停止记录", "Stop recording")
        } else {
            self.tr("开启记录", "Start recording")
        };
        let compare = self.tr("比较", "Compare");
        let draft = self.tr("恢复为草稿", "Open as draft");
        let clear = self.tr("清除此文件历史…", "Clear history for this file…");
        let empty = self.tr("尚无历史版本", "No versions yet");
        let skipped = self.tr("已跳过损坏的版本", "Damaged versions skipped");
        let age = self.tr("分钟前", "min ago");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        w.open_dialog(cx, move |dialog, _, _| {
            let mut body = v_flex()
                .gap_2()
                .child(menus::display_path(&path))
                .child(info);
            let source = path.clone();
            let weak = owner.clone();
            body = body.child(Button::new("history-switch").label(toggle).on_click(
                move |_, w, cx| {
                    w.close_dialog(cx);
                    let _ = weak.update(cx, |s, cx| {
                        if s.file_action || !s.history_source(id, &source) {
                            return;
                        }
                        if !s.history.enabled.remove(&source) {
                            s.history.enabled.insert(source.clone());
                        }
                        cx.notify();
                    });
                },
            ));
            if items.skipped > 0 {
                body = body.child(format!("{skipped} · {}", items.skipped));
            } else if items.rows.is_empty() {
                body = body.child(empty);
            }
            for (i, (entry, text)) in items.rows.iter().enumerate() {
                let label = format!(
                    "#{}   {} {}   ·   {} B",
                    items.rows.len() - i,
                    now.saturating_sub(entry.stamp) / 60_000_000_000,
                    age,
                    entry.size
                );
                let mut row = h_flex().gap_2().child(div().flex_1().child(label.clone()));
                for (a, name) in [compare, draft].into_iter().enumerate() {
                    let body = text.clone();
                    let label = label.clone();
                    let weak = owner.clone();
                    let source = path.clone();
                    let button = Button::new(("history-action", i * 2 + a))
                        .small()
                        .ghost()
                        .label(name);
                    row = row.child(button.on_click(move |_, w, cx| {
                        w.close_dialog(cx);
                        let _ = weak.update(cx, |s, cx| {
                            if s.composing(cx) || !s.history_source(id, &source) {
                                return;
                            }
                            if a == 0 {
                                s.compare_history(label.clone(), body.as_ref().clone(), w, cx);
                            } else {
                                s.append(
                                    Document::default(),
                                    body.as_ref().clone(),
                                    true,
                                    None,
                                    w,
                                    cx,
                                );
                                s.activate(s.tabs.len() - 1, w, cx);
                            }
                        });
                    }));
                }
                body = body.child(row);
            }
            if !items.rows.is_empty() || items.skipped > 0 {
                let weak = owner.clone();
                let source = path.clone();
                let clean = Button::new("history-clean").ghost().label(clear);
                body = body.child(clean.on_click(move |_, w, cx| {
                    w.close_dialog(cx);
                    let _ = weak.update(cx, |s, cx| s.clear_history(source.clone(), w, cx));
                }));
            }
            dialog.centered().width(px(530.)).title(title).child(body)
        });
    }

    fn clear_history(&self, path: PathBuf, w: &mut Window, cx: &mut Cx) {
        let title = self.tr(
            "删除本地历史并停止记录？",
            "Delete this file’s history and stop recording?",
        );
        let owner = cx.weak_entity();
        w.open_alert_dialog(cx, move |dialog, _, _| {
            let weak = owner.clone();
            let path = path.clone();
            dialog
                .confirm()
                .centered()
                .title(title)
                .description(menus::display_path(&path))
                .on_ok(move |_, _, cx| {
                    weak.update(cx, |s, cx| {
                        if s.file_action || s.tabs.iter().any(|t| t.saving) {
                            s.warn(
                                s.tr("请等待当前操作完成。", "Wait for the current operation.")
                                    .into(),
                                cx,
                            );
                            return false;
                        }
                        s.file_action = true;
                        s.history.enabled.remove(&path);
                        s.history.request += 1;
                        let hash = key(&path);
                        let home = s.store.data_dir().to_owned();
                        let work = cx.background_spawn(async move {
                            for item in inventory(&home)?.into_iter().filter(|e| e.key == hash) {
                                fs::remove_file(item.file)?;
                            }
                            Ok::<(), io::Error>(())
                        });
                        cx.spawn(async move |weak, cx| {
                            let result = work.await;
                            let _ = weak.update(cx, |s, cx| {
                                s.file_action = false;
                                cx.notify();
                                if let Err(e) = result {
                                    s.warn(
                                        format!(
                                            "{} · {e}",
                                            s.tr("清除历史失败", "Could not clear history")
                                        ),
                                        cx,
                                    )
                                }
                            });
                        })
                        .detach();
                        true
                    })
                    .unwrap_or(true)
                })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn preserve_versions_per_path_and_reject_tampering() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let path = home.join("a.txt");
        assert!(!History::default().enabled(&path));
        assert!(inventory(&home).unwrap().is_empty());
        for i in 0..14 {
            record(&home, &path, &i.to_string()).unwrap();
        }
        record(&home, &path, "13").unwrap();
        record(&home, &home.join("other"), "别的文件").unwrap();
        let all = inventory(&home).unwrap();
        assert_eq!(all.len(), KEEP + 1);
        assert_eq!(all[1].read(&home).unwrap(), "13");
        assert_eq!(all[KEEP].read(&home).unwrap(), "4");
        fs::write(&all[1].file, "23").unwrap();
        assert!(all[1].read(&home).is_err());
        let available = versions(&home, &key(&path)).unwrap();
        assert_eq!(available.skipped, 1);
        assert_eq!(available.rows.len(), KEEP - 1);
        record(&home, &path, "13").unwrap();
        let repaired = versions(&home, &key(&path)).unwrap();
        assert_eq!(&**repaired.rows[0].1, "13");
        assert!(record(&home, &path, &"a".repeat(LIMIT + 1)).is_err());
    }
    #[test]
    #[cfg(unix)]
    fn refuse_redirected_history_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), tmp.path().join(DIR)).unwrap();
        assert!(record(tmp.path(), Path::new("a"), "content").is_err());
        assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests {
    use super::*;
    use crate::ui_tests::Fixture;
    use core::prelude::v1::test;
    use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};
    #[gpui_kit::test]
    fn explicit_history_keeps_written_revision_and_recovers_as_draft(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.txt");
        fs::write(&path, "original").unwrap();
        let (doc, _) = storage::read(&path).unwrap();
        let app = Fixture::with_tab(cx, doc, None);
        let home = app._home.path().canonicalize().unwrap();
        let show = |cx: &mut TestAppContext| {
            cx.update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| s.show_history(w, cx))
            })
            .unwrap();
            cx.run_until_parked();
            app.render(cx);
        };
        show(cx);
        cx.update_window(app.window.into(), |_, w, cx| w.click("history-switch", cx))
            .unwrap();
        cx.run_until_parked();
        app.input(cx, "new ");
        app.shortcut(cx, "s");
        assert_eq!(fs::read_to_string(&path).unwrap(), "new original");
        let rows = inventory(&home).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].read(&home).unwrap(), "original");
        show(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            w.click(("history-action", 3usize), cx)
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "original");
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert_eq!(s.tabs.len(), 2);
            assert!(s.tabs[1].doc.path.is_none() && s.tabs[1].dirty);
        });
        assert_eq!(fs::read_to_string(path).unwrap(), "new original");
    }
}
