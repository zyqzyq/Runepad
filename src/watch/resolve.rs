//! Resolve a conflict without authorizing a write or stealing input focus.
use super::*;
use component::{
    Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};

#[derive(Clone, Copy)]
enum Choice {
    Compare,
    Both,
    Reload,
    Later,
}

#[derive(Clone)]
struct Shown {
    id: usize,
    revision: u64,
    path: PathBuf,
    generation: u64,
    disk: Conflict,
}

impl Shown {
    fn current(&self, s: &Workspace, w: &mut Window, cx: &mut App) -> bool {
        !s.loading
            && !s.native_dialog
            && !s.file_action
            && !s.composing(cx)
            && !w.has_active_dialog(cx)
            && s.navigator.is_none()
            && !s.explore.visible()
            && s.watch.reload_is_current(self.id, Some(&self.disk))
            && s.tabs.get(s.layout.active).is_some_and(|t| {
                t.id == self.id
                    && t.revision == self.revision
                    && t.dirty
                    && !t.saving
                    && t.discard_generation == self.generation
                    && t.doc.path.as_ref() == Some(&self.path)
            })
    }
}

impl Workspace {
    pub(crate) fn conflict_banner(
        &self,
        width: Pixels,
        p: ui::Palette,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        let t = self.tabs.get(self.layout.active)?;
        let disk = self.watch.conflicts.get(&t.id)?.clone();
        if !t.dirty || disk.kept || t.placeholder() {
            return None;
        }
        let shown = Shown {
            id: t.id,
            revision: t.revision,
            path: t.doc.path.clone()?,
            generation: t.discard_generation,
            disk,
        };
        let actions = [
            (
                "conflict-compare",
                self.tr("查看差异", "Compare"),
                Choice::Compare,
            ),
            (
                "conflict-both",
                self.tr("保留两份", "Keep Both"),
                Choice::Both,
            ),
            (
                "conflict-reload",
                self.tr("重新加载…", "Reload…"),
                Choice::Reload,
            ),
            ("conflict-later", self.tr("稍后", "Later"), Choice::Later),
        ];
        let label = div().min_w_0().truncate().child(format!(
            "{} · {}",
            self.tr("磁盘文件已更改", "File changed on disk"),
            t.name()
        ));
        let buttons = h_flex()
            .gap_1()
            .flex_wrap()
            .children(actions.into_iter().map(|(id, name, choice)| {
                let shown = shown.clone();
                Button::new(id)
                    .small()
                    .compact()
                    .ghost()
                    .label(name)
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.resolve_change(&shown, choice, w, cx)),
                    )
            }));
        let container = if width >= px(550.) {
            h_flex().justify_between()
        } else {
            v_flex().items_start()
        };
        Some(
            container
                .w_full()
                .flex_shrink_0()
                .px_2()
                .py_1()
                .gap_1()
                .bg(p.selected)
                .text_color(p.ink)
                .text_size(px(12.))
                .child(label)
                .child(buttons)
                .into_any_element(),
        )
    }

    fn resolve_change(&mut self, shown: &Shown, choice: Choice, w: &mut Window, cx: &mut Cx) {
        if !shown.current(self, w, cx) {
            return;
        }
        match choice {
            Choice::Compare => self.show_preview(previewer::Kind::Disk, w, cx),
            Choice::Later => {
                if let Some(c) = self.watch.conflicts.get_mut(&shown.id) {
                    c.kept = true;
                }
                self.warn(
                    self.tr(
                        "已保留本地修改，可另存或在文件菜单重新处理冲突。",
                        "Local edits kept. Save As or review the conflict in File.",
                    )
                    .into(),
                    cx,
                );
            }
            Choice::Reload => self.reload(None, w, cx),
            Choice::Both => {
                let shown = shown.clone();
                let draft = self.tabs[self.layout.active].editor.read(cx).text().clone();
                let copy = cx.background_spawn(async move { draft.to_string() });
                cx.spawn_in(w, async move |weak, cx| {
                    let text = copy.await;
                    let _ = weak.update_in(cx, |s, w, cx| {
                        if !shown.current(s, w, cx) {
                            return;
                        }
                        // Install the new draft *before* requesting the disk
                        // reload. A failed/stale reload cannot take it away.
                        let index = s.layout.active;
                        s.append(Document::default(), text, true, None, w, cx);
                        s.tabs[index].discard_generation += 1;
                        s.schedule(cx);
                        s.read_again(index, true, None, w, cx);
                        s.warn(
                            s.tr(
                                "本地修改已保留为新的未保存草稿。",
                                "Local edits kept as a new unsaved draft.",
                            )
                            .into(),
                            cx,
                        );
                    });
                })
                .detach();
            }
        }
    }

    pub(crate) fn review_conflict(&mut self, cx: &mut Cx) {
        if let Some(t) = self.tabs.get(self.layout.active)
            && let Some(c) = self.watch.conflicts.get_mut(&t.id)
        {
            c.kept = false;
            self.notice = None;
            cx.notify();
        }
    }
    pub(crate) fn has_conflict(&self) -> bool {
        self.tabs
            .get(self.layout.active)
            .is_some_and(|t| self.watch.conflicts.contains_key(&t.id))
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use crate::storage;
    use crate::ui_tests::Fixture;
    use gpui_kit::AppContext;
    use gpui_kit::{TestAppContext, test::TestWindowExt};
    use std::fs;

    #[gpui_kit::test]
    fn keep_both_respects_bomless_utf16_and_rechecks_disk(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("utf16.txt");
        fs::write(&path, b"a\0").unwrap();
        let (doc, _) = storage::read_as(&path, Some("UTF-16 LE")).unwrap();
        let app = Fixture::with_tab(cx, doc, Some("draft".into()));
        let check = |cx: &mut TestAppContext| {
            cx.update_window(app.window.into(), |_, w, cx| {
                app.view
                    .update(cx, |s, cx| s.read_again(0, false, None, w, cx))
            })
            .unwrap();
            cx.run_until_parked();
            app.render(cx);
        };
        fs::write(&path, b"b\0").unwrap();
        check(cx);
        cx.update(|cx| assert!(app.view.read(cx).has_conflict()));
        fs::write(&path, b"a\0").unwrap();
        check(cx);
        cx.update(|cx| assert!(!app.view.read(cx).has_conflict()));
        fs::write(&path, b"c\0").unwrap();
        check(cx);
        cx.update_window(app.window.into(), |_, w, cx| w.click("conflict-both", cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "c");
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert!(!s.has_conflict());
            assert_eq!(s.tabs[1].editor.read(cx).text().to_string(), "draft");
        });
        assert_eq!(fs::read(&path).unwrap(), b"c\0");
    }

    #[gpui_kit::test]
    fn compare_then_keep_both_never_writes_the_original(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.txt");
        fs::write(&path, "base").unwrap();
        let (doc, _) = storage::read(&path).unwrap();
        let app = Fixture::with_tab(cx, doc, Some("local draft 中文".into()));
        fs::write(&path, "external").unwrap();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view
                .update(cx, |s, cx| s.read_again(0, false, None, w, cx))
        })
        .unwrap();
        cx.run_until_parked();
        app.render(cx);
        let click = |cx: &mut TestAppContext, id: &'static str| {
            cx.update_window(app.window.into(), |_, w, cx| w.click(id, cx))
                .unwrap();
            cx.run_until_parked();
            app.render(cx);
        };
        click(cx, "conflict-compare");
        cx.update(|cx| assert!(app.view.read(cx).previewer.is_open()));
        click(cx, "conflict-later");
        assert_eq!(app.text(cx), "local draft 中文");
        cx.update(|cx| app.view.update(cx, |s, cx| s.review_conflict(cx)));
        app.render(cx);
        click(cx, "conflict-both");
        assert_eq!(app.text(cx), "external");
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert_eq!(s.tabs.len(), 2);
            assert!(s.tabs[1].dirty && s.tabs[1].doc.path.is_none());
            assert_eq!(
                s.tabs[1].editor.read(cx).text().to_string(),
                "local draft 中文"
            );
            assert!(!s.tabs[0].dirty);
            assert!(!s.has_conflict());
        });
        assert_eq!(fs::read_to_string(path).unwrap(), "external");
    }
}
