use super::*;
use gpui_kit::WindowVisibility;
use std::{fs, time::Duration};

#[gpui_kit::test]
fn title_menu_hover_needs_an_open_menu_and_dismisses_on_tab_change(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "note");
    cx.update_window(app.window.into(), |_, w, cx| {
        w.hover("edit", cx);
        assert!(w.try_find("popup-menu").is_none());
        w.click("file", cx);
        for id in ["edit", "view", "format", "file"] {
            w.hover(id, cx);
            w.render_frame(cx);
            assert_eq!(w.find(id).expanded(), Some(true), "{id}");
            assert_eq!(w.find_all("popup-menu").len(), 1);
        }
        app.view.update(cx, |s, cx| s.new_tab(w, cx));
        w.render_frame(cx);
        assert!(w.try_find("popup-menu").is_none());
        w.hover("edit", cx);
        assert!(w.try_find("popup-menu").is_none());
    })
    .unwrap();
    app.input(cx, "second");
    assert_eq!(app.text(cx), "second");
}

#[gpui_kit::test]
fn hovered_file_menu_dispatches_new_to_the_workspace(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "original");
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("edit", cx);
        w.hover("file", cx);
        w.render_frame(cx);
        let popup = w.find("popup-menu").bounds();
        let trigger = w.find("file").bounds();
        assert!(popup.top() >= trigger.bottom(), "{popup:?} {trigger:?}");
        w.press("down", cx);
        w.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(w.try_find("popup-menu").is_none());
        assert_eq!(app.view.read(cx).tabs.len(), 2);
    })
    .unwrap();
    app.input(cx, "new");
    assert_eq!(app.text(cx), "new");
}

#[gpui_kit::test]
fn status_counts_utf16_columns_from_the_current_line(cx: &mut TestAppContext) {
    let layout = Layout {
        locale: "en-US".into(),
        ..Default::default()
    };
    let app = Fixture::restore(cx, layout, Document::default(), Some("🙂\n中🙂文".into()));
    cx.update_window(app.window.into(), |_, w, cx| w.click("status-position", cx))
        .unwrap();
    app.input(cx, "2:3");
    app.key(cx, "enter");
    cx.update_window(app.window.into(), |_, w, _| {
        assert!(
            w.find("status-position")
                .label()
                .unwrap()
                .contains("Ln 2, Col 4")
        );
    })
    .unwrap();
    cx.update(|cx| assert_eq!(app.view.read(cx).snapshot(cx).tabs[0].position, (1, 2)));
    app.input(cx, "!");
    assert_eq!(app.text(cx), "🙂\n中🙂!文");
}

#[gpui_kit::test]
fn selection_count_uses_characters_and_not_utf16_or_bytes(cx: &mut TestAppContext) {
    let app = Fixture::restore(
        cx,
        Layout {
            locale: "en-US".into(),
            collapsed: true,
            ..Default::default()
        },
        Document::default(),
        Some("中🙂\nX".into()),
    );
    cx.simulate_window_resize(
        app.window.into(),
        gpui_kit::size(gpui_kit::px(1100.), gpui_kit::px(540.)),
    );
    app.render(cx);
    app.shortcut(cx, "a");
    cx.update_window(app.window.into(), |_, w, _| {
        assert_eq!(w.find("document-count").label(), Some("4 selected"));
    })
    .unwrap();
    app.key(cx, "escape");
    cx.update_window(app.window.into(), |_, w, _| {
        assert!(
            w.find("document-count")
                .label()
                .unwrap()
                .ends_with("4 chars")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn equal_byte_selections_with_the_same_caret_refresh_the_character_count(cx: &mut TestAppContext) {
    let app = Fixture::restore(
        cx,
        Layout {
            locale: "en-US".into(),
            collapsed: true,
            ..Default::default()
        },
        Document::default(),
        Some("abc中".into()),
    );
    cx.simulate_window_resize(
        app.window.into(),
        gpui_kit::size(gpui_kit::px(1100.), gpui_kit::px(540.)),
    );
    app.render(cx);
    let notified = std::rc::Rc::new(std::cell::Cell::new(false));
    let _watch = cx.update(|cx| {
        let notified = notified.clone();
        cx.observe(&app.view, move |_, _| notified.set(true))
    });
    for (range, reverse, label) in [(0..3, false, "3 selected"), (3..6, true, "1 selected")] {
        notified.set(false);
        cx.update(|cx| {
            let editor = app.view.read(cx).tabs[0].editor.clone();
            editor.update(cx, |s, cx| {
                s.set_selected_range_with_direction(range, reverse, cx)
            });
            assert_eq!(editor.read(cx).cursor(), 3);
        });
        cx.run_until_parked();
        assert!(notified.get());
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, _| {
            assert_eq!(w.find("document-count").label(), Some(label));
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn focus_mode_keeps_input_in_the_find_field(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "document");
    app.shortcut(cx, "f");
    app.key(cx, "f11");
    app.input(cx, "foo");
    app.key(cx, "f11");
    app.input(cx, "bar");
    assert_eq!(app.text(cx), "document");
    cx.update_window(app.window.into(), |_, w, _| {
        assert_eq!(w.find("rx-query").value(), Some("foobar"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn focus_mode_is_transient_and_preserves_drafts_and_undo(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let saved = cx.update(|cx| app.view.read(cx).layout.collapsed);
    app.key(cx, "f11");
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(w.try_find("leave-focus").is_some());
        assert!(w.try_find("add").is_none());
        assert_eq!(app.view.read(cx).snapshot(cx).layout.collapsed, saved);
    })
    .unwrap();
    app.input(cx, "x");
    app.shortcut(cx, "n");
    app.input(cx, "other");
    app.key(cx, "ctrl-tab");
    assert_eq!(app.text(cx), "xdraft");
    app.key(cx, "f11");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "draft");
    cx.update(|cx| {
        let view = app.view.read(cx);
        assert_eq!(view.layout.collapsed, saved);
        assert!(!view.focus_mode);
        assert_eq!(view.tabs[1].editor.read(cx).value().as_str(), "other");
    });
}

#[gpui_kit::test]
fn close_saved_skips_scratch_missing_and_saving(cx: &mut TestAppContext) {
    let app = Fixture::with_tab(cx, Document::default(), None);
    cx.update(|cx| {
        app.view.update(cx, |s, _| {
            let t = &mut s.tabs[0];
            assert!(!t.can_close_saved());
            t.doc.path = Some("missing.txt".into());
            assert!(t.placeholder() && !t.can_close_saved());
            t.doc.fingerprint = Some("verified".into());
            assert!(t.can_close_saved());
            t.saving = true;
            assert!(!t.can_close_saved());
            t.saving = false;
            t.dirty = true;
            assert!(!t.can_close_saved());
        })
    });
}

#[gpui_kit::test]
fn markdown_spacing_follows_language_and_plain_text_cutoff(cx: &mut TestAppContext) {
    let layout = Layout {
        font_size: 20,
        ..Default::default()
    };
    let doc = Document {
        path: Some("note.md".into()),
        ..Default::default()
    };
    let app = Fixture::restore(cx, layout, doc, Some("# Title".into()));
    let height = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            app.view.read(cx).tabs[0]
                .editor
                .read(cx)
                .line_height()
                .unwrap()
        })
    };
    assert_eq!(height(cx), gpui_kit::px(33.));
    cx.update(|cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            "a\n".repeat(crate::LARGE / 2),
        ))
    });
    app.shortcut(cx, "v");
    assert_eq!(height(cx), gpui_kit::px(30.));
    app.shortcut(cx, "z");
    assert_eq!(height(cx), gpui_kit::px(33.));
}

#[gpui_kit::test]
fn all_imported_themes_style_properties_headings_and_inline_markup(cx: &mut TestAppContext) {
    use gpui_kit::{FontStyle, FontWeight, component::ActiveTheme};
    let app = Fixture::new(cx, "sample");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            for mode in [crate::Mode::Dark, crate::Mode::Light] {
                s.layout.mode = mode;
                let mut properties = std::collections::HashSet::new();
                for preset in crate::session::SYNTAX_THEMES {
                    s.layout.syntax_theme = (*preset).into();
                    s.apply_theme(w, cx);
                    let syntax = &cx.theme().highlight_theme.style.syntax;
                    properties.insert(syntax.property.unwrap());
                    for key in ["type", "tag", "title", "link_uri", "text.code.span"] {
                        assert!(syntax.style(key).unwrap().color.is_some(), "{preset} {key}");
                    }
                    assert_eq!(
                        syntax.style("title").unwrap().font_weight,
                        Some(FontWeight::BOLD)
                    );
                    assert_eq!(
                        syntax.style("emphasis").unwrap().font_style,
                        Some(FontStyle::Italic)
                    );
                }
                assert_eq!(properties.len(), crate::session::SYNTAX_THEMES.len());
            }
        })
    })
    .unwrap();
}

#[gpui_kit::test]
fn unavailable_file_retries_in_place(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("offline.txt");
    let doc = Document {
        path: Some(file.clone()),
        ..Default::default()
    };
    let app = Fixture::with_tab(cx, doc, None);
    let id = cx.update(|cx| app.view.read(cx).tabs[0].id);
    fs::write(file, "restored").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| w.click("retry-file", cx))
        .unwrap();
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(
        app.text(cx),
        "restored",
        "{:?}",
        cx.update(|cx| app.view.read(cx).notice.clone())
    );
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(w.try_find("retry-file").is_none());
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.tabs[0].id, id);
        assert!(!s.tabs[0].dirty);
    })
    .unwrap();
    app.input(cx, "!");
    assert_eq!(app.text(cx), "!restored");
}

#[gpui_kit::test]
fn empty_folder_hint_requires_a_successful_listing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    let layout = Layout {
        root: Some(root.clone()),
        ..Default::default()
    };
    let app = Fixture::restore(cx, layout, Document::default(), None);
    let check = |cx: &mut TestAppContext, empty| {
        cx.run_until_parked();
        cx.update_window(app.window.into(), |_, w, cx| {
            w.render_frame(cx);
            let path = crate::menus::display_path(app.view.read(cx).layout.root.as_ref().unwrap());
            assert_eq!(w.find("explorer-root").label(), Some(path.as_str()));
            assert_eq!(w.try_find("empty-folder").is_some(), empty);
        })
        .unwrap();
    };
    check(cx, false);
    fs::create_dir(&root).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| w.click("refresh", cx))
        .unwrap();
    check(cx, true);
    fs::write(root.join("one.txt"), "entry").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| w.click("refresh", cx))
        .unwrap();
    check(cx, false);
}

#[gpui_kit::test]
fn hidden_window_advances_pending_checkpoint_but_never_saves_preedit(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "");
    let checkpoint = || fs::read(app._home.path().join("session.json")).unwrap();
    app.input(cx, "first");
    cx.simulate_window_visibility_change(app.window.into(), WindowVisibility::Hidden);
    cx.executor().advance_clock(Duration::from_millis(5));
    cx.run_until_parked();
    let first = checkpoint();
    let saved: Snapshot<String> = serde_json::from_slice(&first).unwrap();
    assert_eq!(saved.tabs[0].draft.as_deref(), Some("first"));
    cx.simulate_window_visibility_change(app.window.into(), WindowVisibility::Visible);
    app.input(cx, "second");
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |state, cx| {
            state.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
        });
    })
    .unwrap();
    cx.simulate_window_visibility_change(app.window.into(), WindowVisibility::Hidden);
    cx.executor().advance_clock(Duration::from_millis(800));
    cx.run_until_parked();
    assert_eq!(checkpoint(), first);
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |state, cx| {
            state.replace_text_in_range(None, "中", w, cx)
        });
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_millis(800));
    cx.run_until_parked();
    let saved: Snapshot<String> = serde_json::from_slice(&checkpoint()).unwrap();
    assert_eq!(saved.tabs[0].draft.as_deref(), Some("firstsecond中"));
}
