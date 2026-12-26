# 依赖与技术选择

根目录 Cargo.lock 和 [Cargo.toml](../Cargo.toml) 是正式构建依据。编译器固定为 Rust 1.100.0，edition 2024。Explorer COM 扩展有独立清单与 Cargo.lock。应用运行不需要 Node、WebView 或本地 HTTP 服务。

## 渲染和编辑

- 新增的 Tree-sitter 语法使用 Kit 的 Go、Bash、Java 功能和直接注册的 XML、INI、Properties 解析器。tree-sitter-go、bash、java、xml、properties 使用 MIT，tree-sitter-ini 使用 Apache-2.0。编译时使用原生 C 工具链，语法表静态链接。
- [体积核对](validation/footprint.md)后关闭了 Kit 的 SQL 和 TSX 语法特性，锁文件移除 tree-sitter-sequel 0.3.13（MIT）。Shell 使用原有的 tree-sitter-bash 0.23.3，`.ts` 使用 tree-sitter-typescript 0.23.2。SQL 和 TSX 通过 `LanguageConfig::plain` 保留扩展名识别、注释和会话中的语言名。工具链、会话版本与旧偏好迁移所需的 SQLite 依赖均不变。
- [图标清单](../src/icons.rs)在 Kit 默认组件图标上用 `icon_assets!` 补充应用图标，复用原 SVG 和许可，无新增依赖或运行时下载。添加动态路径时同步检查清单和加载测试。
- renamore 0.3.2（MIT 或 Apache-2.0）用于独占重命名。不支持该操作的平台或文件系统会报告失败。文本对比使用 similar（Apache-2.0），转换和列宽使用 base64、percent-encoding、unicode-width（MIT 或 Apache-2.0）。这些文本工具复用已有锁定依赖。工具链仍为 Rust 1.100.0，没有新增 UI 运行时或常驻服务。

- [GPUI 0.3.0](https://docs.rs/crate/gpui/0.3.0) 通过 [GPUI Kit 1.0.0](https://docs.rs/crate/gpui-kit/1.0.0) 的 gpui-pre 特性启用。Kit 管理 EditorState、文本布局、IME、输入事务和高亮标记。实际锁定 ropey 2.0.0-beta.1 和 tree-sitter 0.27.3。
- notify 9.0.1 与 async-channel 2.5.0 连接系统文件事件和 GPUI。rfd 负责文件选择和确认框。保存受阻时，Windows 和 macOS 用 GPUI 原生提示，Linux 用 rfd 和 Zenity。encoding_rs、same-file、tempfile、BLAKE3 和 SHA-256 用于编码、保存与迁移验证。sys-locale 提供首次语言偏好。
- 普通查找使用 unicode-normalization 0.1.25（MIT 或 Apache-2.0）做 NFKD 分解，兼容 Rust 1.36 及以上。复用已锁定的 tinyvec，Unicode 表静态链接到 EXE。新增依赖和本轮代码的合计体积变化见[平迁记录](GPUI-PARITY.md)。
- 常规正则使用 regex，复杂前后断言和反向引用使用限定回溯次数的 fancy-regex 0.21.0（MIT）。新引入的 bit-set、bit-vec 0.8.0 均为 Apache-2.0 或 MIT。替换模板由应用解析。unicode-segmentation 用于字素簇，macOS 的 core-graphics 和 Linux 的 x11rb 用于旧版窗口坐标转换，均已在锁定依赖树中。兼容仓库固定的 Rust 1.100，增加的正则引擎静态链接进程序。整包体积见[平迁记录](GPUI-PARITY.md)。
- Windows 用 rusty-leveldb 读取旧 WebView2 副本，其他平台用内嵌 SQLite 读取 WebKit 副本。旧存储只参与导入。Windows 专用代码还涉及 winresource 和独立的 Explorer COM 扩展。主程序仅直接启用 `windows` 的 GDI 和高 DPI 接口。移除提权相关特性后，传递依赖仍可能启用其中部分接口。无需新增包、更改锁文件、最低工具链或许可。普通 Release 体积见[验收记录](VALIDATION.md)。
- [AccessKit 局部修复](../vendor/accesskit_windows/RUNEPAD.md) 是唯一的 crates.io 路径补丁。没有维护 GPUI 或 Kit 的框架副本。

## 后端决定

本次分别编译并运行官方后端、[GPUI Fast 0.1.23](https://docs.rs/crate/gpui-fast/0.1.23) 和 [0.1.24](https://docs.rs/crate/gpui-fast/0.1.24)。0.1.23 空白进程内存更低，但自动帧回调在本机停止推进。0.1.24 单轮启动更快并通过基础测试，样本不足以验证多设备稳定性，且需要单独处理其无障碍依赖。保留官方后端，复测时用相同组件、同一组文件和全新临时目录。[实测与局限](VALIDATION.md)列出原始数据及各组标签。

锁文件中仍可能出现 Kit 可选平台依赖。检查当前目标时使用 `cargo tree --locked -i gpui` 和 `cargo tree --locked -e features -p gpui-kit`。`ui-tests` 仅供 GPUI 内存窗口测试，`bench` 启用基准驱动。正式构建不启用这两项。

## 源码调研对设计的影响

| 参考实现 | 观察和取舍 |
|---|---|
| [Zed 的工作区 Item](https://github.com/zed-industries/zed/blob/main/crates/workspace/src/item.rs) | 文档与工作区容器有独立生命周期。Runepad 用稳定 ID 和实体保留非活动标签，避免复制整套工作区或 IDE 服务。 |
| [GPUI Kit 的输入状态](https://github.com/longbridge/gpui-kit/blob/main/crates/base/src/input/base/state.rs) | 复用可撤销编辑、选区及输入法接口。只在应用层处理会话、文件冲突和补充搜索命令。 |
| [mdedit 的文本缓冲](https://github.com/alf5/mdedit/blob/HEAD/crates/mdedit-core/src/buffer.rs) | 关注编辑对位置与反向操作的影响。统计按改动范围更新，历史操作交给编辑器。 |
| [Quiet.md 的编辑核心](https://github.com/s1dashu/quiet-md/blob/HEAD/crates/core/src/editor/core.rs) | 编辑核心独立于块呈现。纯文本场景保留字节范围、行列和滚动信息，不引入 Markdown 块模型。 |
| [Wen 的纯文本编辑器](https://github.com/657kbps/wen/blob/HEAD/src/components/plain_text_editor.rs) | 关注中文输入中预编辑与确认、光标和焦点的区别。组合输入期间延迟切换和持久化。 |
| [rustpad++ 的会话处理](https://github.com/srcmkr/rustpad-plusplus/blob/HEAD/src/session.rs) | 借鉴会话独占和周期恢复。当前数据规模下选择一致的工作区快照与上一代备份。 |
| [Rigel 的代码编辑组件](https://github.com/tyrelchambers/rigel/blob/HEAD/apps/gpui/src/code_editor.rs) | 观察实际业务界面如何嵌入 Kit 编辑器。仅保留编辑、语言和必要的文件操作。 |

这些项目作为设计参考。引用上游时需核对相应版本和许可证。[Windows 依赖清单](validation/windows-dependencies.txt)由两个清单各自执行 `cargo tree --locked --target x86_64-pc-windows-msvc --prefix none --edges normal,build --format '{p} | {l}'` 后汇总、去重并移除本地路径，包含主程序、Explorer 扩展和构建依赖。扩展清单没有单独的许可字段。正式发行仍需核对实际分发库、资源和声明，历史验证版的 licenses.txt 无法覆盖当前构建。
