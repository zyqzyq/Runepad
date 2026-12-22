# Windows 只读文件保存复测

[验收脚本](../scripts/windows/save-permissions.ps1)用只读文件触发保存受阻提示。请在仓库根目录使用 PowerShell 7.2 或更高版本。下面的自检只用内存样本检查判定逻辑，无需编译，也不会启动 Runepad。

```powershell
./scripts/windows/save-permissions.ps1 -CheckOnly
```

## 交互验收

在普通权限的 Windows 桌面上运行，使用本地临时目录。可用 `-Exe` 指定其他普通 Release 程序。

```powershell
cargo build --release --locked
./scripts/windows/save-permissions.ps1 -Interactive -Exe target/release/runepad.exe
```

[桌面夹具](../scripts/windows/desktop-fixture.ps1)为本轮创建独立会话和合成文件。只操作终端指定的窗口和路径。每完成一步，回到终端按 Enter。观察与预期不同请按 Esc 停止。整个流程都不应弹出系统授权请求或打开第二个编辑窗口。

| 步骤 | 人工操作与观察 | 脚本核对 |
|---|---|---|
| 1 | Ctrl+Home 输入半角 `1`，Ctrl+S 后选「继续编辑」。确认仍有未保存标记 | 原文件仍为 `fixture`，草稿为 `1fixture`，原指纹保留 |
| 2 | 在文首加 `2`，Ctrl+S 后选「重试」。再次受阻时选「另存为」，取消文件选择 | 草稿为 `21fixture`，原件及指纹未变。脚本正常关窗，再从会话启动并核对未保存标记 |
| 3 | 确认恢复的正文为 `21fixture`。按 Ctrl+S，保持权限提示框打开，回终端按 Enter | 脚本取消合成文件的只读属性 |
| 4 | 回到提示框选「重试」，确认未保存标记消失 | 原件写入 `21fixture`，更新指纹并清除草稿。脚本将文件再次设为只读 |
| 5 | 在文首加 `3`，Ctrl+S 后选「另存为」，保存到终端指定的新路径 | 副本内容为 `321fixture`，原件仍为 `21fixture`。关窗后核对会话指向副本且无未保存草稿 |

脚本只切换合成原件的只读属性，不修改目录访问权限。结束时关闭本轮子进程并解除只读，保留临时目录。全部通过后，目录中的 `results.json` 记录程序哈希及检查项。按钮、焦点、提示和授权请求由操作者核对。省略模式开关等同于 `-CheckOnly`，输出 `interactiveRun: false` 表示未执行交互验收。

## 发行渠道复核

只读文件无法覆盖目录拒绝创建临时文件等场景。请在隔离测试账户中，分别用 Microsoft Store 版、GitHub 安装版和便携版打开准备好的只读目录中的合成文件，再用新文档尝试另存到该目录。确认失败时原稿保留、不会误报成功、可改存到可写目录。若系统文件选择器先拦截，单独记录这一结果。另核对批量保存和关闭标签时取消操作，确认不会丢弃当前或后续草稿。
