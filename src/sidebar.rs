use super::*;
use crate::ui::{icon, tool};
use component::menu::ContextMenuExt;
use component::{h_flex, tooltip::Tooltip, v_flex};
use gpui_kit::prelude::FluentBuilder;
use std::{
    collections::{HashMap, HashSet},
    fs,
};

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    name: String,
    dir: bool,
}

#[derive(Clone)]
struct ResizeSidebar;

impl Render for ResizeSidebar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Default)]
pub(super) struct Tree {
    entries: HashMap<PathBuf, Vec<Entry>>,
    open: HashSet<PathBuf>,
    rows: Vec<(Entry, usize)>,
    generation: u64,
    root: Option<PathBuf>,
    root_request: u64,
    requests: HashMap<PathBuf, u64>,
    serial: u64,
}

fn read(path: &Path) -> Result<Vec<Entry>, String> {
    let dir = storage::canonical(path)?;
    let mut entries = vec![];
    for e in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let e = e.map_err(|e| e.to_string())?;
        let Ok(kind) = e.file_type() else { continue };
        if !kind.is_file() && !kind.is_dir() && !kind.is_symlink() {
            continue;
        }
        entries.push(Entry {
            path: e.path(),
            name: e.file_name().to_string_lossy().into_owned(),
            // The old tree exposed links as leaf entries. Do not auto-expand
            // a target outside the root or follow cycles during restoration.
            dir: kind.is_dir() && !kind.is_symlink(),
        });
    }
    entries.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase()));
    Ok(entries)
}

impl Tree {
    // A directory can disappear between notifications (e.g. during a
    // rename). Drop cached entries and stale reads, but remember expansion
    // until the user collapses it or switches to another root.
    fn invalidate(&mut self, path: &Path) {
        self.entries.retain(|p, _| !p.starts_with(path));
        self.requests.retain(|p, _| !p.starts_with(path));
    }

    pub(super) fn visible_dirs(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.root.iter().cloned().chain(
            self.rows
                .iter()
                .filter(|(entry, _)| entry.dir && self.open.contains(&entry.path))
                .map(|(entry, _)| entry.path.clone()),
        )
    }

    fn rebuild(&mut self, root: &Path) {
        self.rows.clear();
        let mut stack = vec![(root, 0, 0)];
        while let Some((parent, i, depth)) = stack.pop() {
            if let Some(entry) = self.entries.get(parent).and_then(|v| v.get(i)) {
                self.rows.push((entry.clone(), depth));
                stack.push((parent, i + 1, depth));
                if entry.dir && self.open.contains(&entry.path) {
                    stack.push((&entry.path, 0, depth + 1));
                }
            }
        }
    }
}

impl Workspace {
    pub(super) fn refresh_visible_folder(&mut self, path: PathBuf, cx: &mut Cx) {
        if self.tree.visible_dirs().any(|p| p == path) {
            self.load_dir(path, false, cx);
        }
    }
    pub(super) fn pick_folder(&mut self, w: &mut Window, cx: &mut Cx) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(w)
            .set_title(self.tr("打开文件夹", "Open folder"));
        let generation = self.tree.generation;
        let request = self.tree.root_request;
        self.show_dialog(
            w,
            cx,
            async move { dialog.pick_folder().await },
            move |this, picked, _, cx| {
                if let Some(folder) = picked
                    && this.tree.generation == generation
                    && this.tree.root_request == request
                {
                    this.layout.collapsed = false;
                    this.focus_mode = false;
                    this.load_dir(folder.path().to_owned(), true, cx);
                }
            },
        );
    }

    pub(super) fn load_dir(&mut self, path: PathBuf, root: bool, cx: &mut Cx) {
        let generation = self.tree.generation;
        self.tree.serial += 1;
        let serial = self.tree.serial;
        // A failed switch must leave in-flight reads for the current tree
        // alive. A watcher refresh of the same path is a separate request.
        if root {
            self.tree.root_request = serial;
        } else {
            self.tree.requests.insert(path.clone(), serial);
        }
        let task = cx.background_spawn(async move {
            let result = storage::canonical(&path).and_then(|resolved| {
                if !root && resolved != path {
                    return Err("A directory now points to a different location.".into());
                }
                let entries = read(&resolved)?;
                Ok((resolved, entries))
            });
            (path, result)
        });
        cx.spawn(async move |weak, cx| {
            let (path, res) = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.tree.generation != generation {
                    return;
                }
                if root {
                    if this.tree.root_request != serial {
                        return;
                    }
                } else if this.tree.requests.get(&path) == Some(&serial) {
                    this.tree.requests.remove(&path);
                } else {
                    return;
                }
                match res {
                    Ok((resolved, items)) => {
                        if root {
                            this.tree.generation += 1;
                            let restore = this.layout.root.as_ref() == Some(&path)
                                || this.layout.root.as_ref() == Some(&resolved);
                            if !restore {
                                this.remember_root(&resolved);
                            }
                            this.layout.root = Some(resolved.clone());
                            this.tree.root = Some(resolved.clone());
                            this.tree.entries.clear();
                            this.tree.requests.clear();
                            this.tree.open.clear();
                            if restore {
                                // Session paths are only hints. Descend through
                                // real children of the selected root, never
                                // directly follow an arbitrary stored path.
                                this.tree
                                    .open
                                    .extend(this.layout.expanded.iter().filter_map(|p| {
                                        let relative = p
                                            .strip_prefix(&path)
                                            .ok()
                                            .or_else(|| p.strip_prefix(&resolved).ok())?;
                                        if relative
                                            .components()
                                            .any(|c| !matches!(c, std::path::Component::Normal(_)))
                                        {
                                            return None;
                                        }
                                        Some(resolved.join(relative))
                                    }));
                            }
                        }
                        let subtree = items
                            .iter()
                            .filter(|e| {
                                e.dir
                                    && this.tree.open.contains(&e.path)
                                    && !this.tree.entries.contains_key(&e.path)
                                    && !this.tree.requests.contains_key(&e.path)
                            })
                            .map(|e| e.path.clone())
                            .collect::<Vec<_>>();
                        if let Some(previous) = this.tree.entries.insert(resolved.clone(), items) {
                            let current: HashSet<_> = this.tree.entries[&resolved]
                                .iter()
                                .filter(|e| e.dir)
                                .map(|e| e.path.clone())
                                .collect();
                            for removed in previous
                                .iter()
                                .filter(|e| e.dir && !current.contains(&e.path))
                            {
                                this.tree.invalidate(&removed.path);
                            }
                        }
                        this.rebuild_tree(cx);
                        for child in subtree {
                            this.load_dir(child, false, cx);
                        }
                    }
                    Err(e) => {
                        // The saved root may be temporarily offline at startup.
                        // Its expansion list is still in layout, not yet in
                        // tree.open. A failed read is not a user collapse.
                        if !root {
                            this.tree.invalidate(&path);
                            this.rebuild_tree(cx);
                        }
                        this.warn(format!("{} · {e}", path.display()), cx);
                    }
                }
            });
        })
        .detach();
    }

    fn rebuild_tree(&mut self, cx: &mut Cx) {
        if let Some(p) = &self.layout.root {
            self.tree.rebuild(p);
        }
        let mut expanded = self.tree.open.iter().cloned().collect::<Vec<_>>();
        expanded.sort();
        self.layout.expanded = expanded;
        self.sync_watch();
        self.schedule(cx);
        cx.notify();
    }

    fn toggle_dir(&mut self, path: PathBuf, cx: &mut Cx) {
        if !self.tree.open.remove(&path) {
            self.tree.open.insert(path.clone());
            self.load_dir(path, false, cx);
        } else {
            // Re-read after a collapse, since hidden directories aren't watched.
            self.tree.invalidate(&path);
        }
        self.rebuild_tree(cx);
    }

    pub(super) fn close_folder(&mut self, cx: &mut Cx) {
        self.layout.root = None;
        self.layout.expanded.clear();
        self.tree = Tree {
            generation: self.tree.generation + 1,
            ..Default::default()
        };
        self.sync_watch();
        self.schedule(cx);
        cx.notify();
    }

    pub(super) fn explorer_width(&self, width: Pixels) -> Pixels {
        if self.layout.collapsed {
            return px(0.);
        }
        px(self.layout.sidebar_width.clamp(180, 420) as f32).min((width - px(300.)).max(px(140.)))
    }

    pub(super) fn sidebar(&self, width: Pixels, cx: &mut Cx) -> impl IntoElement {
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
        let mut panel = v_flex()
            .id("explorer-panel")
            .relative()
            .w(width)
            .h_full()
            .flex_shrink_0()
            .bg(palette.chrome)
            .border_r_1()
            .border_color(palette.rule)
            .text_size(px(13.));
        let Some(root) = self.layout.root.clone() else {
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
        let name = root
            .file_name()
            .unwrap_or(root.as_os_str())
            .to_string_lossy()
            .into_owned();
        let full_path = menus::display_path(&root);
        let empty = self.tree.entries.get(&root).is_some_and(Vec::is_empty);
        panel = panel.child(
            h_flex()
                .h(px(39.))
                .pl_3()
                .pr_2()
                .gap_2()
                .flex_shrink_0()
                .border_b_1()
                .border_color(palette.rule)
                .child(icon("folder-open").text_color(palette.accent))
                .child(
                    div()
                        .id("explorer-root")
                        .test_support()
                        .aria_label(full_path.clone())
                        .tooltip(move |w, cx| Tooltip::new(full_path.clone()).build(w, cx))
                        .flex_1()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name)
                        .context_menu(self.file_menu(root.clone(), true, true, cx)),
                )
                .child(
                    tool("refresh", "refresh-cw", self.tr("刷新目录", "Refresh")).on_click(
                        cx.listener(move |this, _, _, cx| this.load_dir(root.clone(), true, cx)),
                    ),
                )
                .child(
                    tool("close-root", "x", self.tr("关闭文件夹", "Close folder")).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.close_folder(cx);
                        }),
                    ),
                ),
        );
        let weak = cx.weak_entity();
        panel
            .role(Role::Tree)
            .aria_label(self.tr("资源管理器", "Explorer"))
            .when(empty, |el| {
                el.child(
                    div()
                        .id("empty-folder")
                        .test_support()
                        .mt_4()
                        .px_2()
                        .text_center()
                        .text_color(palette.sub)
                        .child(self.tr("文件夹为空", "Folder is empty")),
                )
            })
            .child(
                uniform_list("file-tree", self.tree.rows.len(), move |range, _, cx| {
                    weak.update(cx, |this, cx| {
                        let selected = this
                            .tabs
                            .get(this.layout.active)
                            .and_then(|t| t.doc.path.as_ref());
                        range
                            .filter_map(|i| {
                                let (entry, depth) = this.tree.rows.get(i)?;
                                let path = entry.path.clone();
                                let dir = entry.dir;
                                let menu = this.file_menu(path.clone(), dir, false, cx);
                                let is_open = this.tree.open.contains(&path);
                                let selected = Some(&path) == selected;
                                let glyph = if dir {
                                    if is_open { "folder-open" } else { "folder" }
                                } else {
                                    ui::file_icon(&path)
                                };
                                Some(
                                    h_flex()
                                        .id(SharedString::from(format!("entry:{}", path.display())))
                                        .role(Role::TreeItem)
                                        .aria_label(entry.name.clone())
                                        .tooltip({
                                            let path = path.clone();
                                            move |w, cx| {
                                                Tooltip::new(menus::display_path(&path))
                                                    .build(w, cx)
                                            }
                                        })
                                        .aria_selected(selected)
                                        .aria_level(*depth + 1)
                                        .when(dir, |el| el.aria_expanded(is_open))
                                        .focusable()
                                        .tab_stop(true)
                                        .focus_visible(move |s| s.bg(palette.selected))
                                        .w_full()
                                        .h(px(30.))
                                        .rounded(px(6.))
                                        .pl(px(6. + *depth as f32 * 14.))
                                        .pr_2()
                                        .gap_1p5()
                                        .cursor_pointer()
                                        .when(selected, |el| {
                                            el.bg(palette.selected)
                                                .text_color(palette.accent)
                                                .font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .when(!selected, |el| {
                                            el.hover(move |el| el.bg(palette.hover))
                                        })
                                        .when(dir, |el| {
                                            el.child(
                                                icon(if is_open {
                                                    "chevron-down"
                                                } else {
                                                    "chevron-right"
                                                })
                                                .size(px(12.)),
                                            )
                                        })
                                        .when(!dir, |el| el.child(div().w(px(12.))))
                                        .child(icon(glyph).text_color(if dir {
                                            palette.folder
                                        } else {
                                            ui::file_color(&path, palette)
                                        }))
                                        .child(div().flex_1().truncate().child(entry.name.clone()))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            if dir {
                                                this.toggle_dir(path.clone(), cx)
                                            } else {
                                                this.open(vec![path.clone()], w, cx)
                                            }
                                        }))
                                        .context_menu(menu),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
                })
                .flex_1()
                .mt_1p5()
                .mx_1p5(),
            )
            .child(handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    #[cfg(unix)]
    fn links_are_listed_without_descending_through_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::os::unix::fs::symlink(root, root.join("back")).unwrap();
        let entries = read(root).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].dir);
    }

    #[test]
    fn only_open_visible_folders_are_watched() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let child = root.join("nested");
        let leaf = child.join("empty");
        fs::create_dir_all(&leaf).unwrap();
        fs::write(root.join("a.txt"), b"abc").unwrap();
        let mut tree = Tree {
            root: Some(root.clone()),
            ..Default::default()
        };
        tree.entries.insert(root.clone(), read(&root).unwrap());
        tree.entries.insert(child.clone(), read(&child).unwrap());
        tree.open.insert(child.clone());
        tree.open.insert(leaf.clone());
        tree.rebuild(&root);
        assert_eq!(
            tree.visible_dirs().collect::<Vec<_>>(),
            [root.clone(), child.clone(), leaf]
        );
        assert_eq!(tree.rows.last().unwrap().0.name, "a.txt");
        tree.open.remove(&child);
        tree.rebuild(&root);
        assert_eq!(tree.visible_dirs().collect::<Vec<_>>(), [root]);
    }
}
