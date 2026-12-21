//! Real Kit components and application bindings in GPUI's in-memory platform.
//! No native window, installed profile, clipboard or operating-system input.
use super::{Document, Layout, Saved, Snapshot, Store, Workspace, instance, search, ui};
use gpui_kit::{
    AppContext, Entity, EntityInputHandler, TestAppContext, WindowHandle, base::Root,
    test::TestWindowExt,
};
use std::sync::Arc;

struct Fixture {
    window: WindowHandle<Root>,
    view: Entity<Workspace>,
    _home: tempfile::TempDir,
}

impl Fixture {
    fn new(cx: &mut TestAppContext, initial: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let owner = instance::Instance::acquire(home.path(), &[])
            .unwrap()
            .unwrap();
        let store = Arc::new(Store::open(home.path()).unwrap());
        let saved = Snapshot {
            version: 1,
            layout: Layout::default(),
            tabs: vec![Saved {
                doc: Document::default(),
                draft: Some(initial.to_owned()),
                position: (0, 0),
            }],
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            ui::bind(cx);
            search::bind(cx);
        });
        let mut view = None;
        let window = cx.add_window(|w, cx| {
            let (_, urls) = async_channel::unbounded();
            let workspace = cx.new(|cx| Workspace::new(store, saved, vec![], owner, urls, w, cx));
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

    fn render(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window.into(), |_, w, cx| w.render_frame(cx))
            .unwrap();
    }

    fn key(&self, cx: &mut TestAppContext, key: &str) {
        cx.simulate_keystrokes(self.window.into(), key);
        self.render(cx);
    }

    fn text(&self, cx: &mut TestAppContext) -> String {
        cx.update(|cx| {
            let s = self.view.read(cx);
            s.tabs[s.layout.active].editor.read(cx).text().to_string()
        })
    }
}

#[gpui_kit::test]
fn settings_shortcut_opens_menu_and_escape_dismisses_it(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "未保存");
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-,"
        } else {
            "ctrl-,"
        },
    );
    cx.update_window(app.window.into(), |_, w, _| {
        assert!(w.find("popup-menu").visible());
    })
    .unwrap();
    app.key(cx, "escape");
    cx.update_window(app.window.into(), |_, w, _| {
        assert!(w.try_find("popup-menu").is_none());
    })
    .unwrap();
    assert_eq!(app.text(cx), "未保存");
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
