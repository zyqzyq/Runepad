# 架构与目录结构

> 涉及目录布局、Store 划分、扩展预留时查阅。

## 目录结构

```
runepad/                         # 项目根（包名 runepad）
├── AGENTS.md                    # AI 硬规则入口（每次对话注入）
├── docs/                        # 详细参考文档（按需阅读）
│   ├── DEVELOPMENT.md
│   ├── ARCHITECTURE.md
│   ├── STACK.md
│   ├── ROADMAP.md
│   ├── UI.md
│   ├── STARTUP.md
│   ├── CODE_READING.md           # 人类代码导览；AI 默认不读
│   └── CHANGELOG.md
├── src/
│   ├── components/
│   │   ├── editor/              # EditorArea, EditorPanel
│   │   ├── layout/              # AppLayout, TabBar, Sidebar, StatusBar, CloseTabHost, RecentFilesHost, ThemeToggle
│   │   ├── ui/                  # shadcn 生成（button, dialog, scroll-area, sonner, tabs...）
│   │   └── explorer/            # FileTree, FileTreeNode, flattenTree
│   ├── hooks/                   # 业务 Hooks（useFileActions, useCloseTab, useDirWatcher, useSessionRestore...）
│   ├── stores/                  # Zustand Stores（tab/editor/ui/settings/explorer/recent/closeTab）
│   ├── types/                   # TypeScript 类型（tab, editor, dir, session）
│   ├── lib/                     # 工具函数与编辑器基础设施
│   │   ├── editorInstances.ts   # 活动视图、后台文档状态和修订号
│   │   ├── documentStats.ts     # CodeMirror 增量词数和 UTF-8 长度
│   │   ├── codemirrorTheme.ts   # CodeMirror 主题
│   │   ├── codemirrorLanguages.ts # 语言包注册
│   │   ├── editorSearch.ts      # 查找/替换面板控制
│   │   ├── openFileInTab.ts     # 打开文件到 Tab
│   │   ├── pendingDocs.ts       # 待初始化文档内容
│   │   ├── buildSessionSnapshot.ts, restoreSession.ts, persistSession.ts # 会话恢复
│   │   ├── setEditorContent.ts, reloadTabFromDisk.ts # 编辑器内容操作
│   │   ├── normalizePath.ts, parentDir.ts, pathDisplay.ts # 路径工具
│   │   ├── languageFromFilename.ts, dialogFilters.ts # 文件类型
│   │   ├── collectWatchTargets.ts # 目录监听目标收集
│   │   └── utils.ts             # cn() 等通用工具
│   ├── api/                     # 所有 invoke 封装（契约以源码为准）
│   │   ├── fileApi.ts
│   │   ├── dirApi.ts
│   │   ├── menuApi.ts
│   │   ├── sessionApi.ts
│   │   ├── systemApi.ts
│   │   └── index.ts             # 统一再导出
│   ├── i18n/                    # 国际化（messages.ts, index.ts）
│   ├── App.tsx
│   ├── main.tsx
│   └── index.css                # Tailwind v4 入口 + shadcn 变量
├── src-tauri/
│   ├── capabilities/            # Tauri v2 权限（default.json 等）
│   ├── gen/                     # 生成物，禁止手改
│   ├── icons/                   # 应用图标（icon.ico, icon.icns, icon.png, 各尺寸 PNG）
│   ├── src/
│   │   ├── main.rs              # 二进制入口
│   │   ├── lib.rs               # Tauri Builder 组装
│   │   ├── menu.rs              # 原生菜单定义
│   │   ├── commands/            # IPC 命令（file_ops, dir_ops, watch_ops, session_ops, system_ops, menu_ops, window_ops）
│   │   └── utils/               # Rust 工具（encoding, path）
│   ├── shell-ext/                # Windows 11 MSIX ExplorerCommand 右键菜单 DLL
│   ├── windows/                  # NSIS hooks、MSIX manifest、开发证书
│   ├── Cargo.toml
│   └── tauri.conf.json
├── scripts/windows/              # MSIX 打包与开发证书脚本
├── public/
├── index.html
├── vite.config.ts
├── tsconfig.json
├── components.json
├── pnpm-lock.yaml
└── README.md
```

## 文件命名规范

- React 组件: `PascalCase.tsx`（如 `EditorPanel.tsx`）
- Hooks: `useCamelCase.ts`（如 `useDirWatcher.ts`）
- Stores: `camelCaseStore.ts`（如 `tabStore.ts`）
- Rust 模块: `snake_case.rs`（如 `file_ops.rs`）
- i18n: `messages.ts` 为字典，`index.ts` 为 API 入口

## Zustand Store 划分

禁止单一巨型 Store。

```text
stores/tabStore.ts         # Tab 列表、激活 id、增删改
stores/editorStore.ts      # 仅元数据（行列、字数），无 EditorView
stores/uiStore.ts          # 主题、侧栏折叠
stores/settingsStore.ts    # 用户配置（字体、字号、locale），持久化到 localStorage
stores/explorerStore.ts    # 侧边栏文件树（根路径、展开状态、子目录缓存）
stores/recentFilesStore.ts # 最近文件列表，持久化到 localStorage
stores/closeTabStore.ts    # 关闭标签时的确认弹窗状态（待关闭 id、可见性）
stores/permissionSaveStore.ts # 权限不足时待移交到管理员窗口的保存请求
stores/runtimeStore.ts     # 当前进程运行模式（普通 / 管理员单文件窗口）
```

类型定义以 `src/types/tab.ts`、`src/types/editor.ts` 等为准。

## 扩展预留（实现时保持兼容即可）

- 语言：CodeMirror 语言包通过配置注册，不改编辑器核心
- 主题：App 与 CM 主题分离，切换时同一入口
- 快捷键：P0–P2 硬编码；后续可 JSON 覆盖
- 插件系统：**不**在 v1 创建空目录；接口稳定后再议

## 启动与会话链路

- `tabStore` 初始化一个轻量未命名 Tab，保证首屏无需等待会话 IO。
- `main.tsx` 首帧后预取 `EditorPanel`，CodeMirror 不进入首屏关键路径。
- 预览只提供窗口、主题与侧栏布局。标签和未保存正文统一来自主会话。详见[启动与恢复](STARTUP.md)。
- 文档在首次挂载后释放待加载字符串。切换时销毁 DOM 视图，按 ID 保存不可变的 CodeMirror 状态与滚动快照。再次激活复用选择、历史和折叠状态。关闭标签才释放状态。磁盘重载建立新历史。
- 正文变化推进修订号。每次事务只增减改动范围与右侧边界的词数。光标移动只更新行列，既不扫描正文也不触发会话保存。文件或内存 UTF-8 正文达到 1 MiB 时关闭语言解析，状态栏显示提示。
- 读盘和写盘返回原始字节指纹、长度及修改时间。保存只确认发起写入时的修订。外部变化通过重新验证磁盘指纹阻止覆盖，旧会话缺少指纹时退回修改时间。另存副本使用 Ctrl+Shift+S。
- `WindowEvent::CloseRequested` 由 Rust 拦截并发出 `runepad://window-closing`。前端确认最新会话落盘且没有新的编辑后调用 `finish_window_close`。写入失败时，只有无脏稿且用户确认后可跳过本次写入。原会话无法恢复时禁止覆盖，手动保存完所有脏稿后可关闭。

## Windows 平台集成

- NSIS 右键菜单：`src-tauri/windows/nsis-installer-hooks.nsh` 注册 HKCU `Software\Classes\*\shell\Runepad`。
- MSIX 右键菜单：`src-tauri/shell-ext` 构建 `runepad_context_menu.dll`，`src-tauri/windows/msix/Package.appxmanifest` 声明 ExplorerCommand。
- 文件关联：`src-tauri/tauri.conf.json` 的 `bundle.fileAssociations` 是扩展名清单来源。
- 启动文件：`src-tauri/src/commands/system_ops.rs#get_launch_files` 过滤 `--open-with-runepad` 后返回真实文件路径。
- 管理员编辑：普通实例将脏正文写入用户应用数据目录的一次性交接文件，通过 `ShellExecuteExW("runas")` 启动跳过单实例的管理员进程；管理员进程仅允许写回原目标路径，且不加载或保存普通会话。
