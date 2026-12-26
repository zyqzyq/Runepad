use super::*;
use component::{
    WindowExt,
    input::{Input, InputState},
    menu::{PopupMenu, PopupMenuItem},
};
use std::{fs, io};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Operation {
    NewFile,
    NewFolder,
    Rename,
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
    let parent = if op == Operation::Rename {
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
                p.starts_with(path)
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
        Operation::Rename => {
            let kind = base.symlink_metadata()?.file_type();
            if (!kind.is_dir() && !kind.is_file()) || base.canonicalize()? != base || reserved(base)
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Reserved, linked or in use",
                ));
            }
            renamore::rename_exclusive(base, &target)?;
        }
    }
    Ok(target)
}

impl Workspace {
    pub(super) fn root_paths(&self) -> Vec<PathBuf> {
        self.layout.root.iter().cloned().collect()
    }
    pub(super) fn open_history_root(&mut self, path: PathBuf, cx: &mut Cx) {
        if self.composing(cx) || self.native_dialog {
            return;
        }
        self.layout.collapsed = false;
        self.focus_mode = false;
        self.load_dir(path, true, cx);
    }
    pub(super) fn remember_root(&mut self, path: &Path) {
        let key = session::recent_key(path);
        self.layout
            .recent_folders
            .retain(|p| session::recent_key(p) != key);
        self.layout.recent_folders.insert(0, path.to_owned());
        self.layout.recent_folders.truncate(session::RECENT_LIMIT);
    }
    pub(super) fn file_menu(
        &self,
        path: PathBuf,
        dir: bool,
        root: bool,
        cx: &Cx,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let owner = cx.weak_entity();
        let entries = [
            (Operation::NewFile, self.tr("新建文件…", "New File…")),
            (Operation::NewFolder, self.tr("新建文件夹…", "New Folder…")),
            (Operation::Rename, self.tr("重命名…", "Rename…")),
        ];
        let copy = self.tr("复制路径", "Copy Path");
        let reveal = self.tr("在文件管理器中显示", "Show in File Manager");
        move |mut m, _, _| {
            for (op, title) in entries {
                if (op == Operation::Rename && root) || (op != Operation::Rename && !dir) {
                    continue;
                }
                let base = path.clone();
                let weak = owner.clone();
                m = m.item(PopupMenuItem::new(title).on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |s, cx| s.name_dialog(op, base.clone(), title, w, cx));
                }));
            }
            let text = menus::display_path(&path);
            let target = path.clone();
            m.separator()
                .item(PopupMenuItem::new(copy).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                }))
                .item(PopupMenuItem::new(reveal).on_click(move |_, _, cx| cx.reveal_path(&target)))
        }
    }
    fn name_dialog(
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
        let name = if op == Operation::Rename {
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
                    let _ = weak.update(cx, |s, cx| s.manage_entry(op, base.clone(), name, w, cx));
                    true
                })
        });
    }
    fn manage_entry(
        &mut self,
        op: Operation,
        base: PathBuf,
        name: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.file_action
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
        let reload = if op == Operation::Rename {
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
                        if let Some(dir) = reload {
                            s.refresh_visible_folder(dir, cx);
                        }
                        if op == Operation::NewFile {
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
            assert!(apply(&store, Operation::Rename, &internal, "relocated", &[]).is_err());
            assert!(internal.is_dir());
        }
        let dir = apply(&store, Operation::NewFolder, &root, "目录", &[]).unwrap();
        let old = apply(&store, Operation::NewFile, &dir, "file.txt", &[]).unwrap();
        let new = dir.join("kept.txt");
        fs::write(&new, "kept").unwrap();
        assert!(apply(&store, Operation::NewFile, &dir, "kept.txt", &[]).is_err());
        assert!(apply(&store, Operation::Rename, &old, "kept.txt", &[]).is_err());
        assert_eq!(fs::read_to_string(&new).unwrap(), "kept");
        assert!(
            apply(
                &store,
                Operation::Rename,
                &dir,
                "elsewhere",
                std::slice::from_ref(&old)
            )
            .is_err()
        );
        assert!(apply(&store, Operation::Rename, store.data_dir(), "moved", &[]).is_err());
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
            apply(&store, Operation::Rename, &old, "new.txt", &[])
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
        cx.update(|cx| {
            app.view
                .update(cx, |s, cx| s.open_history_root(root.clone(), cx))
        });
        cx.run_until_parked();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                assert_eq!(
                    s.layout.recent_folders.as_slice(),
                    std::slice::from_ref(&root)
                );
                s.open(vec![path.clone()], w, cx);
                s.manage_entry(Operation::Rename, path.clone(), "moved.txt".into(), w, cx);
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
}
