//! Search the disk snapshot independently of the editable tab. A query is
//! only run on explicit submission: typing must not repeatedly scan a big log.
use super::*;
use crate::explore::{query_field, query_value, query_view};
use component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{self, TextareaState},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use ui::{Palette, tool};

#[derive(Default)]
struct Scan {
    cancel: AtomicBool,
    total: AtomicU64,
    done: AtomicU64,
}

pub(super) struct FileFind {
    pub input: Entity<TextareaState>,
    _changes: Subscription,
    query: Option<String>,
    sensitive: bool,
    scan: Arc<Scan>,
    task: Option<Task<()>>,
    repaint: Option<Task<()>>,
    export: Option<Task<()>>,
    preparing: Option<Task<()>>,
    prepared: Option<Result<String, String>>,
    pub results: Option<(pages::Stamp, Arc<search::Report>)>,
    pub selected: Option<usize>,
    scroll: UniformListScrollHandle,
    pub message: Option<String>,
    pub highlight: Option<std::ops::Range<u64>>,
}

impl FileFind {
    // Discard in-flight work, but keep the last complete batch usable.
    fn stop(&mut self) {
        self.scan.cancel.store(true, Ordering::Relaxed);
        self.scan = Arc::default();
        self.task = None;
        self.repaint = None;
        self.export = None;
        self.preparing = None;
        self.message = None;
    }

    fn reset(&mut self) {
        self.stop();
        self.prepared = None;
        self.results = None;
        self.selected = None;
        self.highlight = None;
    }

    pub fn scanning(&self) -> bool {
        self.repaint.is_some()
    }

    fn progress(&self) -> u64 {
        let len = self.scan.total.load(Ordering::Relaxed).max(1);
        self.scan.done.load(Ordering::Relaxed).saturating_mul(100) / len
    }

    fn ready(&self) -> bool {
        self.query.as_ref().is_some_and(|q| !q.is_empty())
    }
}

impl Drop for FileFind {
    fn drop(&mut self) {
        self.scan.cancel.store(true, Ordering::Relaxed);
    }
}

impl Previewer {
    fn file_find(&mut self) -> Option<&mut FileFind> {
        let Content::Browser(b) = self.content.as_mut()? else {
            return None;
        };
        b.find.as_deref_mut()
    }

    pub(crate) fn composing(&self, cx: &App) -> bool {
        matches!(&self.content, Some(Content::Browser(b)) if
            b.find.as_ref().is_some_and(|f| f.input.read(cx).is_composing())
            || b.filter.as_ref().is_some_and(|f| f.composing(cx)))
    }

    pub(crate) fn browser_focused(&self, w: &Window, cx: &App) -> bool {
        matches!(&self.content, Some(Content::Browser(b)) if b.focus.contains_focused(w, cx))
    }
}

impl Workspace {
    pub(crate) fn show_file_find(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.native_dialog
            || self.composing(cx)
            || self.explore.visible()
            || self.navigator.is_some()
        {
            return;
        }
        let hint = self.tr("查找全文 · 回车搜索", "Find in file · Enter to search");
        let Some(Content::Browser(b)) = &mut self.previewer.content else {
            return;
        };
        b.selection = tail::Selection::default();
        let f = b.find.get_or_insert_with(|| {
            let input = query_field(String::new(), hint, w, cx);
            let changes = cx.observe(&input, |s, input, cx| {
                let Some(f) = s.previewer.file_find() else {
                    return;
                };
                if f.input != input || input.read(cx).is_composing() {
                    return;
                }
                let value = query_value(input.read(cx), search::MAX_QUERY);
                if value.as_deref() != f.query.as_deref() {
                    f.reset();
                    f.query = value.map(|s| s.to_string());
                    cx.notify();
                }
            });
            Box::new(FileFind {
                input,
                _changes: changes,
                query: Some(String::new()),
                sensitive: false,
                scan: Arc::default(),
                task: None,
                repaint: None,
                export: None,
                preparing: None,
                prepared: None,
                results: None,
                selected: None,
                scroll: UniformListScrollHandle::new(),
                message: None,
                highlight: None,
            })
        });
        f.input.update(cx, |field, cx| {
            field.focus_handle(cx).focus(w, cx);
            field.select_all(w, cx);
        });
        cx.notify();
    }

    pub(super) fn hide_file_find(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.composing(cx)
            && let Some(Content::Browser(b)) = &mut self.previewer.content
        {
            b.find = None;
            b.focus.focus(w, cx);
            cx.notify();
        }
    }

    pub(super) fn toggle_file_case(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.composing(cx)
            && let Some(f) = self.previewer.file_find()
        {
            f.sensitive = !f.sensitive;
            f.reset();
            f.input.focus_handle(cx).focus(w, cx);
            cx.notify();
            self.scan_file(false, cx);
        }
    }

    pub(super) fn scan_file(&mut self, more: bool, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let stopped = self.tr("已停止", "Stopped");
        let reserved = self.tr("会话保留路径", "Reserved session path");
        let Some(Content::Browser(b)) = &mut self.previewer.content else {
            return;
        };
        let Some(f) = b.find.as_deref_mut() else {
            return;
        };
        if f.scanning() || f.export.is_some() {
            f.stop();
            f.message = Some(stopped.into());
            cx.notify();
            return;
        }
        let continuation = if more {
            let Some((stamp, report)) = &f.results else {
                return;
            };
            let Some(next) = report.next else { return };
            Some((*stamp, next))
        } else {
            None
        };
        let Some(page) = b.page.as_ref() else {
            return;
        };
        let Some(query) = f.query.clone().filter(|q| !q.is_empty()) else {
            return;
        };
        let visible = (page.stamp, page.nominal);
        // A result always belongs to a fixed file, never to an advancing tail.
        self.previewer.task = None;
        self.previewer.serial = self.previewer.serial.wrapping_add(1);
        b.filter = None;
        b.following = false;
        b.paused = false;
        b.pending = None;
        b.additions = None;
        b.error = None;
        if more {
            f.stop();
        } else {
            f.reset();
        }
        let scan = f.scan.clone();
        let path = b.path.clone();
        let sensitive = f.sensitive;
        let store = self.store.clone();
        let work = cx.background_spawn(async move {
            if store.is_internal(&path) {
                return Err(reserved.to_owned());
            }
            let stamp = match continuation {
                Some((stamp, _)) => stamp,
                None => pages::current_stamp(&path).map_err(|e| e.to_string())?,
            };
            scan.total.store(stamp.len, Ordering::Relaxed);
            let report = search::scan(
                &path,
                &query,
                sensitive,
                stamp,
                continuation.map(|(_, c)| c),
                &scan.cancel,
                &scan.done,
            )?;
            // With no jump to a hit, a rotated file would otherwise leave
            // the previous version on screen next to "No matches".
            let refreshed = if report.hits.is_empty() && stamp != visible.0 {
                Some(search::load_page(&path, stamp, visible.1)?)
            } else {
                None
            };
            Ok((stamp, report, refreshed))
        });
        let token = f.scan.clone();
        f.repaint = Some(cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                if weak.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
        f.task = Some(cx.spawn(async move |weak, cx| {
            let result = work.await;
            let _ = weak.update(cx, |s, cx| {
                let Some(Content::Browser(b)) = &mut s.previewer.content else {
                    return;
                };
                let Some(f) = b.find.as_deref_mut() else {
                    return;
                };
                if !Arc::ptr_eq(&token, &f.scan) || token.cancel.load(Ordering::Relaxed) {
                    return;
                }
                f.task = None;
                f.repaint = None;
                match result {
                    Err(e) => {
                        f.reset();
                        f.message = Some(e);
                    }
                    Ok((stamp, report, refreshed)) => {
                        if let Some(page) = refreshed {
                            b.page = Some(Arc::new(page));
                            s.previewer.scroll = UniformListScrollHandle::new();
                        }
                        let found = !report.hits.is_empty();
                        f.scroll = UniformListScrollHandle::new();
                        f.prepared = None;
                        f.results = Some((stamp, Arc::new(report)));
                        if found {
                            s.jump_file_hit(0, cx);
                            s.prepare_file_copy(cx);
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn step_file_hit(&mut self, next: bool, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let Some(f) = self.previewer.file_find() else {
            return self.show_file_find(w, cx);
        };
        if f.scanning() || f.export.is_some() {
            return;
        }
        let count = f.results.as_ref().map_or(0, |(_, r)| r.hits.len());
        // Arrow keys and F3 only navigate. A miss on a multi-GB log must
        // not cause a new disk scan on every keystroke.
        if count == 0 {
            return;
        }
        let i = f
            .selected
            .map_or(0, |i| (i + if next { 1 } else { count - 1 }) % count);
        self.jump_file_hit(i, cx);
    }

    pub(super) fn jump_file_hit(&mut self, i: usize, cx: &mut Cx) {
        let Some(Content::Browser(b)) = &mut self.previewer.content else {
            return;
        };
        let Some(f) = b.find.as_deref_mut() else {
            return;
        };
        if f.export.is_some() || f.scanning() {
            return;
        }
        let Some((stamp, report)) = &f.results else {
            return;
        };
        let Some(hit) = report.hits.get(i).cloned() else {
            return;
        };
        let stamp = *stamp;
        let path = b.path.clone();
        let token = f.scan.clone();
        f.selected = Some(i);
        f.message = None;
        f.highlight = None;
        f.scroll.scroll_to_item(i, ScrollStrategy::Center);
        let span = hit.bytes.clone();
        let work = cx.background_spawn(async move { search::jump(&path, stamp, &hit) });
        f.task = Some(cx.spawn(async move |weak, cx| {
            let result = work.await;
            let _ = weak.update(cx, |s, cx| {
                let Some(Content::Browser(b)) = &mut s.previewer.content else {
                    return;
                };
                let Some(f) = b.find.as_deref_mut() else {
                    return;
                };
                if !Arc::ptr_eq(&token, &f.scan)
                    || f.selected != Some(i)
                    || token.cancel.load(Ordering::Relaxed)
                {
                    return;
                }
                f.task = None;
                match result {
                    Ok((page, row)) => {
                        b.page = Some(Arc::new(page));
                        f.highlight = Some(span);
                        s.previewer
                            .scroll
                            .scroll_to_item_strict(row, ScrollStrategy::Center);
                    }
                    Err(error) => {
                        f.reset();
                        f.message = Some(error);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    // Prepare one bounded snapshot for this batch. Completion never writes
    // to the clipboard, even if a later copy happened in another application.
    fn prepare_file_copy(&mut self, cx: &mut Cx) {
        let reserved = self.tr("会话保留路径", "Reserved session path");
        let Some(Content::Browser(b)) = &mut self.previewer.content else {
            return;
        };
        let Some(f) = b.find.as_deref_mut() else {
            return;
        };
        let Some((stamp, report)) = f.results.clone().filter(|(_, r)| !r.hits.is_empty()) else {
            return;
        };
        let path = b.path.clone();
        let token = f.scan.clone();
        let scan = token.clone();
        let store = self.store.clone();
        let work = cx.background_spawn(async move {
            if store.is_internal(&path) {
                return Err(reserved.to_owned());
            }
            search::extract(&path, stamp, &report.hits, &scan.cancel)
        });
        f.preparing = Some(cx.spawn(async move |weak, cx| {
            let result = work.await;
            let _ = weak.update(cx, |s, cx| {
                if let Some(f) = s.previewer.file_find()
                    && Arc::ptr_eq(&f.scan, &token)
                    && !token.cancel.load(Ordering::Relaxed)
                {
                    f.preparing = None;
                    f.prepared = Some(result);
                    cx.notify();
                }
            });
        }));
    }

    fn extract_file_matches(&mut self, open: bool, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx)
            || self.native_dialog
            || w.has_active_dialog(cx)
            || self.navigator.is_some()
            || self.explore.visible()
        {
            return;
        }
        let copied = self.tr("已复制匹配行", "Matching lines copied");
        let reserved = self.tr("会话保留路径", "Reserved session path");
        let Some(Content::Browser(b)) = &mut self.previewer.content else {
            return;
        };
        let Some(f) = b.find.as_deref_mut() else {
            return;
        };
        let Some((stamp, report)) = f.results.clone() else {
            return;
        };
        if f.scanning() || f.export.is_some() || report.hits.is_empty() {
            return;
        }
        if !open {
            match &f.prepared {
                Some(Ok(text)) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    f.message = Some(copied.into());
                }
                // A failed or cancelled read can be retried for this same
                // snapshot. The next explicit click copies the prepared text.
                Some(Err(_)) | None if f.preparing.is_none() => {
                    f.message = None;
                    f.prepared = None;
                    self.prepare_file_copy(cx);
                }
                _ => return,
            }
            cx.notify();
            return;
        }
        // The export button disappears while busy. Anchor the request to
        // the input that stays mounted, so a later focus change wins.
        f.input.focus_handle(cx).focus(w, cx);
        let path = b.path.clone();
        let token = f.scan.clone();
        let scan = token.clone();
        let store = self.store.clone();
        self.cancel_location_request();
        let navigation = files::Navigation::capture(self, w, cx);
        let Some(f) = self.previewer.file_find() else {
            return;
        };
        let work = cx.background_spawn(async move {
            if store.is_internal(&path) {
                return Err(reserved.to_owned());
            }
            search::extract(&path, stamp, &report.hits, &scan.cancel).map(pages::draft_text)
        });
        f.message = None;
        f.export = Some(cx.spawn_in(w, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                let inactive = !navigation.current(s, w, cx)
                    || s.native_dialog
                    || w.has_active_dialog(cx)
                    || s.navigator.is_some()
                    || s.explore.visible();
                let stopped = s.tr("已停止提取", "Extraction stopped");
                let Some(f) = s.previewer.file_find() else {
                    return;
                };
                if !Arc::ptr_eq(&f.scan, &token) || token.cancel.load(Ordering::Relaxed) {
                    return;
                }
                f.export = None;
                if inactive {
                    f.message = Some(stopped.into());
                } else {
                    match result {
                        Ok(text) => {
                            s.append(Document::default(), text, true, None, w, cx);
                            s.activate(s.tabs.len() - 1, w, cx);
                        }
                        Err(error) => f.message = Some(error),
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn file_find_view(
        &self,
        f: &FileFind,
        width: Pixels,
        height: Pixels,
        p: Palette,
        cx: &mut Cx,
    ) -> AnyElement {
        let busy = f.scanning() || f.export.is_some();
        let case = self.tr("区分大小写", "Match case");
        let query = query_view(
            "file-find-input",
            &f.input,
            self.tr("在整个只读文件中查找", "Find in read-only file"),
            false,
            cx,
        );
        let submit = if f.export.is_some() {
            self.tr("停止提取", "Stop extraction")
        } else if busy {
            self.tr("停止查找", "Stop search")
        } else {
            self.tr("从文件开头查找", "Search from the beginning")
        };
        let controls = h_flex()
            .gap_1()
            .h(px(32.))
            .px_1()
            .w_full()
            .child(
                query
                    .capture_action(cx.listener(|s, a: &input::Enter, w, cx| {
                        cx.stop_propagation();
                        if s.previewer.file_find().is_some_and(|f| {
                            !f.scanning() && f.export.is_none() &&
                            f.results.as_ref().is_none_or(|(_, r)| r.hits.is_empty())
                        }) {
                            s.scan_file(false, cx);
                        } else {
                            s.step_file_hit(!a.shift, w, cx);
                        }
                    }))
                    .capture_action(cx.listener(|s, _: &input::MoveUp, w, cx| {
                        cx.stop_propagation();
                        s.step_file_hit(false, w, cx);
                    }))
                    .capture_action(cx.listener(|s, _: &input::MoveDown, w, cx| {
                        cx.stop_propagation();
                        s.step_file_hit(true, w, cx);
                    })),
            )
            .child(
                Button::new("file-find-case")
                    .small()
                    .compact()
                    .ghost()
                    .label("Aa")
                    .selected(f.sensitive)
                    .toggled(f.sensitive)
                    .accessibility_label(case)
                    .tooltip(case)
                    .when(f.sensitive, |el| el.bg(p.selected).text_color(p.accent))
                    .on_click(cx.listener(|s, _, w, cx| s.toggle_file_case(w, cx))),
            )
            .child(
                tool(
                    "file-find-run",
                    if busy { "square" } else { "search" },
                    submit,
                )
                .disabled(!f.ready() || !matches!(&self.previewer.content, Some(Content::Browser(b)) if b.page.is_some()))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if s.previewer
                        .file_find()
                        .is_some_and(|f| (f.scanning() || f.export.is_some()) == busy)
                    {
                        s.scan_file(false, cx);
                    }
                })),
            );
        let report = f.results.as_ref().map(|(_, r)| r);
        let count = report.map_or(0, |r| r.hits.len());
        let more = report.is_some_and(|r| r.next.is_some());
        let status = if f.query.is_none() {
            self.tr(
                "请输入不超过 8192 字节的单行关键词",
                "Enter a single line of up to 8192 bytes",
            )
            .to_owned()
        } else if let Some(error) = f.message.as_ref() {
            error.clone()
        } else if f.export.is_some() {
            self.tr("正在提取…", "Extracting…").to_owned()
        } else if busy {
            format!("{} {}%", self.tr("查找中", "Searching"), f.progress())
        } else if let Some(i) = f.selected {
            let suffix = if more { "+" } else { "" };
            let current = format!("{} / {count}{suffix}", i + 1);
            if let Some(Err(error)) = &f.prepared {
                format!("{current} · {error}")
            } else {
                current
            }
        } else if report.is_some() {
            self.tr("未找到匹配项", "No matches").to_owned()
        } else {
            self.tr("回车查找全文", "Enter to search the file")
                .to_owned()
        };
        let tip = status.clone();
        let tip_for_reader = status.clone();
        let summary = h_flex()
            .w_full()
            .px_1()
            .h(px(29.))
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.sub)
                    .text_size(px(12.))
                    .id("file-find-status")
                    .test_support()
                    .aria_label(status.clone())
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .child(status),
            )
            .when(count > 0 && !busy && width >= px(260.), |el| {
                el.child(
                    tool(
                        "file-find-prev",
                        "chevron-up",
                        self.tr("上一处匹配", "Previous match"),
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.step_file_hit(false, w, cx))),
                )
                .child(
                    tool(
                        "file-find-next",
                        "chevron-down",
                        self.tr("下一处匹配", "Next match"),
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.step_file_hit(true, w, cx))),
                )
            })
            .when(count > 0 && !busy, |el| {
                el.child(
                    tool(
                        "file-find-copy",
                        "copy",
                        if f.preparing.is_some() {
                            self.tr("正在准备匹配行…", "Preparing matching lines…")
                        } else if matches!(&f.prepared, Some(Err(_))) {
                            self.tr(
                                "重试准备匹配行，就绪后再点击复制",
                                "Retry preparing matching lines, then click again to copy",
                            )
                        } else if f.prepared.is_none() {
                            self.tr(
                                "准备本批匹配行以供复制",
                                "Prepare matching lines for copying",
                            )
                        } else {
                            self.tr(
                                "复制本批匹配行快照",
                                "Copy matching lines from this batch snapshot",
                            )
                        },
                    )
                    .disabled(f.preparing.is_some())
                    .on_click(cx.listener(|s, _, w, cx| s.extract_file_matches(false, w, cx))),
                )
                .child(
                    tool(
                        "file-find-new",
                        "plus",
                        self.tr(
                            "将本批匹配行提取到新标签",
                            "Open matching lines in a new tab",
                        ),
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.extract_file_matches(true, w, cx))),
                )
            })
            .when(more && !busy, |el| {
                el.child(
                    tool(
                        "file-find-more",
                        "chevrons-right",
                        self.tr("继续查找下一批", "Find next batch"),
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.scan_file(true, cx))),
                )
            });
        let mut body = v_flex()
            .flex_shrink_0()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.rule)
            .child(controls)
            .child(summary)
            .when(!busy, |el| {
                el.child(
                    component::live_region::LiveRegion::new("file-find-live", tip_for_reader)
                        .absolute()
                        .size_0()
                        .overflow_hidden(),
                )
            });
        if count > 0 && !f.scanning() {
            let weak = cx.weak_entity();
            let token = f.scan.clone();
            let max_height = ((height - px(285.)) * 0.4).clamp(px(25.), px(175.));
            body = body.child(
                uniform_list("file-find-hits", count, move |range, _, cx| {
                    weak.update(cx, |s, cx| {
                        let Some(f) = s
                            .previewer
                            .file_find()
                            .filter(|f| Arc::ptr_eq(&f.scan, &token))
                        else {
                            return vec![];
                        };
                        let Some((_, report)) = &f.results else {
                            return vec![];
                        };
                        range
                            .filter_map(|i| {
                                let hit = report.hits.get(i)?;
                                let token = token.clone();
                                let selected = f.selected == Some(i);
                                let tip = format!("{} · {}", hit.line, hit.preview);
                                Some(
                                    h_flex()
                                        .id(("file-find-hit", i))
                                        .test_support()
                                        .h(px(25.))
                                        .px_2()
                                        .gap_2()
                                        .w_full()
                                        .role(Role::ListBoxOption)
                                        .aria_selected(selected)
                                        .aria_label(tip.clone())
                                        .tooltip(move |w, cx| {
                                            Tooltip::new(tip.clone()).build(w, cx)
                                        })
                                        .cursor_pointer()
                                        .text_size(px(12.))
                                        .when(selected, |el| el.bg(p.selected))
                                        .when(!selected, |el| el.hover(move |el| el.bg(p.hover)))
                                        .child(div().text_color(p.sub).child(hit.line.to_string()))
                                        .child(div().min_w_0().flex_1().truncate().child(marked(
                                            &hit.preview,
                                            Some(hit.highlight.clone()),
                                            p,
                                        )))
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            if !s.composing(cx)
                                                && let Some(f) = s
                                                    .previewer
                                                    .file_find()
                                                    .filter(|f| Arc::ptr_eq(&f.scan, &token))
                                            {
                                                f.input.focus_handle(cx).focus(w, cx);
                                                s.jump_file_hit(i, cx);
                                            }
                                        })),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
                })
                .track_scroll(&f.scroll)
                .w_full()
                .h(max_height.min(px(25. * count as f32))),
            );
        }
        body.into_any_element()
    }
}

pub(super) fn marked(line: &str, span: Option<std::ops::Range<usize>>, p: Palette) -> StyledText {
    StyledText::new(line.to_owned()).with_highlights(span.into_iter().map(|span| {
        (
            span,
            HighlightStyle {
                color: Some(p.accent),
                background_color: Some(p.accent.opacity(0.2)),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            },
        )
    }))
}

#[cfg(all(test, feature = "ui-tests"))]
use core::prelude::v1::test;

#[cfg(all(test, feature = "ui-tests"))]
fn file_find_fixture(cx: &mut gpui_kit::TestAppContext) -> (crate::ui_tests::Fixture, PathBuf) {
    use crate::ui_tests::Fixture;
    use gpui_kit::AppContext;
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("batch.log");
    std::fs::write(&path, "match\n").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_read_only(path.clone(), false, w, cx);
            s.show_file_find(w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "match");
    app.key(cx, "enter");
    cx.run_until_parked();
    app.render(cx);
    (app, path)
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui_kit::test]
fn extracting_matches_respects_a_new_find_or_refocused_input(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::AppContext;
    let (app, _) = file_find_fixture(cx);
    for existing in [false, true] {
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.extract_file_matches(true, w, cx);
                assert!(s.previewer.file_find().unwrap().export.is_some());
                if existing {
                    let query = s.tabs[0].search.as_ref().unwrap().query_input();
                    query.focus_handle(cx).focus(w, cx);
                } else {
                    s.find(false, false, false, w, cx);
                }
            });
        })
        .unwrap();
        cx.run_until_parked();
        app.render(cx);
        let typed = if existing { "y" } else { "x" };
        app.input(cx, typed);
        cx.update_window(app.window.into(), |_, w, cx| {
            let s = app.view.read(cx);
            assert_eq!(s.tabs.len(), 1);
            let query = s.tabs[0].search.as_ref().unwrap().query_input();
            assert!(query.focus_handle(cx).is_focused(w));
            assert!(query.read(cx).value().contains(typed));
        })
        .unwrap();
        assert_eq!(app.text(cx), "draft");
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui_kit::test]
fn extraction_survives_the_busy_frame_that_hides_its_button(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{AppContext, test::TestWindowExt};
    let (app, _) = file_find_fixture(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("file-find-new", cx);
        w.render_frame(cx);
        assert!(w.try_find("file-find-new").is_none());
        app.view.update(cx, |s, cx| {
            let f = s.previewer.file_find().unwrap();
            assert!(f.export.is_some());
            assert!(f.input.focus_handle(cx).is_focused(w));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "match");
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui_kit::test]
fn a_later_file_jump_supersedes_match_extraction(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::AppContext;
    let (app, _) = file_find_fixture(cx);
    let path = app._home.path().canonicalize().unwrap().join("next.txt");
    std::fs::write(&path, "one\ntwo").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.extract_file_matches(true, w, cx);
            assert!(s.previewer.file_find().unwrap().export.is_some());
            s.open_quick_path(path, Some((2, 1)), w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "one\ntwo");
    assert_eq!(app.selections(cx), vec![4..4]);
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs.len(), 2));
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui_kit::test]
fn failed_copy_preparation_can_be_retried_without_writing_to_the_clipboard(
    cx: &mut gpui_kit::TestAppContext,
) {
    use gpui_kit::{AppContext, test::TestWindowExt};
    use std::fs;
    let (app, path) = file_find_fixture(cx);
    let parked = path.with_extension("parked");
    // Isolate the copy worker after scanning and jumping to the first hit.
    let stamp = pages::current_stamp(&path).unwrap();
    fs::rename(&path, &parked).unwrap();
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            let f = s.previewer.file_find().unwrap();
            assert!(f.results.is_some());
            f.prepared = None;
            s.prepare_file_copy(cx);
        })
    });
    cx.run_until_parked();
    cx.update(|cx| {
        app.view.update(cx, |s, _| {
            assert!(matches!(
                &s.previewer.file_find().unwrap().prepared,
                Some(Err(_))
            ));
        })
    });
    let click = |cx: &mut gpui_kit::TestAppContext| {
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, cx| w.click("file-find-copy", cx))
            .unwrap();
        cx.run_until_parked();
    };
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("unrelated".into())));
    click(cx);
    cx.update(|cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "unrelated"
        )
    });
    fs::rename(&parked, &path).unwrap();
    assert_eq!(pages::current_stamp(&path).unwrap(), stamp);
    click(cx);
    cx.update(|cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "unrelated"
        );
        app.view.update(cx, |s, _| {
            let f = s.previewer.file_find().unwrap();
            assert!(matches!(&f.prepared, Some(Ok(text)) if text == "match"));
            assert!(f.message.is_none());
        });
    });
    click(cx);
    cx.update(|cx| assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "match"));
}
