use super::*;
use component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex, input,
    text::TextView,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use ui::{Palette, icon, tool};

impl SideBySide {
    pub(super) fn folder_hints(&self) -> (Option<String>, Option<String>) {
        // compare_with captures the active (right) source first. Work from
        // those snapshots even if a tab was later saved under another name.
        let [right, left] = self.sources.as_slice() else {
            return (None, None);
        };
        let (Some(left), Some(right)) = (left.path.as_deref(), right.path.as_deref()) else {
            return (None, None);
        };
        let mut hints = ui::path_hints([left, right]);
        (hints.remove(left), hints.remove(right))
    }
}

fn label(id: &'static str, value: &str, hint: Option<String>) -> impl IntoElement {
    let title = value.to_owned();
    let path = Path::new(value);
    let folder = hint.or_else(|| match id {
        "preview-path" | "diff-left" | "diff-right" => {
            Some(path.parent()?.file_name()?.to_string_lossy().into_owned())
        }
        _ => None,
    });
    let display = if folder.is_some()
        && let Some(name) = path.file_name()
    {
        name.to_string_lossy().into_owned()
    } else {
        value.to_owned()
    };
    h_flex()
        .id(id)
        .test_support()
        .aria_label(title.clone())
        .min_w_0()
        .flex_1()
        .child(div().min_w_0().truncate().child(display))
        .when_some(folder, |el, folder| {
            el.gap_1()
                .child("·")
                .child(div().min_w_0().truncate().child(folder))
        })
        .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
}

fn cell(
    side: &'static str,
    index: usize,
    p: Palette,
    value: &str,
    cell: Option<&compare::Cell>,
    tint: Option<Hsla>,
    numbers: bool,
) -> AnyElement {
    let mut el = h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .px_1()
        .gap_1()
        .overflow_hidden()
        .border_r_1()
        .border_color(p.rule);
    let Some(cell) = cell else {
        return el.bg(p.chrome).into_any_element();
    };
    if let Some(color) = tint {
        el = el.bg(color.opacity(0.16));
    }
    let span = &value[cell.span.clone()];
    let mut line = span.trim_end_matches(['\n', '\r']).to_owned();
    if tint.is_some() && span.ends_with('\n') {
        line.push('↵');
    }
    el.when(numbers, |el| {
        el.child(
            div()
                .w(px(40.))
                .text_right()
                .text_size(px(11.))
                .text_color(p.sub)
                .child(cell.number.map(|n| n.to_string()).unwrap_or_default()),
        )
    })
    .child(
        div()
            .id((side, index))
            .min_w_0()
            .flex_1()
            .overflow_x_scroll()
            .whitespace_nowrap()
            .child(line),
    )
    .into_any_element()
}

impl Workspace {
    pub(crate) fn render_preview(
        &self,
        viewport: Size<Pixels>,
        p: Palette,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let width = self.previewer.width(viewport);
        let Some(content) = self.previewer.content.as_ref() else {
            return div().into_any_element();
        };
        let (title, glyph) = match content {
            Content::Choose(_) => (self.tr("选择要对比的标签", "Compare with tab"), "file-diff"),
            Content::Diff(_) => (self.tr("对比快照", "Compare snapshots"), "file-diff"),
            Content::Markdown { .. } => (self.tr("Markdown 预览", "Markdown preview"), "book-open"),
            Content::Browser(b) if b.following => {
                (self.tr("跟踪日志", "Follow log"), "arrow-down-to-line")
            }
            Content::Browser(_) => (self.tr("只读查看", "Read-only file"), "eye"),
            _ => (self.tr("只读预览", "Preview"), "eye"),
        };
        let header = h_flex()
            .h(px(39.))
            .px_2()
            .gap_2()
            .flex_shrink_0()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.rule)
            .child(icon(glyph).text_color(p.accent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when_some(
                match content {
                    Content::Browser(b) => Some(b),
                    _ => None,
                },
                |el, b| {
                    let open = b.find.is_some();
                    el.child(
                        tool(
                            "file-find",
                            "search",
                            if open {
                                self.tr("关闭全文查找", "Close file search")
                            } else {
                                self.tr("查找整个文件", "Search entire file")
                            },
                        )
                        .when(open, |button| button.bg(p.selected).text_color(p.accent))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if open {
                                s.hide_file_find(w, cx);
                            } else {
                                s.show_file_find(w, cx);
                            }
                        })),
                    )
                },
            )
            .child(
                tool("preview-close", "x", self.tr("关闭预览", "Close preview")).on_click(
                    cx.listener(|s, _, w, cx| {
                        if !s.composing(cx) {
                            s.previewer.reset(None);
                            s.focus_before_open(w, cx);
                            cx.notify();
                        }
                    }),
                ),
            );
        let panel = v_flex()
            .id("preview-pane")
            .test_support()
            .aria_label(title)
            .w(width)
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .overflow_hidden()
            .bg(p.paper)
            .text_color(p.ink)
            .text_size(px(13.))
            .border_l_1()
            .border_color(p.rule)
            .child(header);
        let hint = |text: String| div().p_3().text_color(p.sub).child(text).into_any_element();
        let busy = || hint(self.tr("正在读取…", "Loading…").into());
        let body = match content {
            Content::Choose(from) => {
                let source_id = from.id;
                if self.tabs.len() < 2 {
                    hint(
                        self.tr(
                            "请再打开一个文件或新建一个草稿",
                            "Open a second file or draft first",
                        )
                        .into(),
                    )
                } else {
                    let hints = self.tab_hints();
                    v_flex()
                        .id("compare-targets")
                        .overflow_y_scroll()
                        .p_1()
                        .children(self.tabs.iter().filter(|t| t.id != source_id).map(|tab| {
                            let id = tab.id;
                            let full = tab.display_location();
                            let tip = full.clone();
                            let context = tab
                                .doc
                                .path
                                .as_deref()
                                .and_then(|path| hints.get(path))
                                .unwrap_or(&full)
                                .clone();
                            v_flex()
                                .id(("compare-choice", id))
                                .test_support()
                                .role(Role::Button)
                                .aria_label(full)
                                .tab_stop(true)
                                .focusable()
                                .cursor_pointer()
                                .p_2()
                                .rounded_md()
                                .flex_shrink_0()
                                .hover(move |e| e.bg(p.hover))
                                .focus_visible(move |e| e.bg(p.selected))
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                .child(div().truncate().child(tab.name()))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(p.sub)
                                        .child(context),
                                )
                                .on_click(cx.listener(move |s, _, _, cx| s.compare_tab(id, cx)))
                        }))
                        .into_any_element()
                }
            }
            Content::Diff(diff) => self.diff_view(diff, width, p, cx),
            Content::Loading => busy(),
            Content::Error(error) => hint(error.clone()),
            Content::Markdown { limited: true, .. } => hint(
                self.tr("达到 1 MiB 时暂停预览", "Preview paused at 1 MiB")
                    .into(),
            ),
            Content::Markdown {
                source: Some(source),
                text: Some(text),
                ..
            } => {
                // No local paths, data URLs or external resources are opened.
                // A fixed embedded symbol stands in for every document image.
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .gap_2()
                    .child(
                        TextView::markdown(("markdown-preview", source.id), text.clone())
                            .scrollable(true)
                            .selectable(true)
                            .min_h_0()
                            .flex_1()
                            .w_full()
                            .image_source(|_| "icons/image.svg".into())
                            .link(|_, _| None)
                            .on_link_click(|_, _, _, _| {}),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.sub)
                            .child(self.tr("未加载图片，链接已停用", "Images and links disabled")),
                    )
                    .into_any_element()
            }
            Content::Markdown { .. } => busy(),
            Content::Browser(browser) => self.file_view(browser, width, viewport.height, p, cx),
        };
        panel.child(body).into_any_element()
    }

    fn diff_view(&self, diff: &SideBySide, width: Pixels, p: Palette, cx: &mut Cx) -> AnyElement {
        let (left, right) = diff.folder_hints();
        let count = diff.model.hunks.len();
        let changed = diff.sources.iter().any(|k| !k.current(self));
        let indicator = if changed && count == 0 {
            self.tr("请重新比较", "Compare again").to_owned()
        } else if count == 0 {
            self.tr("内容相同", "Identical").to_owned()
        } else {
            format!("{} / {count}", diff.selected + 1)
        };
        let mut panel = v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .gap_1()
                    .px_1()
                    .h(px(32.))
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.accent)
                            .child(indicator),
                    )
                    .child(
                        tool(
                            "prev-hunk",
                            "chevron-up",
                            self.tr("上一处差异", "Previous change"),
                        )
                        .disabled(count == 0)
                        .on_click(cx.listener(|s, _, _, cx| s.move_hunk(false, cx))),
                    )
                    .child(
                        tool(
                            "next-hunk",
                            "chevron-down",
                            self.tr("下一处差异", "Next change"),
                        )
                        .disabled(count == 0)
                        .on_click(cx.listener(|s, _, _, cx| s.move_hunk(true, cx))),
                    ),
            )
            .when(changed, |el| {
                el.child(
                    div()
                        .p_1()
                        .bg(p.selected)
                        .text_color(p.accent)
                        .child(self.tr(
                            "原文已更改，当前显示旧快照",
                            "Source changed. Showing previous snapshot.",
                        )),
                )
            })
            .child(
                h_flex()
                    .px_2()
                    .h(px(28.))
                    .gap_2()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(p.sub)
                    .bg(p.strip)
                    .child(label("diff-left", &diff.left, left))
                    .child(label("diff-right", &diff.right, right)),
            );
        let model = diff.model.clone();
        let font = self.editor_font.clone();
        let selected = model.hunks.get(diff.selected).copied();
        let numbers = width >= px(440.);
        if !model.rows.is_empty() {
            panel = panel.child(
                uniform_list("diff-rows", model.rows.len(), move |range, _, _| {
                    range
                        .filter_map(|i| {
                            let row = model.rows.get(i)?;
                            Some(
                                h_flex()
                                    .w_full()
                                    .h(px(24.))
                                    .text_size(px(12.))
                                    .font(ui_font(font.clone()))
                                    .when(selected == Some(i), |el| {
                                        el.border_t_2().border_color(p.accent)
                                    })
                                    .child(cell(
                                        "before",
                                        i,
                                        p,
                                        &model.old,
                                        row.left.as_ref(),
                                        row.changed.then(|| rgb(0xde5064).into()),
                                        numbers,
                                    ))
                                    .child(cell(
                                        "after",
                                        i,
                                        p,
                                        &model.new,
                                        row.right.as_ref(),
                                        row.changed.then(|| rgb(0x27ae85).into()),
                                        numbers,
                                    )),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .track_scroll(&self.previewer.scroll)
                .flex_1()
                .w_full(),
            );
        }
        panel.into_any_element()
    }

    fn file_view(
        &self,
        browser: &Browser,
        width: Pixels,
        height: Pixels,
        p: Palette,
        cx: &mut Cx,
    ) -> AnyElement {
        let path = browser.path.clone();
        let mut panel = v_flex()
            .flex_1()
            .min_h_0()
            .id("file-browser")
            .track_focus(&browser.focus)
            .key_context("ReadOnlyBrowser")
            .on_key_down(cx.listener(|s, event, w, cx| s.log_key(event, w, cx)))
            .capture_action(cx.listener(|s, _: &input::Search, w, cx| {
                cx.stop_propagation();
                s.show_file_find(w, cx);
            }))
            .capture_action(cx.listener(|s, _: &input::Escape, w, cx| {
                cx.stop_propagation();
                if s.composing(cx) {
                    return;
                }
                if let Some(Content::Browser(b)) = &s.previewer.content {
                    if b.find.is_some() {
                        s.hide_file_find(w, cx);
                    } else if !b.selection.rows.is_empty() {
                        s.clear_log_selection(cx);
                    } else if b.filter.is_some() {
                        s.toggle_log_filter(w, cx);
                    } else {
                        s.focus_before_open(w, cx);
                    }
                }
            }))
            .on_action(cx.listener(|s, _: &ui::FindNext, w, cx| s.step_file_hit(true, w, cx)))
            .on_action(cx.listener(|s, _: &ui::FindPrevious, w, cx| s.step_file_hit(false, w, cx)))
            .child(
                h_flex()
                    .px_2()
                    .h(px(28.))
                    .gap_2()
                    .flex_shrink_0()
                    .bg(p.strip)
                    .text_size(px(12.))
                    .text_color(p.sub)
                    .child(label("preview-path", &menus::display_path(&path), None))
                    .when(browser.following && browser.find.is_none(), |row| {
                        let active = browser.filter.is_some();
                        let hint =
                            self.tr("筛选日志，继续实时跟踪", "Filter the log while following");
                        row.child(
                            Button::new("tail-filter")
                                .small()
                                .compact()
                                .ghost()
                                .label(self.tr("筛选", "Filter"))
                                .tooltip(hint)
                                .accessibility_label(hint)
                                .selected(active)
                                .toggled(active)
                                .when(active, |button| button.bg(p.selected).text_color(p.accent))
                                .on_click(cx.listener(|s, _, w, cx| s.toggle_log_filter(w, cx))),
                        )
                    }),
            );
        if let Some(error) = &browser.error {
            let retry = path.clone();
            let following = browser.following;
            panel = panel.child(
                h_flex()
                    .px_1()
                    .gap_1()
                    .child(label("preview-error", error, None))
                    .child(
                        tool("retry-page", "refresh-cw", self.tr("重新读取", "Retry")).on_click(
                            cx.listener(move |s, _, _, cx| {
                                let location = if following {
                                    pages::Location::End
                                } else {
                                    pages::Location::Offset(0)
                                };
                                s.browse_file(retry.clone(), location, following, cx);
                            }),
                        ),
                    ),
            );
        }
        if let Some(f) = &browser.find {
            panel = panel.child(self.file_find_view(f, width, height, p, cx));
        } else if let Some(f) = &browser.filter {
            panel = panel.child(self.log_filter_controls(browser, f, p, cx));
        }
        let Some(page) = &browser.page else {
            if browser.error.is_none() {
                panel = panel.child(div().p_2().child(self.tr("正在读取…", "Loading…")));
            }
            return panel.into_any_element();
        };
        // Seeking by size keeps multi-gigabyte logs practical without
        // building a line index or reading the skipped pages.
        if browser.find.is_none() && browser.filter.is_none() && page.stamp.len > pages::BLOCK {
            let track = std::rc::Rc::new(std::cell::Cell::new(None));
            let measured = track.clone();
            let len = page.stamp.len;
            let completed = page.end as f32 / len as f32;
            let pick = path.clone();
            let help = self.tr("点击按文件大小跳转", "Click to seek by file position");
            panel = panel.child(
                div()
                    .w_full()
                    .h(px(16.))
                    .py_1()
                    .px_2()
                    .flex_shrink_0()
                    .on_children_prepainted(move |bounds, _, _| {
                        measured.set(bounds.first().copied())
                    })
                    .id("page-seek")
                    .cursor_pointer()
                    .aria_label(help)
                    .tooltip(move |w, cx| Tooltip::new(help).build(w, cx))
                    .child(
                        div()
                            .w_full()
                            .h_full()
                            .rounded_sm()
                            .overflow_hidden()
                            .bg(p.rule)
                            .child(div().h_full().w(relative(completed)).bg(p.accent)),
                    )
                    .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                        if let Some(bounds) = track.get()
                            && bounds.size.width > px(0.)
                        {
                            let f = f32::from(event.position().x - bounds.origin.x)
                                / f32::from(bounds.size.width);
                            let offset = (f.clamp(0., 1.) as f64 * len as f64) as u64;
                            s.browse_file(pick.clone(), pages::Location::Offset(offset), false, cx);
                        }
                    })),
            );
        }
        let prev = page.previous();
        let next = page.next();
        let total = page.stamp.len;
        let narrow = width < px(212.);
        let playing = browser.following && !browser.paused;
        let following = browser.following;
        let mut nav = h_flex().px_1().h(px(33.)).gap_1().flex_shrink_0();
        for (id, glyph, hint, offset, disabled, optional) in [
            (
                "file-start",
                "chevrons-left",
                self.tr("首页", "First page"),
                0,
                page.nominal == 0,
                true,
            ),
            (
                "file-prev",
                "chevron-left",
                self.tr("上一页", "Previous page"),
                prev,
                page.nominal == 0,
                false,
            ),
            (
                "file-next",
                "chevron-right",
                self.tr("下一页", "Next page"),
                next,
                next >= total || page.end >= total,
                false,
            ),
            (
                "file-end",
                "chevrons-right",
                self.tr("末页", "Last page"),
                total.saturating_sub(1),
                page.end >= total,
                true,
            ),
        ] {
            if narrow && optional {
                continue;
            }
            let path = path.clone();
            nav = nav.child(
                tool(id, glyph, hint)
                    .disabled(disabled)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.browse_file(path.clone(), pages::Location::Offset(offset), false, cx);
                    })),
            );
        }
        let (glyph, hint) = if playing {
            ("pause", self.tr("暂停跟踪", "Pause following"))
        } else {
            ("play", self.tr("跳到末尾并跟踪", "Follow from end"))
        };
        let clip = page.clone();
        let filtered = browser.filter_view().cloned();
        let copy = if browser.filter.is_some() {
            self.tr(
                "复制当前页筛选后显示的行",
                "Copy visible lines after filtering this page",
            )
        } else {
            self.tr("复制当前页", "Copy page")
        };
        nav = nav
            .child(
                tool("follow", glyph, hint).on_click(cx.listener(move |s, _, _, cx| {
                    if following {
                        s.previewer.pause(playing);
                        cx.notify();
                    } else {
                        s.browse_file(path.clone(), pages::Location::End, true, cx);
                    }
                })),
            )
            .child(
                tool("copy-page", "copy", copy)
                    .disabled(
                        browser.filter.is_some()
                            && filtered
                                .as_ref()
                                .is_none_or(|index| index.visible.is_empty()),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let Some(Content::Browser(b)) = &s.previewer.content else {
                            return;
                        };
                        // A rule edit or page swap may arrive after this button
                        // was painted. Never fall back to copying hidden lines.
                        if !b.displays(&clip, filtered.as_ref()) {
                            return;
                        }
                        let text = filtered
                            .as_ref()
                            .map_or_else(|| clip.text.clone(), |index| index.visible_text());
                        cx.write_to_clipboard(ClipboardItem::new_string(text))
                    })),
            );
        let status = if let Some(latest) = browser.pending.as_ref().filter(|_| browser.paused) {
            match browser.additions {
                Some((lines, lower)) => {
                    let more = if lower { "+" } else { "" };
                    let matches = browser.added_matches().map_or_else(String::new, |hits| {
                        let clipped = latest.start == page.end
                            && !page.text.is_empty()
                            && !page.text.ends_with('\n');
                        let more = if lower || clipped { "+" } else { "" };
                        format!("+{hits}{more} {} · ", self.tr("命中", "hits"))
                    });
                    format!(
                        "{matches}+{lines}{more} {} · +{} B",
                        self.tr("行", "lines"),
                        latest.stamp.len - total
                    )
                }
                None => self
                    .tr(
                        "文件已被改写，继续跟踪以更新",
                        "File changed. Resume to update.",
                    )
                    .into(),
            }
        } else if browser.paused {
            self.tr("跟踪已暂停", "Following paused").into()
        } else {
            format!("{}–{} / {total} B", page.start, page.end)
        };
        if browser.find.is_none() {
            panel = panel.child(nav).child(
                h_flex()
                    .h(px(24.))
                    .px_2()
                    .text_size(px(11.))
                    .text_color(p.sub)
                    .child(label("file-offset", &status, None)),
            );
        }
        if page.rows.is_empty() {
            return panel
                .child(div().p_2().child(self.tr("文件为空", "Empty file")))
                .into_any_element();
        }
        let filter = if browser.find.is_none() && browser.filter.is_some() {
            let Some(view) = browser.filter_view() else {
                return panel.into_any_element();
            };
            if view.visible.is_empty() {
                return panel
                    .child(
                        div()
                            .p_2()
                            .child(self.tr("末页暂无匹配行", "No matches on this tail page")),
                    )
                    .into_any_element();
            }
            Some(view.clone())
        } else {
            None
        };
        let count = filter
            .as_ref()
            .map_or(page.rows.len(), |view| view.visible.len());
        let selected = browser.selection.rows.clone();
        let can_select = browser.find.is_none();
        if !selected.is_empty() {
            panel = panel.child(self.log_selection_controls(selected.len(), p, cx));
        }
        let font = self.editor_font.clone();
        let chunk = page.clone();
        let active = browser.find.as_ref().and_then(|f| f.highlight.clone());
        let focus = browser.focus.clone();
        let weak = cx.weak_entity();
        panel
            .child(
                uniform_list("page-rows", count, move |range, _, _| {
                    range
                        .filter_map(|i| {
                            let index = match &filter {
                                Some(view) => *view.visible.get(i)?,
                                None => i,
                            };
                            let row = chunk.rows.get(index)?;
                            let line = &chunk.text[row.clone()];
                            let offset = chunk.start + row.start as u64;
                            let span = active.as_ref().and_then(|hit| {
                                let start = hit.start.saturating_sub(offset);
                                let end = hit.end.saturating_sub(offset).min(line.len() as u64);
                                (start < end).then_some(start as usize..end as usize)
                            });
                            let color = if filter.is_some() {
                                p.ink
                            } else if line.contains("ERROR") {
                                Hsla::from(rgb(0xdc5361))
                            } else if line.contains("WARN") {
                                p.folder
                            } else {
                                p.ink
                            };
                            let highlight = span.is_some()
                                || tail::Selection::selected(&selected, &chunk, index);
                            let styled = if let Some(filter) = &filter {
                                filter.styled(line, offset, p)
                            } else {
                                super::find::marked(line, span, p)
                            };
                            Some(
                                div()
                                    .id(("page-line", i))
                                    .test_support()
                                    .h(px(23.))
                                    .px_2()
                                    .w_full()
                                    .font(ui_font(font.clone()))
                                    .text_size(px(12.))
                                    .text_color(color)
                                    .whitespace_nowrap()
                                    .overflow_x_scroll()
                                    .when(highlight, |el| el.bg(p.selected))
                                    .when(can_select, |el| {
                                        let weak = weak.clone();
                                        let page = chunk.clone();
                                        let filter = filter.clone();
                                        el.cursor_pointer()
                                            .role(Role::ListBoxOption)
                                            .aria_selected(highlight)
                                            .on_click(move |event, _, cx| {
                                                let _ = weak.update(cx, |s, cx| {
                                                    s.select_log_line(
                                                        &page,
                                                        filter.as_ref(),
                                                        i,
                                                        event.modifiers().shift,
                                                        cx,
                                                    );
                                                });
                                            })
                                    })
                                    .child(styled),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .track_scroll(&self.previewer.scroll)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, _, w, cx| {
                        if !s.composing(cx) {
                            focus.focus(w, cx);
                        }
                    }),
                )
                .on_scroll(cx.listener(|s, event: &ScrollEvent, _, cx| {
                    if event.delta.pixel_delta(px(23.)).y > px(0.) {
                        s.previewer.pause(true);
                        cx.notify();
                    }
                }))
                .w_full()
                .flex_1(),
            )
            .into_any_element()
    }
}
