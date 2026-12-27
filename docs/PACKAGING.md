# 原生桌面构建与分发

根目录 `Cargo.toml` 提供主程序版本，`rust-toolchain.toml` 固定编译器。先执行 `cargo test --release --locked` 和 `cargo build --release --locked`。普通 Release 只需启动 `target/release/runepad.exe` 或 `target/release/runepad`。若指定 `CARGO_TARGET_DIR`，按设置替换目标目录。

## GitHub Actions

普通分支推送不触发 CI。三个入口调用[共享构建](../.github/workflows/reusable-build.yml)，构建阶段只有读取仓库的权限。全平台包括 Windows x64、Ubuntu 22.04 x64、macOS Apple Silicon（`macos-latest`）和 Intel（`macos-15-intel`）。两种 Mac 分别原生构建。`macos-latest` 跟随 GitHub 的[默认镜像](https://github.com/actions/runner-images#available-images)，不会按排队时间切换机器。

| 入口 | 触发方式 | 结果 |
|---|---|---|
| [CI](../.github/workflows/ci.yml) | PR 或手动 | 四平台格式、检查、Release 测试和普通构建。Windows 加跑 Clippy、内存 UI、Explorer 扩展及 MSIX 清单检查。无安装包。 |
| [Release Candidate](../.github/workflows/release-candidate.yml) | 手动选择分支和 `platforms` | `windows` 默认只构建 Windows，`all` 构建全平台。执行相同检查并打包，工件名为 `runepad-rc-<runner>`，保留 14 天。无发布入口。 |
| [Release](../.github/workflows/release.yml) | 推送正式 `vX.Y.Z` 标签，或从默认分支手动指定已有标签 | 四平台检查及打包，`runepad-release-<runner>` 工件保留 14 天。四项全部成功后单独发布 GitHub Release。 |

发布中断后，若只需重试原配置，可重跑失败任务。若需用更新后的工作流补发，在 **Actions → Release → Run workflow** 选择默认分支，填写尚未发布的原标签。两种入口都锁定标签指向的提交，使用该提交的源码和更新日志，发布前复核标签。手动入口会正式发布，无需移动原标签。

**发布资产命名。** 从下一个版本起，九个 GitHub Release 附件与 Windows 便携 ZIP 统一为 `Runepad-<版本>-<系统>-<架构>[-<类型>].<扩展名>`：系统用 `windows`、`macos`、`linux`，架构统一用 `x64`、`arm64`，Windows NSIS 安装包的类型为 `setup`；macOS 审核 ZIP 为 `Runepad-<版本>-macos-<架构>.zip`，MSIX 沿用 `Runepad-<MSIX 版本>-<架构>-<store|signed|unsigned>.msix`。已发布的 `v0.7.0` 及更早附件名保持不变，包内身份与元数据仍遵循各平台规范。

[手动工作流](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow)需先存在于默认分支。在 **Actions → Release Candidate → Run workflow** 选择待测分支，完成后从本次运行的 **Artifacts** 下载，核对提交 SHA。Windows 工件含便携 ZIP、NSIS、MSI 和未签名的开发 MSIX。试用首选[隔离便携版](../README.md#试用候选构建)。RC 与正式构建采用同一个三段版本号，不要用 RC 安装包覆盖生产环境。

**正式版本标签会触发发布。** RC 与正式包都会先用 [Python 3.11+ 脚本](../scripts/prepare-release.py) 核对主程序、Explorer 扩展、两份 Cargo.lock、MSIX 模板和当前版本的 CHANGELOG 段落。若未发布区仍有条目，预检会提示这些改动未计入当前版本的发布说明。可在本地运行 `python scripts/prepare-release.py --check-metadata`，追加 `v0.7.0` 可校验目标标签字符串，不创建标签。正式发布任务单独取得内容写权限，合并本次工件，校验标签与版本、[九个附件](https://github.com/zyqzyq/Runepad/releases/tag/v0.6.4)的文件名、大小下限和格式标识，确认远端标签仍指向构建提交，再由 [GitHub CLI](https://cli.github.com/manual/gh_release_create) 创建 Release。附件为 Windows 两个安装包、Linux 三个包以及两种架构各自的 DMG 和 App TAR.GZ。开发 MSIX 和额外 ZIP 仅作审核。工作流不使用生产签名凭据，不提交商店。

正式发布前应完成版本、许可、安装、回退及签名策略审核，确认 CHANGELOG 标题和日期，取得发布授权后再推送正式标签。不要用版本标签试跑 RC。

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

两条命令任选其一。前者构建 Release，后者复用指定二进制。生成清单前，脚本核对主程序和 Explorer 扩展的 Cargo 产品版本与 MSIX 模板。旧版 Store 编号偏移仅用于生成的包版本。脚本校验 PE 架构及 CLSID，单独构建 DLL，调用 [MakeAppx](https://learn.microsoft.com/windows/msix/package/create-app-package-with-makeappx-tool) 打包、解包并逐文件校验 SHA-256。临时布局保留在 Cargo 目标目录的 `msix-stage` 下。默认包使用开发 Publisher，未经签名，不能直接安装。传入 `-Architecture arm64` 需要对应 Rust target、ARM64 编译工具及应用程序，当前 CI 仅验证 x64。

[应用清单](../packaging/windows/Package.appxmanifest) 保留 `zyqzyq.Runepad`、PublisherDisplayName `zyqzyq`、应用 ID `Runepad`、可执行文件 `Runepad.exe`、34 个文件关联、Windows 11 [右键菜单](https://learn.microsoft.com/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer) 和最低系统版本 10.0.22000.0。仅声明桌面入口所需的 `runFullTrust`，移除 `allowElevation`。Microsoft Store、GitHub 安装包和便携版使用相同的保存流程。安装器本身的权限策略不变。

**MSIX 包版本。** 开发包和默认 Store 包在应用的三段版本号后追加 `.0`。应用与 Explorer 扩展为 `0.7.0`，对应的 MSIX 版本为 `0.7.0.0`，高于上一版 `0.6.4.0`。默认 x64 商店包输出到 `target/msix/Runepad-0.7.0.0-x64-store.msix`。

- 开发机可用 winapp CLI 执行 `./scripts/windows/create-msix-dev-cert.ps1` 创建测试证书，已有证书不会被覆盖。使用 `-CertificatePath target/msix/certs/devcert.pfx` 打本地测试包，签名使用 Windows SDK SignTool。证书信任由测试机单独管理。禁止提交证书。
- `./scripts/windows/pack-msix.ps1 -Store` 只生成待审核的未签名文件。使用 `-Publisher`、环境变量或根目录私有 `.env` 的 `RUNEPAD_MSIX_PUBLISHER`，按此顺序取值。兼容旧版 `.env` 的 `MSIX_PUBLISHER` 和 `PUBLISHER`。商店模式拒绝缺失值和默认开发值。须与 Partner Center 的原应用 Publisher 精确匹配，开发包默认不会读取这些值。
- 通过 `-PreviousManifest` 传入已安装包的 `AppxManifest.xml` 可校验同架构升级。包名、Publisher、PublisherDisplayName、架构、资源 ID 和应用 ID 须一致，版本须严格递增。运行 `./scripts/windows/test-manifest.ps1` 模拟从 `0.6.4.0` 升级，另测旧权限集、同版、降级及身份不匹配。检查覆盖关联扩展名、打开参数、Explorer CLSID 和唯一桌面权限。
- 若 Partner Center 已分发过旧脚本生成的 `1.7.0.0`，后续更新需要沿用这条版本序列。核对商店最高版本及实际包身份后，在 `pack-msix.ps1` 同时传入 `-Store -PreviousManifest <上一版清单路径> -LegacyStoreVersion`。此选项仅将包的主版本加一，应用、扩展与模板版本保持一致。以合成的应用版本 `0.7.1` 为例，包版本将为 `1.7.1.0`。升级仍须严格递增，同一产品版本重复打包无法升级。清单测试也覆盖此路径。若一直分发 `0.x` 包，请保持默认设置并传入实际上一版清单。
- 本机开发签名包的核对结果见[验收记录](VALIDATION.md)。Partner Center 原应用身份、最高适用包版本、架构覆盖和升级资格仍需确认。应在隔离机先安装旧签名包、创建含中文路径的草稿和最近文件，再用同身份的更高版本包升级。验证包虚拟化后的数据位置、旧数据备份、未保存稿恢复、资源管理器多选、默认程序、右键、二次激活、卸载和回退，最后运行 WACK。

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
