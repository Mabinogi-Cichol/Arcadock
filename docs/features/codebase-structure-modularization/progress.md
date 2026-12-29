# 代码结构治理与超大文件模块化拆分（codebase-structure-modularization）施工记录

> 状态：**已完成**
> 设计方案：[design.md](design.md)
> 分支：`feature/codebase-structure-modularization`

## 阶段检查表

- [x] 阶段 1：测试目录化与夹具止血（零生产改动）
- [x] 阶段 2：后端核心存储与配置/认证模块化
- [x] 阶段 3：插件引擎去硬编码与子模块减重
- [x] 阶段 4：前端超大组件拆分与共享编排收敛

## 记录

### 2026-12-30
- 完成全仓（`core/`、`web/`、`plugins/` 及测试目录）只读代码结构与文件膨胀专项排查，识别 5 项 P0、9 项 P1 与 11 个 P2 预警文件。
- 基于 `main` 创建功能分支 `feature/codebase-structure-modularization`。
- 落盘 [design.md](design.md)、本施工记录并更新 [docs/features/README.md](../README.md) 索引，提交基线 `ff0fe2d`。
- **阶段 1 完成**（Codex `gpt-6.2-sol`，`thread_id`: `01a2c2c5-dd3d-7df1-b683-c8735bd877e9`，提交 `3b6e2a3`）：
  - `core/src/plugin/mod.rs`（3657 → 317 行）：剥离全部内联测试与内置插件 Mock 至 `core/src/plugin/tests/`（12 个文件，最长 587 行）。
  - `core/tests/http.rs`（4395 行 → 删除）：拆为单入口目录模块 `core/tests/http/`（10 个文件，最长 642 行），保持单一集成测试二进制。
  - `core/src/catalog/tests.rs`（2110 行 → 删除）：拆为目录模块 `core/src/catalog/tests/`（6 个文件，最长 462 行）。
  - 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿（共 **263** 项通过：单元测试 189 项 + HTTP 集成测试 74 项）。注：Windows 软链接创建返回权限错误 1314，相关用例按原有分支跳过软链接断言并计为通过。
- **阶段 2 完成**（Codex `gpt-6.2-sol`，`thread_id`: `01a2c2d8-b262-7bf1-8e25-5e908591c484`，提交 `89918d6`）：
  - `core/src/db.rs`（2321 行 → 删除）：拆为 `core/src/db/`（10 个文件，生产最长 393 行，测试最长 364 行）。
  - `core/src/auth.rs`（1516 行 → 删除）：拆为 `core/src/auth/`（5 个文件，生产最长 631 行，测试 351 行）。
  - `core/src/config.rs`（1312 行 → 删除）：拆为 `core/src/config/`（5 个文件，生产最长 435 行，测试 563 行）。
  - 外部调用方零修改，通过 `pub use` 保持原模块路径与导出符号 100% 兼容。
  - 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿（共 **263** 项通过：单测 189 + HTTP 集成 74）。
- **阶段 3 完成**（Codex `gpt-6.2-sol`，`thread_id`: `01a2c2de-49fc-7e02-86dd-35ebf4af3410`，提交 `094ef40`）：
  - `core/src/plugin/manifest.rs`（407 行）新增可选能力字段 `reuse_search_http` 与 `batch_fetch`（均默认 `false`）；`plugins/{steam,dlsite,getchu}/plugin.toml` 声明 `reuse_search_http = true`，`plugins/vndb/plugin.toml` 声明 `batch_fetch = true`。
  - `core/src/plugin/scrape.rs`（668 行）消除全部具体插件 ID 硬编码，批量预取按提供者隔离结果；`plugins/*/main.lua` 未改动，`writer` 历史兼容字段 `document["steam"]["tags"]` 原样保留。
  - `matcher.rs`、`runtime.rs`、`http.rs`、`jobs.rs`、`writer.rs` 拆为目录模块并外置内联测试（生产最长 753 行，测试最长 779 行）。
  - 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿（共 **265** 项通过：单测 191 + HTTP 集成 74，新增 2 项回归用例）；100 条目回环对照与拆批故障隔离均通过。
- **阶段 4 完成**（Codex `gpt-6.1-terra`，`thread_id`: `01a2c2e5-e6ba-7803-92c9-ed9138ecbb5f`）：
  - `web/src/views/LibraryView.vue`（1022 → 718 行）：抽离 `LibraryFilterBar.vue`（315 行）与 `composables/useGameActions.ts`（40 行，与 `HomeView.vue` 共用）。
  - `web/src/components/LibraryEditorDialog.vue`（847 → 681 行）：抽离 `LibraryScanSettingsSection.vue`（154 行）、`LibraryScraperSettingsSection.vue`（126 行）及 `utils/libraryPath.ts`（5 行，与 `ConsoleLibraryCards.vue` 共用）。
  - 验证：`pnpm --dir web typecheck`、`pnpm --dir web build` 通过；`web-ui-verify`（`web/.verify-output/2026-12-29T17-46-40-106Z/report.json`）16 张截图硬指标全绿（`pageErrors: 0`, `consoleErrors: 0`, `failedRequests: 0`, `horizontalOverflows: 0`），经 `read_file` 看图核验明暗双主题与桌面/移动视口均无视觉回归。
- **全仓复扫**：本方案覆盖的所有 P0/P1 超标文件已全部清零；全仓仅剩 P2 预警文件 `core/src/api/catalog.rs`（856 行：生产 581 + 内联测试 275，均在规范阈值内）。
