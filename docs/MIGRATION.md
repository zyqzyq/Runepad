# 从 WebView 版迁移数据

旧版标识为 `com.zyqzyq.runepad`。首次启动前先退出旧程序，确认没有尚在写入的窗口。新版只从旧版读取，所有备份和后续检查点均放在独立的本地目录。原型的 `Runepad-GPUI` 目录也保持独立。

| 平台 | 旧版主会话所在目录 | 新版默认目录 |
|---|---|---|
| Windows | %APPDATA%\com.zyqzyq.runepad | %LOCALAPPDATA%\Runepad |
| macOS | ~/Library/Application Support/com.zyqzyq.runepad | ~/Library/Application Support/Runepad |
| Linux | $XDG_DATA_HOME/com.zyqzyq.runepad | $XDG_DATA_HOME/Runepad |

Linux 未配置 XDG_DATA_HOME 时使用 ~/.local/share。MSIX 升级时可能涉及系统重定向，需以安装包实际访问到的路径为准。

## 首次启动

1. 若新版存在 session.json，直接恢复，不重复导入。若只剩 session.previous.json，则停止并提示检查。旧版、原型和新版不能共用会话目录。
2. 旧版主文件 session.json 和布局预览 session.preview.json 按原字节保存在新版 legacy-backups/tauri-随机标识/。主文件支持版本 1、2。预览没有草稿，只剩预览、版本未知、缺失脏稿正文、读取失败或源会话在导入过程中发生变化都会阻止写入新会话。
3. 读取布局、活动标签、编码、换行符和正文。有路径的显式空串视为用户删空。重复路径的第二份草稿转为未命名文档，防止两个标签同时覆盖一个路径。缺失磁盘文件也不影响已保存到旧会话的草稿。仅在原始文件字节与旧 SHA-256 一致时，才给草稿建立新的 BLAKE3 基准。无法验证时使用「另存为」保存到新路径。
4. 原版设置与最近文件存放在 WebView 本地存储中。Windows 查找 %LOCALAPPDATA%\com.zyqzyq.runepad 下 EBWebView/Default 或 Default 的 Local Storage/leveldb。macOS 查找 ~/Library/WebKit/com.zyqzyq.runepad，Linux 查找旧版数据目录内的 WebKit 存储。复制数据库及必要日志后，仅在另一个临时副本上打开，读取 runepad:settings 和 runepad:recent-files。保留最多 15 条最近记录、语言、字号、语法主题标识和 CSS 字体列表中的首选字体名。字体是否可用取决于本机安装情况。
5. 写入新主会话后才打开编辑窗口。退出旧版前尚未持久化的操作、旧版从未保存的光标或撤销历史，以及旧版已经丢失的文字无法凭空恢复。

Windows 使用 [Chromium 的 LevelDB 键格式](https://chromium.googlesource.com/chromium/src/%2B/5980162e8b05f062c896d01bad07686a1813d976/components/services/storage/dom_storage/leveldb/local_storage_leveldb.cc)，仅识别 http 或 https 下的 tauri.localhost。WebKit 读取 [ItemTable 的 UTF-16 数据](https://bugs.webkit.org/show_bug.cgi?id=69138)。WebView 数据库布局由运行时决定，未找到匹配目录时沿用默认设置，旧数据库保留原位。发现多个 WebKit 数据库、数据库被锁定、损坏或超过 32 MiB 时，可改用导出文件。

## 隔离演练与手动导入

设置 RUNEPAD_HOME 或旧测试变量 RUNEPAD_GPUI_HOME 后，程序仅访问指定的新会话目录，不自动探测真实旧版配置。显式设置 RUNEPAD_LEGACY_DIR 为旧版数据副本的绝对路径，可在一个**全新**的 RUNEPAD_HOME 中验证迁移。测试和 bench 构建关闭自动迁移。

如需导入自定义路径或不兼容的 WebView 数据库，可在旧版数据副本中加入 local-storage.json，优先读取其中两个键。值可为原始 JSON 字符串或已解析的对象和数组。

```json
{
  "runepad:settings": {
    "editorFontFamily": "\"Fira Code\", monospace",
    "editorFontSize": 16,
    "editorSyntaxTheme": "nord",
    "locale": "zh-CN"
  },
  "runepad:recent-files": ["D:\\notes\\日记.txt"]
}
```

隔离会话并不会复制标签指向的实际文档。演练时应使用合成路径和测试文件，避免写入真实文件。

## 检查点与异常恢复

每次检查点按代次串行写入。写前核对当前磁盘文件指纹。若内容不同，先原子保留上一份为 session.previous.json，再原子替换主文件。内容相同则跳过重复写入。写入失败、会话被外部修改或序列化超出 256 MiB，均不确认该代次。正常关窗若无法写入，先另存各份草稿，再排查磁盘、权限等问题。若有外部修改，请保留外部副本。

主文件损坏时，先退出程序并完整复制新版目录。将副本中的 session.previous.json 复制到**新的空目录**并改名为 session.json，以 RUNEPAD_HOME 指向该目录重启，核实内容后另存。前一份检查点不保证包括最新输入。需要回退时可直接使用仍保留在旧目录中的旧数据，新版新增草稿不会回写旧版。

恢复文件与备份均为明文，可能含敏感正文和路径，请保留在当前账户受保护的位置。备份不自动删除。应用崩溃、断电、输入法组合阶段或磁盘写满可能导致最近一次成功检查点之后的输入无法恢复。

## 验证边界

运行 `cargo test --locked session::`。测试使用临时目录、合成的 v1/v2 数据、临时数据库和故障注入，覆盖有意删空、重复路径、磁盘变化、非法版本、旧预览、还原失败、备份失败重试、乱序写和超单文件限制的草稿。真实用户 WebView 配置、MSIX 升级、跨平台目录重定向与旧程序并发运行仍需单独验证。
