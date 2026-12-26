use super::*;
use crate::tree_actions::{Operation, at_or_below};
use crate::ui::{Palette, icon, tool};
use component::{
    h_flex,
    menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use menus::{display_path, item};

#[derive(Clone)]
struct ResizeSidebar;

impl Render for ResizeSidebar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone)]
struct DragRoot(u64, String);
impl Render for DragRoot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .rounded_md()
            .shadow_sm()
            .px_3()
            .py_2()
            .gap_2()
            .child(icon("folder"))
            .child(self.1.clone())
    }
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| display_path(path))
}

fn chevron(expanded: bool) -> component::Icon {
    icon(if expanded {
        "chevron-down"
    } else {
        "chevron-right"
    })
    .size(px(12.))
}

impl Workspace {
    pub(crate) fn explorer_width(&self, width: Pixels) -> Pixels {
        if self.layout.collapsed {
            return px(0.);
        }
        px(self.layout.sidebar_width.clamp(180, 420) as f32).min((width - px(300.)).max(px(140.)))
    }

    pub(crate) fn sidebar(&self, width: Pixels, cx: &mut Cx) -> impl IntoElement {
        let palette = ui::Palette::new(cx);
        let handle = div()
            .id("sidebar-resize")
            .absolute()
            .right_0()
            .top_0()
            .h_full()
            .w(px(5.))
            .occlude()
            .cursor_col_resize()
            .hover(move |el| el.bg(palette.accent.opacity(0.35)))
            .on_drag(ResizeSidebar, |_, _, _, cx| cx.new(|_| ResizeSidebar))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ResizeSidebar>, _, cx| {
                    let width = f32::from(event.event.position.x).round().clamp(180., 420.) as u32;
                    if this.layout.sidebar_width != width {
                        this.layout.sidebar_width = width;
                        this.schedule(cx);
                        cx.notify();
                    }
                }),
            );
        let panel = v_flex()
            .id("explorer-panel")
            .relative()
            .w(width)
            .h_full()
            .flex_shrink_0()
            .bg(palette.chrome)
            .border_r_1()
            .border_color(palette.rule)
            .text_size(px(13.));
        if self.tree.roots.is_empty() {
            return panel
                .p_2()
                .gap_2()
                .child(
                    div()
                        .p_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.sub)
                        .child(self.tr("资源管理器", "Explorer")),
                )
                .child(
                    component::button::Button::new("open-root")
                        .label(self.tr("打开文件夹", "Open folder"))
                        .when(width >= px(165.), |b| b.icon(icon("folder-open")))
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.focus_before_open(w, cx);
                            this.pick_folder(w, cx)
                        })),
                )
                .when(!self.layout.recent.is_empty(), |el| {
                    el.child(
                        div()
                            .mt_2()
                            .p_1()
                            .text_size(px(12.))
                            .text_color(palette.sub)
                            .child(self.tr("最近打开", "Recent files")),
                    )
                    .child(
                        v_flex()
                            .id("recent-list")
                            .overflow_y_scroll()
                            .min_h_0()
                            .children(self.layout.recent.iter().enumerate().map(|(i, path)| {
                                let recent = path.clone();
                                let tip = path.clone();
                                h_flex()
                                    .id(("recent", i))
                                    .role(Role::Button)
                                    .aria_label(menus::display_path(path))
                                    .focusable()
                                    .tab_stop(true)
                                    .focus_visible(move |s| s.bg(palette.selected))
                                    .h(px(30.))
                                    .flex_shrink_0()
                                    .w_full()
                                    .px_2()
                                    .rounded_md()
                                    .gap_2()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(palette.hover))
                                    .tooltip(move |w, cx| {
                                        Tooltip::new(menus::display_path(&tip)).build(w, cx)
                                    })
                                    .child(
                                        icon(ui::file_icon(path))
                                            .text_color(ui::file_color(path, palette)),
                                    )
                                    .child(
                                        div().truncate().child(
                                            path.file_name()
                                                .unwrap_or(path.as_os_str())
                                                .to_string_lossy()
                                                .into_owned(),
                                        ),
                                    )
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.focus_before_open(w, cx);
                                        s.open_recent(recent.clone(), w, cx)
                                    }))
                            })),
                    )
                })
                .child(handle);
        };

        let roots = &self.tree.roots;
        let multi = roots.len() > 1;
        let mut header = h_flex()
            .h(px(39.))
            .px_2()
            .gap_1()
            .flex_shrink_0()
            .border_b_1()
            .border_color(palette.rule);
        let add = tool(
            "add-root",
            "folder-plus",
            self.tr("添加文件夹", "Add folder"),
        )
        .size(px(24.))
        .on_click(cx.listener(|s, _, w, cx| {
            s.focus_before_open(w, cx);
            s.add_folder(w, cx)
        }));
        let reveal = tool(
            "reveal-file",
            "locate",
            self.tr("定位当前文件", "Reveal active file"),
        )
        .size(px(24.))
        .on_click(cx.listener(|s, _, _, cx| s.reveal_active(cx)));
        if multi {
            header = header
                .child(
                    div()
                        .pl_1()
                        .flex_1()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.sub)
                        .child(format!(
                            "{}  {}",
                            self.tr("资源管理器", "Explorer"),
                            roots.len()
                        )),
                )
                .child(reveal)
                .child(add)
                .child(
                    tool(
                        "collapse-roots",
                        "chevrons-down-up",
                        self.tr("折叠所有根目录", "Collapse all roots"),
                    )
                    .size(px(24.))
                    .on_click(cx.listener(|s, _, _, cx| s.collapse_roots(cx))),
                );
        } else {
            let root = &roots[0];
            let id = root.id;
            let path = root.path.clone();
            let full = display_path(&path);
            let refresh = path.clone();
            header = header
                .child(
                    h_flex()
                        .id("explorer-root")
                        .test_support()
                        .role(Role::Button)
                        .aria_label(full.clone())
                        .aria_expanded(!root.collapsed)
                        .when(self.tree.menu.is_none(), |el| {
                            el.tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
                        })
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(move |s| s.bg(palette.selected))
                        .flex_1()
                        .min_w_0()
                        .h(px(29.))
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |s| s.bg(palette.hover))
                        .gap_1()
                        .child(chevron(!root.collapsed))
                        .when(width >= px(204.), |el| {
                            el.child(
                                icon(if root.collapsed {
                                    "folder"
                                } else {
                                    "folder-open"
                                })
                                .text_color(palette.accent),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name(&path)),
                        )
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.toggle_dir(id, path.clone(), cx)),
                        )
                        .context_menu(self.entry_menu(id, root.path.clone(), true, cx)),
                )
                .when(width >= px(184.), |el| el.child(reveal))
                .child(add)
                .child(
                    tool("refresh", "refresh-cw", self.tr("刷新目录", "Refresh"))
                        .size(px(24.))
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.refresh_dir(id, refresh.clone(), cx)),
                        ),
                )
                .when(width >= px(208.), |el| {
                    el.child(
                        tool("close-root", "x", self.tr("移除文件夹", "Remove folder"))
                            .size(px(24.))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.focus_before_open(w, cx);
                                s.remove_root(id, cx);
                            })),
                    )
                });
        }
        let weak = cx.weak_entity();
        panel
            .role(Role::Tree)
            .aria_label(self.tr("资源管理器", "Explorer"))
            .child(header)
            .child(
                uniform_list(
                    "file-tree",
                    self.tree.offset(roots.len()),
                    move |range, _, cx| {
                        weak.update(cx, |s, cx| {
                            let mut rows = Vec::with_capacity(range.len());
                            let hints = ui::path_hints(s.layout.root_paths());
                            let mut offset = 0;
                            for root in &s.tree.roots {
                                if offset >= range.end {
                                    break;
                                }
                                if multi {
                                    if range.contains(&offset) {
                                        rows.push(s.root_row(
                                            root,
                                            hints.get(root.path.as_path()),
                                            cx,
                                        ));
                                    }
                                    offset += 1;
                                }
                                let start = range.start.saturating_sub(offset);
                                let end = range.end.saturating_sub(offset).min(root.rows.len());
                                if start < end {
                                    rows.extend(
                                        root.rows[start..end]
                                            .iter()
                                            .map(|row| s.tree_row(root, row, width, cx)),
                                    );
                                }
                                offset += root.rows.len();
                            }
                            rows
                        })
                        .unwrap_or_default()
                    },
                )
                .track_scroll(&self.tree.scroll)
                .flex_1()
                .min_h_0()
                .mt_1p5()
                .mx_1p5(),
            )
            .child(handle)
    }

    fn root_row(&self, root: &Root, hint: Option<&String>, cx: &mut Cx) -> AnyElement {
        let p = Palette::new(cx);
        let id = root.id;
        let path = root.path.clone();
        let label = name(&path);
        let full = display_path(&path);
        let action = |key: &'static str, glyph, tip: &'static str| {
            h_flex()
                .id((key, id as usize))
                .test_support()
                .role(Role::Button)
                .aria_label(tip)
                .when(self.tree.menu.is_none(), |el| {
                    el.tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                })
                .focusable()
                .tab_stop(true)
                .focus_visible(move |s| s.bg(p.rule).opacity(1.))
                .opacity(0.)
                .group_hover("folder-root", |s| s.opacity(1.))
                .size(px(21.))
                .flex_shrink_0()
                .rounded_sm()
                .justify_center()
                .text_color(p.sub)
                .hover(move |s| s.bg(p.rule))
                .child(icon(glyph).size(px(13.)))
        };
        let refresh = path.clone();
        h_flex()
            .id(("folder-root", id as usize))
            .test_support()
            .group("folder-root")
            .role(Role::TreeItem)
            .aria_level(1)
            .aria_label(full.clone())
            .aria_expanded(!root.collapsed)
            .when(self.tree.menu.is_none(), |el| {
                el.tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
            })
            .focusable()
            .tab_stop(true)
            .focus_visible(move |s| s.bg(p.selected))
            .w_full()
            .h(px(30.))
            .rounded_md()
            .pl_1p5()
            .pr_1()
            .gap_1()
            .cursor_pointer()
            .hover(move |s| s.bg(p.hover))
            .on_drag(DragRoot(id, label.clone()), |value, _, _, cx| {
                cx.new(|_| value.clone())
            })
            .drag_over::<DragRoot>(move |s, _, _, _| s.bg(p.selected))
            .on_drop(cx.listener(move |s, drag: &DragRoot, _, cx| s.reorder_root(drag.0, id, cx)))
            .on_click(cx.listener(move |s, _, _, cx| s.toggle_dir(id, path.clone(), cx)))
            .child(chevron(!root.collapsed))
            .child(
                icon(if root.collapsed {
                    "folder"
                } else {
                    "folder-open"
                })
                .text_color(p.accent),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .gap_1p5()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label),
                    )
                    .when_some(hint, |el, hint| {
                        el.child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(p.sub)
                                .child(hint.clone()),
                        )
                    }),
            )
            .child(
                action("refresh-root", "refresh-cw", self.tr("刷新目录", "Refresh")).on_click(
                    cx.listener(move |s, _, _, cx| {
                        cx.stop_propagation();
                        s.refresh_dir(id, refresh.clone(), cx);
                    }),
                ),
            )
            .child(
                action("remove-root", "x", self.tr("移除文件夹", "Remove folder")).on_click(
                    cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.focus_before_open(w, cx);
                        s.remove_root(id, cx);
                    }),
                ),
            )
            .context_menu(self.entry_menu(id, root.path.clone(), true, cx))
            .into_any_element()
    }

    fn tree_row(&self, root: &Root, row: &Row, width: Pixels, cx: &mut Cx) -> AnyElement {
        let p = Palette::new(cx);
        let id = root.id;
        let multi = self.tree.roots.len() > 1;
        let indent = |depth| px(6. + (depth + usize::from(multi)) as f32 * 14.).min(width * 0.45);
        let selected = self
            .tabs
            .get(self.layout.active)
            .and_then(|t| t.doc.path.as_ref());
        match row {
            Row::Status(path, depth) => {
                let error = root.errors.get(path);
                let empty = root.entries.contains_key(path);
                let label = if error.is_some() {
                    self.tr("暂不可用 · 重试", "Unavailable · Retry")
                } else if empty {
                    self.tr("文件夹为空", "Folder is empty")
                } else {
                    self.tr("正在加载…", "Loading…")
                };
                let key = if !multi && *depth == 0 && empty {
                    "empty-folder".to_string()
                } else {
                    format!("folder-status:{id}:{}", path.display())
                };
                let retry = path.clone();
                h_flex()
                    .id(SharedString::from(key))
                    .test_support()
                    .pl(indent(*depth) + px(18.))
                    .w_full()
                    .h(px(30.))
                    .text_size(px(12.))
                    .text_color(p.sub)
                    .when_some(error.cloned(), |el, error| {
                        el.role(Role::Button)
                            .aria_label(label)
                            .tooltip(move |w, cx| Tooltip::new(error.clone()).build(w, cx))
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(move |s| s.bg(p.selected))
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.hover))
                            .text_color(p.accent)
                            .on_click(
                                cx.listener(move |s, _, _, cx| {
                                    s.refresh_dir(id, retry.clone(), cx)
                                }),
                            )
                    })
                    .child(div().truncate().child(label))
                    .into_any_element()
            }
            Row::Item(entry, depth) => {
                let dir = entry.dir;
                let path = entry.path.clone();
                let full = display_path(&path);
                let is_open = dir && root.open.contains(&path);
                let selected = !dir
                    && selected.is_some_and(|active| {
                        active == &path
                            || (cfg!(windows)
                                && storage::path_key(active) == storage::path_key(&path))
                    });
                let glyph = if dir {
                    if is_open { "folder-open" } else { "folder" }
                } else {
                    ui::file_icon(&path)
                };
                h_flex()
                    .id(SharedString::from(format!("entry:{id}:{}", path.display())))
                    .test_support()
                    .role(Role::TreeItem)
                    .aria_label(entry.name.clone())
                    .when(self.tree.menu.is_none(), |el| {
                        el.tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
                    })
                    .aria_selected(selected)
                    .aria_level(*depth + 1 + usize::from(multi))
                    .when(dir, |el| el.aria_expanded(is_open))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |s| s.bg(p.selected))
                    .w_full()
                    .h(px(30.))
                    .rounded(px(6.))
                    .pl(indent(*depth))
                    .pr_2()
                    .gap_1p5()
                    .cursor_pointer()
                    .when(selected, |el| {
                        el.bg(p.selected)
                            .text_color(p.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |el| el.hover(move |el| el.bg(p.hover)))
                    .when(dir, |el| el.child(chevron(is_open)))
                    .when(!dir, |el| el.child(div().w(px(12.))))
                    .child(icon(glyph).text_color(if dir {
                        p.folder
                    } else {
                        ui::file_color(&path, p)
                    }))
                    .child(div().flex_1().truncate().child(entry.name.clone()))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if dir {
                            s.toggle_dir(id, path.clone(), cx)
                        } else {
                            s.open(vec![path.clone()], w, cx)
                        }
                    }))
                    .context_menu(self.entry_menu(id, entry.path.clone(), dir, cx))
                    .into_any_element()
            }
        }
    }

    fn prepare_rename(
        &self,
        id: u64,
        path: PathBuf,
        dir: bool,
        title: &'static str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.tree.index(id).is_none() || self.file_action || self.composing(cx) {
            return;
        }
        let epoch = self.file_epoch;
        let work = cx.background_spawn(async move {
            let op = Operation::rename(&path, dir);
            (path, op)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (path, op) = work.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if s.tree.index(id).is_none() || s.file_epoch != epoch {
                    return;
                }
                match op {
                    Ok(op) => s.name_dialog(op, path, title, w, cx),
                    Err(e) => {
                        let message = s.tr(
                            "无法核对原文件或目录，已取消重命名。",
                            "Cannot verify the original item. Rename cancelled.",
                        );
                        s.warn(format!("{message} · {e}"), cx);
                    }
                }
            });
        })
        .detach();
    }

    fn entry_menu(
        &self,
        id: u64,
        path: PathBuf,
        dir: bool,
        cx: &Cx,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let weak = cx.weak_entity();
        move |mut menu, _, cx| {
            // A delayed path tooltip can otherwise cover the first menu item.
            let popup = cx.entity_id();
            let Ok(Some((index, count, top, expanded, protected, en))) =
                weak.update(cx, |s, cx| {
                    let index = s.tree.index(id)?;
                    s.tree.menu = Some(popup);
                    cx.notify();
                    let root = &s.tree.roots[index];
                    Some((
                        index,
                        s.tree.roots.len(),
                        path == root.path,
                        root.expanded(&path),
                        dir && s.layout.root_paths().any(|root| at_or_below(root, &path)),
                        s.layout.locale == "en-US",
                    ))
                })
            else {
                return menu;
            };
            let owner = weak.clone();
            cx.on_release(move |_, cx| {
                let _ = owner.update(cx, |s, cx| {
                    if s.tree.menu == Some(popup) {
                        s.tree.menu = None;
                        cx.notify();
                    }
                });
            })
            .detach();
            menu = menu.scrollable(true);
            let tr = |zh: &'static str, us: &'static str| if en { us } else { zh };
            let open = path.clone();
            if dir {
                let toggle = if expanded {
                    tr("折叠", "Collapse")
                } else {
                    tr("展开", "Expand")
                };
                let refresh = path.clone();
                menu = menu
                    .item(item(toggle, &weak, move |s, _, cx| {
                        s.toggle_dir(id, open.clone(), cx)
                    }))
                    .item(item(
                        tr("刷新目录", "Refresh"),
                        &weak,
                        move |s, _, cx| s.refresh_dir(id, refresh.clone(), cx),
                    ));
                if !top {
                    let nested = path.clone();
                    menu = menu.item(item(
                        tr("添加为根目录", "Add as Root Folder"),
                        &weak,
                        move |s, w, cx| s.choose_folders(vec![nested.clone()], false, w, cx),
                    ));
                }
                menu = menu.item(item(
                    tr("添加文件夹…", "Add Folder…"),
                    &weak,
                    |s, w, cx| s.add_folder(w, cx),
                ));
            } else {
                menu = menu.item(item(
                    tr("打开文件", "Open File"),
                    &weak,
                    move |s, w, cx| s.open(vec![open.clone()], w, cx),
                ));
            }
            menu = menu.separator();
            if dir {
                for (operation, title) in [
                    (Operation::NewFile, tr("新建文件…", "New File…")),
                    (Operation::NewFolder, tr("新建文件夹…", "New Folder…")),
                ] {
                    let base = path.clone();
                    menu = menu.item(item(title, &weak, move |s, w, cx| {
                        if s.tree.index(id).is_some() {
                            s.name_dialog(operation.clone(), base.clone(), title, w, cx);
                        }
                    }));
                }
            }
            if !protected {
                let base = path.clone();
                let title = tr("重命名…", "Rename…");
                menu = menu.item(item(title, &weak, move |s, w, cx| {
                    s.prepare_rename(id, base.clone(), dir, title, w, cx);
                }));
            }
            let copy = display_path(&path);
            let reveal = path.clone();
            menu = menu
                .separator()
                .item(
                    PopupMenuItem::new(tr("复制路径", "Copy Path")).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                    }),
                )
                .item(
                    PopupMenuItem::new(tr("在系统文件管理器中显示", "Show in File Manager"))
                        .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                );
            if top {
                menu = menu.separator();
                if count > 1 {
                    for (delta, label) in
                        [(-1, tr("上移", "Move Up")), (1, tr("下移", "Move Down"))]
                    {
                        menu = menu.item(
                            item(label, &weak, move |s, _, cx| {
                                if let Some(to) =
                                    s.tree.index(id).and_then(|i| i.checked_add_signed(delta))
                                    && let Some(target) = s.tree.roots.get(to)
                                {
                                    s.reorder_root(id, target.id, cx);
                                }
                            })
                            .disabled(index.checked_add_signed(delta).is_none_or(|to| to >= count)),
                        );
                    }
                }
                menu = menu.item(item(
                    tr("移除文件夹", "Remove Folder"),
                    &weak,
                    move |s, w, cx| {
                        s.focus_before_open(w, cx);
                        s.remove_root(id, cx);
                    },
                ));
            }
            menu
        }
    }
}
