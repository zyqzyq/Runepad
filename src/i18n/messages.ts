import type { AppLocale } from "@/stores/settingsStore";

export type MessageKey =
  | "settings.title"
  | "settings.close"
  | "settings.apply"
  | "settings.confirm"
  | "settings.resetDefault"
  | "settings.tab.appearance"
  | "settings.tab.editor"
  | "settings.tab.language"
  | "settings.theme.label"
  | "settings.theme.light"
  | "settings.theme.dark"
  | "settings.theme.system"
  | "settings.font.family"
  | "settings.font.size"
  | "settings.font.preset.default"
  | "settings.font.preset.cascadia"
  | "settings.font.preset.consolas"
  | "settings.font.preset.jetbrains"
  | "settings.font.preset.fira"
  | "settings.syntaxTheme.label"
  | "settings.syntaxTheme.default"
  | "settings.syntaxTheme.vscodeDark"
  | "settings.syntaxTheme.githubLight"
  | "settings.syntaxTheme.dracula"
  | "settings.syntaxTheme.nord"
  | "settings.syntaxTheme.tokyoNight"
  | "settings.syntaxTheme.xcodeLight"
  | "settings.locale.label"
  | "settings.locale.zh"
  | "settings.locale.en"
  | "header.appName"
  | "header.menu.file"
  | "header.menu.edit"
  | "header.newFile"
  | "header.openFile"
  | "header.saveFile"
  | "header.closeTab"
  | "header.recentFiles"
  | "header.openFolder"
  | "header.closeFolder"
  | "header.find"
  | "header.replace"
  | "header.settings"
  | "header.minimize"
  | "header.maximize"
  | "header.restore"
  | "header.closeWindow"
  | "header.administrator"
  | "recent.title"
  | "recent.description.empty"
  | "recent.description.list"
  | "recent.clear"
  | "recent.close"
  | "closeTab.title"
  | "closeTab.description"
  | "closeTab.cancel"
  | "closeTab.discard"
  | "closeTab.save"
  | "permissionSave.title"
  | "permissionSave.description"
  | "permissionSave.cancel"
  | "permissionSave.confirm"
  | "permissionSave.launching"
  | "fileChange.title"
  | "fileChange.description"
  | "fileChange.keep"
  | "fileChange.discardReload"
  | "sidebar.explorer"
  | "sidebar.expand"
  | "sidebar.collapse"
  | "tab.untitled"
  | "tab.untitledN"
  | "tab.unsaved"
  | "tab.dragReorder"
  | "tab.close"
  | "tab.closeCurrent"
  | "tab.closeLeft"
  | "tab.closeRight"
  | "tab.closeAll"
  | "tab.closeSaved"
  | "tab.scrollLeft"
  | "tab.scrollRight"
  | "status.lineCol"
  | "status.words"
  | "status.largeFile"
  | "editor.unavailable"
  | "editor.retry"
  | "toast.savedOversize"
  | "toast.saveAsHint"
  | "toast.fileBusy"
  | "toast.destinationOpen"
  | "toast.changedDuringSave"
  | "toast.changedDuringHandoff"
  | "toast.documentNotReady"
  | "toast.sessionMissingDraft"
  | "toast.sessionCloseBusy"
  | "dialog.closeWithoutSession"
  | "toast.sessionRestoreBlocked"
  | "toast.sessionSaveFailed"
  | "explorer.emptyFolder"
  | "dialog.filter.textFiles"
  | "dialog.filter.allFiles"
  | "toast.saved"
  | "toast.elevatedOpened"
  | "toast.sessionRestoreFailed"
  | "toast.fileWatchFailed"
  | "toast.reloadFailed"
  | "toast.error";

const zhCN: Record<MessageKey, string> = {
  "settings.title": "设置",
  "settings.close": "关闭",
  "settings.apply": "应用",
  "settings.confirm": "确认",
  "settings.resetDefault": "恢复默认",
  "settings.tab.appearance": "外观",
  "settings.tab.editor": "编辑器",
  "settings.tab.language": "语言",
  "settings.theme.label": "主题",
  "settings.theme.light": "浅色",
  "settings.theme.dark": "深色",
  "settings.theme.system": "跟随系统",
  "settings.font.family": "字体",
  "settings.font.size": "字号",
  "settings.font.preset.default": "系统默认",
  "settings.font.preset.cascadia": "Cascadia Mono",
  "settings.font.preset.consolas": "Consolas",
  "settings.font.preset.jetbrains": "JetBrains Mono",
  "settings.font.preset.fira": "Fira Code",
  "settings.syntaxTheme.label": "语法主题",
  "settings.syntaxTheme.default": "Runepad 默认",
  "settings.syntaxTheme.vscodeDark": "VS Code Dark",
  "settings.syntaxTheme.githubLight": "GitHub Light",
  "settings.syntaxTheme.dracula": "Dracula",
  "settings.syntaxTheme.nord": "Nord",
  "settings.syntaxTheme.tokyoNight": "Tokyo Night",
  "settings.syntaxTheme.xcodeLight": "Xcode Light",
  "settings.locale.label": "界面语言",
  "settings.locale.zh": "简体中文",
  "settings.locale.en": "English",
  "header.appName": "Runepad",
  "header.menu.file": "文件",
  "header.menu.edit": "编辑",
  "header.newFile": "新建",
  "header.openFile": "打开文件",
  "header.saveFile": "保存",
  "header.closeTab": "关闭标签",
  "header.recentFiles": "最近文件",
  "header.openFolder": "打开文件夹",
  "header.closeFolder": "关闭文件夹",
  "header.find": "查找",
  "header.replace": "替换",
  "header.settings": "设置",
  "header.minimize": "最小化",
  "header.maximize": "最大化",
  "header.restore": "还原",
  "header.closeWindow": "关闭窗口",
  "header.administrator": "管理员窗口",
  "recent.title": "最近打开",
  "recent.description.empty": "暂无最近文件。打开或保存文件后会出现在这里。",
  "recent.description.list": "选择要打开的文件。",
  "recent.clear": "清空列表",
  "recent.close": "关闭",
  "closeTab.title": "未保存的更改",
  "closeTab.description": "“{filename}”有未保存的更改。不保存并关闭？",
  "closeTab.cancel": "取消",
  "closeTab.discard": "不保存",
  "closeTab.save": "保存",
  "permissionSave.title": "需要管理员权限",
  "permissionSave.description":
    "“{filename}”无法使用当前权限保存。是否在独立的管理员窗口中继续编辑？",
  "permissionSave.cancel": "取消",
  "permissionSave.confirm": "在管理员窗口中打开",
  "permissionSave.launching": "正在请求权限…",
  "fileChange.title": "文件已在磁盘上更改",
  "fileChange.description":
    "“{filename}”有未保存的编辑。保留当前编辑，还是丢弃修改并加载本地文件？",
  "fileChange.keep": "保留当前编辑",
  "fileChange.discardReload": "丢弃并加载",
  "sidebar.explorer": "资源管理器",
  "sidebar.expand": "展开侧栏",
  "sidebar.collapse": "折叠侧栏",
  "tab.untitled": "未命名",
  "tab.untitledN": "未命名-{n}",
  "tab.unsaved": "有未保存的更改",
  "tab.dragReorder": "拖动以重新排序 {filename}",
  "tab.close": "关闭 {filename}",
  "tab.closeCurrent": "关闭当前",
  "tab.closeLeft": "关闭左侧所有",
  "tab.closeRight": "关闭右侧所有",
  "tab.closeAll": "关闭所有",
  "tab.closeSaved": "关闭所有已保存的",
  "tab.scrollLeft": "向左滚动标签",
  "tab.scrollRight": "向右滚动标签",
  "status.lineCol": "行 {line}，列 {col}",
  "status.words": "{count} 词",
  "status.largeFile": "大文件 · 已停用语法高亮",
  "editor.unavailable": "无法读取「{filename}」。请检查文件位置和权限。",
  "editor.retry": "重新读取",
  "toast.savedOversize": "文件已保存，大小超过 10 MiB，当前版本无法重新打开。",
  "toast.saveAsHint": "如果磁盘上的文件已更改，可用 Ctrl+Shift+S 另存副本。",
  "toast.fileBusy": "请先等待文件操作完成并确认输入法候选。",
  "toast.destinationOpen": "该文件已在其他标签中打开，请选择其他路径。",
  "toast.changedDuringSave": "已保存较早的版本，最新修改仍未保存。",
  "toast.changedDuringHandoff": "管理员窗口已打开较早的版本，最新修改仍保留在当前标签中。",
  "toast.documentNotReady": "正文尚未就绪，无法保存。",
  "toast.sessionMissingDraft": "找不到「{filename}」的草稿，已停止覆盖会话。",
  "toast.sessionCloseBusy": "正在恢复、保存或输入，或文档已更新，请稍后再次关闭窗口。",
  "dialog.closeWithoutSession": "无法保存会话。{message}\n\n所有文档都已保存。仍要退出吗？下次启动可能恢复旧标签和旧草稿。",
  "toast.sessionRestoreBlocked": "原会话读取失败，已暂停自动保存。请手动保存当前文件后关闭。",
  "toast.sessionSaveFailed": "会话保存失败，请先保存文档或重试。{message}",
  "explorer.emptyFolder": "文件夹为空",
  "dialog.filter.textFiles": "文本文件",
  "dialog.filter.allFiles": "所有文件",
  "toast.saved": "已保存 {filename}",
  "toast.elevatedOpened": "已在管理员窗口中打开 {filename}",
  "toast.sessionRestoreFailed": "会话恢复失败：{message}",
  "toast.fileWatchFailed": "文件监视失败：{message}",
  "toast.reloadFailed": "无法重新加载 {filename}：{message}",
  "toast.error": "{message}",
};

const enUS: Record<MessageKey, string> = {
  "settings.title": "Settings",
  "settings.close": "Close",
  "settings.apply": "Apply",
  "settings.confirm": "OK",
  "settings.resetDefault": "Restore defaults",
  "settings.tab.appearance": "Appearance",
  "settings.tab.editor": "Editor",
  "settings.tab.language": "Language",
  "settings.theme.label": "Theme",
  "settings.theme.light": "Light",
  "settings.theme.dark": "Dark",
  "settings.theme.system": "System",
  "settings.font.family": "Font",
  "settings.font.size": "Font size",
  "settings.font.preset.default": "System default",
  "settings.font.preset.cascadia": "Cascadia Mono",
  "settings.font.preset.consolas": "Consolas",
  "settings.font.preset.jetbrains": "JetBrains Mono",
  "settings.font.preset.fira": "Fira Code",
  "settings.syntaxTheme.label": "Syntax theme",
  "settings.syntaxTheme.default": "Runepad default",
  "settings.syntaxTheme.vscodeDark": "VS Code Dark",
  "settings.syntaxTheme.githubLight": "GitHub Light",
  "settings.syntaxTheme.dracula": "Dracula",
  "settings.syntaxTheme.nord": "Nord",
  "settings.syntaxTheme.tokyoNight": "Tokyo Night",
  "settings.syntaxTheme.xcodeLight": "Xcode Light",
  "settings.locale.label": "Interface language",
  "settings.locale.zh": "简体中文",
  "settings.locale.en": "English",
  "header.appName": "Runepad",
  "header.menu.file": "File",
  "header.menu.edit": "Edit",
  "header.newFile": "New file",
  "header.openFile": "Open file",
  "header.saveFile": "Save",
  "header.closeTab": "Close tab",
  "header.recentFiles": "Recent files",
  "header.openFolder": "Open folder",
  "header.closeFolder": "Close folder",
  "header.find": "Find",
  "header.replace": "Replace",
  "header.settings": "Settings",
  "header.minimize": "Minimize",
  "header.maximize": "Maximize",
  "header.restore": "Restore",
  "header.closeWindow": "Close window",
  "header.administrator": "Administrator window",
  "recent.title": "Recent files",
  "recent.description.empty":
    "No recent files yet. Open or save a file to add it here.",
  "recent.description.list": "Select a file to open.",
  "recent.clear": "Clear list",
  "recent.close": "Close",
  "closeTab.title": "Unsaved changes",
  "closeTab.description":
    "'{filename}' has unsaved changes. Close without saving?",
  "closeTab.cancel": "Cancel",
  "closeTab.discard": "Don't save",
  "closeTab.save": "Save",
  "permissionSave.title": "Administrator permission required",
  "permissionSave.description":
    "'{filename}' cannot be saved with the current permission. Continue editing it in a separate administrator window?",
  "permissionSave.cancel": "Cancel",
  "permissionSave.confirm": "Open as administrator",
  "permissionSave.launching": "Requesting permission…",
  "fileChange.title": "File changed on disk",
  "fileChange.description":
    "'{filename}' has unsaved edits. Keep your current edits, or discard them and load the local file?",
  "fileChange.keep": "Keep current edits",
  "fileChange.discardReload": "Discard and reload",
  "sidebar.explorer": "Explorer",
  "sidebar.expand": "Expand sidebar",
  "sidebar.collapse": "Collapse sidebar",
  "tab.untitled": "Untitled",
  "tab.untitledN": "Untitled-{n}",
  "tab.unsaved": "Unsaved changes",
  "tab.dragReorder": "Drag to reorder {filename}",
  "tab.close": "Close {filename}",
  "tab.closeCurrent": "Close current",
  "tab.closeLeft": "Close tabs to the left",
  "tab.closeRight": "Close tabs to the right",
  "tab.closeAll": "Close all tabs",
  "tab.closeSaved": "Close saved tabs",
  "tab.scrollLeft": "Scroll tabs left",
  "tab.scrollRight": "Scroll tabs right",
  "status.lineCol": "Ln {line}, Col {col}",
  "status.words": "{count} words",
  "status.largeFile": "Large file · Highlighting disabled",
  "editor.unavailable": "Could not read “{filename}”. Check its location and permissions.",
  "editor.retry": "Retry",
  "toast.savedOversize": "File saved. This version cannot reopen files larger than 10 MiB.",
  "toast.saveAsHint": "If the file changed on disk, use Ctrl+Shift+S to save a copy.",
  "toast.fileBusy": "Wait for the file operation to finish and confirm any pending input.",
  "toast.destinationOpen": "The file is open in another tab. Choose a different path.",
  "toast.changedDuringSave": "An earlier version was saved. Newer edits are still unsaved.",
  "toast.changedDuringHandoff": "The administrator window opened an earlier version. Your latest edits are still in this tab.",
  "toast.documentNotReady": "The document is not ready to save.",
  "toast.sessionMissingDraft": "Draft for “{filename}” is missing. Session writing has stopped.",
  "toast.sessionCloseBusy": "Restore, save or input is pending, or a document changed. Try closing again.",
  "dialog.closeWithoutSession": "Could not save the session. {message}\n\nAll documents are saved. Quit anyway? Older tabs and drafts may reappear on the next launch.",
  "toast.sessionRestoreBlocked": "Recovery failed. Automatic session saving is paused. Save your files before closing.",
  "toast.sessionSaveFailed": "Session save failed. Save your documents or retry. {message}",
  "explorer.emptyFolder": "Empty folder",
  "dialog.filter.textFiles": "Text files",
  "dialog.filter.allFiles": "All files",
  "toast.saved": "Saved {filename}",
  "toast.elevatedOpened": "Opened {filename} in an administrator window",
  "toast.sessionRestoreFailed": "Session restore failed: {message}",
  "toast.fileWatchFailed": "File watch failed: {message}",
  "toast.reloadFailed": "Could not reload {filename}: {message}",
  "toast.error": "{message}",
};

const catalogs: Record<AppLocale, Record<MessageKey, string>> = {
  "zh-CN": zhCN,
  "en-US": enUS,
};

export function t(
  key: MessageKey,
  locale: AppLocale,
  params?: Record<string, string>,
): string {
  let text = catalogs[locale][key] ?? catalogs["en-US"][key] ?? key;
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      text = text.split(`{${k}}`).join(v);
    }
  }
  return text;
}
