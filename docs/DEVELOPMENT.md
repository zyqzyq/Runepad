# 开发指南

在仓库根目录操作。主程序由 Cargo 构建，Windows 资源管理器扩展是单独的 Rust 动态库。日常开发只需准备原生工具链。旧客户端的依赖仅用于[历史对测](TESTING.md#复测旧客户端与原型)。

## 准备环境

安装 [rustup](https://rustup.rs/)。[工具链文件](../rust-toolchain.toml) 固定 Rust 1.100.0 和 minimal 配置。首次构建会下载依赖，编译 GPUI、平台组件和语法库。请为调试、发布与性能测试分别预留空间。

| 环境 | 前置条件 |
|---|---|
| Windows x64 | Visual Studio C++ 桌面开发工具、MSVC、Windows SDK。窗口回归与打包脚本使用 PowerShell 7.2 及以上版本。 |
| macOS | Xcode、Command Line Tools 和 CMake。检查 `xcrun --find metal`。打包需要 jq、plutil、codesign、ditto。 |
| Ubuntu 22.04 | 安装[共享构建](../.github/workflows/reusable-build.yml)中 Linux 步骤列出的编译器、库头文件、桌面和打包工具。运行时安装 `zenity` 用于确认框，在 X11 或 Wayland 桌面检查显卡驱动、中文字体和文件选择器。 |

```sh
rustup show active-toolchain
rustup component add rustfmt clippy
cargo check --locked
cargo build --release --locked
```

默认产物是 Windows 的 `target/release/runepad.exe`，以及 macOS、Linux 的 `target/release/runepad`。调试运行使用 `cargo run --locked`。需要迁移构建缓存时，先将 `CARGO_TARGET_DIR` 设为本地可写目录的绝对路径，后续使用该目录下的 `release`。Windows 可选较短目录避免链接阶段路径过长。NSIS 默认读取仓库的 `target/release/runepad.exe`，可通过 `/DRUNEPAD_EXE=绝对路径` 指定其他构建。

## 隔离开发会话

**默认启动会使用当前账户的 Runepad 数据。** 做改动时先开一个新终端，指定独立的空目录。在同一目录重复启动可验证单实例参数转发，关闭窗口后再次启动可验证恢复。打开并保存文件仍会改动所选的磁盘文件，所以示例只使用新建的合成文本。

Windows PowerShell 7

```powershell
$env:RUNEPAD_LEGACY_DIR = $null
$env:RUNEPAD_HOME = Join-Path $env:TEMP ("runepad-dev-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $env:RUNEPAD_HOME | Out-Null
$sample = Join-Path $env:RUNEPAD_HOME '样例 A.txt'
[IO.File]::WriteAllText($sample, '本地测试')
cargo run --release --locked -- --open-with-runepad $sample
```

macOS 与 Linux

```sh
unset RUNEPAD_LEGACY_DIR
RUNEPAD_HOME="$(mktemp -d)" || exit 1
export RUNEPAD_HOME
printf '%s\n' '本地测试' > "$RUNEPAD_HOME/样例 A.txt"
cargo run --release --locked -- "$RUNEPAD_HOME/样例 A.txt"
```

`RUNEPAD_HOME` 优先于原型的 `RUNEPAD_GPUI_HOME`。显式配置 `RUNEPAD_LEGACY_DIR` 会指定旧数据来源，演练时仅指向独立的合成副本。测试结束后关闭该终端即可解除环境变量设置。临时目录会保留，检查点和备份包含明文，请勿上传。[迁移指南](MIGRATION.md)列出各平台正式路径、导入限制及回退流程。

## 从功能找到源码

| 目标 | 主要入口 | 修改时重点核对 |
|---|---|---|
| 编辑与交互 | [main.rs](../src/main.rs)、[ui.rs](../src/ui.rs)、[menus.rs](../src/menus.rs)、[search.rs](../src/search.rs) | 每个标签独立持有 EditorState 和 Rope。切换只更换活动项，异步回调校验文档 ID 和修订。组合输入时保护文档和焦点。 |
| 保存、打开、外部变更 | [files.rs](../src/files.rs)、[storage.rs](../src/storage.rs)、[watch.rs](../src/watch.rs) | 存盘前检查路径、文件身份、原字节和编码。只有实际保存的版本可以清除修改标记。 |
| 会话与迁移 | [session.rs](../src/session.rs)、[legacy.rs](../src/legacy.rs)、[local_storage.rs](../src/local_storage.rs) | 区分无草稿和主动清空。快照按代次提交。变更格式时加入旧样本和错误恢复测试。 |
| 桌面与偏好 | [instance.rs](../src/instance.rs)、[preferences.rs](../src/preferences.rs)、[sidebar.rs](../src/sidebar.rs) | 使用同一用户配置目录完成转发。保持中英界面、系统主题、窗口几何和目录状态一致。 |
| Windows 专项 | [保存受阻回归](SAVE-PERMISSIONS.md)、[Explorer 扩展](../packaging/windows/shell-ext)、[AccessKit 补丁](../vendor/accesskit_windows/RUNEPAD.md) | 审查权限边界、参数传递和窗口销毁。无障碍桥与界面功能一同回归。 |

详细设计见[架构](ARCHITECTURE.md)。依赖变更同步更新 [Cargo.toml](../Cargo.toml) 与 [Cargo.lock](../Cargo.lock)。核对解析结果时可用 `cargo tree --locked -e features -p gpui-kit`。当前启用的 `gpui-pre` 指向官方 GPUI。仅凭锁文件中的可选包名称无法判断实际后端。

## 交付前检查

```sh
cargo fmt --all --check
cargo check --locked
cargo test --release --locked
cargo build --release --locked
```

Windows CI 还检查内存窗口交互和 Clippy。在本机可用以下命令复现。

```sh
rustup component add clippy
cargo test --release --locked --features ui-tests
cargo clippy --locked --all-targets --features bench,ui-tests --no-deps -- -D warnings
```

涉及 Windows 外壳的变更还需在 Windows 运行 `cargo build --release --locked --manifest-path packaging/windows/shell-ext/Cargo.toml`。打包前确认使用普通 Release，避免带入基准或测试特性。

普通分支推送不触发工作流。[CI](../.github/workflows/ci.yml) 由 PR 或手动触发，在四种原生环境检查、测试及构建。[Release Candidate](../.github/workflows/release-candidate.yml) 仅手动生成测试包，默认 Windows。正式版本标签会触发[全平台构建及发布](../.github/workflows/release.yml)。三者共用[同一构建流程](../.github/workflows/reusable-build.yml)。v0.7.0 RC 未指定发布日期。桌面交互、真实输入法和升级路径按[测试指南](TESTING.md)验证，分发前检查见[打包指南](PACKAGING.md)。
