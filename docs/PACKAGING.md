# 原生桌面构建与分发

根目录 `Cargo.toml` 提供主程序版本，`rust-toolchain.toml` 固定编译器。先执行 `cargo test --release --locked` 和 `cargo build --release --locked`。普通 Release 只需启动 `target/release/runepad.exe` 或 `target/release/runepad`。若指定 `CARGO_TARGET_DIR`，按设置替换目标目录。

[桌面工作流](../.github/workflows/release.yml) 在拉取请求、主线推送、版本标签或手动触发时分别构建 Windows x64、Ubuntu 24.04 x64、macOS Apple Silicon 和 Intel，上传限期审核工件。工作流只读仓库，无发布、签名凭据或商店上传步骤。审核后应重新从已批准的提交构建，核对版本、许可证及第三方资源声明，完成签名、安装和回退验证后再人工发布。

## Windows

在仓库根目录使用 PowerShell 7、Visual Studio C++ 工具和 Windows SDK。应用图标位于 [packaging](../packaging)。由 GPUI 内置清单声明 PerMonitorV2 和 asInvoker，重复嵌入清单会引发 CVT1100。独立的 [Explorer DLL](../packaging/windows/shell-ext) 通过 COM 传递选中文件，用参数列表启动同目录 Runepad。它有独立 Cargo.lock，并沿用原 ExplorerCommand 的 CLSID。

运行 `./scripts/windows/close-uia.ps1 -Exe target/release/runepad.exe -Rounds 20 -MiB 5` 可从临时目录独立启动客户端，反复在 UI Automation 查询区域期间关闭窗口，校验退出码、中文草稿与文件恢复状态。查看临时目录内的 results.json。如果 ChildReads 始终为零，只能确认根窗口属性可查询，仍需配合 Narrator 检查实际无障碍树。

### MSIX

```powershell
./scripts/windows/pack-msix.ps1 -SkipSigning
./scripts/windows/pack-msix.ps1 -Exe target/release/runepad.exe -OutputDir target/msix -SkipSigning
```

两条命令任选其一。前者构建 Release，后者复用指定二进制。脚本校验 PE 架构及 CLSID，单独构建 DLL，调用 [MakeAppx](https://learn.microsoft.com/windows/msix/package/create-app-package-with-makeappx-tool) 打包、解包并逐文件校验 SHA-256。临时布局保留在 Cargo 目标目录的 `msix-stage` 下。默认包使用开发 Publisher，未经签名，不能直接安装。传入 `-Architecture arm64` 需要对应 Rust target、ARM64 编译工具及应用程序，当前 CI 仅验证 x64。

[应用清单](../packaging/windows/Package.appxmanifest) 保留 `zyqzyq.Runepad`、PublisherDisplayName `zyqzyq`、应用 ID `Runepad`、可执行文件 `Runepad.exe`、34 个文件关联、Windows 11 [右键菜单](https://learn.microsoft.com/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer) 和最低系统版本 10.0.22000.0。MSIX 的版本由 Cargo 三段版本追加 `.0`，升级包需高于已安装版本。保持原有 `runFullTrust` 和 `allowElevation` 声明，提交前重新审查实际需要和商店批准情况。

- 开发机可用 winapp CLI 执行 `./scripts/windows/create-msix-dev-cert.ps1` 创建测试证书，已有证书不会被覆盖。使用 `-CertificatePath target/msix/certs/devcert.pfx` 打本地测试包，签名使用 Windows SDK SignTool。证书信任由测试机单独管理。禁止提交证书。
- `./scripts/windows/pack-msix.ps1 -Store` 只生成待审核的未签名文件。使用 `-Publisher`、环境变量或根目录私有 `.env` 的 `RUNEPAD_MSIX_PUBLISHER`，按此顺序取值。商店模式拒绝缺失值和默认开发值。须与 Partner Center 的原应用 Publisher 精确匹配。
- 当前尚未核实商店账户、生产身份或升级资格。应在隔离机先安装旧签名包、创建含中文路径的草稿和最近文件，再用同身份的更高版本包升级。验证包虚拟化后的数据位置、旧数据备份、未保存稿恢复、资源管理器多选、默认程序、右键、二次激活、卸载和回退，最后运行 WACK。

### 传统安装包

用 NSIS 3 编译 [installer.nsi](../packaging/windows/installer.nsi)。输入默认为根目录 `target/release/runepad.exe`。在 PowerShell 中可用 `makensis "/DRUNEPAD_EXE=$((Resolve-Path dist/Runepad.exe).Path)" packaging/windows/installer.nsi` 指定审核版本。先创建 `dist` 目录，再运行 `makensis packaging/windows/installer.nsi`。按当前用户安装，登记独立的 Runepad.Native 注册项、36 个可选关联和经典右键命令。卸载仅移除自身的文件与注册项，保留用户配置。与旧安装器同时存在时可能出现重复入口，需在干净测试机和已安装旧版两种环境核对。

## macOS 与 Linux

```sh
cargo build --release --locked
bash scripts/package-unix.sh
```

- macOS 需要 Xcode、Metal 工具、CMake 和 jq。脚本生成 `dist/Runepad-*-macOS-*.zip`，保留 `com.zyqzyq.runepad` Bundle ID、图标和文档类型，执行 plist 检查及本地 ad hoc 签名验证。对外分发另需 Developer ID 签名、公证和 Gatekeeper 验证。
- Linux 依赖见工作流的 apt 清单。脚本校验桌面条目，通过 dpkg-shlibdeps 获取当前系统的动态库依赖，生成 `dist/runepad_*.deb`。在有桌面和可用 GPU 的机器上检查 X11、Wayland、文件选择器、字体和多路径打开。
- 上述两平台脚本仅在本机做过 Bash 语法检查和 plist XML 读取，未进行跨平台编译、安装或运行。
