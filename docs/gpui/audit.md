> 历史诊断记录。请在 Git 提交 `85d2f66` 的独立工作树中复现以下步骤，当前主线不含旧版测试代码。

# Tauri 版文档状态审计

基线为 `main` 的 `b3ad830`。**切换标签确实会丢失未保存内容，单独移动光标也会触发全文计词。** 两者均可在当前技术栈内修正。建议把数据安全修复列入下一次稳定版，即使 GPUI 对测尚未结束也要处理。

## 复现结果

在 Windows 的隔离副本运行 [9 个诊断场景](https://github.com/zyqzyq/Runepad/blob/85d2f66/docs/gpui/migrationAudit.test.tsx.txt)。使用真实的 React 18.3.1、Zustand 5.0.13、CodeMirror View 6.43.0、`EditorArea` 和懒加载的 `EditorPanel`，由 jsdom 模拟窗口，模拟文件 IPC 并直接操作编辑器事务。没有访问用户文档、调用真实文件监听或执行桌面输入法操作。脚本断言实验前提并打印观察值，测试通过仅代表完成采样。

| 场景 | 观察值 | 影响 |
|---|---|---|
| 新建 A，输入“草稿”，切到 B 再回来 | A 正文变空，撤销深度 1 → 0，脏标志仍为真 | 不能靠撤销恢复 |
| 已有 A 从 `disk` 改为 `disk草稿`，切到 B | A 的快照 `content` 为 `""`，调用后台保存返回 `false` | 关闭时的“保存”无法保存后台标签，旧快照也可能被空内容更新 |
| 再切回 A | 正文回到 `disk`，撤销深度 1 → 0，脏标志仍为真 | 显示内容与用户最后输入不一致 |
| 已有 A 修改并模拟成功保存，再切走、切回 | 传给写入 API 的是 `disk草稿`，界面重新显示 `disk`，脏标志为假 | 后续文件监听若及时重载可能掩盖问题，当前实验没有向磁盘写旧内容 |
| 写入 `disk1` 后，在异步返回前再输入 `2` | 缓冲区为 `disk12`，完成时脏标志为假 | 新输入可能不进入会话 |
| 外部变更触发异步读取，在返回前输入 `1` | `disk1` 被 `external` 覆盖，脏标志为假 | 发起读取时检查一次脏标志不够 |
| 在干净文档移动一次光标，不改正文 | 模拟计时器到 499 ms 时 0 次保存，到 500 ms 时调用 1 次保存会话 API | 连续移动会重置防抖，停顿后会写会话，其他脏标签有额外拷贝风险 |

### 对应代码

- `src/components/editor/EditorArea.tsx:51–61` 只渲染活动标签，以 ID 为 React key。`EditorPanel.tsx:76–78,154–156` 切换时销毁旧视图，再以 `pendingInitialDocs` 中的初始值或空串重建。`src/lib/editorInstances.ts:8–14` 删除引用，更新监听器没有把新的不可变 `EditorState` 留给文档。新输入、选区、撤销历史都随视图消失。
- `src/lib/buildSessionSnapshot.ts:20–28` 把缺少实例解释为正文为空。`src/lib/restoreSession.ts:73–88` 将脏标签的空串视为有效内容。原有 `tests/unit/sessionAndWatch.test.ts:43–51` 同时放入两个模拟视图，绕过了这个单视图生命周期。
- `src/hooks/useFileActions.ts:48–85` 依赖已挂载的实例，异步写入结束后无条件清脏。`src/lib/fileChangeDecision.ts` 与 `src/lib/reloadTabFromDisk.ts:26–37` 在文件读取完成后没有再次检查版本。
- `src/components/editor/EditorPanel.tsx:44–48,80–88,135–142` 把 `selectionSet` 和 `docChanged` 都交给 `doc.toString().trim().split(/\s+/)` 计数。这是空白分隔词数，不能代表中文字数。`src/hooks/useSessionRestore.ts:213–216` 订阅全部编辑器元数据并安排 500 ms 防抖保存。

## 单独测量全文计词

针对相同的 CodeMirror 事务，A 为基线，B 只在挂载和正文变更时重计词，光标位置仍实时更新。两者使用同一套前端依赖。每行 ASCII 字符串 `Runepad 0123456789 abcdef ` 右补空格至 63 字节，追加 LF，重复至整 MiB。每轮文档载入后先移动 4 次，再对 31 次连续向右移动的同步 `view.dispatch` 分别计时，取中位数。单独再移动 10 次，监听当前文档的 `toString` 调用次数，避免监听器保留大字符串影响计时。A、B 交替各跑 3 轮。

| 大小 | A 各轮中位数，ms | B 各轮中位数，ms | A / B 全文读取次数，每 10 次移动 |
|---|---|---|---|
| 1 MiB | 2.4024 / 2.2404 / 2.1630 | 0.0984 / 0.1051 / 0.0981 | 10 / 0 |
| 5 MiB | 11.7194 / 11.3430 / 10.5498 | 0.1005 / 0.0980 / 0.1093 | 10 / 0 |
| 10 MiB | 21.9577 / 22.4333 / 21.4281 | 0.0785 / 0.0864 / 0.0866 | 10 / 0 |

这是 Node 24.16.0、Vitest 4.1.7、jsdom 27.4.0 的同步调用耗时。没有 WebView2、真实布局绘制、窗口合成和键盘消息处理。并行工程构建可能影响绝对时间。**此差值归因于应用代码，不能计入 GPUI 的框架收益。** B 仍会在每次插入时做全文扫描，也仍会触发会话防抖和上述切换问题。正式修复还要分开“正文变化”和“选择变化”的订阅，并按编辑的行或区块增量计数。

### 复跑

在仓库根目录使用 PowerShell。把测试放进一个临时副本，可避免影响正常测试和构建。

```powershell
$work = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString()))
Copy-Item -LiteralPath src,tests,package.json,pnpm-lock.yaml,vite.config.ts,tsconfig.json,tsconfig.node.json -Recurse -Destination $work.FullName
$fixture = Get-ChildItem docs -Recurse -Filter migrationAudit.test.tsx.txt | Select-Object -First 1
Copy-Item -LiteralPath $fixture.FullName -Destination (Join-Path $work.FullName 'tests/unit/migrationAudit.test.tsx')
Push-Location $work.FullName
pnpm install --frozen-lockfile --ignore-scripts
pnpm exec vitest run tests/unit/migrationAudit.test.tsx --reporter=verbose
```

在这个临时副本的 `src/components/editor/EditorPanel.tsx` 应用下列三处变化后重跑，获得 B。按 A、B、A、B、A、B 顺序复跑时，每次 A 从原始源码复制。完成后用 `Pop-Location` 回到原路径。

```diff
-    const updateMeta = (view: EditorView): void => {
+    let words = 0
+    const updateMeta = (view: EditorView, changed = true): void => {
+      if (changed) words = countWords(view.state.doc.toString())
@@
-        wordCount: countWords(view.state.doc.toString()),
+        wordCount: words,
@@
-            updateMeta(update.view);
+            updateMeta(update.view, update.docChanged);
```

额外执行 `pnpm exec tsc -p tsconfig.test.json` 时，在已有的 E2E、文件变更、打开文件、会话恢复、Tab Store 测试及 Vite 配置看到 10 条类型诊断，包括窗口属性声明、模拟函数签名、UUID 字面量类型、`Array.at` 库目标及多余的 `@ts-expect-error`。这些与常规应用类型检查 `pnpm exec tsc --noEmit` 分开，诊断脚本没有新增报错。

## 其他数据风险

- **实测 UTF-16 回写变码。** 独立小型 Rust 程序直接引用 `src-tauri/src/utils/encoding.rs` 与锁定的 `encoding_rs 0.8.35`，分别把“中”的 LE 字节 `FF FE 2D 4E` 和 BE 字节 `FE FF 4E 2D` 传给 `decode_file_content`，将返回的正文、标签原样传给 `encode_file_content`。两次都输出无 BOM 的 UTF-8 字节 `E4 B8 AD`。UTF-16 需显式按字节序写入 BOM 和 `encode_utf16()` 结果。
- **源码检查发现关窗保护不完整。** `src-tauri/src/commands/file_ops.rs:11,45` 允许打开恰好 10 MiB 的文件，但 `session_ops.rs:10,195–206` 限制整个序列化会话为 8 MiB。`useSessionRestore.ts:89–104,198–204` 忽略最终保存失败继续关闭，`src-tauri/src/lib.rs` 退出重试也忽略错误。没有实机模拟断电或磁盘写满。
- **大文件与多标签。** `openFileInTab.ts` 按后缀指定语言，`EditorPanel.tsx:197–218` 直接加载扩展，未见 `AGENTS.md` 中 1 MiB 降级高亮的判断。`TabBar.tsx:228–237` 为每个标签预先构造左右及全部 ID 列表，整体二次复杂度。`restoreSession.ts:148–164,250–273` 预览、全量阶段都可能并发发起相同干净标签的读取，后台任务未全部等待。对测应分开报告活动标签就绪、所有文档就绪。
- **正文和会话都直接覆盖目标文件。** 正文与会话均直接 `tokio::fs::write` 目标。会话锁只保护内存缓存，未覆盖多个异步写入及其先后顺序。

## 两套实现都应满足的验收条件

1. **每个文档自持正文、选择和撤销历史。** 切走只更换视图。对 CodeMirror 可保存不可变 `EditorState` 并复用单个 `EditorView`，生命周期属于文档，滚动位置单独保留。缺少正文和主动删空必须有不同表示。
2. **保存、重载与恢复都校验文档 ID 和修订号。** 保存只确认实际写入版本。读盘后若已有新增修改，保留用户输入并提示冲突。测试要覆盖未命名、已保存、后台标签、输入法组合中切换和乱序完成。
3. **会话按修订写，失败可重试。** 防抖、串行、原子替换，错误不能悄悄关闭最后一个恢复入口。验证 10 MiB 脏文件、多份草稿、磁盘满与进程被终止。避免将恢复数据写入旧版目录。
4. **对照优化后的基线再做框架决策。** 在相同文件内容、相同行宽和相同重载策略下重新测量。单独记录实际插入、光标移动、渲染与会话写入。
