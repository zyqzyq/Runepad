use super::*;
use component::{
    WindowExt,
    input::{Input, InputState},
};
use std::{fs, io};

#[derive(Clone, Debug)]
pub(super) enum Operation {
    NewFile,
    NewFolder,
    Rename(Arc<same_file::Handle>),
}

impl Operation {
    // Keep exactly one identity alive for the life of the dialog, not a
    // handle per entry in the tree. Never open links or special files.
    pub(super) fn rename(path: &Path, dir: bool) -> io::Result<Self> {
        let kind = path.symlink_metadata()?.file_type();
        if !(kind.is_file() || kind.is_dir())
            || kind.is_dir() != dir
            || path.canonicalize()? != path
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Source changed or linked",
            ));
        }
        let source = same_file::Handle::from_path(path)?;
        if source.as_file().metadata()?.file_type() != kind {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Source changed"));
        }
        Ok(Self::Rename(Arc::new(source)))
    }

    fn is_rename(&self) -> bool {
        matches!(self, Self::Rename(_))
    }
}

// A collapsed or offline root can still have a legacy Windows prefix.
// Preserve it and all its ancestors even if it hasn't been listed yet.
pub(super) fn at_or_below(path: &Path, parent: &Path) -> bool {
    path.starts_with(parent)
        || (cfg!(windows)
            && Path::new(&storage::path_key(path)).starts_with(storage::path_key(parent)))
}

fn valid_name(text: &str) -> bool {
    #[cfg(windows)]
    {
        if text.contains(['<', '>', '"', '|', '?', '*']) || text.encode_utf16().count() > 255 {
            return false;
        }
        // Win32 device names still refer to devices with an extension.
        // The DOS parser also recognizes superscript 1, 2 and 3.
        let stem = text
            .split_once('.')
            .map_or(text, |(stem, _)| stem)
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        if matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        {
            return false;
        }
    }
    !text.trim().is_empty()
        && !text.ends_with([' ', '.'])
        && !text.contains(['/', '\\', ':', '\0'])
        && !text.contains(char::is_control)
        && Path::new(text).components().count() == 1
        && matches!(
            Path::new(text).components().next(),
            Some(std::path::Component::Normal(_))
        )
}

fn apply(
    store: &Store,
    op: Operation,
    base: &Path,
    name: &str,
    protected: &[PathBuf],
) -> io::Result<PathBuf> {
    if !valid_name(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid file name",
        ));
    }
    let parent = if op.is_rename() {
        base.parent()
            .ok_or_else(|| io::Error::other("Invalid parent"))?
    } else {
        base
    };
    if fs::canonicalize(parent)? != parent {
        return Err(io::Error::other("Directory changed"));
    }
    let target = parent.join(name);
    let reserved = |path: &Path| {
        store.is_internal(path)
            || store.data_dir().starts_with(path)
            || protected.iter().any(|p| {
                at_or_below(p, path)
                    || storage::same_entry(p, path)
                    || p.ancestors().any(|p| storage::same_file(p, path))
            })
    };
    if reserved(&target) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Reserved or in use",
        ));
    }
    match op {
        Operation::NewFolder => fs::create_dir(&target)?,
        Operation::NewFile => {
            fs::File::create_new(&target)?;
        }
        Operation::Rename(source) => {
            if reserved(base) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Reserved, linked or in use",
                ));
            }
            // A canonical name can refer to an entirely different entry by
            // the time the user accepts the dialog. Recheck just before I/O.
            let kind = base.symlink_metadata()?.file_type();
            if kind != source.as_file().metadata()?.file_type()
                || base.canonicalize()? != base
                || same_file::Handle::from_path(base)? != *source
            {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "Source changed"));
            }
            renamore::rename_exclusive(base, &target)?;
        }
    }
    Ok(target)
}

impl Workspace {
    pub(super) fn root_paths(&self) -> Vec<PathBuf> {
        self.layout.root_paths().map(Path::to_owned).collect()
    }
    pub(super) fn remember_root(&mut self, path: &Path) {
        let key = session::recent_key(path);
        self.layout
            .recent_folders
            .retain(|p| session::recent_key(p) != key);
        self.layout.recent_folders.insert(0, path.to_owned());
        self.layout.recent_folders.truncate(session::RECENT_LIMIT);
    }

    pub(super) fn name_dialog(
        &self,
        op: Operation,
        base: PathBuf,
        title: &'static str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.loading
            || self.composing(cx)
            || self.native_dialog
            || w.has_active_dialog(cx)
            || self.file_action
        {
            return;
        }
        let name = if op.is_rename() {
            base.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        } else {
            String::new()
        };
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(name)
                .validate(|s, _| s.len() <= 1024)
        });
        let owner = cx.weak_entity();
        let ok = self.tr("确定", "OK");
        let cancel = self.tr("取消", "Cancel");
        let description = menus::display_path(&base);
        w.open_alert_dialog(cx, move |dialog, _, _| {
            let op = op.clone();
            let field = input.clone();
            let cancel_field = field.clone();
            let weak = owner.clone();
            let base = base.clone();
            dialog
                .confirm()
                .centered()
                .width(px(420.))
                .title(title)
                .description(description.clone())
                .child(Input::new(&input).aria_label(title))
                .ok_text(ok)
                .cancel_text(cancel)
                .on_cancel(move |_, _, cx| !cancel_field.read(cx).is_composing())
                .on_ok(move |_, w, cx| {
                    if field.read(cx).is_composing() {
                        return false;
                    }
                    let name = field.read(cx).value().to_string();
                    let _ = weak.update(cx, |s, cx| {
                        s.manage_entry(op.clone(), base.clone(), name, w, cx)
                    });
                    true
                })
        });
    }
    pub(super) fn manage_entry(
        &mut self,
        op: Operation,
        base: PathBuf,
        name: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.file_action
            || (op.is_rename() && self.tree.adding_folders())
            || self.native_dialog
            || self.composing(cx)
            || self.tabs.iter().any(|t| t.saving)
        {
            return self.warn(
                self.tr("请等待当前操作完成。", "Wait for the current operation.")
                    .into(),
                cx,
            );
        }
        if !valid_name(&name) {
            return self.warn(
                self.tr(
                    "请输入单个有效的名称，不能包含目录路径。",
                    "Enter a single valid name without a directory path.",
                )
                .into(),
                cx,
            );
        }
        let roots = self.root_paths();
        if !roots.iter().any(|p| base.starts_with(p)) {
            return;
        }
        let mut protected = roots;
        protected.extend(self.tabs.iter().filter_map(|t| t.doc.path.clone()));
        self.file_action = true;
        self.file_epoch += 1;
        let store = self.store.clone();
        let new_file = matches!(op, Operation::NewFile);
        let renamed = op.is_rename().then(|| base.clone());
        let reload = if op.is_rename() {
            base.parent().map(Path::to_owned)
        } else {
            Some(base.clone())
        };
        let work = cx.background_spawn(async move { apply(&store, op, &base, &name, &protected) });
        cx.spawn_in(w, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.file_action = false;
                match result {
                    Err(e) => {
                        let message = match e.kind() {
                            io::ErrorKind::InvalidData | io::ErrorKind::NotFound
                                if renamed.is_some() =>
                            {
                                if let Some(dir) = &reload {
                                    s.refresh_visible(dir, cx);
                                }
                                s.tr(
                                    "原文件或目录已变化，已取消重命名。",
                                    "The original item changed. Rename cancelled.",
                                )
                            }
                            io::ErrorKind::AlreadyExists => s.tr(
                                "名称已存在，未覆盖。",
                                "Name already exists. Nothing overwritten.",
                            ),
                            io::ErrorKind::PermissionDenied => s.tr(
                                "请关闭相关标签，检查路径和权限后重试。",
                                "Close affected tabs and check the path and permissions.",
                            ),
                            _ => s.tr("文件操作失败", "File operation failed"),
                        };
                        s.warn(format!("{message} · {e}"), cx);
                    }
                    Ok(path) => {
                        if let Some(before) = renamed {
                            s.rename_branch(&before, &path, cx);
                        }
                        if let Some(dir) = reload {
                            s.refresh_visible(&dir, cx);
                        }
                        if new_file {
                            s.open(vec![path], w, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn portable_child_names_can_contain_device_name_fragments() {
        for name in [
            "CONtext.md",
            "auxiliary",
            "COM10.txt",
            "lpt12",
            ".config",
            "新建 1.txt",
        ] {
            assert!(valid_name(name), "{name}");
        }
        for bad in ["x.", "x ", "a\r", "a\tb", "x\0y"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_devices_and_invalid_characters_are_rejected_before_io() {
        for bad in [
            "con",
            "Prn.txt",
            "aux .html",
            "NUL.a.b",
            "conin$",
            "CONOUT$.log",
            "Com1",
            "LPT9.md",
            "com¹",
            "Lpt².TXT",
            "COM³",
            "a<b",
            "a>b",
            "a\"b",
            "a?b",
            "a|b",
            "a*b",
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
        assert!(valid_name(&"😀".repeat(127)));
        assert!(!valid_name(&"😀".repeat(128)));
    }

    #[test]
    fn only_child_names_no_clobber_or_rename_of_open_items() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let store = Store::open(&root.join("profile")).unwrap();
        for bad in [
            "../a", "/a", "\\x", "..", "x/y", "a:b", "a\\b", "", ".", "   ",
        ] {
            assert!(!valid_name(bad));
        }
        for name in [crate::local_history::DIR, "legacy-backups", "forward"] {
            let internal = store.data_dir().join(name);
            fs::create_dir_all(&internal).unwrap();
            assert!(
                apply(
                    &store,
                    Operation::rename(&internal, true).unwrap(),
                    &internal,
                    "relocated",
                    &[]
                )
                .is_err()
            );
            assert!(internal.is_dir());
        }
        let dir = apply(&store, Operation::NewFolder, &root, "目录", &[]).unwrap();
        let old = apply(&store, Operation::NewFile, &dir, "file.txt", &[]).unwrap();
        let new = dir.join("kept.txt");
        fs::write(&new, "kept").unwrap();
        assert!(apply(&store, Operation::NewFile, &dir, "kept.txt", &[]).is_err());
        assert!(
            apply(
                &store,
                Operation::rename(&old, false).unwrap(),
                &old,
                "kept.txt",
                &[]
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&new).unwrap(), "kept");
        assert!(
            apply(
                &store,
                Operation::rename(&dir, true).unwrap(),
                &dir,
                "elsewhere",
                std::slice::from_ref(&old)
            )
            .is_err()
        );
        assert!(
            apply(
                &store,
                Operation::rename(store.data_dir(), true).unwrap(),
                store.data_dir(),
                "moved",
                &[]
            )
            .is_err()
        );
        assert!(
            apply(
                &store,
                Operation::NewFile,
                store.data_dir(),
                "session.json",
                &[]
            )
            .is_err()
        );
        assert!(
            apply(
                &store,
                Operation::rename(&old, false).unwrap(),
                &old,
                "new.txt",
                &[]
            )
            .unwrap()
            .is_file()
        );
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests {
    use super::Operation;
    use crate::ui_tests::Fixture;
    use gpui_kit::{AppContext, TestAppContext};
    use std::{fs, time::Duration};

    #[gpui_kit::test]
    fn open_in_flight_cannot_resurrect_a_renamed_path(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let path = root.join("previous.txt");
        fs::write(&path, "original").unwrap();
        let app = Fixture::new(cx, "untouched");
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view
                .update(cx, |s, cx| s.open_history_root(root.clone(), w, cx))
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                assert_eq!(
                    s.layout.recent_folders.as_slice(),
                    std::slice::from_ref(&root)
                );
                s.open(vec![path.clone()], w, cx);
                s.manage_entry(
                    Operation::rename(&path, false).unwrap(),
                    path.clone(),
                    "moved.txt".into(),
                    w,
                    cx,
                );
                assert!(s.file_action);
                assert!(!s.flush(cx));
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        assert!(!path.exists());
        assert_eq!(
            fs::read_to_string(root.join("moved.txt")).unwrap(),
            "original"
        );
        assert_eq!(app.text(cx), "untouched");
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert!(!s.file_action);
            assert_eq!(s.tabs.len(), 1);
            assert!(s.open_tab(&path).is_none());
            assert_eq!(s.snapshot(cx).layout.recent_folders, [root]);
        });
    }

    #[gpui_kit::test]
    fn rename_rejects_replaced_sources_even_of_the_same_type(cx: &mut TestAppContext) {
        for replace_with_dir in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let source = root.join("a.txt");
            fs::write(&source, "first").unwrap();
            let layout = crate::Layout {
                root: Some(root.clone()),
                collapsed: false,
                ..Default::default()
            };
            let app = crate::ui_tests::Fixture::restore(
                cx,
                layout,
                crate::Document::default(),
                Some("x".into()),
            );
            let operation = Operation::rename(&source, false).unwrap();
            fs::rename(&source, root.join("moved.txt")).unwrap();
            if replace_with_dir {
                fs::create_dir(&source).unwrap();
            } else {
                fs::write(&source, "first").unwrap();
            }
            cx.update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    s.manage_entry(operation, source.clone(), "b.txt".into(), w, cx)
                })
            })
            .unwrap();
            cx.run_until_parked();
            assert!(source.exists() && !root.join("b.txt").exists());
            assert_eq!(source.is_dir(), replace_with_dir);
            cx.update(|cx| assert!(app.view.read(cx).notice.is_some()));
        }
    }
}
