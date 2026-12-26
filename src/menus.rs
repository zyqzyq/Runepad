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
            M::action(
                tr("快速打开与切换标签…", "Quick Open and Switch Tab…"),
                SwitchTab,
            ),
            M::action(tr("命令面板…", "Command Palette…"), RunTool),
            M::action(
                tr("新建同语言文档", "New with Same Language"),
                NewSameLanguage,
            ),
            M::action(tr("处理磁盘冲突…", "Review Disk Conflict…"), ReviewConflict),
            M::submenu(Menu::new(tr("最近打开", "Open Recent")).items(recent)),
            M::action(tr("打开文件夹…", "Open Folder…"), Folder),
            M::action(tr("添加文件夹…", "Add Folder…"), AddFolder),
            M::action(tr("关闭所有文件夹", "Close All Folders"), CloseFolder),
            M::separator(),
            M::action(tr("保存", "Save"), Save),
            M::action(tr("另存为…", "Save As…"), SaveAs),
            M::action(tr("全部保存", "Save All"), SaveAll),
            M::action(tr("关闭标签", "Close Tab"), Close),
            M::action(tr("重新打开已关闭文件", "Reopen Closed File"), ReopenClosed),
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
            M::action(tr("跨文件查找…", "Find in Files…"), CrossSearch),
            M::action(
                tr("返回搜索结果", "Return to Search Results"),
                RecallResults,
            ),
            M::action(tr("下一处跨文件结果", "Next Search Result"), NextResult),
            M::action(
                tr("上一处跨文件结果", "Previous Search Result"),
                PreviousResult,
            ),
            M::action(tr("下一处未保存改动", "Next Unsaved Change"), NextChange),
            M::action(
                tr("上一处未保存改动", "Previous Unsaved Change"),
                PreviousChange,
            ),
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
    Language,
    Tab(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseScope {
    Current,
    Left,
    Right,
    Others,
    Saved,
    All,
}

impl CloseScope {
    // Use the same predicate when opening the menu and when the user acts.
    // Positions, pin state and save status may change between these events.
    fn targets(self, tabs: &[Tab], at: usize) -> impl Iterator<Item = usize> + '_ {
        tabs.iter().enumerate().filter_map(move |(i, tab)| {
            if tab.tools.pinned && self != Self::Current {
                return None;
            }
            let include = match self {
                Self::Current => i == at,
                Self::Left => i < at,
                Self::Right => i > at,
                Self::Others => i != at,
                Self::Saved => tab.can_close_saved(),
                Self::All => true,
            };
            include.then_some(tab.id)
        })
    }
}

type Builder = Box<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

impl Workspace {
    pub(super) fn menu(&self, panel: Panel, cx: &Cx) -> Builder {
        let weak = cx.weak_entity();
        Box::new(move |m, w, cx| {
            let Ok(s) = weak.read_with(cx, |s, _| {
                (
                    s.layout.clone(),
                    s.pane_widths(w.viewport_size()).0 > px(0.),
                    s.tabs.get(s.layout.active).map(|t| {
                        (
                            (t.id, t.revision),
                            t.editor.clone(),
                            comment_for(t),
                            t.doc.eol.clone(),
                            t.doc.encoding.clone(),
                        )
                    }),
                )
            }) else {
                return m;
            };
            let (layout, tree_visible, Some((target, editor, comment, current_eol, encoding))) = s
            else {
                return m;
            };
            // The editor may change before the next paint dismisses a stale menu.
            let still_current = move |s: &Workspace| {
                s.tabs
                    .get(s.layout.active)
                    .is_some_and(|t| (t.id, t.revision) == target)
            };
            let english = layout.locale == "en-US";
            let tr = move |zh: &'static str, en: &'static str| if english { en } else { zh };
            let m = m.action_context(editor.focus_handle(cx));
            match panel {
                Panel::File => {
                    let has_conflict = weak.read_with(cx, |s, _| s.has_conflict()).unwrap_or(false);
                    let recents = layout.recent.clone();
                    let folders = layout.recent_folders.clone();
                    let folder_owner = weak.clone();
                    let empty = tr("暂无记录", "No recent files");
                    let clear = tr("清空记录", "Clear Recent");
                    let owner = weak.clone();
                    m.menu(tr("新建", "New"), Box::new(New))
                        .when(has_conflict, |m| {
                            m.item(item(
                                tr("处理磁盘冲突…", "Review Disk Conflict…"),
                                &weak,
                                |s, _, cx| s.review_conflict(cx),
                            ))
                        })
                        .item(item(
                            tr("新建同语言文档", "New with Same Language"),
                            &weak,
                            |s, w, cx| s.new_same_language(w, cx),
                        ))
                        .menu(tr("打开文件…", "Open…"), Box::new(Open))
                        .menu(
                            tr("快速打开与切换标签…", "Quick Open and Switch Tab…"),
                            Box::new(SwitchTab),
                        )
                        .menu(tr("命令面板…", "Command Palette…"), Box::new(RunTool))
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
                        .menu(
                            tr("重新打开已关闭文件", "Reopen Closed File"),
                            Box::new(ReopenClosed),
                        )
                        .menu(tr("打开文件夹…", "Open Folder…"), Box::new(Folder))
                        .menu(tr("添加文件夹…", "Add Folder…"), Box::new(AddFolder))
                        .submenu(
                            tr("最近打开的文件夹", "Recent Folders"),
                            w,
                            cx,
                            move |mut m, _, _| {
                                if folders.is_empty() {
                                    return m.item(
                                        Item::new(tr("暂无记录", "No recent folders"))
                                            .disabled(true),
                                    );
                                }
                                for root in &folders {
                                    let path = root.clone();
                                    m = m.item(item(
                                        display_path(root),
                                        &folder_owner,
                                        move |s, w, cx| s.open_history_root(path.clone(), w, cx),
                                    ));
                                }
                                m.scrollable(true).separator().item(item(
                                    tr("清空文件夹记录", "Clear Recent Folders"),
                                    &folder_owner,
                                    |s, _, cx| {
                                        s.layout.recent_folders.clear();
                                        s.schedule(cx);
                                        cx.notify();
                                    },
                                ))
                            },
                        )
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
                        .item(item(
                            tr("本地历史…", "Local History…"),
                            &weak,
                            move |s, w, cx| {
                                if still_current(s) {
                                    s.show_history(w, cx)
                                }
                            },
                        ))
                        .menu(tr("关闭标签", "Close Tab"), Box::new(Close))
                        .menu(tr("退出", "Quit"), Box::new(Quit))
                }
                Panel::Language => languages(m, &weak, target.0, layout.locale == "en-US", cx),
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
                    .menu(tr("跨文件查找…", "Find in Files…"), Box::new(CrossSearch))
                    .menu(
                        tr("返回搜索结果", "Return to Search Results"),
                        Box::new(RecallResults),
                    )
                    .menu(
                        tr("下一处跨文件结果", "Next Search Result"),
                        Box::new(NextResult),
                    )
                    .menu(
                        tr("上一处跨文件结果", "Previous Search Result"),
                        Box::new(PreviousResult),
                    )
                    .menu(
                        tr("下一处未保存改动", "Next Unsaved Change"),
                        Box::new(NextChange),
                    )
                    .menu(
                        tr("上一处未保存改动", "Previous Unsaved Change"),
                        Box::new(PreviousChange),
                    )
                    .item(item(
                        tr("查找所有已打开文档…", "Find in Open Documents…"),
                        &weak,
                        |s, w, cx| s.show_explore(explore::Scope::Open, w, cx),
                    ))
                    .item(item(
                        tr("按文件名查找…", "Find by File Name…"),
                        &weak,
                        |s, w, cx| s.show_explore(explore::Scope::Names, w, cx),
                    ))
                    .item(item(
                        tr("筛选行与多色标记…", "Filter Lines and Highlight…"),
                        &weak,
                        |s, w, cx| s.show_explore(explore::Scope::Lines, w, cx),
                    ))
                    .menu(tr("跳转到行", "Go to Line"), Box::new(search::GoToLine))
                    .item(item(
                        tr("打开光标处路径", "Open Path at Cursor"),
                        &weak,
                        move |s, w, cx| {
                            if still_current(s) {
                                s.open_path_at_cursor(w, cx)
                            }
                        },
                    ))
                    .submenu(tr("行书签", "Bookmarks"), w, cx, move |m, _, _| {
                        m.menu(tr("切换书签", "Toggle Bookmark"), Box::new(MarkLine))
                            .menu(tr("下一书签", "Next Bookmark"), Box::new(NextMark))
                            .menu(tr("上一书签", "Previous Bookmark"), Box::new(PreviousMark))
                    })
                    .scrollable(true)
                    .separator()
                    .menu_with_disabled(
                        tr("切换注释", "Toggle Comment"),
                        Box::new(Comment),
                        comment.is_none(),
                    ),
                Panel::View => {
                    let preview_owner = weak.clone();

                    m.submenu(
                        tr("比较与预览", "Compare and Preview"),
                        w,
                        cx,
                        move |mut m, _, _| {
                            use previewer::Kind::*;
                            for (kind, title) in [
                                (Tabs, tr("与其他标签比较…", "Compare with Another Tab…")),
                                (Disk, tr("与磁盘版本比较", "Compare with Disk")),
                                (Clipboard, tr("与剪贴板比较", "Compare with Clipboard")),
                                (Markdown, tr("预览 Markdown", "Markdown Preview")),
                                (Tail, tr("实时追踪日志…", "Follow Log…")),
                                (LargeFile, tr("只读浏览大文件…", "Browse Large File…")),
                            ] {
                                m = m.item(item(title, &preview_owner, move |s, w, cx| {
                                    if still_current(s) {
                                        s.show_preview(kind, w, cx)
                                    }
                                }));
                            }
                            m
                        },
                    )
                    .separator()
                    .item(
                        item(
                            tr("显示空白与换行", "Show Whitespace and Line Breaks"),
                            &weak,
                            |s, w, cx| s.toggle_whitespace(w, cx),
                        )
                        .checked(layout.whitespace),
                    )
                    .menu(tr("专注模式", "Focus Mode"), Box::new(FocusMode))
                    .menu_with_check(
                        tr("资源管理器", "Explorer"),
                        tree_visible,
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
                    .menu(tr("切换主题", "Switch Theme"), Box::new(Appearance))
                    .scrollable(true)
                }
                Panel::Format | Panel::Endings => {
                    let mut m = m;
                    if matches!(panel, Panel::Format) {
                        let english = layout.locale == "en-US";
                        let owner = weak.clone();
                        m = m.submenu(
                            tr("语言模式", "Language Mode"),
                            w,
                            cx,
                            move |m, _, cx| languages(m, &owner, target.0, english, cx),
                        );
                        m = crate::transform::menu(m, w, cx, &weak, target, english).separator();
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
                    use CloseScope::*;
                    let choices = [
                        (Current, tr("关闭当前标签", "Close Tab")),
                        (Left, tr("关闭左侧", "Close Left")),
                        (Right, tr("关闭右侧", "Close Right")),
                        (Others, tr("关闭其他", "Close Others")),
                        (Saved, tr("关闭已保存", "Close Saved")),
                        (All, tr("全部关闭", "Close All")),
                    ];
                    let Ok(Some((choices, path, pinned))) = weak.read_with(cx, |s, _| {
                        let at = s.tabs.iter().position(|t| t.id == id)?;
                        Some((
                            choices.map(|(scope, label)| {
                                (scope, label, scope.targets(&s.tabs, at).next().is_none())
                            }),
                            s.tabs[at].doc.path.clone(),
                            s.tabs[at].tools.pinned,
                        ))
                    }) else {
                        return m;
                    };
                    let mut m = m
                        .item(item(
                            if pinned {
                                tr("取消固定", "Unpin Tab")
                            } else {
                                tr("固定标签", "Pin Tab")
                            },
                            &weak,
                            move |s, _, cx| s.pin(id, cx),
                        ))
                        .when_some(path, |m, path| {
                            let reveal = path.clone();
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
                            .item(
                                Item::new(tr("在文件管理器中显示", "Show in File Manager"))
                                    .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                            )
                            .item(Item::new(tr("复制文件路径", "Copy File Path")).on_click(
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(display_path(
                                        &path,
                                    )));
                                },
                            ))
                            .separator()
                        });
                    for (scope, label, disabled) in choices {
                        if scope == Left {
                            m = m.separator()
                        }
                        m = m.item(
                            item(label, &weak, move |s, w, cx| {
                                let Some(idx) = s.tabs.iter().position(|t| t.id == id) else {
                                    return;
                                };
                                if scope == Current {
                                    s.close_one(id, w, cx);
                                } else {
                                    let ids = scope.targets(&s.tabs, idx).collect();
                                    s.close_many(ids, w, cx);
                                }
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
        let style = match tab.syntax() {
            "rust" | "javascript" | "typescript" | "tsx" | "css" | "java" | "go" | "sql" => {
                CommentStyle::Block("/*", "*/")
            }
            "html" | "xml" | "markdown" => CommentStyle::Block("<!--", "-->"),
            _ => return,
        };
        self.transform_comments(false, style, w, cx);
    }

    pub(super) fn comment(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &self.tabs[self.layout.active];
        let Some(style) = comment_for(tab) else {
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

fn languages(
    mut menu: PopupMenu,
    weak: &WeakEntity<Workspace>,
    id: usize,
    english: bool,
    cx: &App,
) -> PopupMenu {
    let mode = weak
        .read_with(cx, |s, _| {
            s.tabs
                .iter()
                .find(|t| t.id == id)
                .and_then(|t| t.tools.mode)
        })
        .ok()
        .flatten();
    menu = menu
        .item(
            item(
                if english {
                    "Auto Detect"
                } else {
                    "自动识别"
                },
                weak,
                move |s, w, cx| s.change_language(id, None, w, cx),
            )
            .checked(mode.is_none()),
        )
        .separator();
    for &(value, title) in desk::LANGUAGES {
        let label = if !english && value == "text" {
            "纯文本"
        } else {
            title
        };
        menu = menu.item(
            item(label, weak, move |s, w, cx| {
                s.change_language(id, Some(value), w, cx)
            })
            .checked(mode == Some(value)),
        );
    }
    menu.scrollable(true)
}

fn comment_for(tab: &Tab) -> Option<CommentStyle> {
    if let Some(mode) = tab.tools.mode {
        return style(mode, tab.doc.path.as_deref(), tab.scratch.as_ref());
    }
    comment_style(tab.doc.path.as_deref(), tab.scratch.as_ref())
}

fn comment_style(path: Option<&Path>, scratch: Option<&session::Scratch>) -> Option<CommentStyle> {
    // Syntax highlighting can be disabled on large files. The extension
    // remains meaningful even when the editor's active language is text.
    style(syntax_language(path, scratch), path, scratch)
}
fn style(
    lang: &str,
    path: Option<&Path>,
    scratch: Option<&session::Scratch>,
) -> Option<CommentStyle> {
    use CommentStyle::*;
    match lang {
        "sql" => Some(Line("--")),
        "ini" => Some(Line(";")),
        "properties" | "bash" => Some(Line("#")),
        "go" | "java" => Some(Line("//")),
        "xml" => Some(Block("<!--", "-->")),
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

#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests {
    use super::CloseScope::*;
    use crate::ui_tests::Fixture;
    use gpui_kit::{AppContext, TestAppContext};

    #[gpui_kit::test]
    fn close_menu_only_allows_explicit_close_for_pinned_tabs(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "modified");
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let first = s.tabs[0].id;
                s.pin(first, cx);
                s.new_tab(w, cx);
                let second = s.tabs[1].id;
                assert!(Left.targets(&s.tabs, 1).next().is_none());
                assert!(Others.targets(&s.tabs, 1).next().is_none());
                assert!(Right.targets(&s.tabs, 0).eq([second]));
                assert!(All.targets(&s.tabs, 0).eq([second]));
                s.pin(second, cx);
                for scope in [Left, Right, Others, Saved, All] {
                    assert!(scope.targets(&s.tabs, 0).next().is_none());
                    assert!(scope.targets(&s.tabs, 1).next().is_none());
                }
                assert!(Current.targets(&s.tabs, 0).eq([first]));
                assert!(Current.targets(&s.tabs, 1).eq([second]));
            })
        })
        .unwrap();
        app.render(cx);
    }
}
