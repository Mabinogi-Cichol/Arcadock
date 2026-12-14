# M1：多库配置与目录扫描索引 — 施工记录

> 所属里程碑：M1 · 功能设计：[design.md](design.md) · 开发分支：`feature/m1-config-catalog`
>
> 当前状态：**已完成**（阶段 1–4 全部实现并通过 `fmt` / `clippy` / `test` 校验）。

---

## 变更日志

### 2026-12-15
- **阶段**：功能设计起草
- **完成内容**：
  - 从 `main` 切出功能分支 `feature/m1-config-catalog`；
  - 完成 [design.md](design.md) 起草，明确 `src/config.rs`（多源优先级合并、互斥与字段校验、相对路径基准、`rescan` 重载接口）与 `src/catalog.rs`（核心内存结构、跨平台 `item_id` 规范化、多库多目录扫描与容错、`data/meta/` 降级与资产槽位发现、排序与内容感知 `ETag`）以及 C1–C7 / S1–S12 测试用例矩阵；
  - 同步更新 [docs/features/README.md](../README.md) 索引与 [docs/mvp-v1-progress.md](../../mvp-v1-progress.md) 中 M1 状态为 `待确认`。
  - 根据评审意见在 [design.md](design.md) 补充第 4 节「施工阶段拆分」（阶段 1–4 范围、涉及文件与完成标志），待最终确认后开工。
- **阶段**：阶段 1–4 施工与全量验收
- **完成内容**：
  - **阶段 1**：在 `Cargo.toml` 仅新增 `[dev-dependencies] tempfile = "3"`（零运行期新增依赖）；在 `src/main.rs` 挂载 `mod config;` 与 `mod catalog;`。
  - **阶段 2**：实现 `src/config.rs`（`CliArgs`、`FileConfig`、`LibraryConfig`、`ConfigSource`、`AppConfig`、`ConfigError`，`CLI > Env > TOML > 默认值` 合并、来源互斥校验、相对路径基准解析、`validate_libraries`、`reload_libraries()`）及 C1–C7 单元测试。
  - **阶段 3**：实现 `src/catalog.rs`（`Catalog`、`LibrarySnapshot`、`SourceKind`、`AssetSlot`、`GameRecord`、`LaunchConfig`/`SteamConfig`/`ProtonConfig`、`ScanError`，跨平台 `normalize_path` 与 `compute_item_id`、多库多目录只读扫描与容错、显式栈体积统计与符号链接跳过、`data/meta/` 降级与 5 类资产槽位自动发现、确定性排序、零依赖 UTC RFC 3339 时间戳与内容感知 `ETag`）及 S1–S12 单元测试。
  - **阶段 4**：使用本机 Rust 1.94.0 工具链完成全量静态检查与单元测试，同步更新功能索引与 MVP 进度表。
- **验证命令与结果**：
  - `cargo fmt --all -- --check`：通过（退出码 0）
  - `cargo clippy --all-targets -- -D warnings`：通过（零警告，退出码 0）
  - `cargo test -- --nocapture`：通过（19 passed, 0 failed, 0 ignored；耗时 0.12s）
  - **环境备注**：`catalog::tests::s11_skips_symlinks_to_files_directories_and_cycles` 在当前非特权 Windows 环境下因缺少符号链接创建权限（`os error 1314`）按设计优雅跳过符号链接断言，在开启 Windows 开发者模式或 Linux 环境下可完整执行。

---

## 待办与后续

- [x] 经用户确认 `design.md`（含 4 个边界决策与施工阶段拆分）
- [x] **阶段 1**：补充 `tempfile` 测试依赖并在 `src/main.rs` 挂载 `mod config;`、`mod catalog;`
- [x] **阶段 2**：实现 `src/config.rs` 及单元测试（C1–C7）
- [x] **阶段 3**：实现 `src/catalog.rs` 及单元测试（S1–S12）
- [x] **阶段 4**：执行 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全量校验并更新进度文档
