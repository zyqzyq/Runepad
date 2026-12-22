# Runepad 工程约定

Runepad 是轻量的原生桌面文本编辑器。仓库只有一个 Rust + GPUI 客户端。主程序在根目录构建，Windows Explorer 扩展有独立清单和锁文件。旧版实现和对照实验可从 Git 提交 `85d2f66` 读取。

## 先定位任务

- 阅读 [README](README.md) 与 [路线图](docs/ROADMAP.md)。触及状态或文件时先读[架构](docs/ARCHITECTURE.md)和[迁移](docs/MIGRATION.md)，交互看 [UI](docs/UI.md)，性能看[启动与性能](docs/STARTUP.md)。
- 版本以 [Cargo.toml](Cargo.toml)、Cargo.lock、rust-toolchain.toml 和 [Explorer 清单](packaging/windows/shell-ext/Cargo.toml) 为准。依赖变更说明兼容性、体积和许可影响，同步锁文件。不要引入第二个 UI 运行时或长期分叉框架。
- 默认不修改用户已有变更。直接在仓库实现并验证任务，保持范围集中。产品可见变更同步到 CHANGELOG.md 的未发布区。发版前不改版本和日期，未经授权不推送、发布或签名。

## 不变量

1. 每个 Tab 持有独立 EditorState 和事件订阅。唯一在编辑的正文是该实体中的 Rope。切换和重排保持实体、选区、折叠和撤销历史。保存基线和后台快照可以克隆 Rope，禁止额外维护可变全文副本。
2. 异步回调核对稳定 ID、修订号及任务状态。保存成功只能确认写入的那一版。组合输入期间不提交半成品、不重载、不切走或销毁编辑器。关闭标签与退出工作区的语义不同。
3. 路径用 Path 和 PathBuf，外部输入与 I/O 不用 unwrap。后台执行文件读取、编码、指纹和常规检查点，退出必须等落盘。保护内部会话目标，保存前检查文件身份、预期字节和编码，临时文件同目录替换。不得无确认覆盖外部改动、删除原始会话或丢弃未保存文本。
4. 旧会话、用户草稿和设置先备份再迁移。未知版本、损坏、写入失败需要可见且可恢复的错误。撤销测试不能只测前台标签。新增持久化字段给出兼容策略和旧样本回归。
5. 模块默认拒绝 unsafe。所有渠道只用当前进程权限保存。Windows Explorer COM 桥需单独审计。禁止把文件名拼入 shell，禁止在日志、测试工件、提交中包含用户内容、证书、私钥或本机配置。真实窗口测试使用独立临时目录和合成文件。
6. 新菜单和提示同步中英文，使用 Workspace::tr 和 Kit 的 locale。保留平台键位、焦点、IME、无障碍与高 DPI 支持。不能因修复关窗而关闭 AccessKit。
7. 1 MiB 起使用纯文本模式。打开和重载按磁盘字节限制为 10 MiB。允许编辑后超限保存和另存为，按含 BOM、换行转换的实际写出字节提示可能无法重开。连续保存、文件监听、旧稿指纹核验和覆盖确认须支持超限文件，限长分块核对原字节。恢复快照独立限额。滚动和光标移动不得扫描全文。性能结论必须说明构建、场景、样本和未测项。

## 交付

按[开发指南](docs/DEVELOPMENT.md)运行 `cargo fmt --all --check`、`cargo check --locked`、`cargo test --release --locked`、`cargo build --release --locked`。涉及桌面体验、数据或打包时加跑[对应验证](docs/TESTING.md)。不要交付 bench 构建。未测平台和失败用例单列。

修改会话格式、命令行、打包身份或扩展协议时，交付回复先写「### ⚠️ 契约变更」，列出变更项、影响文件及迁移办法。历史材料位于 docs/gpui、docs/TAURI_SAFETY.md 和 docs/tauri-validation，里面的旧路径和构建命令仅用于复现当时版本。
