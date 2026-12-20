use super::*;
use crate::ui::{icon, tool};
use component::{h_flex, v_flex};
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

#[derive(Default)]
pub(super) struct Tree {
    entries: HashMap<PathBuf, Vec<Entry>>,
    open: HashSet<PathBuf>,
    rows: Vec<(Entry, usize)>,
    generation: u64,
}

fn read(path: &Path) -> Result<Vec<Entry>, String> {
    let dir = storage::canonical(path)?;
    let mut entries = vec![];
    for e in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let e = e.map_err(|e| e.to_string())?;
        let Ok(kind) = e.file_type() else { continue };
        if !kind.is_file() && !kind.is_dir() {
            continue;
        }
        entries.push(Entry {
            path: e.path(),
            name: e.file_name().to_string_lossy().into_owned(),
            dir: kind.is_dir(),
        });
    }
    entries.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase()));
    Ok(entries)
}

impl Tree {
    fn rebuild(&mut self, root: &Path) {
        self.rows.clear();
        let mut stack = vec![(root, 0, 0)];
        while let Some((parent, i, depth)) = stack.pop() {
            if let Some(entry) = self.entries.get(parent).and_then(|v| v.get(i)) {
                self.rows.push((entry.clone(), depth));
                stack.push((parent, i + 1, depth));
                if self.open.contains(&entry.path) {
                    stack.push((&entry.path, 0, depth + 1));
                }
            }
        }
    }
}

impl Workspace {
    pub(super) fn pick_folder(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(path) = rfd::FileDialog::new().set_parent(w).pick_folder() {
            self.layout.collapsed = false;
            self.load_dir(path, true, cx);
        }
    }

    pub(super) fn load_dir(&mut self, path: PathBuf, root: bool, cx: &mut Cx) {
        if root {
            self.tree.generation += 1;
        }
        let generation = self.tree.generation;
        let task = cx.background_spawn(async move {
            let result = read(&path);
            (path, result)
        });
        cx.spawn(async move |weak, cx| {
            let (path, res) = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.tree.generation != generation {
                    return;
                }
                match res {
                    Ok(items) => {
                        if root {
                            this.layout.root = Some(path.clone());
                            this.tree.entries.clear();
                            this.tree.open.clear();
                            this.schedule(cx);
                        }
                        this.tree.entries.insert(path, items);
                        if let Some(p) = &this.layout.root {
                            this.tree.rebuild(p);
                        }
                        cx.notify();
                    }
                    Err(e) => {
                        this.tree.open.remove(&path);
                        this.warn(e, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn toggle_dir(&mut self, path: PathBuf, cx: &mut Cx) {
        if !self.tree.open.remove(&path) {
            self.tree.open.insert(path.clone());
            if !self.tree.entries.contains_key(&path) {
                self.load_dir(path, false, cx);
                return;
            }
        }
        if let Some(p) = &self.layout.root {
            self.tree.rebuild(p);
        }
        cx.notify();
    }

    pub(super) fn sidebar(&self, cx: &mut Cx) -> impl IntoElement {
        let palette = ui::Palette::new(cx);
        let mut panel = v_flex()
            .w(px(222.))
            .h_full()
            .flex_shrink_0()
            .bg(palette.chrome)
            .border_r_1()
            .border_color(palette.rule)
            .text_size(px(13.));
        let Some(root) = self.layout.root.clone() else {
            return panel
                .p_3()
                .gap_3()
                .child(div().text_color(palette.sub).child("资源管理器"))
                .child(
                    component::button::Button::new("open-root")
                        .label("打开文件夹")
                        .icon(icon("folder-open"))
                        .on_click(cx.listener(|this, _, w, cx| this.pick_folder(w, cx))),
                );
        };
        let name = root
            .file_name()
            .unwrap_or(root.as_os_str())
            .to_string_lossy()
            .into_owned();
        panel = panel.child(
            h_flex()
                .h(px(39.))
                .px_2()
                .gap_1()
                .flex_shrink_0()
                .child(icon("folder-open").text_color(palette.accent))
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(tool("refresh", "refresh-cw", "刷新目录").on_click(
                    cx.listener(move |this, _, _, cx| this.load_dir(root.clone(), true, cx)),
                ))
                .child(tool("close-root", "x", "关闭文件夹").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.layout.root = None;
                        this.tree = Tree {
                            generation: this.tree.generation + 1,
                            ..Default::default()
                        };
                        this.schedule(cx);
                        cx.notify();
                    },
                ))),
        );
        let weak = cx.weak_entity();
        panel.child(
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
                            let is_open = this.tree.open.contains(&path);
                            let selected = Some(&path) == selected;
                            let glyph = if dir {
                                if is_open { "folder-open" } else { "folder" }
                            } else {
                                ui::file_icon(&path)
                            };
                            Some(
                                h_flex()
                                    .id(("entry", i))
                                    .h(px(27.))
                                    .pl(px(10. + *depth as f32 * 14.))
                                    .pr_2()
                                    .gap_1p5()
                                    .cursor_pointer()
                                    .when(selected, |el| {
                                        el.bg(palette.selected).text_color(palette.accent)
                                    })
                                    .hover(move |el| el.bg(palette.hover))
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
                                    })),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
            })
            .flex_1()
            .w_full(),
        )
    }
}
