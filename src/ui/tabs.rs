//! Keep a real layout slot for every tab. Build the interactive subtree only
//! after GPUI has applied the actual scroll offset for this frame.
use super::*;
use component::Disableable;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const NAME_LIMIT: f32 = 186.;
const FOLDER_LIMIT: f32 = 104.;
const STRIP_HEIGHT: Pixels = px(39.);

#[derive(Default)]
pub(crate) struct CaptionCache {
    snapshot: RefCell<Option<Measured>>,
    reveal: Cell<bool>,
    #[cfg(all(test, feature = "ui-tests"))]
    strip_renders: std::cell::Cell<usize>,
    #[cfg(all(test, feature = "ui-tests"))]
    measurements: std::cell::Cell<usize>,
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) status_renders: std::cell::Cell<usize>,
}

struct Measured {
    font: Font,
    scale: f32,
    entries: Rc<[Caption]>,
}

// One snapshot for the strip. Adding, renaming or moving a document can
// change another tab's distinguishing suffix. Edits and selection changes
// never affect these measurements, even when the active weight changes.
impl CaptionCache {
    fn entries(&self, workspace: &Workspace, font: Font, w: &Window) -> Rc<[Caption]> {
        let scale = w.scale_factor();
        let tabs = &workspace.tabs;
        if let Some(previous) = self.snapshot.borrow().as_ref()
            && previous.font == font
            && previous.scale == scale
            && previous.entries.len() == tabs.len()
            && previous.entries.iter().zip(tabs).all(|(c, t)| c.matches(t))
        {
            return previous.entries.clone();
        }
        let mut hints = workspace.tab_hints();
        #[cfg(all(test, feature = "ui-tests"))]
        self.measurements.set(self.measurements.get() + tabs.len());
        let entries: Rc<[Caption]> = tabs
            .iter()
            .map(|tab| {
                let folder = tab.doc.path.as_deref().and_then(|path| hints.remove(path));
                Caption::measure(tab, folder, &font, w)
            })
            .collect();
        *self.snapshot.borrow_mut() = Some(Measured {
            font,
            scale,
            entries: entries.clone(),
        });
        entries
    }
}

struct Caption {
    id: usize,
    path: Option<PathBuf>,
    name: SharedString,
    folder: Option<SharedString>,
    name_width: Pixels,
    natural_width: Pixels,
}

impl Caption {
    fn matches(&self, tab: &Tab) -> bool {
        self.id == tab.id
            && match (&self.path, &tab.doc.path) {
                (Some(old), Some(new)) => old.as_os_str() == new.as_os_str(),
                (None, None) => {
                    self.name.as_ref() == tab.scratch.as_ref().map_or("", |s| s.name.as_str())
                }
                _ => false,
            }
    }

    fn measure(tab: &Tab, folder: Option<String>, font: &Font, w: &Window) -> Self {
        let name = tab.name();
        // Reserve the active weight up front. Switching must not shift the
        // neighbours or change the hit target under a stationary pointer.
        let width = |value: &str, size, limit| {
            let mut run = w.text_style().to_run(value.len());
            run.font = font.clone();
            w.text_system()
                .layout_line(value, px(size), &[run], None)
                .width
                .ceil()
                .min(px(limit))
        };
        // Horizontal padding 11+7, icon 16, close 20, two gaps of 6.
        let name_width = width(&name, 13., NAME_LIMIT);
        let mut natural_width = px(66.) + name_width;
        if let Some(folder) = &folder {
            natural_width += px(6.) + width(folder, 12., FOLDER_LIMIT);
        }
        Self {
            id: tab.id,
            path: tab.doc.path.clone(),
            name: name.into(),
            folder: folder.map(Into::into),
            name_width,
            natural_width,
        }
    }
}

// Let GPUI replay the strip during keyboard editing. Keep the status bar
// live and keep the same entity when switching to full interactive layout.
struct TabStrip {
    owner: WeakEntity<Workspace>,
    captions: Rc<[Caption]>,
    badges: Vec<(bool, bool)>,
    active: usize,
    dark: bool,
    english: bool,
    arrows: (bool, bool),
    offset: Pixels,
    area: Pixels,
    wide: bool,
}

impl TabStrip {
    fn new(
        owner: WeakEntity<Workspace>,
        s: &Workspace,
        captions: Rc<[Caption]>,
        w: &Window,
        cx: &App,
    ) -> Self {
        Self {
            owner,
            captions,
            badges: s.tabs.iter().map(|t| (t.dirty, t.tools.pinned)).collect(),
            active: s.layout.active,
            dark: cx.theme().is_dark(),
            english: s.layout.locale == "en-US",
            arrows: s.tab_arrows,
            offset: s.tab_scroll.offset().x,
            area: s.tab_area_width,
            wide: wide_picker(w.viewport_size().width),
        }
    }

    fn matches(&self, s: &Workspace, captions: &Rc<[Caption]>, w: &Window, cx: &Cx) -> bool {
        Rc::ptr_eq(&self.captions, captions)
            && self.active == s.layout.active
            && self.dark == cx.theme().is_dark()
            && self.english == (s.layout.locale == "en-US")
            && self.arrows == s.tab_arrows
            && self.offset == s.tab_scroll.offset().x
            && self.area == s.tab_area_width
            && self.wide == wide_picker(w.viewport_size().width)
            && self
                .badges
                .iter()
                .copied()
                .eq(s.tabs.iter().map(|t| (t.dirty, t.tools.pinned)))
    }
}

impl Render for TabStrip {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.owner
            .update(cx, |s, cx| {
                s.build_strip(&self.captions, w, cx).into_any_element()
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl Workspace {
    // A reveal is pending until prepaint, even when reselecting the current
    // tab after scrolling it out of view. The offset alone can't detect it.
    pub(crate) fn reveal_tab(&self, index: usize) {
        self.tab_captions.reveal.set(true);
        self.tab_scroll.scroll_to_item(index);
    }

    fn tab_button(
        &self,
        i: usize,
        caption: &Caption,
        slot: Pixels,
        p: Palette,
        cx: &mut Cx,
    ) -> AnyElement {
        let tab = &self.tabs[i];
        let name = caption.name.clone();
        let folder = caption.folder.clone();
        // When constrained, reserve up to half the text area for the name.
        let room = slot - px(72.);
        let folder_limit = (room - caption.name_width.min(room * 0.5)).min(px(FOLDER_LIMIT));
        let active = i == self.layout.active;
        let id = tab.id;
        let path = tab.doc.path.as_deref().unwrap_or(Path::new(""));
        let label: SharedString = if folder.is_some() {
            menus::display_path(path).into()
        } else {
            name.clone()
        };
        let close_label = format!("{} {}", self.tr("关闭", "Close"), label);
        let label = if tab.tools.pinned {
            format!("{} · {}", label, self.tr("已固定", "Pinned")).into()
        } else {
            label
        };
        h_flex()
            .id(("tab", tab.id))
            .test_support()
            .group("document-tab")
            .role(Role::Tab)
            .when_some(tab.doc.path.clone(), |el, path| {
                el.tooltip(move |w, cx| Tooltip::new(menus::display_path(&path)).build(w, cx))
            })
            .aria_label(if tab.dirty {
                format!("{} · {}", label, self.tr("未保存", "Modified")).into()
            } else {
                label
            })
            .aria_selected(active)
            .track_focus(&tab.header_focus)
            .tab_stop(true)
            .focus_visible(move |s| s.bg(p.selected))
            .h_full()
            .flex_shrink_0()
            .w(slot)
            .pl(px(11.))
            .pr(px(7.))
            .gap(px(6.))
            .cursor_pointer()
            .rounded_t(px(7.))
            .when(active, |el| {
                el.bg(cx.theme().background)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |el| {
                el.text_color(p.sub).hover(move |el| el.bg(p.hover))
            })
            .on_click(cx.listener(move |s, _, w, cx| {
                if let Some(index) = s.tabs.iter().position(|tab| tab.id == id) {
                    s.activate(index, w, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |s, _, w, cx| s.close_one(id, w, cx)),
            )
            .on_drag(DraggedTab(id, name.clone()), |value, _, _, cx| {
                cx.new(|_| value.clone())
            })
            .drag_over::<DraggedTab>(move |el, _, _, _| el.bg(p.selected))
            .on_drop(cx.listener(move |s, drag: &DraggedTab, _, cx| s.reorder_tab(drag.0, id, cx)))
            .child(
                h_flex()
                    .relative()
                    .size(px(16.))
                    .flex_shrink_0()
                    .justify_center()
                    .when(tab.tools.pinned || !tab.dirty, |el| {
                        let glyph = if tab.tools.pinned {
                            "pin"
                        } else {
                            file_icon(path)
                        };
                        el.child(icon(glyph).text_color(glyph_color(glyph, p)))
                    })
                    .when(tab.dirty, |el| {
                        el.child(div().size(px(8.)).rounded_full().bg(p.accent).when(
                            tab.tools.pinned,
                            |dot| {
                                dot.absolute()
                                    .right(-px(2.))
                                    .bottom(-px(1.))
                                    .border_1()
                                    .border_color(if active { p.paper } else { p.strip })
                            },
                        ))
                    }),
            )
            .child(div().min_w_0().flex_1().truncate().child(name))
            .when_some(folder, |el, folder| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.sub)
                        .flex_shrink_0()
                        .max_w(folder_limit)
                        .truncate()
                        .child(folder),
                )
            })
            .child(
                h_flex()
                    .id(("close", tab.id))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(close_label)
                    .focusable()
                    .tab_stop(true)
                    .when(!active, |el| {
                        el.opacity(0.)
                            .group_hover("document-tab", |s| s.opacity(1.))
                    })
                    .focus_visible(move |s| s.bg(p.rule).opacity(1.))
                    .size(px(20.))
                    .flex_shrink_0()
                    .rounded_sm()
                    .justify_center()
                    .text_color(p.sub)
                    .hover(move |el| el.bg(p.rule))
                    .child(icon("x").size(px(13.)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.close_one(id, w, cx)
                    })),
            )
            .when(active, |el| {
                el.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(10.))
                        .right(px(10.))
                        .h(px(2.))
                        .rounded_full()
                        .bg(p.accent),
                )
            })
            .context_menu(self.menu(Panel::Tab(id), cx))
            .into_any_element()
    }

    pub(super) fn tabs(&self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let mut font = ui_font(cx.theme().font_family.clone());
        font.weight = FontWeight::SEMIBOLD;
        let captions = self.tab_captions.entries(self, font, w);
        let owner = cx.weak_entity();
        let strip = w.use_keyed_state("tab-strip", cx, |w, cx| {
            TabStrip::new(owner.clone(), self, captions.clone(), w, cx)
        });
        let reveal = self.tab_captions.reveal.replace(false);
        if !strip.read(cx).matches(self, &captions, w, cx) {
            strip.update(cx, |strip, cx| {
                *strip = TabStrip::new(owner, self, captions, w, cx)
            });
            // A notification during rendering would only affect a later
            // frame. Render the changed controls immediately.
            return strip.into_element();
        }
        if !reveal && w.last_input_was_keyboard() && self.clip_tabs(w, cx) {
            strip.cached(
                StyleRefinement::default()
                    .w_full()
                    .h(STRIP_HEIGHT)
                    .flex_shrink_0(),
            )
        } else {
            strip.into_element()
        }
    }

    fn clip_tabs(&self, w: &Window, cx: &App) -> bool {
        let current = &self.tabs[self.layout.active];
        self.tabs.len() > 6
            && current.editor.focus_handle(cx).is_focused(w)
            && (!current.placeholder() || current.awaiting_restore())
            && !current.commands.tab_moves_focus()
            && !cx.has_active_drag()
            && !w.is_a11y_active()
    }

    fn build_strip(&self, captions: &Rc<[Caption]>, w: &Window, cx: &mut Cx) -> impl IntoElement {
        #[cfg(all(test, feature = "ui-tests"))]
        self.tab_captions
            .strip_renders
            .set(self.tab_captions.strip_renders.get() + 1);
        let width = w.viewport_size().width;
        let p = Palette::new(cx);
        // Bound even a duplicate with two long names to the available strip.
        // Reserve padding and gaps, New, both arrows, and the compact picker.
        let show_picker = !wide_picker(width) && self.tabs.len() > 1;
        let show_count = self.tab_area_width >= px(540.);
        let picker_width = if show_picker {
            if show_count { 56. } else { 28. }
        } else {
            0.
        };
        let gaps = if show_picker { 4. } else { 3. };
        let arrows_width = if self.tabs.len() > 1 { 56. } else { 0. };
        let controls = 12. + 4. * gaps + 28. + arrows_width + picker_width;
        let limit = (self.tab_area_width - px(controls)).max(px(92.));
        // Tab traversal and assistive technology need the entire tab list.
        // Keep drag targets and open menus alive even while scrolled away.
        let clip = self.clip_tabs(w, cx);
        let strip = h_flex()
            .id("tabs")
            .role(Role::TabList)
            .aria_label(self.tr("打开的文档", "Open documents"))
            .track_scroll(&self.tab_scroll)
            .overflow_x_scroll()
            .h_full()
            .min_w_0()
            .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                // Resizing only clamps the cached natural width.
                let slot = captions[i].natural_width.clamp(px(92.), limit);
                if !clip {
                    return self.tab_button(i, &captions[i], slot, p, cx);
                }
                let captions = captions.clone();
                let owner = cx.weak_entity();
                let id = tab.id;
                canvas(
                    move |bounds, w, cx| {
                        if !bounds.intersects(&w.content_mask().bounds) {
                            return None;
                        }
                        let mut button = owner
                            .update(cx, |s, cx| {
                                if s.tabs.get(i)?.id != id {
                                    return None;
                                }
                                Some(s.tab_button(i, &captions[i], slot, p, cx))
                            })
                            .ok()??;
                        button.prepaint_as_root(
                            bounds.origin,
                            bounds.size.map(AvailableSpace::Definite),
                            w,
                            cx,
                        );
                        Some(button)
                    },
                    |_, button, w, cx| {
                        if let Some(mut button) = button {
                            button.paint(w, cx);
                        }
                    },
                )
                .w(slot)
                .h_full()
                .flex_shrink_0()
                .into_any_element()
            }));
        let (left, right) = self.tab_arrows;
        let scroll = self.tab_scroll.clone();
        let owner = cx.weak_entity();
        let arrows = h_flex()
            .flex_shrink_0()
            .on_children_prepainted(move |bounds, _, cx| {
                // The strip has now laid out and clamped its offset. Account
                // for the space the buttons themselves occupy, so they also
                // disappear when the tabs would fit without them.
                let width: Pixels = bounds.iter().map(|b| b.size.width).sum();
                let max = scroll.max_offset().x;
                let offset = scroll.offset().x;
                let overflow = max > width + px(1.);
                let next = (
                    overflow && offset < px(0.),
                    overflow && max + offset > px(1.),
                );
                if next != (left, right) {
                    let owner = owner.clone();
                    cx.defer(move |cx| {
                        let _ = owner.update(cx, |s, cx| {
                            if !left && !right && (next.0 || next.1) {
                                // Keep the active tab in view as the strip narrows.
                                s.reveal_tab(s.layout.active);
                            }
                            s.tab_arrows = next;
                            cx.notify();
                        });
                    });
                }
            })
            // Keep both controls in place at either end. Otherwise a second
            // click can land on the opposite arrow or shrink the viewport.
            .when(left || right, |el| {
                el.child(
                    tool(
                        "previous",
                        "chevron-left",
                        self.tr("向左滚动", "Scroll Left"),
                    )
                    .size(px(28.))
                    .disabled(!left)
                    .on_click(cx.listener(|s, _, _, cx| s.scroll_tabs(false, cx))),
                )
                .child(
                    tool("next", "chevron-right", self.tr("向右滚动", "Scroll Right"))
                        .size(px(28.))
                        .disabled(!right)
                        .on_click(cx.listener(|s, _, _, cx| s.scroll_tabs(true, cx))),
                )
            });
        h_flex()
            .h(STRIP_HEIGHT)
            .w_full()
            .pt(px(5.))
            .px(px(6.))
            .gap(px(4.))
            .flex_shrink_0()
            .bg(p.strip)
            .text_size(px(13.))
            .child(strip)
            .child(
                action_tool("add", "plus", self.tr("新建", "New"), &New)
                    .on_click(cx.listener(|s, _, w, cx| s.new_tab(w, cx))),
            )
            .child(
                div()
                    .id("empty-tab-strip")
                    .flex_1()
                    .h_full()
                    .on_click(cx.listener(|s, ev: &ClickEvent, w, cx| {
                        if ev.click_count() == 2 {
                            s.new_tab(w, cx);
                        }
                    })),
            )
            .child(arrows)
            .when(show_picker, |el| {
                el.child(
                    action_tool(
                        "tab-switcher",
                        "chevron-down",
                        self.tr("切换标签", "Switch Tab"),
                        &SwitchTab,
                    )
                    .when(show_count, |b| {
                        b.w(px(picker_width)).px_1().gap_1().child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.sub)
                                .child(self.tabs.len().to_string()),
                        )
                    })
                    .on_click(cx.listener(|s, _, w, cx| s.show_navigator(w, cx))),
                )
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::Rc;
    use crate::ui_tests::Fixture;
    use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn cursor_steps_across_same_named_tabs_reuse_all_caption_widths(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "0123456789abcdef".repeat(3).as_str());
        cx.simulate_window_resize(app.window.into(), size(px(800.), px(600.)));
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.layout.locale = "en-US".into();
                for _ in 1..32 {
                    s.new_tab(w, cx);
                }
                for (i, t) in s.tabs.iter_mut().enumerate() {
                    t.doc.path = Some(app._home.path().join(format!("{i}/log.txt")));
                }
                s.activate(0, w, cx);
            });
        })
        .unwrap();
        app.render(cx);
        let counts = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let cache = &app.view.read(cx).tab_captions;
                (
                    cache.strip_renders.get(),
                    cache.status_renders.get(),
                    cache.measurements.get(),
                )
            })
        };
        let before = counts(cx);
        for _ in 0..32 {
            app.key(cx, "right");
        }
        let after = counts(cx);
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert_eq!(s.tabs[0].editor.read(cx).cursor(), 32);
        });
        assert!(after.1 > before.1);
        assert_eq!(after.2, before.2);
        eprintln!(
            "32 cursor steps with forced refresh: strip {}, status {}, captions measured {}",
            after.0 - before.0,
            after.1 - before.1,
            after.2 - before.2
        );
        // Kit's render_frame explicitly calls Window::refresh, which
        // disables GPUI subtree reuse. Also exercise ordinary draws.
        for _ in 0..32 {
            cx.simulate_keystrokes(app.window.into(), "left");
            cx.update_window(app.window.into(), |_, w, cx| w.draw(cx).clear(cx))
                .unwrap();
        }
        let normal = counts(cx);
        eprintln!(
            "32 cursor steps with ordinary draws: strip {}, status {}, captions measured {}",
            normal.0 - after.0,
            normal.1 - after.1,
            normal.2 - after.2
        );
        assert_eq!(normal.2, after.2);
        assert!(normal.1 - after.1 >= 32);
        cx.update_window(app.window.into(), |_, w, cx| {
            let s = app.view.read(cx);
            assert_eq!(s.tabs[0].editor.read(cx).cursor(), 0);
            assert!(
                w.find("status-position")
                    .label()
                    .unwrap()
                    .contains("Ln 1, Col 1")
            );
            if !w.is_a11y_active() {
                assert!(normal.0 - after.0 < 8, "strip rebuilt on cursor motion");
            }
            w.click("next", cx);
        })
        .unwrap();
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                assert!(s.tab_scroll.offset().x < px(0.));
                s.activate(0, w, cx);
            });
        })
        .unwrap();
        cx.update_window(app.window.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        cx.update(|cx| assert_eq!(app.view.read(cx).tab_scroll.offset().x, px(0.)));
    }

    #[gpui_kit::test]
    fn cached_strip_updates_badges_and_locale_on_the_next_draw(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "abcd");
        let id = cx
            .update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    s.layout.locale = "en-US".into();
                    for _ in 1..8 {
                        s.new_tab(w, cx);
                    }
                    s.activate(0, w, cx);
                    s.tabs[0].id
                })
            })
            .unwrap();
        app.render(cx);
        for change in 0..3 {
            cx.simulate_keystrokes(app.window.into(), "right");
            cx.update_window(app.window.into(), |_, w, cx| {
                w.draw(cx).clear(cx);
                app.view.update(cx, |s, _| match change {
                    0 => s.tabs[0].tools.pinned = true,
                    1 => s.tabs[0].dirty = false,
                    _ => s.layout.locale = "zh-CN".into(),
                });
                w.draw(cx).clear(cx);
                let tab = w.find(("tab", id));
                let label = tab.label().unwrap();
                assert!(label.contains(if change == 2 { "已固定" } else { "Pinned" }));
                assert_eq!(label.contains("Modified"), change == 0);
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn caption_measurements_follow_names_order_and_scale_but_not_edits(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "notes");
        app.shortcut(cx, "n");
        let cached = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let cache = &app.view.read(cx).tab_captions;
                cache.snapshot.borrow().as_ref().unwrap().entries.clone()
            })
        };
        let initial = cached(cx);
        app.input(cx, "文");
        app.key(cx, "left");
        app.key(cx, "ctrl-tab");
        cx.simulate_window_resize(app.window.into(), size(px(540.), px(400.)));
        app.render(cx);
        assert!(Rc::ptr_eq(&initial, &cached(cx)));

        cx.update(|cx| {
            app.view.update(cx, |s, cx| {
                s.tabs[0].scratch.as_mut().unwrap().name = "草稿".into();
                cx.notify();
            });
        });
        app.render(cx);
        assert_eq!(cached(cx)[0].name.as_ref(), "草稿");
        cx.update(|cx| {
            app.view.update(cx, |s, cx| {
                s.tabs[0].doc.path = Some(app._home.path().join("a/log.txt"));
                s.tabs[1].doc.path = Some(app._home.path().join("b/log.txt"));
                cx.notify();
            });
        });
        app.render(cx);
        let duplicate = cached(cx);
        assert_eq!(duplicate[0].folder.as_deref(), Some("a"));
        assert_eq!(duplicate[1].folder.as_deref(), Some("b"));
        cx.update(|cx| {
            app.view.update(cx, |s, cx| {
                s.reorder_tab(duplicate[0].id, duplicate[1].id, cx);
            });
        });
        app.render(cx);
        let reordered = cached(cx);
        assert_eq!(reordered[0].folder.as_deref(), Some("b"));
        cx.update_window(app.window.into(), |_, w, _| {
            w.set_scale_factor(w.scale_factor() + 0.5);
        })
        .unwrap();
        app.render(cx);
        assert!(!Rc::ptr_eq(&reordered, &cached(cx)));
    }
}
