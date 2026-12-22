use super::Fixture;
use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};

fn crowded(cx: &mut TestAppContext) -> Fixture {
    let app = Fixture::new(cx, "first");
    cx.simulate_window_resize(app.window.into(), size(px(800.), px(600.)));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            for i in 1..32 {
                s.new_tab(w, cx);
                s.tabs[i].scratch.as_mut().unwrap().name = match i % 3 {
                    0 => format!("日志-{i}"),
                    1 => format!("notes-{i}.md"),
                    _ => format!("long-name-for-a-planning-document-{i}.txt"),
                };
            }
            s.activate(0, w, cx);
        });
    })
    .unwrap();
    app.render(cx);
    app.render(cx);
    app
}

#[gpui_kit::test]
fn many_tabs_keep_width_scroll_targets_and_clicks_stable(cx: &mut TestAppContext) {
    let app = crowded(cx);
    let geometry = |cx: &mut TestAppContext| {
        cx.update_window(app.window.into(), |_, w, cx| {
            let s = app.view.read(cx);
            let scroll = &s.tab_scroll;
            let viewport = scroll.bounds();
            let active = &s.tabs[s.layout.active];
            let bounds = w.find(("tab", active.id)).bounds();
            assert!(
                bounds.left() >= viewport.left() - px(1.)
                    && bounds.right() <= viewport.right() + px(1.),
                "active {} outside strip: {bounds:?} {viewport:?}",
                s.layout.active
            );
            let close = w.find(("close", active.id)).bounds();
            assert!(bounds.contains(&close.center()));
            assert_eq!(scroll.children_count(), s.tabs.len());
            let slots = (0..s.tabs.len())
                .map(|i| scroll.bounds_for_item(i).unwrap().size.width)
                .collect::<Vec<_>>();
            (slots, viewport.size.width, w.find("add").bounds().left())
        })
        .unwrap()
    };
    let initial = geometry(cx);
    for _ in 0..32 {
        app.key(cx, "ctrl-tab");
        app.render(cx);
        assert_eq!(initial, geometry(cx));
    }
    app.key(cx, "ctrl-shift-tab");
    app.render(cx);
    assert_eq!(initial, geometry(cx));
    cx.update_window(app.window.into(), |_, w, cx| {
        let id = app.view.read(cx).tabs[30].id;
        w.click(("tab", id), cx);
    })
    .unwrap();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert_eq!(s.layout.active, 30);
        let id = s.tabs[30].id;
        w.click(("close", id), cx);
    })
    .unwrap();
    app.render(cx);
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs.len(), 31));
    app.key(cx, "ctrl-tab");
    assert_eq!(app.text(cx), "first");
}

#[gpui_kit::test]
fn save_as_longer_name_keeps_the_active_close_button_in_view(cx: &mut TestAppContext) {
    let app = crowded(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.activate(30, w, cx));
    })
    .unwrap();
    app.render(cx);
    app.render(cx);
    let path = app
        ._home
        .path()
        .join("long-name-after-saving-the-short-scratch-tab.txt");
    std::fs::write(&path, "").unwrap();
    let doc = crate::storage::read(&path).unwrap().0;
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let t = &s.tabs[30];
            let baseline = t.editor.read(cx).text().clone();
            assert!(s.complete_write(30, doc, baseline, t.revision, w, cx));
            cx.notify();
        });
    })
    .unwrap();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert_eq!(s.layout.active, 30);
        let close = w.find(("close", s.tabs[30].id)).bounds();
        assert!(s.tab_scroll.bounds().contains(&close.center()));
    })
    .unwrap();
}

#[gpui_kit::test]
fn long_duplicate_tabs_fit_the_narrowest_sidebar_layout(cx: &mut TestAppContext) {
    let app = crowded(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.collapsed = false;
            for (i, t) in s.tabs.iter_mut().enumerate() {
                let folder = app._home.path().join(format!("very-long-folder-name-{i}"));
                t.doc.path = Some(folder.join("中文文档-very-long-filename-to-truncate.txt"));
                t.dirty = true;
            }
            s.activate(28, w, cx);
        });
    })
    .unwrap();
    for width in [400., 640., 900., 1080., 400.] {
        cx.simulate_window_resize(app.window.into(), size(px(width), px(440.)));
        app.render(cx);
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            let s = app.view.read(cx);
            let viewport = s.tab_scroll.bounds();
            let id = s.tabs[s.layout.active].id;
            let tab = w.find(("tab", id)).bounds();
            let close = w.find(("close", id)).bounds();
            assert!(
                tab.left() >= viewport.left() - px(1.) && tab.right() <= viewport.right() + px(1.),
                "{width}: {tab:?} vs {viewport:?}"
            );
            assert!(viewport.contains(&close.center()));
            assert!(w.find("tab-switcher").bounds().right() <= px(width));
        })
        .unwrap();
        app.key(cx, "ctrl-tab");
        app.render(cx);
    }
}

#[gpui_kit::test]
fn many_tabs_preserve_focus_traversal_and_manual_scroll(cx: &mut TestAppContext) {
    let app = crowded(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        if !w.is_a11y_active() {
            assert!(w.try_find(("tab", s.tabs[31].id)).is_none());
        }
        w.click("next", cx);
    })
    .unwrap();
    app.render(cx);
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        let left = s.tab_scroll.offset().x;
        assert!(left < px(0.));
        assert_eq!(s.layout.active, 0);
        for (i, tab) in s.tabs.iter().enumerate() {
            let slot = s.tab_scroll.bounds_for_item(i).unwrap();
            let x = slot.center().x + left;
            let clip = s.tab_scroll.bounds();
            if x > clip.left() && x < clip.right() {
                assert!((w.find(("tab", tab.id)).bounds().center().x - x).abs() <= px(1.));
            }
        }
    })
    .unwrap();
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "alt-shift-m"
        } else {
            "ctrl-m"
        },
    );
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        for tab in &s.tabs {
            assert!(w.try_find(("tab", tab.id)).is_some());
            assert!(w.try_find(("close", tab.id)).is_some());
        }
    })
    .unwrap();
    let mut visited = std::collections::HashSet::new();
    for _ in 0..96 {
        app.key(cx, "tab");
        cx.update_window(app.window.into(), |_, w, cx| {
            let s = app.view.read(cx);
            if let Some(tab) = s
                .tabs
                .iter()
                .find(|tab| tab.header_focus.contains_focused(w, cx))
            {
                let viewport = s.tab_scroll.bounds();
                let bounds = w.find(("tab", tab.id)).bounds();
                assert!(
                    bounds.left() >= viewport.left() - px(1.)
                        && bounds.right() <= viewport.right() + px(1.),
                    "keyboard focus outside strip: {bounds:?} vs {viewport:?}"
                );
                visited.insert(tab.id);
            }
        })
        .unwrap();
        if visited.len() == 32 {
            break;
        }
    }
    assert_eq!(visited.len(), 32);
    // Scrolling without a mouse move leaves the input modality as keyboard.
    // An unrelated render must not pull the strip back to the focused tab.
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.tab_scroll.offset().x < px(0.));
            s.tab_scroll.set_offset(Default::default());
            cx.notify();
        });
    });
    app.render(cx);
    app.render(cx);
    cx.update(|cx| assert_eq!(app.view.read(cx).tab_scroll.offset().x, px(0.)));
    assert_eq!(app.text(cx), "first");
}
