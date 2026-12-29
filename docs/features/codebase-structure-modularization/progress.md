# 代码结构治理与超大文件模块化拆分（codebase-structure-modularization）施工记录

> 状态：**待实现**
> 设计方案：[design.md](design.md)
> 分支：`feature/codebase-structure-modularization`

## 阶段检查表

- [x] 阶段 1：测试目录化与夹具止血（零生产改动）
- [x] 阶段 2：后端核心存储与配置/认证模块化
- [ ] 阶段 3：插件引擎去硬编码与子模块减重
- [ ] 阶段 4：前端超大组件拆分与共享编排收敛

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
- **阶段 2 完成**（Codex `gpt-6.2-sol`，`thread_id`: `01a2c2d8-b262-7bf1-8e25-5e908591c484`）：
  - `core/src/db.rs`（2321 行 → 删除）：拆为 `core/src/db/`（10 个文件，生产最长 393 行，测试最长 364 行）。
  - `core/src/auth.rs`（1516 行 → 删除）：拆为 `core/src/auth/`（5 个文件，生产最长 631 行，测试 351 行）。
  - `core/src/config.rs`（1312 行 → 删除）：拆为 `core/src/config/`（5 个文件，生产最长 435 行，测试 563 行）。
  - 外部调用方零修改，通过 `pub use` 保持原模块路径与导出符号 100% 兼容。
  - 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿（共 **263** 项通过：单测 189 + HTTP 集成 74）。
