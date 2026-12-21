# Runepad 的 Windows 无障碍适配补丁

## 来源与范围

本目录基于 [accesskit_windows 0.34.0](https://crates.io/crates/accesskit_windows/0.34.0) 发布包。包内 `.cargo_vcs_info.json` 指向 [AccessKit 提交 c88605b 的 platforms/windows](https://github.com/AccessKit/accesskit/tree/c88605b96d04431f9c3c792464a0f2f253480e94/platforms/windows)。原始 `.crate` 文件的 SHA-256 是 `106c2b961215864d1c2e703ee63269c25c4e80a577ffb2c1017b9c17dcdf83a1`。

保留上游源码版权头、[MIT 许可](LICENSE-MIT)和 [README](README.md)。本地清单来自发布包的规范化 Cargo.toml，省略示例和上游测试专用依赖。保留的上游测试源码需要完整上游环境运行。日常回归从仓库根目录执行，使用[根清单](../../Cargo.toml)的 `[patch.crates-io]` 定向替换兼容的 Windows 适配器版本。

## 为什么需要此改动

[历史关窗故障](../../docs/gpui/README.md)涉及 UI Automation 查询、窗口销毁和无效 HWND。客户端持有的元素提供程序可能比窗口存活更久。在旧逻辑中，`ClientToScreen` 返回失败会触发 `unwrap`，导致 Windows 回调边界上的 panic 和异常退出。修正后的坐标转换失败会返回 `UIA_E_ELEMENTNOTAVAILABLE`，保留无障碍树和有效窗口的正常坐标转换。

| 文件 | 本地差异 |
|---|---|
| [util.rs](src/util.rs) | `client_top_left` 检查 API 的布尔返回值。失败时使用上游已有的 `element_not_available()`。 |
| [context.rs](src/context.rs) | 将屏幕原点查询的返回类型改为 `windows::core::Result<Point>`。 |
| [node.rs](src/node.rs) | `BoundingRectangle`、`ElementProviderFromPoint` 和 `RangeFromPoint` 传播失败。计算节点边界前先校验窗口。 |
| [text.rs](src/text.rs) | `GetBoundingRectangles` 在将文本范围转换为屏幕坐标前传播失败。 |

## 验证与移除条件

在 Windows 仓库根目录运行以下命令。第一行应展示本目录的实际路径及其调用方。锁文件还可记录未在当前目标启用的包。

```powershell
cargo tree --locked -i accesskit_windows@0.34.0
cargo test --release --locked
cargo build --release --locked
./scripts/windows/close-uia.ps1 -Exe target/release/runepad.exe -Rounds 20 -MiB 5
```

[UIA 脚本](../../scripts/windows/close-uia.ps1)读取窗口和首个子元素的区域，同时正常关闭独立测试窗口。逐轮检查子元素读取次数、进程退出码和草稿恢复。零次子元素读取不能确认子树可用。脚本无法保证命中竞态，也未覆盖所有点命中和文本范围 API。升级时还应配合 Narrator 和 UIA 客户端测试选区朗读、鼠标定位、文本范围边界、缩放变化和窗口销毁后的陈旧引用。

升级 GPUI 或 AccessKit 时，先确认实际选中的上游版本对无效句柄返回可传播的错误，且上述四个调用点均能安全失败。随后在独立分支移除根清单补丁、更新锁文件并核对依赖树。用同样的脚本和人工步骤复测，确认无障碍与会话均正常后再移除本目录。若回归仍出现，保留独立复现记录和最小改动，避免长期维护框架副本。
