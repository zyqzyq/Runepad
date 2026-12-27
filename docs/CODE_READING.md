# 从一次编辑读懂 Runepad

第一次看代码，可以沿着「启动 → 修改一行 → 保存 → 退出 → 重开」这条路径读。先对照[操作指南](UI.md)跑一遍，再用下文的函数名定位源码。构建命令见[开发指南](DEVELOPMENT.md)，模块边界和生命周期见[架构](ARCHITECTURE.md)。

## 先认清四个对象

| 对象 | 负责什么 | 源码 |
|---|---|---|
| `Workspace` | 窗口中的标签顺序、活动索引、外观、文件树、监听和待处理任务 | [main.rs](../src/main.rs) |
| `Tab` | 一份打开的文档，包括稳定 ID、编辑器实体、保存基线、修订号、状态和订阅 | [main.rs](../src/main.rs) |
| `Document` | 路径、编码、换行符与磁盘字节指纹 | [storage.rs](../src/storage.rs) |
| `Snapshot<T>` | 用于恢复的 `Layout` 和各标签的 `Saved<T>`。后台写入时传共享 Rope，读取后得到 String | [session.rs](../src/session.rs) |

`impl Workspace` 分布在多个文件里。`Cx` 是工作区的 GPUI 上下文，`w` 代表窗口。标签拖动会改变数组下标，后台任务返回时要重新按 `id` 找标签，并根据 `revision` 判断结果能否应用。区分这两个量能解释大部分异步代码。

## 1. 启动时，谁能写会话

从 [main.rs](../src/main.rs) 的 `launch` 开始。程序确定数据目录、收集启动路径，接着调用 [instance.rs](../src/instance.rs) 的 `Instance::acquire`。持有该目录 `instance.lock` 的进程负责会话。后来的进程将路径列表写入 `forward`，等待接收后退出。系统打开 URL 的回调也会把本地文件交给工作区。

[session.rs](../src/session.rs) 的 `Store::load` 优先检查 `session.json`。主文件损坏、版本未知或只剩 `session.previous.json` 时会报告错误，避免新建空白会话覆盖可恢复的数据。首次迁移再读两个文件。

- [legacy.rs](../src/legacy.rs) 的 `import` 先备份旧版文件，`OldSession::convert` 转换旧标签。只有预览时无法恢复草稿。`storage::legacy_fingerprint` 校验旧 SHA-256，确认原始字节后才建立新的 BLAKE3 指纹。
- [local_storage.rs](../src/local_storage.rs) 处理旧设置与最近文件，优先读取导出数据，也能处理受支持的旧 WebView 存储副本。平台格式与路径见[迁移指南](MIGRATION.md)。

随后 `launch` 调用 [files.rs](../src/files.rs) 的 `Startup::prepare`，在后台准备文档，同时初始化 Kit、菜单和按键，创建窗口。`Workspace::new` 注册退出、外观和窗口边界回调，再通过 `startup` 接收准备好的文档。`Loaded::restore` 优先使用草稿。没有草稿时尝试读盘，无法读取时保留可重试的路径并取消原路径覆盖凭据。

## 2. 输入一个字符，哪些状态会变

[main.rs](../src/main.rs) 的 `Workspace::append` 为每个标签创建独立的 `Entity<EditorState>`。正在编辑的正文只由这个实体中的 Rope 持有。切换标签用 `activate`，重排移动整个 `Tab`，因此相应的选区和撤销记录仍归同一个编辑器。

- `InputEditsEvent` 把局部修改交给 [word_count.rs](../src/word_count.rs) 的 `Counter::record`。操作过多或改动过大时，`count_words` 延迟到后台统计。普通光标移动不扫描全文。
- `InputEvent::Change` 标记未保存并递增修订号，按扩展名与 UTF-8 长度重查语言模式，安排统计和会话检查点。撤销后若内容回到保存基线，后台相等性检查会在修订号仍匹配时清除修改标记。
- 编辑器的观察回调只在活动标签的光标或查找状态改变时要求外层刷新。排查滚动卡顿时，先检查新增观察逻辑是否导致文件树、标签栏随每帧重建。
- [标签栏](../src/ui/tabs.rs)为所有文档保留稳定宽度的布局位置。正文编辑时，超过六个标签就按实际滚动范围构建可见控件。键盘遍历、拖动或启用辅助功能时提供完整列表。文档 ID 用于匹配点击和关闭事件，`header_focus` 用于将键盘焦点所在的标签或关闭按钮滚入视野。

查找界面从 [ui.rs](../src/ui.rs) 的 `render` 和 `bind` 进入。[menus.rs](../src/menus.rs) 组织菜单与注释命令。[search.rs](../src/search.rs) 在后台使用[同一匹配器](../src/search/engine.rs)执行普通和正则查找，返回时复核面板身份、查询、替换内容、标签、修订号、选区与输入法状态。[预览](../src/search/preview.rs)只更新标记。[编辑快捷键](../src/search/keys.rs)集中管理选区和编辑命令。

多文档切换从 [navigator.rs](../src/navigator.rs) 的 `show_navigator` 进入。浮层用稳定 ID 跟踪标签，异步打开、关闭或改名会刷新列表。[快速打开](../src/navigator/quick.rs)按需建立临时目录清单，用独立任务处理筛选与大纲，切换根目录或关闭面板会取消旧任务。键盘事件使用独立的 `RunepadNavigator` 上下文。若发现筛选内容进入正文，优先排查 `activate` 和查找完成回调中的焦点转移。专注模式属于 `Workspace` 的临时显示状态，恢复会话时沿用已保存的常规布局。

## 3. 保存后，怎样知道磁盘上是哪一版

沿 [files.rs](../src/files.rs) 的 `save_next` 经 [preflight.rs](../src/files/preflight.rs) 的 `Reservation` 进入 [storage.rs](../src/storage.rs)，依次看 `select`、`Target::inspect`、`write_checked`、`replace`。

1. 原路径要有预期指纹。另存为既有文件时，先读取目标指纹再要求确认。`pending_save` 帮助避免保存过程中重复打开或写入同一目标。
2. [paths.rs](../src/storage/paths.rs) 处理路径和换行，[encoding.rs](../src/storage/encoding.rs) 处理编码及 BOM。打开时限制 10 MiB，存盘前验证编码往返与磁盘指纹。超限写入后提示重开限制。
3. 在目标所在目录写临时文件并同步，替换前复核指纹和路径。新文件使用 `persist_noclobber` 防止抢占。已有文件的最终检查和重命名之间仍有竞争窗口。
4. 成功后由 `complete_write` 更新保存基线。写入期间又有输入时，已写的快照与当前内容属于不同修订，标签继续显示修改状态。`run_batch` 用稳定 ID 串行处理全部保存和批量关闭。
5. `save_failed` 处理权限和文件占用错误。`SaveAttempt` 保存目标路径和原操作的标签、修订、关闭及批量任务信息。另存与重试都重新进入 `write_to`，没有成功写入就不推进批量任务。

外部改动走 [watch.rs](../src/watch.rs) 的 `sync_watch → changed → read_again → decide`。监听覆盖打开文件的父目录、文件树已加载的可见目录与暂不可用目录的直接父目录。事件合并后重新核对字节。读取期间发生输入、本地已有修改或非空文件被截空时，重点看 `check_conflict` 的保留与重载分支。

多根文件树从 [folders.rs](../src/sidebar/folders.rs) 的 `receive_paths → apply_folders` 或 [sidebar.rs](../src/sidebar.rs) 的 `restore_folders` 开始。检查 `list_dir → finish_listing` 的根 ID 和读取令牌，定位看 `advance_reveal`，菜单和可见行看 [view.rs](../src/sidebar/view.rs)。新旧字段兼容在[会话目录模块](../src/session/folders.rs)。

## 4. 关闭一个标签与退出整个窗口

关标签看 [files.rs](../src/files.rs) 的 `request_close`、`close_many` 和 `run_batch`。退出窗口看 [checkpoint.rs](../src/checkpoint.rs) 的 `schedule`、`snapshot` 与 `request_exit`，再看 [session.rs](../src/session.rs) 的 `commit` 与 `persist`。

- 常规检查点在改动停顿约 650 ms 后安排，持续输入时以约 5 秒为调度目标。组合输入期间会延迟。上一代写入完成后才取最新快照，写入锁内仍使用 `generation` 排除旧快照。
- `draft: null` 表示没有草稿，`draft: ""` 表示用户把正文清空，缺少字段则属于无效数据。选区和滚动位置在 `Layout.views` 中，撤销栈不写入会话。整个快照的序列化上限为 256 MiB。
- 关标签时的 `protect_missing` 和退出时的后台核验可在监听事件到达前识别文件消失或截空。`request_exit` 在保存中、编辑器仍有组合输入或写入会话失败时阻止关窗。启动加载尚未完成时退出会保留原有恢复数据。

## 按问题找入口

| 问题 | 推荐起点 |
|---|---|
| 字体、主题、语言、窗口位置 | [preferences.rs](../src/preferences.rs)、[menus.rs](../src/menus.rs)、`Layout::sanitize` |
| Windows 保存受阻与资源管理器 | [权限回归](../src/files/ui_tests/permissions.rs)、[Explorer 扩展](../packaging/windows/shell-ext)、[打包指南](PACKAGING.md) |
| Windows 关窗崩溃 | [AccessKit 补丁说明](../vendor/accesskit_windows/RUNEPAD.md)、[UIA 关窗脚本](../scripts/windows/close-uia.ps1) |
| 草稿、旧版导入、空文件和异常退出 | [recovery_tests.rs](../src/recovery_tests.rs)、各模块的 `#[cfg(test)]`、[隔离窗口脚本](../scripts/windows/workflow.ps1) |
| 启动、输入、滚动与多标签 | [measure.rs](../src/measure.rs) 仅供 `bench` 构建使用。参阅[性能记录](validation/final.md)，交付使用普通 Release |

代码路径只说明实现意图。查看[路线图](ROADMAP.md)区分已有证据和仍需目标环境复核的部分，尤其是真实输入法、读屏、跨平台安装和升级。
