use super::*;
use crate::ui::*;
use component::{
    input,
    menu::{PopupMenu, PopupMenuItem as Item},
};

pub(super) fn native(layout: &Layout, cx: &App) {
    let tr = |zh: &'static str, en: &'static str| if layout.locale == "en-US" { en } else { zh };
    use MenuItem as M;
    cx.set_menus([
        Menu::new("Runepad").items([
            M::action(tr("设置", "Settings"), Preferences),
            M::separator(),
            M::action(tr("退出", "Quit"), Quit),
        ]),
        Menu::new(tr("文件", "File")).items([
            M::action(tr("新建", "New"), New),
            M::action(tr("打开…", "Open…"), Open),
            M::action(tr("打开文件夹…", "Open Folder…"), Folder),
            M::separator(),
            M::action(tr("保存", "Save"), Save),
            M::action(tr("另存为…", "Save As…"), SaveAs),
            M::action(tr("全部保存", "Save All"), SaveAll),
            M::action(tr("关闭标签", "Close Tab"), Close),
        ]),
        Menu::new(tr("编辑", "Edit")).items([
            M::action(tr("撤销", "Undo"), input::Undo),
            M::action(tr("重做", "Redo"), input::Redo),
            M::separator(),
            M::action(tr("剪切", "Cut"), input::Cut),
            M::action(tr("复制", "Copy"), input::Copy),
            M::action(tr("粘贴", "Paste"), input::Paste),
            M::action(tr("全选", "Select All"), input::SelectAll),
            M::separator(),
            M::action(tr("查找", "Find"), input::Search),
            M::action(tr("替换", "Replace"), input::Replace),
            M::action(tr("查找下一个", "Find Next"), FindNext),
            M::action(tr("查找上一个", "Find Previous"), FindPrevious),
        ]),
    ]);
}

fn item(
    label: impl Into<SharedString>,
    weak: &WeakEntity<Workspace>,
    f: impl Fn(&mut Workspace, &mut Window, &mut Cx) + 'static,
) -> Item {
    let weak = weak.clone();
    Item::new(label).on_click(move |_, w, cx| {
        let _ = weak.update(cx, |s, cx| f(s, w, cx));
    })
}

#[derive(Clone, Copy)]
pub(super) enum Panel {
    File,
    Edit,
    View,
    Format,
    Settings,
    Tab(usize),
}

type Builder = Box<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

impl Workspace {
    pub(super) fn menu(&self, panel: Panel, cx: &Cx) -> Builder {
        let weak = cx.weak_entity();
        Box::new(move |m, w, cx| {
            let Ok(s) = weak.read_with(cx, |s, _| {
                (
                    s.layout.clone(),
                    s.tabs
                        .get(s.layout.active)
                        .map(|t| (t.editor.clone(), comment_style(t.doc.path.as_deref()))),
                )
            }) else {
                return m;
            };
            let (layout, Some((editor, comment))) = s else {
                return m;
            };
            let tr =
                |zh: &'static str, en: &'static str| if layout.locale == "en-US" { en } else { zh };
            let m = m.action_context(editor.focus_handle(cx));
            match panel {
                Panel::File => {
                    let recents = layout.recent.clone();
                    let empty = tr("暂无记录", "No recent files");
                    let clear = tr("清空记录", "Clear Recent");
                    let owner = weak.clone();
                    m.menu(tr("新建", "New"), Box::new(New))
                        .menu(tr("打开文件…", "Open…"), Box::new(Open))
                        .submenu(
                            tr("最近打开", "Open Recent"),
                            w,
                            cx,
                            move |mut m, _, _| {
                                if recents.is_empty() {
                                    return m.item(Item::new(empty).disabled(true));
                                }
                                for path in &recents {
                                    let p = path.clone();
                                    m = m.item(item(
                                        path.display()
                                            .to_string()
                                            .trim_start_matches(r"\\?\")
                                            .to_string(),
                                        &owner,
                                        move |s, w, cx| s.open(vec![p.clone()], w, cx),
                                    ));
                                }
                                m.scrollable(true).separator().item(item(
                                    clear,
                                    &owner,
                                    |s, _, cx| {
                                        s.layout.recent.clear();
                                        s.schedule(cx);
                                        cx.notify()
                                    },
                                ))
                            },
                        )
                        .menu(tr("打开文件夹…", "Open Folder…"), Box::new(Folder))
                        .item(
                            item(tr("关闭文件夹", "Close Folder"), &weak, |s, _, cx| {
                                s.close_folder(cx)
                            })
                            .disabled(layout.root.is_none()),
                        )
                        .separator()
                        .menu(tr("保存", "Save"), Box::new(Save))
                        .menu(tr("另存为…", "Save As…"), Box::new(SaveAs))
                        .menu(tr("全部保存", "Save All"), Box::new(SaveAll))
                        .item(item(
                            tr("从磁盘重新加载", "Reload from Disk"),
                            &weak,
                            |s, w, cx| s.reload(None, w, cx),
                        ))
                        .separator()
                        .menu(tr("关闭标签", "Close Tab"), Box::new(Close))
                        .menu(tr("退出", "Quit"), Box::new(Quit))
                }
                Panel::Edit => m
                    .menu(tr("撤销", "Undo"), Box::new(input::Undo))
                    .menu(tr("重做", "Redo"), Box::new(input::Redo))
                    .separator()
                    .menu(tr("剪切", "Cut"), Box::new(input::Cut))
                    .menu(tr("复制", "Copy"), Box::new(input::Copy))
                    .menu(tr("粘贴", "Paste"), Box::new(input::Paste))
                    .menu(tr("全选", "Select All"), Box::new(input::SelectAll))
                    .separator()
                    .menu(tr("查找", "Find"), Box::new(input::Search))
                    .menu(tr("替换", "Replace"), Box::new(input::Replace))
                    .menu(
                        tr("正则查找与替换", "Regex Find and Replace"),
                        Box::new(crate::search::RegexFind),
                    )
                    .menu(
                        tr("选中全部匹配", "Select All Matches"),
                        Box::new(crate::search::SelectMatches),
                    )
                    .menu(tr("查找下一个", "Find Next"), Box::new(FindNext))
                    .menu(tr("查找上一个", "Find Previous"), Box::new(FindPrevious))
                    .separator()
                    .menu_with_disabled(
                        tr("切换注释", "Toggle Comment"),
                        Box::new(Comment),
                        comment.is_none(),
                    ),
                Panel::View => m
                    .menu_with_check(
                        tr("资源管理器", "Explorer"),
                        !layout.collapsed,
                        Box::new(Sidebar),
                    )
                    .menu_with_check(tr("自动换行", "Word Wrap"), layout.wrap, Box::new(Wrap))
                    .item(
                        item(tr("行号", "Line Numbers"), &weak, |s, w, cx| {
                            s.layout.line_numbers = Some(!s.layout.line_numbers.unwrap_or(true));
                            s.settings_changed(w, cx)
                        })
                        .checked(layout.line_numbers.unwrap_or(true)),
                    )
                    .separator()
                    .item(item(tr("全部折叠", "Fold All"), &weak, |s, _, cx| {
                        s.tabs[s.layout.active]
                            .editor
                            .update(cx, |s, cx| s.fold_all(cx))
                    }))
                    .item(item(tr("全部展开", "Unfold All"), &weak, |s, _, cx| {
                        s.tabs[s.layout.active]
                            .editor
                            .update(cx, |s, cx| s.unfold_all(cx))
                    }))
                    .separator()
                    .menu(tr("放大", "Zoom In"), Box::new(ZoomIn))
                    .menu(tr("缩小", "Zoom Out"), Box::new(ZoomOut))
                    .menu(tr("重置字号", "Reset Zoom"), Box::new(ResetZoom))
                    .menu(tr("切换主题", "Switch Theme"), Box::new(Appearance)),
                Panel::Format => {
                    let mut m = m;
                    for (mode, title) in [
                        (0, tr("以指定编码打开…", "Open with Encoding…")),
                        (1, tr("以指定编码重新打开", "Reopen with Encoding")),
                        (2, tr("转换编码", "Convert Encoding")),
                    ] {
                        let owner = weak.clone();
                        m = m.submenu(title, w, cx, move |mut m, _, _| {
                            for &label in storage::ENCODINGS {
                                m = m.item(item(label, &owner, move |s, w, cx| {
                                    if mode == 0 {
                                        s.pick_as(label, w, cx)
                                    } else if mode == 1 {
                                        s.reload(Some(label), w, cx)
                                    } else {
                                        s.convert_encoding(label, w, cx)
                                    }
                                }));
                            }
                            m.scrollable(true)
                        });
                    }
                    m = m.separator();
                    for eol in ["LF", "CRLF", "CR"] {
                        m = m.item(item(eol, &weak, move |s, w, cx| s.set_eol(eol, w, cx)));
                    }
                    m
                }
                Panel::Settings => {
                    let mut m = m;
                    for (mode, name) in [
                        (Mode::System, tr("跟随系统", "System")),
                        (Mode::Light, tr("浅色", "Light")),
                        (Mode::Dark, tr("深色", "Dark")),
                    ] {
                        m = m.item(
                            item(name, &weak, move |s, w, cx| {
                                s.layout.mode = mode;
                                s.settings_changed(w, cx)
                            })
                            .checked(layout.mode == mode),
                        );
                    }
                    let groups = [
                        (
                            tr("编辑字体", "Editor Font"),
                            vec![
                                "Consolas",
                                "Cascadia Mono",
                                "JetBrains Mono",
                                "Fira Code",
                                "Courier New",
                                "Menlo",
                                "DejaVu Sans Mono",
                                "monospace",
                            ],
                            layout.font_family.clone(),
                        ),
                        (
                            tr("字号", "Font Size"),
                            vec!["12", "13", "14", "15", "16", "18", "20", "24", "28", "32"],
                            layout.font_size.to_string(),
                        ),
                        (
                            tr("语法配色", "Syntax Palette"),
                            vec![
                                "default",
                                "vscode-dark",
                                "github-light",
                                "dracula",
                                "nord",
                                "tokyo-night",
                                "xcode-light",
                            ],
                            layout.syntax_theme.clone(),
                        ),
                        (
                            tr("缩进空格", "Indent Width"),
                            vec!["2", "4", "8"],
                            layout.tab_size.unwrap_or(4).to_string(),
                        ),
                        (
                            tr("界面语言", "Language"),
                            vec!["zh-CN", "en-US"],
                            layout.locale.clone(),
                        ),
                    ];
                    m = m.separator();
                    for (i, (title, options, current)) in groups.into_iter().enumerate() {
                        let owner = weak.clone();
                        m = m.submenu(title, w, cx, move |mut m, _, _| {
                            for &v in &options {
                                let name = match v {
                                    "zh-CN" => "简体中文",
                                    "en-US" => "English",
                                    _ => v,
                                };
                                m = m.item(
                                    item(name, &owner, move |s, w, cx| {
                                        match i {
                                            0 => s.layout.font_family = v.into(),
                                            1 => s.layout.font_size = v.parse().unwrap_or(14),
                                            2 => s.layout.syntax_theme = v.into(),
                                            3 => s.layout.tab_size = v.parse().ok(),
                                            _ => s.layout.locale = v.into(),
                                        }
                                        s.settings_changed(w, cx)
                                    })
                                    .checked(current == v),
                                );
                            }
                            m.scrollable(true)
                        });
                    }
                    m.separator().item(item(
                        tr("恢复外观默认值", "Reset Appearance"),
                        &weak,
                        |s, w, cx| {
                            let default = Layout::default();
                            s.layout.mode = default.mode;
                            s.layout.font_family = default.font_family;
                            s.layout.font_size = default.font_size;
                            s.layout.syntax_theme = default.syntax_theme;
                            s.layout.line_numbers = None;
                            s.layout.tab_size = None;
                            s.settings_changed(w, cx)
                        },
                    ))
                }
                Panel::Tab(id) => {
                    let mut m = m;
                    for (i, label) in [
                        tr("关闭当前标签", "Close Tab"),
                        tr("关闭左侧", "Close Left"),
                        tr("关闭右侧", "Close Right"),
                        tr("关闭其他", "Close Others"),
                        tr("关闭已保存", "Close Saved"),
                        tr("全部关闭", "Close All"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if i == 1 {
                            m = m.separator()
                        }
                        m = m.item(item(label, &weak, move |s, w, cx| {
                            let Some(idx) = s.tabs.iter().position(|t| t.id == id) else {
                                return;
                            };
                            let ids = s
                                .tabs
                                .iter()
                                .enumerate()
                                .filter(|(j, t)| match i {
                                    0 => *j == idx,
                                    1 => *j < idx,
                                    2 => *j > idx,
                                    3 => *j != idx,
                                    4 => !t.dirty,
                                    _ => true,
                                })
                                .map(|(_, t)| t.id)
                                .collect();
                            s.close_many(ids, w, cx)
                        }));
                    }
                    m
                }
            }
        })
    }

    pub(super) fn comment(&mut self, w: &mut Window, cx: &mut Cx) {
        use input::RopeExt;
        if self.composing(cx) {
            return;
        }
        let tab = &self.tabs[self.layout.active];
        let Some(style) = comment_style(tab.doc.path.as_deref()) else {
            return self.warn(
                self.tr(
                    "此文件格式不支持注释。",
                    "Comments are unavailable for this file type.",
                )
                .into(),
                cx,
            );
        };
        let changed = tab.editor.update(cx, |s, cx| {
            let selected = s.selected_range();
            let text = s.text();
            let first = text.offset_to_position(selected.start).line as usize;
            let mut last = text.offset_to_position(selected.end).line as usize;
            if last > first && text.line_start_offset(last) == selected.end {
                last -= 1
            }
            let start = text.line_start_offset(first);
            let end = text.line_end_offset(last);
            let block = text.slice(start..end).to_string();
            let Some(replacement) = style.toggle(&block) else {
                return false;
            };
            let len = replacement.len();
            s.set_selected_range(start..end, cx);
            s.replace_text_in_range(None, &replacement, w, cx);
            s.set_selected_range(start..start + len, cx);
            true
        });
        if !changed {
            self.warn(
                self.tr(
                    "选区含冲突的注释标记，已保留原文。",
                    "Conflicting comment delimiters. Text left unchanged.",
                )
                .into(),
                cx,
            );
        }
    }
}

#[derive(Clone, Copy)]
enum CommentStyle {
    Line(&'static str),
    Block(&'static str, &'static str),
}

fn comment_style(path: Option<&Path>) -> Option<CommentStyle> {
    // Syntax highlighting can be disabled on large files. The extension
    // remains meaningful even when the editor's active language is text.
    use CommentStyle::*;
    match language(path, 0) {
        "yaml" | "python" | "toml" => Some(Line("#")),
        "javascript" | "typescript" | "tsx" | "rust" => Some(Line("//")),
        "json"
            if path
                .and_then(Path::extension)
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonc")) =>
        {
            Some(Line("//"))
        }
        "html" | "markdown" => Some(Block("<!--", "-->")),
        "css" => Some(Block("/*", "*/")),
        _ => None,
    }
}

impl CommentStyle {
    fn toggle(self, block: &str) -> Option<String> {
        let (open, close) = match self {
            Self::Line(marker) => return Some(toggle(block, marker)),
            Self::Block(open, close) => (open, close),
        };
        if let Some(body) = block.strip_prefix(open).and_then(|s| s.strip_suffix(close)) {
            if body.contains(close) || body.contains(open) {
                return None;
            }
            let body = body.strip_prefix(' ').unwrap_or(body);
            return Some(body.strip_suffix(' ').unwrap_or(body).to_owned());
        }
        if block.contains(close) || block.contains(open) || (open == "<!--" && block.contains("--"))
        {
            return None;
        }
        Some(format!("{open} {block} {close}"))
    }
}

fn toggle(block: &str, marker: &str) -> String {
    let remove = block
        .split('\n')
        .all(|l| l.trim_start().starts_with(marker));
    block
        .split('\n')
        .map(|line| {
            let body = line.trim_start();
            let indent = &line[..line.len() - body.len()];
            if remove {
                let rest = &body[marker.len()..];
                format!("{indent}{}", rest.strip_prefix(' ').unwrap_or(rest))
            } else {
                format!("{indent}{marker} {body}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::{Path, comment_style, toggle};
    #[test]
    fn comment_roundtrip() {
        for text in ["", "  空白\n\t第二行\n", "fn main() {}"] {
            assert_eq!(toggle(&toggle(text, "//"), "//"), text);
        }
    }

    #[test]
    fn comments_respect_file_syntax() {
        for (path, expected) in [
            ("test.jsonc", "// 中文"),
            ("test.py", "# 中文"),
            ("test.tsx", "// 中文"),
            ("test.css", "/* 中文 */"),
            ("test.md", "<!-- 中文 -->"),
            ("test.HTML", "<!-- 中文 -->"),
        ] {
            let syntax = comment_style(Some(Path::new(path))).unwrap();
            assert_eq!(syntax.toggle("中文").unwrap(), expected);
            for text in ["", "  中文", "空白\n\t第二行\n"] {
                let commented = syntax.toggle(text).unwrap();
                assert_eq!(syntax.toggle(&commented).unwrap(), text);
            }
        }
        assert!(comment_style(Some(Path::new("标准.JSON"))).is_none());
        assert!(comment_style(None).is_none());
        let css = comment_style(Some(Path::new("a.css"))).unwrap();
        assert!(css.toggle("/* a */ b /* c */").is_none());
        let html = comment_style(Some(Path::new("a.html"))).unwrap();
        assert!(html.toggle("a --> b").is_none());
    }
}
