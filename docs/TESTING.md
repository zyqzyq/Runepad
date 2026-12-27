# 测试指南

这里记录复测方法和通过条件。本次实测环境、结果和未确认项见[验收记录](VALIDATION.md)。所有命令从仓库根目录执行。桌面脚本在 Windows 的交互式会话中运行，请保持桌面解锁，逐项运行，避免干预测试窗口。

## 候选构建体验

先按 [README](../README.md#试用候选构建) 解压便携版，使用独立目录和两份合成样例。以下键位适用于 Windows。

1. 分别修改两份样例，按 Ctrl+Alt+S 全部保存，立即按 Ctrl+P 并用中文输入法选词。检查两个原文件均更新，筛选输入没有进入正文。再加入一份有内容的未命名稿重复测试，若选词时轮到它，应等提交或取消组合后再弹出另存为窗口。
2. 在正文输入一段未保存文字，立即进入 Ctrl+P 并保持拼音候选。约一秒后检查隔离目录的 `session.json`，应能看到已编辑草稿，筛选拼音不写入快照。取消候选和切换器，退出再启动，核对草稿与原文件。
3. 两个文件均保存后退出。在同一终端重启，立即按 Ctrl+Tab 切换到另一份文件，用其他编辑器改写该文件。干净标签应更新。有本地编辑时应保留本地稿并提示冲突。不要在日常文档上演练覆盖。
4. 实机上队列和注册可能已经完成。用 `cargo test --release --locked --features ui-tests -- switcher_preedit switcher_cancel save_race_all_waits startup_rechecks` 固定时序，复测另存前修订变化、无关对话框、提前激活和仍在读取的情况。真实候选窗和系统监听分别按下文验证。

试用 v0.8.0 RC 时，在两个临时文件夹中各放一份同名样例，每份写入一次相同的关键词。按 Ctrl+Shift+O 同时打开两个文件夹。按 Ctrl+Shift+F，选择「全部目录」搜索该词，核对分组和路径。打开第一处匹配后按 F4，应跳转到另一份文件。拖动根目录排序、折叠其中一个后退出，重启检查顺序和折叠状态。超限 UTF-8 文件的只读预览按[回归步骤](PREVIEWS.md#回归验证)单独复测。

## 核心回归

在独立数据目录中验证新增工具。只使用合成目录、文件和剪贴板内容。

快速复测本轮六项功能可执行 `cargo test --release --locked --features ui-tests -j 1 -- --test-threads=1 changes:: watch::resolve:: navigator::quick:: explore:: search:: previewer:: transform::`。以下场景还需在真实窗口复核。

- 用包含多行 Windows 路径的文本查找替换，调用两种历史并分别删除。检查选区范围和撤销。跨目录查找时打开上下文，确认首次回车命中，F4 逐处跳转，收起和移除文件后检查导出范围。
- 在两个文件中制造不连续修改。展开和折叠代码，检查行旁色条与 F7 定位，单独还原一处，切换标签再撤销。外部改写后查看差异，分别测试稍后处理、保留两份、取消重载，核对磁盘文件没有被覆盖。
- 在快速打开中输入 `文件名:行:列`、`@标题`、`>反转`，输入法组合时切换候选再取消。跟踪日志时筛选多组关键词，追加跨页长行并暂停，核对命中提示以及提取的选中行。分别在窄窗口和高 DPI 屏幕检查操作入口。

### 文件、标签与检索

针对发版审查的回归可执行 `cargo test --release --locked --features ui-tests -j 1 -- --test-threads=1 checkpoint:: files::ui_tests:: watch:: explore:: previewer:: search::tests:: transform::ops::`。在隔离桌面上另测以下跨进程和焦点场景。

- 在 A 中查找，按 Esc 后另存为 B，重开 A 再按 F4。旧结果应失效。快速打开慢速路径后立即新建草稿并输入，检查后续文字只留在新草稿中。
- 快速打开或提取匹配行后立即进入查找或跳行，继续输入，确认正文未被修改。在跨文件面板用 Tab 和 Shift+Tab 循环，焦点不能移出面板，按钮获得焦点时按 Esc 应返回编辑器。预览输入法组合时缩窄窗口并切换侧栏，输入框与候选应保持可见。
- 从编辑菜单打开光标处的相对路径，确认菜单收起后仍能跳到指定行。快速打开和隐藏查找栏后的 F3 交替操作，应以最后一次导航为准。等待读盘时添加多个选区，确认输入只替换选中的文字。
- 恢复两个标签。让第一个标签按指定编码重载，切到第二个标签开始选词。检查第一个文件正常加载，未生成空草稿，第二个标签的输入法候选保留。
- 修改文件后让外部程序写入相同正文，查看差异，再由外部程序写入不同内容。核对旧快照提示及重载确认，取消后重新比较应看到最新差异。
- 对没有指纹的旧稿执行同样操作。保持重载确认框打开，再次改写磁盘，等待监听通知后确认，旧稿应保留。重新比较后仍需另存才能保留草稿。
- 在大日志查找中等待复制按钮就绪，复制匹配行，马上在另一个应用复制新文字。新文字应保留。重新查找、停止续查、切换预览也不能自动写剪贴板。
- 退出写入期间用第二个进程转发一批文件，另测不带文件路径的启动请求。已接收的请求应保留窗口和全部标签。让已有冲突的日志持续追加，再次退出后检查本地草稿与磁盘内容均保留。

第三轮可用 `cargo test --release --locked --features ui-tests -j 1 -- --test-threads=1 files:: desk::ui_tests::reopen watch:: checkpoint:: ui::tabs:: markdown` 复测。用独立临时目录建立同名文件、目录别名和硬链接。读取期间另存、切换标签或修改草稿，核对文件身份、保存版本和活动标签。关闭检查期间输入、固定标签或显式重载，旧任务不能关闭新版本。真实窗口另测慢速共享目录，在等待期间连续输入，单独记录界面响应和磁盘操作完成时间。

第四轮可用 `cargo test --release --locked --features ui-tests -j 1 -- --test-threads=1 --nocapture ui::tabs:: ui_tests::tabs:: markdown_cold markdown_reuses markdown_revokes keys::comments::ui_tests:: opening_many_files opening_in_turns staged_open_` 复测。设置 `SEED=0` 和 `ITERATIONS=5` 可重复运行 GPUI 用例。

- 比较 32 个同名标签下普通绘制与显式刷新，分别记录标签栏、状态栏构建次数和标题测量次数。检查普通绘制后箭头仍可点击，重新选中当前标签会让它回到视野内。再检查固定、修改标记和界面语言。
- 连续输入 Markdown 列表时核对内外层编号、围栏和撤销。大选区注释期间改变语言、切走或开始组合输入，核对未提交旧任务。空光标和相距超过 64 KiB 的多光标重复切换块注释，核对标记与选区方向。从查找框触发注释后检查焦点。按两种顺序交替触发异步注释和同文多选，验证只有最新请求生效。
- 分别打开 32 个文件、三个并发批次和两个含大文件的标签。分批期间继续输入、外部改写、调整换行、另存或再次打开同一文件。核对草稿、最终内容、最近文件顺序、监听与重试。打开文件名输入对话框时应暂缓挂接，关闭后继续。真实窗口另测首个编辑器构造与最后一次挂接的等待。

第五轮可用 `cargo test --release --locked --features ui-tests -j 1 -- --test-threads=1 word_count::ui_tests:: startup_command_file startup_failed_or_preview prepared_open_and_reload startup_rechecks undo_during_save staged_open_ markdown_prepared markdown_interrupted markdown_cold markdown_reuses markdown_revokes large_export_ short_row_export_` 复测。设置 `SEED=0` 和 `ITERATIONS=5` 可重复运行这 26 项内存窗口用例。

- 恢复 32 个带非零光标位置的草稿，核对后台标签不生成全文计数，快速切换和继续输入只接收当前版本结果。另测撤销后立即切走，原标签仍能核对保存点。
- 保存尚未回报时撤销，输入使正文暂时与磁盘一致的候选，等保存回报后取消候选。另在一次更新中先删除再开始组合输入。两种情况下都要核对未保存标记、快照草稿和字数。
- 用启动文件覆盖工作区原来的活动选择，核对 1 MiB 草稿首次显示前后的显示映射、重复路径、缺失文件、只读预览和输入焦点。用含中文和表情的 UTF-8 BOM 文件验证 CRLF 与等长改写。
- 在 180 项连续编号列表中移动光标，核对旧替换失效、编号断点、一步撤销和准备中断。用跨 UTF-8 分块边界的长行以及两份各 520 行的短行结果验证重复复制、排除文件、收起后返回、查询和来源失效。复制使用 GPUI 测试剪贴板。

1. 新建同名文件并尝试覆盖式重命名。核对已有文件内容不变。重命名框打开期间，外部移走源文件，分别换成同名同内容文件和同名目录，确认后必须保留换入的对象并提示取消。正在编辑文件时改名其父目录应被阻止。
2. 固定一个有修改的标签，批量关闭其他标签，核对固定标签、撤销栈和焦点。在批量保存并关闭期间固定当前正在保存的标签或后面的标签，两者均应保留。单独关闭磁盘文件，在外部修改后用主键+Shift+T 重开，应显示新内容。
3. 在旧版会话中恢复未命名草稿，指定 SQL、添加行书签、插入多行、切换空白显示和标签顺序，重启后逐一核对。确认 SQL 选择保留，正文按纯文本显示，行注释和块注释可切换与撤销。从已折叠的 Rust 文档切到 SQL 后，原来折叠的行应全部可见。使用拼音输入法验证选词期间不会误触切换和转换。
   - 用 `.sh`、`.bash` 和 `.zsh` 打开 Shell 条件语句，确认 Bash 高亮、`#` 行注释和重启后的语言选择。切换到 TSX 后旧折叠应消失。`.tsx` 保留 `//` 和 `/* … */` 注释。输入 `<Card>` 时 JSX 补全结束标签，TSX 保持原文，普通 TypeScript 仍有高亮。
   - 检查标签、工具栏、设置、文件树、查找、书签、比较、分页和 Markdown 图片占位图标。自动测试核对 Kit 默认集、应用额外图标和动态文件类型路径均能加载。
4. 使用临时小文件开启本地历史并保存两次。检查无关文件未留下副本。损坏其中一个版本后仍应能恢复其余版本为新草稿。清除后检查副本和记录状态。退出重启验证未自动开启记录。
5. 按[搜索](SEARCH-TOOLS.md#回归检查)、[文本工具](TEXT-TOOLS.md#回归检查)和[预览](PREVIEWS.md#回归验证)分别复测，在不同缩放比例、窄窗口和中英文界面核对结果。
6. 选中配置文件中间的一段，启用「选区内」，验证正则捕获组、中文、增删行、零宽匹配和范围外同词。跳转几次后全部替换，确认只改选中范围。切换标签再回来撤销。另测清空范围后再次点全部替换，确认不会改写其他内容。
7. 直接打开超过 10 MiB 的合成 UTF-8 日志。在右侧按主键+F，搜索跨 128 KiB 边界的关键词，再用高频词测试下一批、提取完整行、停止和关闭预览。替换磁盘文件后跳转应提示重新查找。核对左侧编辑器的正文、撤销和查找条件。

先按[开发指南](DEVELOPMENT.md)准备工具链。修改期间可按模块过滤，提交前运行完整检查。

需要避免抢占桌面焦点时，可用下列命令运行低并发的内存窗口与临时文件回归。不会启动 Runepad 桌面进程或操作系统输入。Windows 目录联接辅助进程禁用控制台窗口。此方式无法验证真实输入法候选窗、原生文件夹选择器和资源管理器跨窗口拖动。

```sh
cargo test --release --locked --features ui-tests -j 2 -- --test-threads=1
```

仅复测这三种查找场景时，可运行 `cargo test --release --locked --features ui-tests -j 1 -- --test-threads=1 search:: search_parity:: explore:: previewer::`。其中 `previewer::search` 覆盖只读分块搜索，不启动桌面程序。

核对检查点、监听注册、保存预检和异步退出时，运行 `cargo test --release --locked --features ui-tests -j 1 -- --test-threads=1 checkpoint:: watch:: startup_rechecks files::preflight save_race_ in_a_watched_folder layout_change_rotates unchanged_checkpoint`。慢写入期间继续输入应只保留最新待写快照。等待退出时出现新编辑、拼音预编辑或写入失败，应保留窗口。注册完成前改写磁盘文件，不必再触发第二个通知。在已监听目录中另测新文件和另存目标，模拟事件先于打开或保存回调到达。

重点核对同一批目录事件中整体换入同名祖先、移除离线根后逐层重建、混合拖入前后保存不同文件，以及删空行和多行输入法替换后的书签位置。日志测试同时覆盖保留长度和时间戳的文件轮转，以及末尾字符或 CRLF 跨越分页边界。

```sh
cargo test --release --locked session::
cargo test --release --locked storage::
cargo test --release --locked watch::
cargo test --release --locked instance::
cargo test --release --locked word_count::
cargo test --release --locked
cargo test --release --locked --features ui-tests
cargo clippy --locked --all-targets --features bench,ui-tests --no-deps -- -D warnings
```

`ui-tests` 额外启用 GPUI 测试平台。它在内存中创建真实 Workspace 和 Kit 编辑器，使用临时配置写入会话。测试不接收操作系统输入，不启动工作区的外部监听线程。单实例和文件事件另有系统级测试。测试覆盖设置弹窗开关、正则替换并撤销、组合输入期间阻止退出和新建、10 MiB 正文输入中文后切换标签、回读后台草稿和撤销。实际的输入法候选与系统焦点切换仍需按下文复测。

- 会话测试覆盖旧版 v1/v2、有效空稿、重复路径、备份失败、写入乱序、损坏快照及恢复容量。Windows 和其他平台分别走 LevelDB、SQLite 夹具，需在对应系统各跑一次。
- 文件测试覆盖 BOM、字节序、传统编码、混合换行、覆盖确认后再次修改、原文件消失及新目标意外出现。比较写出字节和原文件，不能只检查界面文本。 用 `cargo test --release --locked --features ui-tests -- storage::safety_tests ui_tests::safety save_race previous_checkpoint files::ui_tests::permissions forwarding_waits` 复测写入中断、短写后模拟磁盘满、目标替换、批量保存、关窗和恢复。具备创建符号链接权限的 Windows 环境可单独执行 `cargo test --release --locked -- --ignored restore_refuses_a_redirected_leaf`。
- 用 `cargo test --release --locked --features ui-tests -- retry_rejects_a_save_as_directory save_race_missing` 复测另存为失败后目录改指原件，以及后台标签占用缺失文件名的情况。Windows 测试调用系统 Windows PowerShell 在临时目录内创建目录联接，无需开发者模式。Unix 使用目录符号链接，常规 Release 测试另有文件符号链接改指的用例。
- 监听与转发测试使用真实临时目录。超时时记录文件系统类型、监控配额和测试输出。计词用增量结果与完整扫描交叉验证。

本轮[平迁核对清单](GPUI-PARITY.md)将内存编辑器测试、真实系统 I/O、旧版合成样本和待做的实机验收分开记录。可用 `cargo test --release --locked --features ui-tests -- scratch_metadata undo_during_save regex_preview files::ui_tests::permissions` 复查草稿重排、保存时撤销、跨标签预览和权限不足时的选择、取消、重试及会话回读。

用 `cargo test --release --locked --features ui-tests -- search::engine search_parity syntax_parity markdown` 复测查找、选区映射、折叠、语法导航、缩进和 Markdown。用 `cargo test --release --locked instance::tests::` 复测中文路径、空激活及 Windows 回执删除期间的访问错误。Explorer 扩展的独立 Clippy 和链接器检查见[打包说明](PACKAGING.md)。

用 `cargo test --release --locked --features ui-tests -- files::ui_tests comment escape scratch_ tab_arrows unavailable_folder` 复查重启、占位只读、硬链接、重开脏稿、普通选区、草稿顺序、目录暂时消失和标签滚动。用 `cargo test --release --locked -- oversize open_limit hard_link session_lock` 核对超限指纹、原子替换目标和持有重复句柄时的会话锁。

用 `cargo test --release --locked --features ui-tests -- deferred_ ui_tests::parity keyboard_finds whole_word dollar_is js_enter jsx_ retry_recovers` 复核按需恢复、指定编码与监听并发、菜单、目录、隐藏检查点、全字替换、JSX 和旧版偏好补导。

用 `cargo test --release --locked --features ui-tests -- many_tabs long_duplicate_tabs tab_arrows opening_many_files startup_rechecks save_as_longer_name equal_byte_selections` 复测 32 个标签的滚动、按键、关闭、缩放、另存改名、最近文件排序、选区字符计数与监听注册空档。测试窗口在内存中运行。标签宽度检查使用 400、640、900、1080 逻辑像素并展开侧栏。

用 `cargo test --release --locked --features bench,ui-tests profile_tab_workloads -- --nocapture` 单独测量读取、保留路径校验、整批接收和切换到测试帧完成的用时。每批 32 个 16 KiB 文件，测 7 批，切换统计排除首批。每批轮换普通编辑和键盘焦点遍历的测试顺序。每种模式先切换一圈预热，再测一圈，两种布局各保留 192 次。整批接收已包含路径校验，两者不可相加。测试帧没有系统合成与真实按键延迟。仅与同一环境下的相同诊断比较，真实进程另用下文的配对基准。

## 普通 Release 的真实窗口

在干净的 PowerShell 7.2+ 终端运行。以下示例显式指定输出目录。所有验证文件位于临时目录，运行结束后保留证据。

```powershell
$ErrorActionPreference = 'Stop'
$work = Join-Path $env:TEMP ('rp-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$native = Join-Path $work 'native'
cargo build --release --locked --target-dir $native
if ($LASTEXITCODE) { throw 'Release build failed' }
$exe = Join-Path $native 'release/runepad.exe'
Get-FileHash -LiteralPath $exe
./scripts/windows/workflow.ps1 -Exe $exe
./scripts/windows/workflow.ps1 -Exe $exe -CrashRecovery
./scripts/windows/multi-root.ps1 -Exe $exe -Menus
./scripts/windows/data-safety.ps1 -Exe $exe
./scripts/windows/close-uia.ps1 -Exe $exe -Rounds 20 -MiB 5
```

[多目录脚本](../scripts/windows/multi-root.ps1)在隔离目录生成三个根和两个同名文件，核对重启后的顺序、独立折叠、展开记录、首根兼容字段及旧版单根恢复。默认保存多根浅色和单根深色的客户区截图。`-Menus` 通过测试子窗口的句柄打开目录菜单和切换器并截图，需至少 1040 逻辑像素的窗口。视觉结果需查看输出的 PNG，检查路径提示是否遮挡菜单。

复测 Windows 原生多选时，在同一测试父目录内创建两个目录。打开「打开文件夹」，在列表中选中两行，焦点留在列表，按 Alt+O，确认两根同时出现。再用「添加文件夹」选中另外两行，按 Alt+O 应追加两根。重开后取消，列表应不变。另测点击确认按钮、用 Tab 聚焦按钮后按 Enter 和在列表内直接按 Enter，分别记录结果和 Windows 构建号。在名称输入框里键入两个名字不能验证多选。

复测资源管理器跨窗口拖放时，单独运行 `./scripts/windows/mixed-drop.ps1 -Exe $exe -Verbose`。脚本打开隔离的测试窗口和只含两个目录、两个文件的临时文件夹。手动全选四项，一次拖入测试正文，核对两份文件的内容。再将这四项拖到根目录行，确认目录和标签没有重复。关闭测试窗口后，脚本读取退出检查点，验证原目录、草稿和标签仍在，仅追加两个根、打开两份文件，核对包括子文件在内的四个源文件的哈希。脚本不模拟鼠标，最终检查点无法证明拖动次数或落点，需在操作时另行记录。

复测读取回调的不同顺序时，在独立终端设置环境变量 `SEED=0` 和 `ITERATIONS=32`，执行 `cargo test --release --locked --features ui-tests -- sidebar::ui_tests watch::ui_tests switcher_distinguishes unavailable_folder`。

用 `cargo test --release --locked --features ui-tests -- sidebar:: watch::ui_tests ui::paths:: folder_ switcher_distinguishes unavailable_folder` 复测目录批次、混合拖入、折叠与重排、离线恢复、旧版布局修复、后台标签撤销和同名路径。另在目标平台用原生选择器多选目录，取消一次，再从系统文件管理器混合拖入。核对「打开文件夹」替换、「添加文件夹」追加、同名目录消歧、拖动根排序和主键+Shift+E 定位。移除根后外部改写干净标签，确认仍能收到文件变更。

[工作流脚本](../scripts/windows/workflow.ps1)生成旧版主会话、预览、偏好和文件，核对导入、第二实例转发、中文空格路径去重、后台文件替换和删除、重启恢复、备份及原件哈希。它通过进程、窗口标题和磁盘状态观察结果。`-CrashRecovery` 在确认检查点后才强制终止本轮测试进程，验证已提交的内容。两种模式仅管理脚本启动的子进程。通过时查看脚本输出目录内的 `results.json`。

[数据安全脚本](../scripts/windows/data-safety.ps1)创建 100 份草稿和一份路径超过 260 个字符的只读合成文件。独占正文及主会话文件后尝试关窗，检查窗口保留、解锁后自动重试和 101 份草稿。随后仅在测试目录截断主会话，分别取消和确认恢复，校验两份原件的备份和只读文件哈希。脚本只操作自身启动的进程，按进程 ID 和测试路径核对原生对话框。无需修改系统剪贴板、输入法或请求管理员授权。

[UIA 脚本](../scripts/windows/close-uia.ps1)每轮使用独立目录和带中文的草稿。辅助线程连续读取自动化元素边界，主线程正常关闭窗口。核对每轮退出码、`SessionOK` 和 `RootReads`。若 `ChildReads` 为零，该轮仅覆盖顶层元素。另用 Narrator 在有选区、搜索面板和多个标签时回归，检查焦点、选区朗读、跳转和关窗。排查步骤见 [AccessKit 维护说明](../vendor/accesskit_windows/RUNEPAD.md)。

## Windows 拼音、多屏和保存受阻

在普通权限的 PowerShell 7.2 以上终端运行。真实窗口脚本使用独立目录、合成文件和普通 Release。逐项运行，测试期间避免同时操作键盘、鼠标或切换窗口。每轮成功会输出构建哈希和通过项目。

```powershell
$exe = 'target/release/runepad.exe'
cargo test --release --locked --features ui-tests -- search::ime_tests preferences::tests files::ui_tests::permissions
./scripts/windows/mixed-dpi.ps1 -Exe $exe -Verbose
./scripts/windows/pinyin.ps1 -Exe $exe
./scripts/windows/save-permissions.ps1 -CheckOnly
```

- [混合 DPI](../scripts/windows/mixed-dpi.ps1) 需要两块不同缩放的活动屏。检查主屏、另一屏和移回主屏时的实际 DPI、客户区、普通重启、最大化重启后还原及磁盘字节。客户区换算误差上限 2 个物理像素，重启前后外框位置和尺寸各允许 3 个物理像素。脚本不更改显示设置。
- [微软拼音](../scripts/windows/pinyin.ps1) 先选择简体中文全拼中文模式，关闭 Caps Lock。脚本不切换输入法。若未自动置前，在 45 秒内激活新建的“窗口验收.txt”测试窗口，避免点击正文改变光标。每次发键先检查窗口归属、焦点和修饰键。主屏按空格、不同缩放的副屏按数字 1，预期 `nihao` 首选“你好”。每次再输入 `zhong` 并按 Esc。若个人词序不同，先核实首选项。只有一块屏时只执行主屏分支。完成上述操作后再提交一次“你好”，立即进入 Ctrl+P，保持 `zhong` 预编辑并检查正文已写入检查点。提交筛选词、退出切换器后，正文和原文件均不应包含该筛选词。
- 另看候选窗是否贴近当前光标、切屏后是否移到新屏、Esc 后是否消失。加 `-RequireCandidateWindow` 要求识别独立候选窗并核对其左上角位于测试窗内。系统未暴露可识别的独立窗口时，默认提示未核实，严格模式报错。窗口边界检查无法判定与插入点的精确距离。
- [只读文件保存复测](SAVE-PERMISSIONS.md) 默认及 `-CheckOnly` 只校验合成断言。`-Interactive -Exe $exe` 使用合成文件逐步验证继续编辑、取消另存、重启恢复、重试和改存副本。另用实际拒绝写入的测试目录覆盖新建和同目录暂存失败。

## 插桩版与性能

继续使用上节的 `$work` 和 `$exe`。另建 Cargo 目标目录以保留普通版。驱动仅随 `bench` 特性编译，测试期间不要输入、点击、最小化或移动窗口。Python 3 仅用于汇总，脚本使用标准库。

```powershell
$instrumented = Join-Path $work 'instrumented'
cargo build --release --locked --features bench --target-dir $instrumented
if ($LASTEXITCODE) { throw 'Benchmark build failed' }
$probe = Join-Path $instrumented 'release/runepad.exe'
./bench/smoke.ps1 -Gpui $probe
$runs = Join-Path $work 'runs'
./bench/run.ps1 -Gpui $probe -Out $runs -Rounds 3
python ./bench/summarize.py $runs --json "$work/measurements.json"
./bench/verify-recovery.ps1 -Gpui $exe -Runs $runs -Out "$work/recovery"
```

- [smoke.ps1](../bench/smoke.ps1)检查组合串、阻止组合期间关窗和新建、中文与 emoji 提交、后台草稿、切换、撤销、重做、替换、双脏稿、检查点、回读和折叠。输入来自 GPUI 文本接口，候选窗口定位需另测。
- 在非活动 Windows 桌面，系统可能为进程选中辅助窗口。`mainWindowMs` 记录系统首次返回非零窗口句柄的时间。编辑器就绪与切换计时来自进程内插桩。冒烟和基准脚本退出时先核对窗口标题，匹配时通过系统请求正常关闭。若不匹配，按测试子进程的线程和 GPUI 窗口类定位，仅向唯一匹配且可用的窗口发出关闭请求。改变 GPUI 版本后若窗口类有变化，请复核 [common.ps1](../bench/common.ps1)。
- [run.ps1](../bench/run.ps1)默认覆盖空白、1 / 5 / 10 MiB、32 个文件与恢复 32 个标签。可用 `-Cases 'blank,10'` 做短测。指定 `restore32` 会自动加入前置打开。每次指定尚不存在的 `-Out`。样本中的 32 个文件大小相同。每次切换都核对活动标签和正文长度，等待读取结束后才记录帧时间。`switchesNeedingExtraFrames` 表示首次帧回调时仍在等待的次数。
- [verify-recovery.ps1](../bench/verify-recovery.ps1)要求前三轮均包含 10 MiB 场景。逐字节检查初始文件和追加 21 个字符的草稿，将第一轮会话复制到新目录后用**普通版**重启，核对标题、正常关闭、草稿和原始文件。相同检查点允许跳过重写，`sessionRewrittenOnClose` 仅供诊断。
- [summarize.py](../bench/summarize.py)从每轮的 `sample.json` 和 `app.json` 读取限定字段。核对预期轮数、有效轮数、焦点、稳定进程树、滚动位移和各指标样本数。超时、崩溃或缺报告应另外登记。原始文件含本机路径、进程标识和草稿，仅分享复核过的汇总。

### 连续输入与检查点

在同一 PowerShell 会话中运行以下长测。插入次数可设为 20 到 1200。首字符单计，420 次测量预期在文首增加 421 个字符，移动光标和翻页仍各为 20 次。覆盖周期性检查点时也要核实上一代快照，不能仅凭测试持续时间推断曾写入。

```powershell
$long = Join-Path $work 'sustained'
./bench/run.ps1 -Gpui $probe -Out $long -Cases 10 -Rounds 3 -EditCount 420
python ./bench/summarize.py $long --json "$work/sustained.json"
./bench/verify-recovery.ps1 -Gpui $exe -Runs $long -Out "$work/long-recovery" -EditCount 420
```

### 解读指标

样本生成和程序文件读取会预热缓存。启动时间以创建进程前为起点，区分窗口句柄、编辑器就绪和首次 API 插入完成。默认单轮每项操作 20 次取中位数，再对有效轮次取中位数。P95 使用完整轮次的合并样本和最近秩。帧回调包含同步操作，不能据此推断实际显示帧率。检查能否滚动、P95、最大值和超过 16.67 ms 的样本数。

进程树在静置 2.5 秒后采样约 3 秒。CPU 以一个逻辑核心为 100%，工作集可能重复计入共享页，3D 为相关引擎总和。计数器不可用时保留缺测标记。真实冷启动需另记重启后的首次打开，键盘到像素的延迟需独立输入与显示测量。保留硬件、驱动、系统、DPI、刷新率、应用哈希和后台负载记录，避免同时编译。

## 复测旧客户端与原型

以下步骤需要本地有 Git 提交 `85d2f66`。这份历史快照同时包含修复后的 Tauri 版和独立 GPUI 原型。早期[技术验证](gpui/README.md)中的 Tauri 数据来自修复前的 `b3ad830`，[旧版安全回归](TAURI_SAFETY.md)单独记录修复影响。区分两条基线。

### 原型与当前客户端

沿用上一节 PowerShell 变量，在临时目录创建独立工作树。使用当前的 `run.ps1` 比较两份 GPUI 插桩程序。`Compare` 列对应原型，`GPUI` 列对应当前程序。原型烟测使用其自带脚本，检查项与当前脚本不同。

```powershell
$old = Join-Path $work 'history'
git worktree add --detach $old 85d2f66
if ($LASTEXITCODE) { throw 'Historical checkout failed' }
$proto = Join-Path $work 'prototype'
$manifest = Join-Path $old 'gpui/Cargo.toml'
cargo +1.100.0 build --locked --release --features bench --manifest-path $manifest --target-dir $proto
if ($LASTEXITCODE) { throw 'Prototype build failed' }
$oldProbe = Join-Path $proto 'release/runepad-gpui.exe'
& "$old/gpui/bench/smoke.ps1" -Gpui $oldProbe
./bench/run.ps1 -Compare $oldProbe -Gpui $probe -Out "$work/pair" -Rounds 3
python ./bench/summarize.py "$work/pair" --json "$work/pair.json"
cargo +1.100.0 build --locked --release --manifest-path $manifest --target-dir "$work/old-native"
if ($LASTEXITCODE) { throw 'Ordinary prototype build failed' }
./bench/idle.ps1 -Compare "$work/old-native/release/runepad-gpui.exe" -Gpui $exe -Out "$work/idle"
```

[空闲对测](../bench/idle.ps1)每版使用独立空白配置，交替运行三轮，清除测量驱动环境变量。用于比较普通窗口静置开销，需与插桩版操作后的结果分开。

### Tauri 与当前客户端

仅这项历史实验需要旧工具链中的 Node.js、pnpm 和 WebView2。使用上面创建的工作树及其中的构建和测量脚本。先确认当前终端没有自定义 `RUNEPAD_*` 变量，防止旧驱动的环境与新配置重叠。

```powershell
if (Get-ChildItem Env:RUNEPAD_* -ErrorAction SilentlyContinue) { throw 'Use a clean test shell' }
& "$old/gpui/bench/tauri-build.ps1" -RepoRoot $old -BuildRoot "$work/web" -Variant measure
& "$old/gpui/bench/run.ps1" -Tauri "$work/web/measure/runepad.exe" -Gpui $probe -Out "$work/web-pair" -Rounds 3
python ./bench/summarize.py "$work/web-pair" --json "$work/web-pair.json"
```

历史脚本为 Tauri 使用 `com.zyqzyq.runepad.measure` 隔离身份。若脚本提示测量目录已有内容，先检查并保留原件，不要强制清空。当前 `bench/run.ps1` 只接收两份 GPUI 程序。要重现最早的对照，可另建 `b3ad830` 工作树，传给历史构建脚本的 `-RepoRoot`，并用 `$oldProbe` 作为对照。结束后先执行 `git -C $old status --short`，确认干净再执行 `git worktree remove $old`。

## 发布前手动验证

| 场景 | 检查点 |
|---|---|
| 输入法与无障碍 | 微软拼音和第三方输入法分别测试预编辑、翻页、候选取消和提交。输入中切换、保存或关窗，不应写入半成品。跨屏测试 100%、150%、200% 缩放下的候选定位。 |
| 日常编辑 | 多标签重排、关闭左右或其他标签、取消保存、撤销到保存点，检查各标签正文、选区、滚动和撤销历史。退出重启后核对草稿与视图，撤销记录仅在打开的标签内保留。 |
| 原生对话框 | 在光标闪烁时按 Ctrl+Shift+S、Ctrl+O，打开目录、关闭脏标签和处理外部更改，每个对话框停留数秒。分别测试取消及确认，检查进程不退出、无叠加弹窗，取消后仍可编辑，旧确认不能丢弃新修订。 |
| 查找与格式 | 测大小写、整词、正则捕获、非法表达式、多行恢复、折叠和多选。后台搜索时继续输入或切换文档，过期结果不得覆盖新修订。 |
| 文件异常 | 修改有未保存编辑的文件、外部删除、原子替换、只读、存储不足、另存覆盖前再次改动。应保留用户内容并明确提示，关闭失败时窗口保持可恢复。 |
| 容量 | 打开恰好 10 MiB 的合成文本，加一个字节后保存、再次保存、另存和覆盖确认。检查超限提示、关闭重开限制、后续编辑的草稿恢复。另测 BOM、UTF-16 和 CRLF 使写出结果越界，外部仅改动文件尾时不得覆盖。 |
| 低配 | 恰好 1 MiB、长单行、CJK 混排、100 个以上标签。验证语法降级和滚动长尾。使用低内存、集显和远程桌面复测。 |
| 系统集成 | Windows 验证单实例、各发行渠道保存受阻时不请求提权、取消后草稿恢复、资源管理器多选、默认程序、NSIS 卸载和同身份 MSIX 升级。macOS 验证 Finder 打开与 Command 菜单。Linux 分别检查 X11、Wayland 和文件选择器。 |

产物验证见[打包指南](PACKAGING.md)。CI 通过后仍须记录上述场景的实际环境、观察结果及未测项。
