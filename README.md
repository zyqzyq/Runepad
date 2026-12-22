# Runepad

面向日常写作、日志、配置和代码片段的轻量桌面文本编辑器。Runepad 使用 Rust、GPUI 和 GPUI Kit，可直接打开文件或一个文件夹。每个标签都有独立的编辑器、撤销记录和滚动位置。

![Runepad 浅色模式](docs/screenshots/ux-audit/after-light.jpeg)

[深色窗口](docs/screenshots/ux-audit/after-dark.jpeg) · [专注书写](docs/screenshots/ux-audit/after-focus.jpeg) · [标签切换](docs/screenshots/ux-audit/after-switcher.jpeg) · [查找与替换](docs/screenshots/ux-audit/after-find.jpeg) · [体验审计与对照](docs/UX-AUDIT.md) · [旧版窗口](docs/gpui/tauri.jpg) · [实测与风险](docs/VALIDATION.md)

## 运行

安装 [Rustup](https://rustup.rs/) 和所在平台的[构建工具](docs/DEVELOPMENT.md)，在仓库根目录执行以下命令。

```sh
cargo run --release --locked
cargo run --release --locked -- README.md CHANGELOG.md
```

如只需构建，执行 `cargo build --release --locked`。Windows 可直接启动 `target/release/runepad.exe`，macOS 和 Linux 使用 `target/release/runepad`。本轮改动和验证范围见[平迁核对清单](docs/GPUI-PARITY.md)。以往 `dist` 目录的工件仅对应各自的[审核记录](docs/VALIDATION.md)。尚未发布新的安装版本。

**从旧版升级前请先退出旧应用。** 新客户端第一次启动会备份并导入可识别的旧会话、草稿、设置和最近文件。原始数据原位保留。Windows 的新会话在 `%LOCALAPPDATA%\Runepad`。首次试用可按[迁移与恢复指南](docs/MIGRATION.md)隔离测试。备份和草稿为明文，请妥善保管。

## 常用操作

- 用 Ctrl+O 打开文件，Ctrl+Shift+O 打开目录，Ctrl+B 切换文件树。拖动标签排序，右键批量关闭。
- 用 Ctrl+P 按文件名或路径切换已打开的标签。F11 暂时收起工具栏和侧栏，便于专注写作。
- Ctrl+F 查找，Ctrl+R 替换，Alt+Z 切换自动换行。可在视图或设置菜单调节行号、缩进、折叠、字体、配色和语言。macOS 的主修饰键为 Command。
- Ctrl+S 保存，Ctrl+Shift+S 另存，Ctrl+Alt+S 全部保存。关闭一个有改动的标签会询问如何处理。退出窗口会写入恢复会话，原文件保持上次手动保存的状态。
- 文件只读、没有写入权限或文件被占用时，可[另存为、重试或继续编辑](docs/UI.md#无法保存文件)。Microsoft Store 版、GitHub 安装版和便携版都使用当前进程的权限保存。
- 支持 UTF-8、UTF-16、GBK、GB18030、Big5、Shift_JIS、EUC-KR 和 Windows-1252。可按指定编码重开，或转换下次保存的编码与换行符。遇到外部修改时可保留本地稿另存。
- 磁盘文件或 UTF-8 正文达到 1 MiB 时切换纯文本。打开和重新加载的上限为 10 MiB。编辑后超过上限仍可保存、连续保存和另存为。**超限文件关闭后可能无法再次用 Runepad 打开**，如需重开，请在关闭前另存合规副本。未保存草稿按独立的会话限额恢复。

## 开发与验收

| 主题 | 文档 |
|---|---|
| 开始开发 | [环境与命令](docs/DEVELOPMENT.md) · [代码导览](docs/CODE_READING.md) · [技术选型](docs/STACK.md) |
| 产品与实现 | [操作和快捷键](docs/UI.md) · [架构](docs/ARCHITECTURE.md) · [性能](docs/STARTUP.md) |
| 回归和交付 | [测试指南](docs/TESTING.md) · [验收记录](docs/VALIDATION.md) · [多平台打包](docs/PACKAGING.md) |
| 项目状态 | [路线图](docs/ROADMAP.md) · [更新日志](CHANGELOG.md) · [历史评估](docs/gpui/README.md) |

旧客户端和验证原型保存在 Git 提交 `85d2f66`。Windows Release 已本地运行，macOS 与 Linux 的原生构建及商店升级还需要目标环境验收。

[MIT 许可证](LICENSE)
