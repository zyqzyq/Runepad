//! Real Kit components and application bindings in GPUI's in-memory platform.
//! No native window, installed profile, clipboard or operating-system input.
use super::{Document, Layout, Saved, Snapshot, Store, Workspace, instance, search, ui};
use gpui_kit::{
    AppContext, Entity, EntityInputHandler, TestAppContext, WindowHandle, base::Root,
    test::TestWindowExt,
};
use std::sync::Arc;

mod parity;
mod safety;
mod tabs;

pub(super) struct Fixture {
    pub(super) window: WindowHandle<Root>,
    pub(super) view: Entity<Workspace>,
    pub(super) _home: tempfile::TempDir,
}

impl Fixture {
    pub(super) fn new(cx: &mut TestAppContext, initial: &str) -> Self {
        Self::with_tab(cx, Document::default(), Some(initial.to_owned()))
    }

    pub(super) fn with_tab(cx: &mut TestAppContext, doc: Document, draft: Option<String>) -> Self {
        Self::restore(cx, Layout::default(), doc, draft)
    }

    pub(super) fn restore(
        cx: &mut TestAppContext,
        layout: Layout,
        doc: Document,
        draft: Option<String>,
    ) -> Self {
        let saved = Snapshot {
            version: 1,
            layout,
            tabs: vec![Saved {
                doc,
                draft,
                position: (0, 0),
            }],
        };
        Self::with_snapshot(cx, saved)
    }

    pub(super) fn with_snapshot(cx: &mut TestAppContext, saved: Snapshot<String>) -> Self {
        Self::with_launch(cx, saved, vec![])
    }

    pub(super) fn with_launch(
        cx: &mut TestAppContext,
        saved: Snapshot<String>,
        paths: Vec<std::path::PathBuf>,
    ) -> Self {
        cx.update(|cx| {
            gpui_kit::init(cx);
            ui::bind(cx);
            search::bind(cx);
        });
        Self::open_paths(cx, saved, paths)
    }

    fn open(cx: &mut TestAppContext, saved: Snapshot<String>) -> Self {
        Self::open_paths(cx, saved, vec![])
    }

    fn open_paths(
        cx: &mut TestAppContext,
        saved: Snapshot<String>,
        paths: Vec<std::path::PathBuf>,
    ) -> Self {
        let home = tempfile::tempdir().unwrap();
        let owner = instance::Instance::acquire(home.path(), &[])
            .unwrap()
            .unwrap();
        let store = Arc::new(Store::open(home.path()).unwrap());
        let mut view = None;
        let window = cx.add_window(|w, cx| {
            let (_, urls) = async_channel::unbounded();
            let startup = crate::files::Startup::prepare(
                &store,
                saved.tabs,
                saved.layout.active,
                paths,
                cx.background_executor(),
            );
            let workspace =
                cx.new(|cx| Workspace::new(store, saved.layout, startup, owner, urls, w, cx));
            view = Some(workspace.clone());
            Root::new(workspace, w, cx)
        });
        cx.run_until_parked();
        let fixture = Self {
            window,
            view: view.unwrap(),
            _home: home,
        };
        fixture.render(cx);
        fixture
    }

    pub(super) fn render(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window.into(), |_, w, cx| w.render_frame(cx))
            .unwrap();
    }

    pub(super) fn key(&self, cx: &mut TestAppContext, key: &str) {
        cx.simulate_keystrokes(self.window.into(), key);
        self.render(cx);
    }

    pub(super) fn text(&self, cx: &mut TestAppContext) -> String {
        cx.update(|cx| {
            let s = self.view.read(cx);
            s.tabs[s.layout.active].editor.read(cx).text().to_string()
        })
    }
}

#[gpui_kit::test]
fn fresh_profile_starts_in_the_editor_and_never_saves_the_hint(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let fresh = Store::open(home.path()).unwrap().load().unwrap();
    assert!(fresh.layout.collapsed);
    let app = Fixture::with_snapshot(cx, fresh);
    cx.simulate_window_resize(
        app.window.into(),
        gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(600.)),
    );
    app.render(cx);
    let start_visible = |cx: &mut TestAppContext| {
        cx.update_window(app.window.into(), |_, w, _| {
            w.try_find("start-file").is_some()
        })
        .unwrap()
    };
    assert!(start_visible(cx));
    assert_eq!(app.text(cx), "");
    cx.update(|cx| assert!(app.view.read(cx).snapshot(cx).tabs[0].draft.is_none()));
    app.shortcut(cx, "f");
    assert!(!start_visible(cx));
    app.key(cx, "escape");
    assert!(start_visible(cx));
    app.input(cx, "第一行");
    assert_eq!(app.text(cx), "第一行");
    assert!(!start_visible(cx));
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "");
    assert!(!start_visible(cx));
}

#[gpui_kit::test]
fn title_bar_leaves_a_drag_region_at_each_breakpoint(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    let app = Fixture::restore(
        cx,
        Layout {
            locale: "en-US".into(),
            ..Layout::default()
        },
        Document::default(),
        Some("note".into()),
    );
    for (width, left, right) in [
        (400., "format", "settings"),
        (480., "format", "settings"),
        (530., "sidebar", "settings"),
        (580., "sidebar", "find"),
        (650., "sidebar", "find"),
        (720., "sidebar", "find"),
        (840., "save", "find"),
        (960., "save", "find"),
    ] {
        cx.simulate_window_resize(app.window.into(), size(px(width), px(460.)));
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, _| {
            let start = w.find(left).bounds().right();
            let end = w.find(right).bounds().left();
            assert!(end - start >= px(32.), "{width}: {start:?} to {end:?}");
            let settings = w.find("settings").bounds();
            assert_eq!(settings.size, size(px(30.), px(30.)));
            assert!(settings.right() <= px(width));
            if let Some(minimize) = w.try_find("minimize") {
                assert!(settings.right() <= minimize.bounds().left());
            }
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn title_menus_open_on_click_and_dismiss_on_escape(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    let app = Fixture::new(cx, "note");
    for width in [1100., 400.] {
        cx.simulate_window_resize(app.window.into(), size(px(width), px(600.)));
        app.render(cx);
        for menu in ["file", "edit", "view", "format"] {
            cx.update_window(app.window.into(), |_, w, cx| {
                w.click(menu, cx);
                assert!(w.try_find("popup-menu").is_some(), "{menu} at {width}");
            })
            .unwrap();
            app.key(cx, "escape");
            cx.update_window(app.window.into(), |_, w, _| {
                assert!(w.try_find("popup-menu").is_none(), "{menu} at {width}");
            })
            .unwrap();
        }
    }
}

#[gpui_kit::test]
fn line_ending_menu_does_not_convert_a_newly_activated_document(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "note");
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("status-eol", cx);
        assert!(w.try_find("popup-menu").is_some());
        // A forwarded open can activate another tab without a mouse click.
        app.view.update(cx, |s, cx| s.new_tab(w, cx));
        w.render_frame(cx);
        assert!(w.try_find("popup-menu").is_none());
        let s = app.view.read(cx);
        assert_eq!(s.layout.active, 1);
        assert_eq!(s.tabs[0].doc.eol, "LF");
        assert_eq!(s.tabs[1].doc.eol, "LF");
        assert!(!s.tabs[1].dirty);
        w.click("status-eol", cx);
        w.click("popup-menu", cx); // Middle row is CRLF.
        let s = app.view.read(cx);
        assert_eq!(s.tabs[0].doc.eol, "LF");
        assert_eq!(s.tabs[1].doc.eol, "CRLF");
        assert!(s.tabs[1].dirty);
    })
    .unwrap();
}

#[gpui_kit::test]
fn line_ending_menu_ignores_a_superseded_revision(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "note");
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("status-eol", cx);
        app.view.update(cx, |s, cx| s.set_eol("CR", w, cx));
        w.click("popup-menu", cx);
        assert_eq!(app.view.read(cx).tabs[0].doc.eol, "CR");
    })
    .unwrap();
}

#[gpui_kit::test]
fn title_search_buttons_follow_the_current_panel_and_toggle_it(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    let app = Fixture::new(cx, "trail");
    cx.simulate_window_resize(app.window.into(), size(px(1100.), px(600.)));
    app.render(cx);
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(app.window.into(), |_, w, cx| w.click(id, cx))
            .unwrap();
    };
    let checked = |cx: &mut TestAppContext, find, replace| {
        cx.update_window(app.window.into(), |_, w, _| {
            assert_eq!(w.find("find").checked(), Some(find));
            assert_eq!(w.find("replace").checked(), Some(replace));
        })
        .unwrap();
    };
    checked(cx, false, false);
    click(cx, "find");
    app.input(cx, "tr");
    checked(cx, true, false);
    click(cx, "replace");
    checked(cx, false, true);
    cx.update_window(app.window.into(), |_, w, _| {
        assert_eq!(w.find("rx-query").value(), Some("tr"));
        assert_eq!(w.find("rx-replacement").focused(), Some(true));
    })
    .unwrap();
    click(cx, "replace");
    checked(cx, false, false);
    app.input(cx, ">");
    assert_eq!(app.text(cx), ">trail");
    click(cx, "status-position");
    checked(cx, false, false);
}

#[gpui_kit::test]
fn narrow_window_keeps_search_and_settings_controls_reachable(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    let app = Fixture::restore(
        cx,
        Layout {
            collapsed: false,
            locale: "en-US".into(),
            ..Layout::default()
        },
        Document::default(),
        Some("line".into()),
    );
    cx.simulate_window_resize(app.window.into(), size(px(400.), px(300.)));
    let check = |cx: &mut TestAppContext, ids: &[&'static str]| {
        cx.update_window(app.window.into(), |_, w, _| {
            for &id in ids {
                let control = w.find(id);
                let bounds = control.bounds();
                assert!(
                    control.visible()
                        && bounds.left() >= px(0.)
                        && bounds.right() <= px(400.)
                        && bounds.top() >= px(0.)
                        && bounds.bottom() <= px(300.),
                    "{id} {bounds:?}"
                );
            }
        })
        .unwrap();
    };
    app.shortcut(cx, "r");
    check(
        cx,
        &[
            "rx-query",
            "rx-replacement",
            "rx-next",
            "rx-close",
            "rx-all",
        ],
    );
    app.key(cx, "escape");
    app.shortcut(cx, ",");
    check(
        cx,
        &[
            "settings-reset",
            "settings-apply",
            "settings-ok",
            "settings-close",
        ],
    );
}

#[gpui_kit::test]
fn status_position_jumps_and_restores_editor_focus(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "first\nsecond");
    cx.update_window(app.window.into(), |_, w, cx| w.click("status-position", cx))
        .unwrap();
    app.input(cx, "2");
    app.key(cx, "enter");
    app.input(cx, ">");
    assert_eq!(app.text(cx), "first\n>second");
}

#[gpui_kit::test]
fn settings_shortcut_opens_dialog_and_escape_dismisses_it(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt;
    let app = Fixture::new(cx, "未保存");
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-,"
        } else {
            "ctrl-,"
        },
    );
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(w.has_active_dialog(cx));
        assert!(w.find("settings-apply").visible());
    })
    .unwrap();
    app.key(cx, "escape");
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(!w.has_active_dialog(cx));
    })
    .unwrap();
    assert_eq!(app.text(cx), "未保存");
}

#[gpui_kit::test]
fn settings_reset_waits_for_apply_and_preserves_the_live_workspace(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "草稿");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.font_size = 20;
            s.layout.mode = super::Mode::Dark;
            s.layout.locale = if Layout::default().locale == "zh-CN" {
                "en-US"
            } else {
                "zh-CN"
            }
            .into();
            s.settings_dialog(w, cx);
            s.layout.recent.push("live.txt".into());
        });
    })
    .unwrap();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("settings-reset", cx);
        assert_eq!(app.view.read(cx).layout.font_size, 20);
        w.click("settings-apply", cx);
        let s = app.view.read(cx);
        assert_eq!(s.layout.font_size, 14);
        assert_eq!(s.layout.mode, super::Mode::System);
        assert_eq!(s.layout.locale, Layout::default().locale);
        assert_eq!(s.layout.recent, [std::path::PathBuf::from("live.txt")]);
        w.click("settings-close", cx);
    })
    .unwrap();
    assert_eq!(app.text(cx), "草稿");
}

#[gpui_kit::test]
fn recent_files_are_limited_and_missing_entries_are_removed(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "草稿");
    let path = app._home.path().join("missing.txt");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            for i in 0..20 {
                s.remember(&app._home.path().join(format!("{i}.txt")), cx);
            }
            s.remember(&path, cx);
            s.remember(&path, cx);
            assert_eq!(s.layout.recent.len(), 15);
            assert_eq!(s.layout.recent[0], path);
            s.open_recent(path.clone(), w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.layout.recent.len(), 14);
            assert!(!s.layout.recent.contains(&path));
            assert!(s.notice.is_some());
            s.clear_recent(cx);
            assert!(s.layout.recent.is_empty());
        })
    });
    assert_eq!(app.text(cx), "草稿");
}

#[gpui_kit::test]
fn unavailable_folder_retains_expansion_until_refresh(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("offline");
    let child = root.join("child");
    let nested = child.join("nested");
    let layout = Layout {
        root: Some(root.clone()),
        expanded: vec![child.clone(), nested.clone()],
        ..Default::default()
    };
    let app = Fixture::restore(cx, layout, Document::default(), None);
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.notice.is_some());
            assert!(s.flush(cx));
            let saved = s.store.load().unwrap();
            assert_eq!(saved.layout.expanded, [child.clone(), nested.clone()]);
        });
    });
    std::fs::create_dir_all(&nested).unwrap();
    cx.update(|cx| app.view.update(cx, |s, cx| s.refresh_visible(&root, cx)));
    cx.run_until_parked();
    let dirs = [root, child, nested].map(|p| p.canonicalize().unwrap());
    let visible = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update(|cx| app.view.read(cx).tree.visible_dirs().collect::<Vec<_>>())
    };
    assert_eq!(visible(cx), dirs);
    // A watcher refresh between two renames should drop the cached entries,
    // then restore them when the real directory is listed again.
    let hidden = dirs[0].join("tmp");
    std::fs::rename(&dirs[1], &hidden).unwrap();
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            s.refresh_visible(&dirs[1], cx);
            s.refresh_visible(&dirs[0], cx);
        })
    });
    assert_eq!(visible(cx), dirs[..1]);
    std::fs::rename(hidden, &dirs[1]).unwrap();
    cx.update(|cx| app.view.update(cx, |s, cx| s.refresh_visible(&dirs[0], cx)));
    assert_eq!(visible(cx), dirs);
    cx.update(|cx| app.view.update(cx, |s, cx| s.refresh_visible(&dirs[0], cx)));
    assert_eq!(visible(cx), dirs);
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.layout.expanded, dirs[1..]);
            s.close_folder(cx);
            assert!(s.layout.expanded.is_empty());
        });
    });
}

#[gpui_kit::test]
fn editor_fills_the_space_between_tabs_and_status_after_resize(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    let app = Fixture::new(cx, &"test\n".repeat(100));
    for (width, height) in [(1100., 740.), (480., 400.)] {
        cx.simulate_window_resize(app.window.into(), size(px(width), px(height)));
        app.render(cx);
        cx.update(|cx| {
            let workspace = app.view.read(cx);
            let tabs = workspace.tab_scroll.bounds();
            let pane = workspace.tabs[0].editor.read(cx).input_bounds();
            assert!(tabs.top() < px(80.), "tabs: {tabs:?}");
            assert!(
                pane.top() >= tabs.bottom() && pane.top() < tabs.bottom() + px(20.),
                "pane: {pane:?}"
            );
            assert!(pane.bottom() >= px(height - 50.), "pane: {pane:?}");
            assert!(pane.size.height > px(height - 150.), "pane: {pane:?}");
        });
        app.shortcut(cx, "b");
    }
}

#[gpui_kit::test]
fn tab_arrows_follow_actual_overflow_and_scroll_direction(cx: &mut TestAppContext) {
    use gpui_kit::{InputEvent, ScrollDelta, ScrollEvent, point, px, size};
    let app = Fixture::new(cx, "first");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.new_tab(w, cx);
            s.new_tab(w, cx);
            for (i, tab) in s.tabs.iter_mut().enumerate() {
                tab.scratch.as_mut().unwrap().name = format!("a-long-file-name-for-the-tabs-{i}");
            }
            s.activate(0, w, cx);
        });
    })
    .unwrap();
    let arrows = |cx: &mut TestAppContext| {
        // One frame measures the strip, the next renders its controls.
        app.render(cx);
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, _| {
            (
                w.try_find("previous")
                    .is_some_and(|el| el.disabled() != Some(true)),
                w.try_find("next")
                    .is_some_and(|el| el.disabled() != Some(true)),
            )
        })
        .unwrap()
    };
    cx.simulate_window_resize(app.window.into(), size(px(440.), px(480.)));
    assert_eq!(arrows(cx), (false, true));
    cx.update_window(app.window.into(), |_, w, cx| w.click("next", cx))
        .unwrap();
    assert_eq!(arrows(cx), (true, true));
    cx.update_window(app.window.into(), |_, w, cx| {
        w.dispatch_event(
            ScrollEvent {
                position: app.view.read(cx).tab_scroll.bounds().center(),
                delta: ScrollDelta::Lines(point(0., 100.)),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    })
    .unwrap();
    assert_eq!(arrows(cx), (false, true));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.new_tab(w, cx));
    })
    .unwrap();
    assert_eq!(arrows(cx), (true, false));
    cx.simulate_window_resize(app.window.into(), size(px(1800.), px(480.)));
    assert_eq!(arrows(cx), (false, false));
    // The active tab is still the last one. Keep it visible as the
    // strip starts overflowing and then narrows further.
    for width in [680., 440.] {
        cx.simulate_window_resize(app.window.into(), size(px(width), px(480.)));
        assert_eq!(arrows(cx), (true, false));
    }
    cx.update_window(app.window.into(), |_, w, cx| w.click("previous", cx))
        .unwrap();
    assert_eq!(arrows(cx), (true, true));
}

#[gpui_kit::test]
fn moving_an_inactive_tab_preserves_focus_and_both_undo_stacks(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "first");
    let ids = cx
        .update_window(app.window.into(), |_, w, cx| {
            w.input("x", cx);
            app.view.update(cx, |s, cx| {
                s.new_tab(w, cx);
                (s.tabs[0].id, s.tabs[1].id)
            })
        })
        .unwrap();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        w.input("y", cx);
        app.view.update(cx, |s, cx| {
            s.reorder_tab(ids.0, ids.1, cx);
            assert_eq!(s.layout.active, 0);
            assert_eq!(s.tabs[0].id, ids.1);
            assert_eq!(s.tabs[1].id, ids.0);
        })
    })
    .unwrap();
    app.render(cx);
    let undo = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    assert_eq!(app.text(cx), "y");
    app.key(cx, undo);
    assert_eq!(app.text(cx), "");
    app.key(cx, "ctrl-tab");
    assert_eq!(app.text(cx), "xfirst");
    app.key(cx, undo);
    assert_eq!(app.text(cx), "first");
}

#[gpui_kit::test]
fn scratch_metadata_follows_the_tab_through_reordering_and_checkpoint(cx: &mut TestAppContext) {
    let mut layout = Layout::default();
    layout.scratch.insert(
        0,
        crate::session::Scratch {
            name: "未命名-7".into(),
            language: "python".into(),
        },
    );
    // Simulate an invalid persisted selection in the middle of a UTF-8 character.
    layout.views.push(crate::session::ViewState {
        selections: vec![(1..2, false)],
        scroll: (0., 0.),
    });
    let app = Fixture::restore(cx, layout, Document::default(), Some("变量 = 1".into()));
    assert_eq!(app.selections(cx), vec![0..0]);
    app.shortcut(cx, "/");
    assert_eq!(app.text(cx), "# 变量 = 1");
    app.shortcut(cx, "n");
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.tabs[0].name(), "未命名-7");
            assert_eq!(s.tabs[1].name(), s.tr("未命名-8", "Untitled-8"));
            s.reorder_tab(s.tabs[0].id, s.tabs[1].id, cx);
            assert!(s.flush(cx));
            let saved = s.store.load().unwrap();
            assert_eq!(saved.layout.scratch.len(), 2);
            assert_eq!(saved.layout.scratch[&0].name, s.tabs[0].name());
            assert_eq!(saved.layout.scratch[&1].name, "未命名-7");
            assert_eq!(saved.layout.scratch[&1].language, "python");
            assert_eq!(saved.tabs[1].draft.as_deref(), Some("# 变量 = 1"));
            assert!(saved.tabs[1].doc.path.is_none());
        });
    });
}

#[gpui_kit::test]
fn native_scratch_names_survive_reorder_restart_and_new_tabs(cx: &mut TestAppContext) {
    let app = Fixture::restore(
        cx,
        Layout {
            locale: "en-US".into(),
            ..Default::default()
        },
        Document::default(),
        Some("first".into()),
    );
    app.shortcut(cx, "n");
    app.input(cx, "second");
    app.shortcut(cx, "n");
    let saved = cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            s.reorder_tab(s.tabs[2].id, s.tabs[0].id, cx);
            assert!(s.flush(cx));
            s.store.load().unwrap()
        })
    });
    let reopened = Fixture::open(cx, saved);
    assert_eq!(reopened.text(cx), "");
    reopened.shortcut(cx, "n");
    cx.update(|cx| {
        let s = reopened.view.read(cx);
        assert_eq!(
            s.tabs.iter().map(super::Tab::name).collect::<Vec<_>>(),
            ["Untitled-2", "Untitled", "Untitled-1", "Untitled-3"]
        );
        assert_eq!(s.tabs[1].editor.read(cx).text().to_string(), "first");
        assert_eq!(s.tabs[2].editor.read(cx).text().to_string(), "second");
    });
}

#[gpui_kit::test]
fn undo_during_save_cannot_clear_the_later_draft(cx: &mut TestAppContext) {
    use crate::storage;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("race.txt");
    std::fs::write(&path, b"old").unwrap();
    let doc = storage::read(&path).unwrap().0;
    let app = Fixture::with_tab(cx, doc.clone(), None);
    app.input(cx, "new");
    let (rev, snapshot) = cx.update(|cx| {
        let tab = &app.view.read(cx).tabs[0];
        (tab.revision, tab.editor.read(cx).text().clone())
    });
    // Undo schedules a comparison against "old" before the writer reports success.
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "old");
    let target = storage::select(&doc, &path).unwrap();
    let written = storage::write(&doc, target, &snapshot.to_string()).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(!s.complete_write(0, written, snapshot, rev, w, cx));
        });
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(800));
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[0].dirty);
        assert_eq!(
            s.snapshot(cx).tabs[0].draft.as_ref().unwrap().to_string(),
            "old"
        );
    });
    assert_eq!(std::fs::read(&path).unwrap(), b"newold");
}

#[gpui_kit::test]
fn regex_preview_tracks_query_without_changing_selection(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "a1 中 bb2");
    let before = app.selections(cx);
    app.shortcut(cx, "alt-f");
    app.input(cx, r"[a-z]+\d");
    let ranges = |cx: &mut TestAppContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(80));
        cx.run_until_parked();
        cx.update(|cx| {
            app.view.read(cx).tabs[0]
                .search
                .as_ref()
                .unwrap()
                .preview_ranges(cx)
        })
    };
    assert_eq!(ranges(cx), vec![0..2, 7..10]);
    assert_eq!(app.selections(cx), before);
    app.shortcut(cx, "n");
    assert!(ranges(cx).is_empty());
    app.key(cx, "ctrl-tab");
    assert_eq!(ranges(cx), vec![0..2, 7..10]);
    // Ctrl+F would toggle the visible panel shut. Focus its query again.
    app.shortcut(cx, "alt-f");
    app.input(cx, "bb");
    assert_eq!(ranges(cx), vec![7..9]);
    app.key(cx, "escape");
    assert!(ranges(cx).is_empty());
    assert_eq!(app.text(cx), "a1 中 bb2");
    assert_eq!(app.selections(cx), before);
}

#[gpui_kit::test]
fn regex_shortcut_replace_and_undo(cx: &mut TestAppContext) {
    let original = "07:30 出发\n10:45 到达";
    let app = Fixture::new(cx, original);
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-alt-f"
        } else {
            "ctrl-alt-f"
        },
    );
    cx.update_window(app.window.into(), |_, w, cx| {
        assert_eq!(w.find("rx-query").focused(), Some(true));
        w.input(r"(\d+):(\d+)", cx);
        w.click("rx-replacement", cx);
        w.input("${1}h$2", cx);
        w.click("rx-all", cx);
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(app.text(cx), "07h30 出发\n10h45 到达");
    cx.update_window(app.window.into(), |_, w, cx| w.click("rx-close", cx))
        .unwrap();
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        },
    );
    assert_eq!(app.text(cx), original);
}

#[gpui_kit::test]
fn active_composition_blocks_flush_and_new_tab(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let editor = s.tabs[0].editor.clone();
            editor.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
                assert!(state.is_composing());
            });
            assert!(!s.flush(cx));
            s.new_tab(w, cx);
            assert_eq!(s.tabs.len(), 1);
            editor.update(cx, |state, cx| {
                state.replace_text_in_range(None, "中文📝", w, cx);
            });
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "中文📝");
}

#[gpui_kit::test]
fn ten_mib_edit_survives_switch_checkpoint_and_undo(cx: &mut TestAppContext) {
    let original = format!("{:<63}\n", "Runepad").repeat(10 * 1024 * 1024 / 64);
    let app = Fixture::new(cx, &original);
    cx.update_window(app.window.into(), |_, w, cx| w.input("中", cx))
        .unwrap();
    cx.run_until_parked();
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-n"
        } else {
            "ctrl-n"
        },
    );
    assert!(app.text(cx).is_empty());
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.layout.active, 1);
            assert!(s.flush(cx));
        })
    });
    let saved = cx.update(|cx| app.view.read(cx).store.load().unwrap());
    let draft = saved.tabs[0].draft.as_deref().unwrap();
    assert!(draft.strip_prefix('中') == Some(original.as_str()));
    app.key(cx, "ctrl-shift-tab");
    assert!(app.text(cx) == draft);
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        },
    );
    assert!(app.text(cx) == original);
}

#[gpui_kit::test]
fn external_rewrite_redetects_utf8_and_preserves_ansi_in_the_editor(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("console.log");
    std::fs::write(&path, b"caf\xe9").unwrap();
    let doc = crate::storage::read_as(&path, Some("Windows-1252"))
        .unwrap()
        .0;
    let app = Fixture::with_tab(cx, doc, None);
    assert_eq!(app.text(cx), "café");
    let body = "\x1b[32m中文\x1b[0m\n";
    std::fs::write(&path, body).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.read_again(0, false, None, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(app.text(cx), body);
    cx.update(|cx| {
        let tab = &app.view.read(cx).tabs[0];
        assert_eq!(tab.doc.encoding, "UTF-8");
        assert!(!tab.dirty);
    });
}

#[gpui_kit::test]
fn unverified_legacy_draft_survives_startup_watcher_and_checkpoint(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("draft.txt");
    std::fs::write(&path, b"original").unwrap();
    let mut doc = crate::storage::read(&path).unwrap().0;
    doc.fingerprint = None;
    let app = Fixture::with_tab(cx, doc, Some("旧版草稿".into()));
    std::fs::write(&path, b"changed").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.read_again(0, false, None, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "旧版草稿");
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.tabs[0].dirty);
            assert!(s.tabs[0].doc.fingerprint.is_none());
            assert!(s.notice.as_ref().is_some_and(
                |message| message.contains("无法验证") || message.contains("Cannot verify")
            ));
            assert!(s.flush(cx));
            let saved = s.store.load().unwrap();
            assert_eq!(saved.tabs[0].draft.as_deref(), Some("旧版草稿"));
        })
    });
    assert_eq!(std::fs::read(&path).unwrap(), b"changed");
}

impl Fixture {
    pub(super) fn shortcut(&self, cx: &mut TestAppContext, key: &str) {
        let main = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        self.key(cx, &format!("{main}-{key}"));
        cx.run_until_parked();
        self.render(cx);
    }

    pub(super) fn input(&self, cx: &mut TestAppContext, text: &str) {
        cx.update_window(self.window.into(), |_, w, cx| w.input(text, cx))
            .unwrap();
        cx.run_until_parked();
        self.render(cx);
    }

    pub(super) fn selections(&self, cx: &mut TestAppContext) -> Vec<std::ops::Range<usize>> {
        cx.update(|cx| {
            let s = self.view.read(cx);
            s.tabs[s.layout.active]
                .editor
                .read(cx)
                .selections()
                .into_iter()
                .map(|(r, _)| r)
                .collect()
        })
    }
}

#[gpui_kit::test]
fn editor_search_uses_live_selection_and_refreshes_closed_query(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "中a a");
    app.shortcut(cx, "f");
    app.input(cx, "a");
    app.key(cx, "enter");
    cx.run_until_parked();
    assert_eq!(app.selections(cx), vec![3..4]);
    app.shortcut(cx, "g");
    assert_eq!(app.selections(cx), vec![5..6]);
    app.shortcut(cx, "shift-g");
    assert_eq!(app.selections(cx), vec![3..4]);
    app.shortcut(cx, "f");
    app.input(cx, "🙂");
    assert_eq!(app.text(cx), "中🙂 a");
    app.shortcut(cx, "alt-enter");
    assert_eq!(app.selections(cx), vec![8..9]);
    app.input(cx, "b");
    assert_eq!(app.text(cx), "中🙂 b");
}

#[gpui_kit::test]
fn editor_regex_enter_navigation_replace_and_toggle(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "a1 a2");
    app.shortcut(cx, "alt-f");
    app.input(cx, r"a(\d)");
    app.key(cx, "enter");
    cx.run_until_parked();
    assert_eq!(app.selections(cx), vec![0..2]);
    app.key(cx, "tab");
    app.input(cx, "$1h");
    app.key(cx, "enter");
    cx.run_until_parked();
    assert_eq!(app.text(cx), "1h a2");
    // CodeMirror selects the replacement. The next press locates the
    // following match without immediately changing it.
    assert_eq!(app.selections(cx), vec![0..2]);
    app.key(cx, "enter");
    cx.run_until_parked();
    assert_eq!(app.text(cx), "1h a2");
    assert_eq!(app.selections(cx), vec![3..5]);
    app.shortcut(cx, "r");
    app.input(cx, "end");
    assert_eq!(app.text(cx), "1h end");
}

#[gpui_kit::test]
fn editor_selection_shortcuts_and_line_commands_are_undoable(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "aa 中 aa aa\nlast");
    app.shortcut(cx, "d");
    assert_eq!(app.selections(cx), vec![0..2]);
    app.shortcut(cx, "d");
    assert_eq!(app.selections(cx).len(), 2);
    app.shortcut(cx, "shift-l");
    assert_eq!(app.selections(cx).len(), 3);
    app.input(cx, "x");
    assert_eq!(app.text(cx), "x 中 x x\nlast");
    app.shortcut(cx, "alt-g");
    app.input(cx, "2");
    app.key(cx, "enter");
    app.key(cx, "alt-up");
    assert_eq!(app.text(cx), "last\nx 中 x x");
    app.key(cx, "alt-shift-down");
    assert_eq!(app.text(cx), "last\nlast\nx 中 x x");
    app.shortcut(cx, "shift-k");
    assert_eq!(app.text(cx), "last\nx 中 x x");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "last\nlast\nx 中 x x");
}

#[gpui_kit::test]
fn editor_search_drop_stale_replace_on_switch_and_preedit(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "a 中文");
    app.shortcut(cx, "alt-f");
    app.input(cx, "a");
    app.key(cx, "tab");
    app.input(cx, "b");
    // Queue replace-all and switch away and back before the background work can commit.
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("rx-all", cx);
        app.view.update(cx, |s, cx| {
            s.new_tab(w, cx);
            assert!(s.tabs[1].search.is_none());
            s.activate(0, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(app.text(cx), "a 中文");
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("rx-all", cx);
        app.view.update(cx, |s, cx| {
            s.tabs[0].editor.update(cx, |e, cx| {
                e.replace_and_mark_text_in_range(None, "shi", Some(3..3), w, cx)
            });
            assert!(s.composing(cx));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "shia 中文");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.read(cx).tabs[0]
            .editor
            .clone()
            .update(cx, |e, cx| e.replace_text_in_range(None, "是", w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "是a 中文");
}

#[gpui_kit::test]
fn editor_selection_history_is_per_tab_and_uses_kit_at_edit_boundaries(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "a a");
    app.shortcut(cx, "d");
    app.shortcut(cx, "d");
    assert_eq!(app.selections(cx).len(), 2);
    app.shortcut(cx, "n");
    app.input(cx, "next");
    app.shortcut(cx, "u");
    assert_eq!(app.text(cx), "");
    app.key(cx, "ctrl-shift-tab");
    app.shortcut(cx, "u");
    assert_eq!(app.selections(cx), vec![0..1]);
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-shift-u"
        } else {
            "alt-u"
        },
    );
    assert_eq!(app.selections(cx).len(), 2);
    app.input(cx, "中文");
    // Replacing the two selections and typing at the resulting carets
    // are separate Kit transactions.
    assert_eq!(app.text(cx), "中文 中文");
    app.shortcut(cx, "u");
    assert_eq!(app.text(cx), "中 中");
    app.shortcut(cx, "u");
    assert_eq!(app.text(cx), "a a");
    let redo = if cfg!(target_os = "macos") {
        "cmd-shift-u"
    } else {
        "alt-u"
    };
    app.key(cx, redo);
    assert_eq!(app.text(cx), "中 中");
    app.key(cx, redo);
    assert_eq!(app.text(cx), "中文 中文");
}

#[gpui_kit::test]
fn editor_multi_line_delete_deduplicates_rows_and_undoes_together(cx: &mut TestAppContext) {
    let original = "a a\n保留\na\na\n文\na";
    let app = Fixture::new(cx, original);
    app.shortcut(cx, "shift-l");
    assert_eq!(app.selections(cx).len(), 5);
    app.shortcut(cx, "shift-k");
    assert_eq!(app.text(cx), "保留\n文");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), original);
}

#[gpui_kit::test]
fn editor_tab_focus_does_not_insert_text(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "abc");
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "alt-shift-m"
        } else {
            "ctrl-m"
        },
    );
    app.key(cx, "tab");
    assert_eq!(app.text(cx), "abc");
}

#[gpui_kit::test]
fn editor_syntax_selection_movement_and_reindent(cx: &mut TestAppContext) {
    let doc = Document {
        path: Some("syntax.json".into()),
        ..Document::default()
    };
    let original = "{\n\"foo\": [1, 2]\n}";
    let app = Fixture::with_tab(cx, doc, Some(original.to_owned()));
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "ctrl-right"
        } else {
            "alt-right"
        },
    );
    assert_eq!(app.selections(cx), vec![original.len()..original.len()]);
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "ctrl-shift-left"
        } else {
            "alt-shift-left"
        },
    );
    assert_eq!(app.selections(cx), vec![0..original.len()]);
    app.shortcut(cx, "alt-\\");
    assert_eq!(app.text(cx), "{\n    \"foo\": [1, 2]\n}");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), original);
    app.shortcut(cx, "alt-g");
    app.input(cx, "2:8");
    app.key(cx, "enter");
    app.shortcut(cx, "i");
    assert_eq!(app.selections(cx), vec![10..11]);
    app.shortcut(cx, "i");
    assert_eq!(app.selections(cx), vec![9..15]);
}

#[path = "search/keys/ui_tests.rs"]
mod editing;

#[path = "search/keys/syntax_tests.rs"]
mod syntax_parity;

#[path = "search/ui_tests.rs"]
mod search_parity;
