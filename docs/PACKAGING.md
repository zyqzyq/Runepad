# 原生桌面构建与分发

根目录 `Cargo.toml` 提供主程序版本，`rust-toolchain.toml` 固定编译器。先执行 `cargo test --release --locked` 和 `cargo build --release --locked`。普通 Release 只需启动 `target/release/runepad.exe` 或 `target/release/runepad`。若指定 `CARGO_TARGET_DIR`，按设置替换目标目录。

[桌面工作流](../.github/workflows/release.yml) 在拉取请求、主线推送、版本标签或手动触发时分别构建 Windows x64、Ubuntu 22.04 x64、macOS Apple Silicon 和 Intel，上传限期审核工件。构建任务只读仓库。手动运行默认只生成审核工件。

**推送符合版本的 `vX.Y.Z` 标签会正式发布 GitHub Release。** 手动发布同样需要选择已有版本标签并显式开启 `publish`。只有四个平台全部通过后，单独的发布任务才取得仓库内容写权限。[离线检查脚本](../scripts/prepare-release.py) 核对标签与 Cargo 版本、对应的 CHANGELOG 段落和 [v0.6.4 的九个附件](https://github.com/zyqzyq/Runepad/releases/tag/v0.6.4)的文件名、大小下限及格式标识，再由 [GitHub CLI](https://cli.github.com/manual/gh_release_create) 一次创建正式发布。开发 MSIX 和额外 ZIP 仅作审核。工作流不使用生产签名凭据，不提交商店。获授权推送标签前，应完成版本、许可、安装、回退和签名策略审核。

## Windows

在仓库根目录使用 PowerShell 7、Visual Studio C++ 工具和 Windows SDK。应用图标位于 [packaging](../packaging)。由 GPUI 内置清单声明 PerMonitorV2 和 asInvoker，重复嵌入清单会引发 CVT1100。独立的 [Explorer DLL](../packaging/windows/shell-ext) 通过 COM 传递选中文件，用参数列表启动同目录 Runepad。它有独立 Cargo.lock，并沿用原 ExplorerCommand 的 CLSID。

MSVC 目标通过[构建脚本](../packaging/windows/shell-ext/build.rs)向链接器传入[模块定义文件](../packaging/windows/shell-ext/runepad_context_menu.def)。`DllCanUnloadNow` 和 `DllGetClassObject` 标为 `PRIVATE`，保留按名称查询的 DLL 导出，同时从导入库移除这两个入口。可用以下命令检查扩展，并将链接警告视作错误。用 `dumpbin /exports` 检查该构建的 DLL，另用 `dumpbin /linkermember:1` 确认其导入库不再列出这两个入口及对应的 `__imp_` 符号。

```powershell
cargo fmt --manifest-path packaging/windows/shell-ext/Cargo.toml --all --check
cargo clippy --locked --manifest-path packaging/windows/shell-ext/Cargo.toml --target-dir target/shell-ext --target x86_64-pc-windows-msvc --release --no-deps -- -D warnings
cargo rustc --locked --manifest-path packaging/windows/shell-ext/Cargo.toml --target-dir target/shell-ext --target x86_64-pc-windows-msvc --release --lib -- -D warnings -C link-arg=/WX
```

运行 `./scripts/windows/close-uia.ps1 -Exe target/release/runepad.exe -Rounds 20 -MiB 5` 可从临时目录独立启动客户端，反复在 UI Automation 查询区域期间关闭窗口，校验退出码、中文草稿与文件恢复状态。查看临时目录内的 results.json。如果 ChildReads 始终为零，只能确认根窗口属性可查询，仍需配合 Narrator 检查实际无障碍树。

### MSIX

```powershell
./scripts/windows/pack-msix.ps1 -SkipSigning
./scripts/windows/pack-msix.ps1 -Exe target/release/runepad.exe -OutputDir target/msix -SkipSigning
```

两条命令任选其一。前者构建 Release，后者复用指定二进制。脚本校验 PE 架构及 CLSID，单独构建 DLL，调用 [MakeAppx](https://learn.microsoft.com/windows/msix/package/create-app-package-with-makeappx-tool) 打包、解包并逐文件校验 SHA-256。临时布局保留在 Cargo 目标目录的 `msix-stage` 下。默认包使用开发 Publisher，未经签名，不能直接安装。传入 `-Architecture arm64` 需要对应 Rust target、ARM64 编译工具及应用程序，当前 CI 仅验证 x64。

[应用清单](../packaging/windows/Package.appxmanifest) 保留 `zyqzyq.Runepad`、PublisherDisplayName `zyqzyq`、应用 ID `Runepad`、可执行文件 `Runepad.exe`、34 个文件关联、Windows 11 [右键菜单](https://learn.microsoft.com/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer) 和最低系统版本 10.0.22000.0。MSIX 的版本由 Cargo 三段版本追加 `.0`，升级包需高于已安装版本。仅声明桌面入口所需的 `runFullTrust`，移除 `allowElevation`。Microsoft Store、GitHub 安装包和便携版使用相同的保存流程。安装器本身的权限策略不变。

- 开发机可用 winapp CLI 执行 `./scripts/windows/create-msix-dev-cert.ps1` 创建测试证书，已有证书不会被覆盖。使用 `-CertificatePath target/msix/certs/devcert.pfx` 打本地测试包，签名使用 Windows SDK SignTool。证书信任由测试机单独管理。禁止提交证书。
- `./scripts/windows/pack-msix.ps1 -Store` 只生成待审核的未签名文件。使用 `-Publisher`、环境变量或根目录私有 `.env` 的 `RUNEPAD_MSIX_PUBLISHER`，按此顺序取值。兼容旧版 `.env` 的 `MSIX_PUBLISHER` 和 `PUBLISHER`。商店模式拒绝缺失值和默认开发值。须与 Partner Center 的原应用 Publisher 精确匹配，开发包默认不会读取这些值。
- 通过 `-PreviousManifest` 传入已安装包的 `AppxManifest.xml` 可在打包前校验同架构升级。包名、Publisher、架构、资源 ID 和应用 ID 必须一致，版本必须严格递增。当前版本仍是 `0.6.4.0`，不能覆盖升级同版本。运行 `./scripts/windows/test-manifest.ps1` 可检查开发与 Store 清单的权限、文件关联和参数，并模拟从带额外权限的低版本升级，拒绝同版本及身份不匹配的情形。提交前仍须核对[商店要求](https://learn.microsoft.com/windows/apps/publish/publish-your-app/msix/app-package-requirements)。
- 当前尚未核实商店账户、生产身份或升级资格。应在隔离机先安装旧签名包、创建含中文路径的草稿和最近文件，再用同身份的更高版本包升级。验证包虚拟化后的数据位置、旧数据备份、未保存稿恢复、资源管理器多选、默认程序、右键、二次激活、卸载和回退，最后运行 WACK。

### 传统安装包

使用 NSIS 3 和 [WiX 3.14.1](https://github.com/wixtoolset/wix3/releases/tag/wix3141rtm) 构建两种 x64 安装器。将工具加入 PATH 或用 `-MakeNsis`、`-WixBin` 指定 makensis.exe 和包含 candle.exe、light.exe 的目录。在 PowerShell 中运行 `./scripts/windows/pack-installers.ps1 -Exe target/release/runepad.exe -OutputDir dist`。仅需 NSIS 时可以先创建 dist 目录，再运行 `makensis packaging/windows/installer.nsi`。

脚本复制同一个 EXE 到独立暂存目录，输出其 SHA-256，并以只读模式核对 MSI 的 UpgradeCode、升级版本上界及主程序大小。NSIS 的 MSI 检测代码必须使用相同的 UpgradeCode。NSIS 以警告视为错误的模式编译，核对安装器版本。通过检查只代表安装器可以生成，仍须验证升级和卸载。

#### NSIS 用户安装

[安装器](../packaging/windows/installer.nsi) 沿用旧版 Runepad 卸载项、文件类、经典右键命令和 36 个可选关联。[中英文向导](../packaging/windows/installer-pages.nsh) 新装时可选择目录，默认 `%LOCALAPPDATA%\Programs\Runepad`。识别到旧版 NSIS 会沿用其目录，提供原地更新、重装和卸载，拒绝降级。完成时可启动应用并创建桌面链接。已有快捷方式予以保留，卸载只清理指向当前程序的链接，保留草稿、会话和偏好。

**已安装 MSI 时请优先用 MSI 升级。** NSIS 写入前通过 [Windows Installer](https://learn.microsoft.com/windows/win32/api/msi/nf-msi-msienumrelatedproductsw) 按 UpgradeCode 检查。检测到相关产品或检查失败都会停止安装，交互模式提示原因，静默与进度模式返回非零退出码。安装器不会自动卸载 MSI。若确需切换，先保存重要文件、退出应用并[备份旧版和新版数据](MIGRATION.md)，在 Windows 设置中卸载 MSI，再安装 NSIS。机器级卸载会影响其他账户，请先核对。若此前已混装，仍可通过原 NSIS 卸载器清理用户安装。

| 参数 | 行为 |
|---|---|
| `/S` 或 `/P` | 静默或只显示进度。若程序文件被占用则退出，不强制结束编辑器。卸载器也接受这两个参数。 |
| `/D=绝对路径` | 指定新装目录，放在参数末尾，按 NSIS 约定不加引号。已识别的旧安装仍在原位更新。 |
| `/NS` | 跳过创建开始菜单和桌面链接。 |
| `/UPDATE` | 跳过维护页，保留用户现有的快捷方式选择。 |
| `/R` 和可选的 `/ARGS` | 在静默或进度模式完成时启动 Runepad，并传递指定参数。显式以管理员身份运行安装器时不自动启动编辑器。 |

早期未发布的 `Runepad.Native` 审核包使用另一套卸载项，试装过的机器需先卸载该审核包，避免旧卸载器影响新文件。

#### MSI 计算机安装

[MSI](../packaging/windows/installer.wxs) 沿用 v0.6.4 x64 的 UpgradeCode `27C94636-C55D-52CA-AE3C-5DAA45D60DA1`，用 WiX MajorUpgrade 和更高的三段版本升级。相同版本的不同包会被拦截。交互升级会在目录页预填旧 MSI 的 `InstallDir`，完成时可启动应用。原 Tauri 安装目录保存在当前用户注册表中，首次无人值守迁移自选路径须显式传入 `INSTALLDIR`，后续版本记录到计算机注册表。此安排避免普通用户修改机器级静默安装目标。

两种安装方式应分别在干净机及已有同类型旧版的隔离机上测试，不混装。覆盖自选路径、编辑器运行中取消和重试、快捷方式、文件关联、卸载项、保留草稿、同版本重装或拦截、低版本拒绝和高版本升级。检查新装不会替换用户的默认打开方式。另在已安装 v0.6.4 MSI 的虚拟机测试 NSIS 交互、`/S`、`/P` 与 `/UPDATE`，确认被拦截时程序、快捷方式、卸载项和数据原样保留。按上面的步骤切换后，核对恢复结果和安装归属。

## macOS 与 Linux

Linux 下现有的 `rfd` 使用系统 `zenity` 显示确认框，缺失时关闭脏标签等操作可能静默取消。DEB 和 RPM 声明并检查该运行依赖。AppImage 和独立二进制需在宿主安装 `zenity`。依赖由系统包管理器提供，可能额外安装 GTK 相关组件。Runepad 不链接或分发 Zenity，程序和归档不增加它的二进制体积，Rust 依赖、锁文件和项目许可均未改变。

```sh
cargo build --release --locked
bash scripts/package-unix.sh
```

- macOS 需要 Xcode、Metal 工具、CMake 和 jq。按架构生成 DMG、App TAR.GZ 和审核 ZIP，保留 `com.zyqzyq.runepad` Bundle ID、图标和旧版的 36 个扩展名。脚本检查 plist、二进制架构、磁盘映像及本地 ad hoc 签名。对外分发另需 Developer ID 签名、公证和 Gatekeeper 验证。
- Linux x64 依赖见工作流的 apt 清单。脚本保留包名 `runepad` 和 `Runepad.desktop`，校验桌面条目，生成 DEB、RPM 和 AppImage。AppImage 单独引入约 1 MiB 的 [type2-runtime 20251108](https://github.com/AppImage/type2-runtime/releases/tag/20251108) 启动器，下载时校验固定 SHA-256，内含[许可与第三方依赖声明](https://raw.githubusercontent.com/AppImage/type2-runtime/20251108/LICENSE)。正式发行前复核其静态链接依赖及对应源码分发要求。AppImage 仍依赖系统图形栈和动态库。需在有桌面和可用 GPU 的机器上检查 X11、Wayland、文件选择器、字体和多路径打开。
- macOS 两个任务各自执行 `lipo "$binary" -verify_arch "$machine"`，使用原生架构名 `arm64` 或 `x86_64`。脚本核对 Bundle ID、两项版本和可执行文件名，分别解开 ZIP 和 TAR.GZ，检查可执行权限、签名及主程序字节，再创建并校验 DMG。Linux 检查 DEB 的包名、版本和解包后的主程序，核对 RPM 的包名、版本、架构及桌面文件路径，并比对 AppImage 解包后的主程序。以对应架构的 CI 结果确认打包，安装和桌面行为另行验收。
