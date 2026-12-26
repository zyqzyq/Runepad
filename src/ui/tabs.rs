//! Keep a real layout slot for every tab. Build the interactive subtree only
//! after GPUI has applied the actual scroll offset for this frame.
use super::*;
use component::Disableable;

const NAME_LIMIT: f32 = 186.;
const FOLDER_LIMIT: f32 = 104.;

struct Caption {
    name: String,
    folder: Option<String>,
    slot: Pixels,
}

impl Caption {
    fn measure(tab: &Tab, duplicate: bool, limit: Pixels, font: &Font, w: &Window) -> Self {
        let name = tab.name();
        let folder = duplicate
            .then(|| tab.doc.path.as_deref()?.parent()?.file_name())
            .flatten()
            .map(|n| n.to_string_lossy().into_owned());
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
        let mut slot = px(66.) + width(&name, 13., NAME_LIMIT);
        if let Some(folder) = &folder {
            slot += px(6.) + width(folder, 12., FOLDER_LIMIT);
        }
        Self {
            name,
            folder,
            slot: slot.clamp(px(92.), limit),
        }
    }
}

impl Workspace {
    fn tab_button(&self, i: usize, caption: Caption, p: Palette, cx: &mut Cx) -> AnyElement {
        let tab = &self.tabs[i];
        let Caption { name, folder, slot } = caption;
        let active = i == self.layout.active;
        let id = tab.id;
        let path = tab.doc.path.as_deref().unwrap_or(Path::new(""));
        let label = if folder.is_some() {
            menus::display_path(path)
        } else {
            name.clone()
        };
        let close_label = format!("{} {}", self.tr("关闭", "Close"), label);
        let label = if tab.tools.pinned {
            format!("{} · {}", label, self.tr("已固定", "Pinned"))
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
                format!("{} · {}", label, self.tr("未保存", "Modified"))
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
                cx.listener(move |s, _, w, cx| s.close_many(vec![id], w, cx)),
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
                        .max_w(((slot - px(72.)) * 0.4).min(px(FOLDER_LIMIT)))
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
                        s.close_many(vec![id], w, cx)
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

    pub(super) fn tabs(
        &self,
        width: Pixels,
        p: Palette,
        w: &Window,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let duplicates = duplicate_names(&self.tabs);
        let mut font = ui_font(cx.theme().font_family.clone());
        font.weight = FontWeight::SEMIBOLD;
        let current = &self.tabs[self.layout.active];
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
        let clip = self.tabs.len() > 6
            && current.editor.focus_handle(cx).is_focused(w)
            && (!current.placeholder() || current.awaiting_restore())
            && !current.commands.tab_moves_focus()
            && !cx.has_active_drag()
            && !w.is_a11y_active();
        let strip = h_flex()
            .id("tabs")
            .role(Role::TabList)
            .aria_label(self.tr("打开的文档", "Open documents"))
            .track_scroll(&self.tab_scroll)
            .overflow_x_scroll()
            .h_full()
            .min_w_0()
            .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                let duplicate = !duplicates.is_empty()
                    && tab
                        .doc
                        .path
                        .as_deref()
                        .and_then(Path::file_name)
                        .is_some_and(|name| duplicates.contains(name));
                let caption = Caption::measure(tab, duplicate, limit, &font, w);
                if !clip {
                    return self.tab_button(i, caption, p, cx);
                }
                let slot = caption.slot;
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
                                Some(s.tab_button(i, caption, p, cx))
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
                                s.tab_scroll.scroll_to_item(s.layout.active);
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
            .h(px(39.))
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
