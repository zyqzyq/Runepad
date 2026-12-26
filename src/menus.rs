use super::*;
use crate::ui::*;
use component::{
    input,
    menu::{PopupMenu, PopupMenuItem as Item},
};

use gpui_kit as gpui;
use gpui_kit::prelude::FluentBuilder;

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = runepad, no_json)]
pub(super) struct OpenRecent(pub PathBuf);

pub(super) fn display_path(path: &Path) -> String {
    let name = path.to_string_lossy();
    if cfg!(windows) {
        if let Some(unc) = name.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}");
        }
        return name.trim_start_matches(r"\\?\").to_string();
    }
    name.into_owned()
}

pub(super) fn native(layout: &Layout, cx: &App) {
    let tr = |zh: &'static str, en: &'static str| if layout.locale == "en-US" { en } else { zh };
    use MenuItem as M;
    let mut recent = layout
        .recent
        .iter()
        .map(|p| M::action(display_path(p), OpenRecent(p.clone())))
        .collect::<Vec<_>>();
    if !recent.is_empty() {
        recent.push(M::separator());
    }
    recent.push(M::action(tr("清空记录", "Clear Recent"), ClearRecent));
    cx.set_menus([
        Menu::new("Runepad").items([
            M::action(tr("设置", "Settings"), Preferences),
            M::separator(),
            M::action(tr("退出", "Quit"), Quit),
        ]),
        Menu::new(tr("文件", "File")).items([
            M::action(tr("新建", "New"), New),
            M::action(tr("打开…", "Open…"), Open),
            M::action(tr("切换标签…", "Switch Tab…"), SwitchTab),
            M::submenu(Menu::new(tr("最近打开", "Open Recent")).items(recent)),
            M::action(tr("打开文件夹…", "Open Folder…"), Folder),
            M::action(tr("添加文件夹…", "Add Folder…"), AddFolder),
            M::action(tr("关闭所有文件夹", "Close All Folders"), CloseFolder),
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
        Menu::new(tr("视图", "View")).items([
            M::action(tr("专注模式", "Focus Mode"), FocusMode),
            M::action(tr("资源管理器", "Explorer"), Sidebar),
            M::action(tr("定位当前文件", "Reveal Active File"), RevealFile),
            M::action(tr("自动换行", "Word Wrap"), Wrap),
        ]),
    ]);
}

pub(super) fn item(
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
    Endings,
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
                    s.tabs.get(s.layout.active).map(|t| {
                        (
                            (t.id, t.revision),
                            t.editor.clone(),
                            comment_style(t.doc.path.as_deref(), t.scratch.as_ref()),
                            t.doc.eol.clone(),
                            t.doc.encoding.clone(),
                        )
                    }),
                )
            }) else {
                return m;
            };
            let (layout, Some((target, editor, comment, current_eol, encoding))) = s else {
                return m;
            };
            // The editor may change before the next paint dismisses a stale menu.
            let still_current = move |s: &Workspace| {
                s.tabs
                    .get(s.layout.active)
                    .is_some_and(|t| (t.id, t.revision) == target)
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
                        .menu(tr("切换标签…", "Switch Tab…"), Box::new(SwitchTab))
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
                                        display_path(path),
                                        &owner,
                                        move |s, w, cx| s.open_recent(p.clone(), w, cx),
                                    ));
                                }
                                m.scrollable(true).separator().item(item(
                                    clear,
                                    &owner,
                                    |s, _, cx| s.clear_recent(cx),
                                ))
                            },
                        )
                        .menu(tr("打开文件夹…", "Open Folder…"), Box::new(Folder))
                        .menu(tr("添加文件夹…", "Add Folder…"), Box::new(AddFolder))
                        .item(
                            item(
                                tr("关闭所有文件夹", "Close All Folders"),
                                &weak,
                                |s, _, cx| s.close_folder(cx),
                            )
                            .disabled(layout.root.is_none()),
                        )
                        .separator()
                        .menu(tr("保存", "Save"), Box::new(Save))
                        .menu(tr("另存为…", "Save As…"), Box::new(SaveAs))
                        .menu(tr("全部保存", "Save All"), Box::new(SaveAll))
                        .item(item(
                            tr("从磁盘重新加载", "Reload from Disk"),
                            &weak,
                            move |s, w, cx| {
                                if still_current(s) {
                                    s.reload(None, w, cx);
                                }
                            },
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
                    .menu(tr("跳转到行", "Go to Line"), Box::new(search::GoToLine))
                    .separator()
                    .menu_with_disabled(
                        tr("切换注释", "Toggle Comment"),
                        Box::new(Comment),
                        comment.is_none(),
                    ),
                Panel::View => m
                    .menu(tr("专注模式", "Focus Mode"), Box::new(FocusMode))
                    .menu_with_check(
                        tr("资源管理器", "Explorer"),
                        !layout.collapsed,
                        Box::new(Sidebar),
                    )
                    .menu(
                        tr("定位当前文件", "Reveal Active File"),
                        Box::new(RevealFile),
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
                        s.fold(true, true, cx)
                    }))
                    .item(item(tr("全部展开", "Unfold All"), &weak, |s, _, cx| {
                        s.fold(false, true, cx)
                    }))
                    .separator()
                    .menu(tr("放大", "Zoom In"), Box::new(ZoomIn))
                    .menu(tr("缩小", "Zoom Out"), Box::new(ZoomOut))
                    .menu(tr("重置字号", "Reset Zoom"), Box::new(ResetZoom))
                    .menu(tr("切换主题", "Switch Theme"), Box::new(Appearance)),
                Panel::Format | Panel::Endings => {
                    let mut m = m;
                    if matches!(panel, Panel::Format) {
                        for (mode, title) in [
                            (0, tr("以指定编码打开…", "Open with Encoding…")),
                            (1, tr("以指定编码重新打开", "Reopen with Encoding")),
                            (2, tr("转换编码", "Convert Encoding")),
                        ] {
                            let owner = weak.clone();
                            let encoding = encoding.clone();
                            m = m.submenu(title, w, cx, move |mut m, _, _| {
                                for &label in storage::ENCODINGS {
                                    m = m.item(
                                        item(label, &owner, move |s, w, cx| {
                                            if mode == 0 {
                                                s.pick_as(label, w, cx)
                                            } else if still_current(s) {
                                                if mode == 1 {
                                                    s.reload(Some(label), w, cx)
                                                } else {
                                                    s.convert_encoding(label, w, cx)
                                                }
                                            }
                                        })
                                        .checked(mode == 2 && label == encoding),
                                    );
                                }
                                m.scrollable(true)
                            });
                        }
                        m = m.separator();
                    }
                    for eol in ["LF", "CRLF", "CR"] {
                        m = m.item(
                            item(eol, &weak, move |s, w, cx| {
                                if still_current(s) {
                                    s.set_eol(eol, w, cx);
                                }
                            })
                            .checked(eol == current_eol),
                        );
                    }
                    m
                }
                Panel::Tab(id) => {
                    let Ok(Some((at, len, saved, path))) = weak.read_with(cx, |s, _| {
                        let at = s.tabs.iter().position(|t| t.id == id)?;
                        Some((
                            at,
                            s.tabs.len(),
                            s.tabs.iter().any(Tab::can_close_saved),
                            s.tabs[at].doc.path.clone(),
                        ))
                    }) else {
                        return m;
                    };
                    let mut m = m.when_some(path, |m, path| {
                        m.item(item(
                            tr("在文件树中定位", "Reveal in File Tree"),
                            &weak,
                            move |s, w, cx| {
                                if let Some(index) = s.tabs.iter().position(|t| t.id == id)
                                    && !s.composing(cx)
                                {
                                    s.activate(index, w, cx);
                                    s.reveal_active(cx);
                                }
                            },
                        ))
                        .item(Item::new(tr("复制文件路径", "Copy File Path")).on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(display_path(
                                    &path,
                                )));
                            },
                        ))
                        .separator()
                    });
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
                        let disabled = match i {
                            1 => at == 0,
                            2 => at + 1 == len,
                            3 => len == 1,
                            4 => !saved,
                            _ => false,
                        };
                        m = m.item(
                            item(label, &weak, move |s, w, cx| {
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
                                        4 => t.can_close_saved(),
                                        _ => true,
                                    })
                                    .map(|(_, t)| t.id)
                                    .collect();
                                s.close_many(ids, w, cx)
                            })
                            .disabled(disabled),
                        );
                    }
                    m
                }
            }
        })
    }

    pub(super) fn block_comment(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &self.tabs[self.layout.active];
        let style = match syntax_language(tab.doc.path.as_deref(), tab.scratch.as_ref()) {
            "rust" | "javascript" | "typescript" | "tsx" | "css" => CommentStyle::Block("/*", "*/"),
            "html" | "markdown" => CommentStyle::Block("<!--", "-->"),
            _ => return,
        };
        self.transform_comments(false, style, w, cx);
    }

    pub(super) fn comment(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &self.tabs[self.layout.active];
        let Some(style) = comment_style(tab.doc.path.as_deref(), tab.scratch.as_ref()) else {
            return self.warn(
                self.tr(
                    "此文件格式不支持注释。",
                    "Comments are unavailable for this file type.",
                )
                .into(),
                cx,
            );
        };
        self.transform_comments(true, style, w, cx);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum CommentStyle {
    Line(&'static str),
    Block(&'static str, &'static str),
}

impl Tab {
    pub(super) fn can_close_saved(&self) -> bool {
        !self.dirty && !self.saving && self.doc.path.is_some() && self.doc.fingerprint.is_some()
    }
}

fn comment_style(path: Option<&Path>, scratch: Option<&session::Scratch>) -> Option<CommentStyle> {
    // Syntax highlighting can be disabled on large files. The extension
    // remains meaningful even when the editor's active language is text.
    use CommentStyle::*;
    match syntax_language(path, scratch) {
        "yaml" | "python" | "toml" => Some(Line("#")),
        "javascript" | "typescript" | "tsx" | "rust" => Some(Line("//")),
        "json"
            if path
                .or_else(|| scratch.map(|m| Path::new(&m.name)))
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

#[cfg(test)]
mod tests {
    use super::{CommentStyle::*, Path, comment_style};

    #[test]
    fn comments_respect_file_syntax() {
        for (path, expected) in [
            ("test.jsonc", Line("//")),
            ("test.py", Line("#")),
            ("test.tsx", Line("//")),
            ("test.css", Block("/*", "*/")),
            ("test.md", Block("<!--", "-->")),
            ("test.HTML", Block("<!--", "-->")),
        ] {
            assert_eq!(comment_style(Some(Path::new(path)), None), Some(expected));
        }
        assert!(comment_style(Some(Path::new("标准.JSON")), None).is_none());
        assert!(comment_style(None, None).is_none());
    }
}
