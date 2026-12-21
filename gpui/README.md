# Runepad · GPUI 验证版

Windows x64 的独立 Rust 可执行程序。与主线 Tauri 并存，使用同一仓库内的编码、路径规则和图标，不读取原版会话。详见[迁移验证报告](../docs/gpui/README.md)。

## 运行

在本次验证的机器上，可以从仓库根直接运行 `.\gpui\target\release\runepad-gpui.exe`。该文件是未签名的普通版，位于 Git 忽略的构建目录。其他机器请从源码编译。

在仓库根打开 PowerShell。已安装 rustup、Visual Studio C++ Build Tools 和 Windows SDK 的机器可执行

```powershell
cd gpui
cargo run --release --locked
cargo run --release --locked -- --open-with-runepad 'D:\notes\todo.txt' 'D:\notes\计划.md'
cargo test --release --locked
```

`rust-toolchain.toml` 限定此目录为 Rust 1.100.0。根目录调用时使用 `cargo +1.100.0 run --release --locked --manifest-path gpui/Cargo.toml`。首次编译规模较大，可先将 `$env:CARGO_TARGET_DIR` 设在空间充足的磁盘。Tauri 的 `pnpm tauri dev`、`pnpm tauri build` 和发布配置不变。

## 操作

| 用途 | 快捷键或操作 |
|---|---|
| 新建、打开多个文件、打开目录 | Ctrl+N、Ctrl+O、Ctrl+Shift+O。支持拖入文件 |
| 保存、另存、关闭 | Ctrl+S、Ctrl+Shift+S、Ctrl+W 或中键。关闭脏标签可保存、放弃或取消 |
| 切换标签、侧栏、自动换行 | Ctrl+Tab、Ctrl+Shift+Tab、Ctrl+B、Alt+Z |
| 查找、替换 | Ctrl+F、Ctrl+H 或 Ctrl+R。面板支持大小写与整词 |
| 撤销、重做 | Ctrl+Z、Ctrl+Y |
| 折叠 | 在支持语法的文件中点击行号旁的折叠箭头 |
| 主题 | 右上角按钮或 Ctrl+Shift+L。支持系统、浅色、深色 |
| 刷新目录 | 文件夹标题右侧刷新按钮。不会自动覆盖已打开正文 |

**安全边界**　先用副本试用。单文件读取和编码后写入上限都是 10 MiB。满额文件增加内容后仍可编辑和恢复草稿，必须缩减到限制内才能写文件。混合换行、裸 CR、明显二进制、无法无损回读的数据会报错。非 UTF-8 编码的猜测可能不正确，确认显示后再保存。另存可以转 UTF-8。检测到外部写入请先另存到新文件。

**会话**　关窗口保留草稿，Ctrl+W 显式关闭标签。默认目录为 `%LOCALAPPDATA%\Runepad-GPUI`，可用环境变量 `RUNEPAD_GPUI_HOME` 指定另一个独立目录。`session.json` 包含路径及未保存的**明文**，同目录限单实例。会话读取、解析或版本校验失败时保留原文件。单个干净文件加载失败时会跳过该标签，此后会话可能被更新，退出后可先备份它，再指定空目录启动。异常退出可能失去自上次成功快照以来的输入。不要用它保管唯一一份重要记录。

## 复测

以下命令从仓库根运行，需要 PowerShell 7.2+、Python 3、pnpm 和 Windows SDK。`$out` 使用新目录，避免覆盖上轮。插桩版只用于生成的样本。测试期间保持桌面解锁，让窗口正常显示，避免操作测试程序。测试脚本不改动原版会话。

迁移评估使用修复前的 Tauri 基线 `b3ad830`，以下命令用独立工作树复现。若测试当前 Tauri 版，跳过创建基线工作树的步骤，省略 `-RepoRoot $baseline`，并跳过仅适用于旧版的延迟计词实验。

```powershell
$out = Join-Path $env:TEMP ("Runepad-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $out | Out-Null
$baseline = Join-Path $out 'baseline'
git worktree add --detach $baseline b3ad830
if ($LASTEXITCODE -ne 0) { throw 'Cannot prepare Tauri baseline' }
$env:CARGO_TARGET_DIR = Join-Path $out 'native'
./gpui/bench/tauri-build.ps1 -RepoRoot $baseline -BuildRoot "$out/web" -Variant measure
cargo +1.100.0 build --release --locked --manifest-path gpui/Cargo.toml --features bench
$exe = "$out/native/release/runepad-gpui.exe"
./gpui/bench/smoke.ps1 -Gpui $exe
./gpui/bench/run.ps1 -Gpui $exe -Tauri "$out/web/measure/runepad.exe" -Out "$out/runs" -Rounds 3
python ./gpui/bench/summarize.py "$out/runs" --json "$out/results.json"
```

`-Cases 1,5,10` 可单测大文件。`-Cases restore32` 自动生成 32 标签的前置会话。测试会启动多次 GUI，遇到未知测量目录内容将拒绝运行。结果目录含样本会话和进程信息，分享时只选脱敏 JSON。

### 分离计词、空闲和恢复测试

在同一 PowerShell 会话中继续。前两行只修改临时副本，让首次挂载仍计词，随后仅在最后一次编辑 320 ms 后计词。后续重新构建普通版，避免在空闲和恢复验证中执行测试驱动。

```powershell
./gpui/bench/tauri-build.ps1 -RepoRoot $baseline -BuildRoot "$out/web" -Variant measure -DeferWordCount
./gpui/bench/run.ps1 -Gpui $exe -Tauri "$out/web/deferred/runepad.exe" -Out "$out/deferred" -Cases 10 -Rounds 3
python ./gpui/bench/summarize.py "$out/deferred" --json "$out/deferred.json"
./gpui/bench/tauri-build.ps1 -RepoRoot $baseline -BuildRoot "$out/web" -Variant bench
git worktree remove $baseline
cargo +1.100.0 build --release --locked --manifest-path gpui/Cargo.toml
./gpui/bench/idle.ps1 -Gpui $exe -Tauri "$out/web/bench/runepad.exe" -Out "$out/idle"
./gpui/bench/verify-recovery.ps1 -Gpui $exe -Runs "$out/runs" -Out "$out/recovery"
```

### 离线 MSIX 检查

先构建不带测量功能的程序。若已按上节生成 Tauri 普通版，可在最后一行追加 `-TauriExe "$out/web/bench/runepad.exe"`，保持打包清单完全一致比较体积。此脚本会在新目录编译临时 shell 扩展，使用测试包标识、Publisher、CLSID，并用 MakeAppx 打包与解包核验。不会签名、安装、注册或上传。

```powershell
if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $PWD 'gpui/target' }
cargo +1.100.0 build --release --locked --manifest-path gpui/Cargo.toml
cargo fetch --locked --manifest-path src-tauri/shell-ext/Cargo.toml
./gpui/bench/check-msix.ps1 -Exe "$env:CARGO_TARGET_DIR/release/runepad-gpui.exe"
```

## 代码入口

- `src/main.rs` 管理窗口、每个标签的 EditorState、修订号、词数任务和会话防抖。
- `src/ui.rs` 与 `src/sidebar.rs` 管理原生标题栏、操作、虚拟化目录和编辑区。
- `src/files.rs` 管理读取、激活、保存、关闭与恢复。`src/storage.rs` 在工作线程完成路径检查、往返校验和同目录临时文件替换。
- `src/session.rs` 管理会话格式和写入顺序。`src/measure.rs` 仅供 `bench` 特性启用。
