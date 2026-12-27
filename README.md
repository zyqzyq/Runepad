# Runepad

**[下载正式版 v0.7.0](https://github.com/zyqzyq/Runepad/releases/tag/v0.7.0)** · [试用 v0.8.0 RC](#试用候选构建) · [更新日志](CHANGELOG.md) · [验收记录](docs/VALIDATION.md) · [历史版本](https://github.com/zyqzyq/Runepad/releases)

面向日常写作、日志、配置和代码片段的轻量桌面文本编辑器。Runepad 使用 Rust、GPUI 和 GPUI Kit。每个标签都有独立的编辑器、撤销记录和滚动位置。

**v0.8.0 发布候选版**支持在[一个窗口里打开多个文件夹](docs/UI.md#在一个窗口里使用多个文件夹)，按 Ctrl+Shift+F [跨目录查找](docs/SEARCH-TOOLS.md)，也可以[只读浏览和搜索超过 10 MiB 的 UTF-8 文件](docs/PREVIEWS.md#在只读文件中查找)。这些功能可通过候选构建或当前源码试用。

[多目录实拍](docs/screenshots/multi-root/multi.png) · [目录菜单](docs/screenshots/multi-root/menu.png) · [同名文件切换](docs/screenshots/multi-root/switcher.png) · [单目录深色模式](docs/screenshots/multi-root/single.png)

![Runepad 浅色模式](docs/screenshots/ux-audit/after-light.jpeg)

[深色窗口](docs/screenshots/ux-audit/after-dark.jpeg) · [专注书写](docs/screenshots/ux-audit/after-focus.jpeg) · [标签切换](docs/screenshots/ux-audit/after-switcher.jpeg) · [查找与替换](docs/screenshots/ux-audit/after-find.jpeg) · [体验审计与对照](docs/UX-AUDIT.md) · [旧版窗口](docs/gpui/tauri.jpg) · [实测与风险](docs/VALIDATION.md)

## 下载与升级

从 [GitHub Releases](https://github.com/zyqzyq/Runepad/releases/tag/v0.7.0) 下载适合系统的安装包。Windows x64 提供 EXE 和 MSI，升级时请沿用原安装方式。macOS 请按芯片选择 Apple Silicon（aarch64）或 Intel（x64）。Linux x64 提供 DEB、RPM 和 AppImage，使用 AppImage 前请安装 Zenity。

升级前请退出旧版并备份数据目录。v0.8.0 RC 可直接恢复 v0.7.0 的单目录会话。回退到 v0.7.0 后，旧版再次保存会话时只保留第一个根目录，详见[升级与恢复说明](docs/MIGRATION.md)。

<details>
<summary>试用 v0.8.0 RC，使用独立数据目录</summary>

## 试用候选构建

在 GitHub Actions 的 **Release Candidate → Run workflow** 选择待测分支。默认 `windows`，选择 `all` 可同时构建 Linux 和两种架构的 macOS 包。测试包保留 14 天，详见[打包指南](docs/PACKAGING.md)。

Windows 推荐从 `runepad-rc-windows-latest` 工件中解压 `Runepad-0.8.0-windows-x64.zip`。在解压目录打开新的 PowerShell，使用隔离会话体验，避免导入日常草稿。

```powershell
$env:RUNEPAD_LEGACY_DIR = $null
$env:RUNEPAD_HOME = Join-Path $env:TEMP ("runepad-rc-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $env:RUNEPAD_HOME | Out-Null
$files = '示例 A.txt','示例 B.txt' | ForEach-Object {
    $path = Join-Path $env:RUNEPAD_HOME $_
    [IO.File]::WriteAllText($path, '试用文本')
    $path
}
./Runepad.exe @files
```

退出后在同一终端执行 `./Runepad.exe` 可检查恢复。建议按[RC 体验清单](docs/TESTING.md#候选构建体验)复核全部保存、中文选词和外部修改。测试文件和明文草稿留在该临时目录。测试安装包与正式版使用相同的产品版本，安装升级请使用隔离系统。

</details>

## 从源码运行

安装 [Rustup](https://rustup.rs/) 和所在平台的[构建工具](docs/DEVELOPMENT.md)，在仓库根目录执行以下命令。

```sh
cargo run --release --locked
cargo run --release --locked -- README.md CHANGELOG.md
```

如只需构建，执行 `cargo build --release --locked`。Windows 可直接启动 `target/release/runepad.exe`，macOS 和 Linux 使用 `target/release/runepad`。从源码试用也可按[开发指南](docs/DEVELOPMENT.md#隔离开发会话)设置独立数据目录。历史构建对照见[平迁核对清单](docs/GPUI-PARITY.md)。

**从 v0.6.4 等 WebView 版本升级时**，原生客户端第一次启动会备份并导入可识别的旧会话、草稿、设置和最近文件。原始数据原位保留。Windows 的新会话在 `%LOCALAPPDATA%\Runepad`。首次试用可按[迁移与恢复指南](docs/MIGRATION.md)隔离测试。备份和草稿为明文，请妥善保管。

## 常用操作

### v0.8.0 RC 新增

- 选中文字后按 Ctrl+F 或 Ctrl+R，点「选区内」即可限定[查找替换范围](docs/UI.md#查找与替换)。Ctrl+Shift+F 打开[跨文件查找](docs/SEARCH-TOOLS.md)，可用「全部目录」统一搜索多个文件夹中的内容或文件名。
- Ctrl+Shift+T 重开刚关闭的文件。右键标签可固定，右键文件树可新建或重命名。更多操作见[书签和语言模式](docs/UI.md#标签与文件工具)。
- Ctrl+Shift+O 选择一个或多个目录替换当前目录列表。用「文件 → 添加文件夹」或拖入目录追加。拖动根目录可排序，Ctrl+Shift+E 定位当前文件。
- 「格式」提供 [JSON、行操作、编码转换和列编辑](docs/TEXT-TOOLS.md)。
- 「视图 → 比较与预览」可[比较两个版本、预览 Markdown、追踪日志、只读浏览大文件](docs/PREVIEWS.md)。直接打开超过 10 MiB 的 UTF-8 文件时会转到只读预览，在右侧按 Ctrl+F 可[查找整个文件](docs/PREVIEWS.md#在只读文件中查找)。
- 「文件 → 本地历史」可为当前路径开启[本地明文版本](docs/MIGRATION.md#本地文本历史)，默认关闭。
- Ctrl+P [快速打开](docs/UI.md#多文档与专注书写)已打开、最近使用和目录内的文件。输入 `main.rs:42` 直接到第 42 行，输入 `@` 查大纲、`>` 查命令。Ctrl+Shift+P 直接打开命令面板。
- [多行查找替换](docs/FIND.md)支持粘贴、Ctrl+Enter 插入换行和 Alt+↓ 调用历史。跨文件查找后可用 F4 / Shift+F4 连续跳转，或返回结果列表移除文件。
- F7 / Shift+F7 浏览未保存的改动，点击行旁的色条可查看原文和还原一处。遇到外部改写时可查看差异并保留两份。跟踪日志时可高亮、筛选、暂停、复制和提取选中的行。

### v0.7.0 和 v0.8.0 RC 通用

- 用 Ctrl+O 打开文件，Ctrl+Shift+O 打开目录，Ctrl+B 切换文件树。拖动标签排序，右键批量关闭。
- Ctrl+P 按文件名或路径切换已打开的标签。F11 切换专注模式。
- Ctrl+F 查找，Ctrl+R 替换，Alt+Z 切换自动换行。可在视图或设置菜单调节行号、缩进、折叠、字体、配色和语言。macOS 的主修饰键为 Command。
- Ctrl+S 保存，Ctrl+Shift+S 另存，Ctrl+Alt+S 全部保存。关闭一个有改动的标签会询问如何处理。退出窗口会写入恢复会话，原文件保持上次手动保存的状态。
- 文件只读、没有写入权限或文件被占用时，可[另存为、重试或继续编辑](docs/UI.md#无法保存文件)。Microsoft Store 版、GitHub 安装版和便携版都使用当前进程的权限保存。
- 支持 UTF-8、UTF-16、GBK、GB18030、Big5、Shift_JIS、EUC-KR 和 Windows-1252。可按指定编码重开，或转换下次保存的编码与换行符。遇到外部修改时可保留本地稿另存。
- 磁盘文件或 UTF-8 正文达到 1 MiB 时切换纯文本。以可编辑方式打开和重新加载的上限为 10 MiB。编辑后超过上限仍可保存、连续保存和另存为。**需要重新打开并编辑时，请在关闭前另存一份不超过上限的副本。** 未保存草稿按独立的会话限额恢复。

## 开发与验收

| 主题 | 文档 |
|---|---|
| 开始开发 | [环境与命令](docs/DEVELOPMENT.md) · [代码导览](docs/CODE_READING.md) · [技术选型](docs/STACK.md) |
| 产品与实现 | [操作和快捷键](docs/UI.md) · [架构](docs/ARCHITECTURE.md) · [性能](docs/STARTUP.md) |
| 回归和交付 | [测试指南](docs/TESTING.md) · [验收记录](docs/VALIDATION.md) · [多平台打包](docs/PACKAGING.md) |
| 项目状态 | [路线图](docs/ROADMAP.md) · [更新日志](CHANGELOG.md) · [历史评估](docs/gpui/README.md) |

旧客户端和验证原型保存在 Git 提交 `85d2f66`。Windows Release 已本地运行，macOS 与 Linux 的原生构建及商店升级还需要目标环境验收。

[MIT 许可证](LICENSE)
