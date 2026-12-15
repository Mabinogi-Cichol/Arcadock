# Arcadock MVP v1 进度追踪

> 对应立项规范：[mvp-v1.md](mvp-v1.md) · 功能级施工索引：[features/README.md](features/README.md)
>
> 当前整体状态：**已完成**（M1–M5 全部里程碑交付并通过端到端验收）。

---

## 1. 里程碑总览

| 里程碑 | 核心范围 | 状态 | 功能文档目录 | 验证摘要 | 更新日期 |
| --- | --- | --- | --- | --- | --- |
| **M1：多库配置与目录扫描索引** | `config.rs`（`arcadock.toml` + CLI/Env + 单目录快捷模式）与 `catalog.rs`（多库多目录扫描、`item_id`、`data/meta/` 合并、容错、`ETag`） | 已完成 | [m1-config-catalog](features/m1-config-catalog/) | `fmt`/`clippy` 零警告，`cargo test` 19/19 通过 | 2026-12-15 |
| **M2：只读 API 与实时流式下载** | `routes.rs` 中 `libraries`、`health`、`games`（`?library=`/`?q=`/`ETag`/`304`）、`games/{id}`、`download`（流式 ZIP64）、`assets/{slot}` | 已完成 | [m2-readonly-api-download](features/m2-readonly-api-download/) | `fmt`/`clippy` 零警告，`cargo test` 32/32 通过 | 2026-12-16 |
| **M3：鉴权 `rescan` 与优雅启动** | 迁移至 `core/` 职责分离结构，实现 `core/src/api` 的 `rescan` 与元数据修正接口、`core/src/main.rs` 启动/退出闭环 | 已完成 | [m3-m5-mvp-completion](features/m3-m5-mvp-completion/) | `core/` 下 `fmt`/`clippy` 零警告，`cargo test` 49/49 通过 | 2026-12-16 |
| **M4：内嵌 Web UI（Vue 3 + Fluent Design）** | `web/` 首页库切换与封面墙、搜索/标签筛选、沉浸式详情页与侧滑管理面板、运维状态区，以及 `core/src/embed` `rust-embed` 内嵌 `../web/dist` | 已完成 | [m3-m5-mvp-completion](features/m3-m5-mvp-completion/) | `pnpm run typecheck`/`build` 通过（gzip ~50 kB） | 2026-12-16 |
| **M5：单二进制发布验收** | 生产构建 `web/dist/` + `core/` 下 `cargo build --release`，脱离源码目录独立启动与端到端全量验收 | 已完成 | [m3-m5-mvp-completion](features/m3-m5-mvp-completion/) | 单二进制 4.23 MB 独立冷启动 E2E 全部通过，`fmt`/`clippy`/49 测试全绿 | 2026-12-16 |

> 状态枚举约定：`待实现` → `设计中` → `待确认` → `施工中` → `已实现（待验收）` → `已完成`。

---

## 2. MVP v1 完成定义（DoD）检查表

- [x] 7 个 HTTP API 契约与错误码符合 [mvp-v1.md](mvp-v1.md) 第 3.4 节约定，且经过自动化测试覆盖
- [x] 游戏源目录全程只读零污染，元数据与封面统一读写自独立的 `<data_dir>/meta/<item_id>/`
- [x] 单个目录源离线或单条 `meta.json` 损坏时，服务仍可正常启动、展示其余游戏并在 `/api/v1/health` 与 Web 端准确报告错误
- [x] 游戏目录实时流式打包下载产出合法的 ZIP64 流（无临时文件、零路径穿越风险），解压后与原目录文件一致
- [x] `core/` 下 `cargo build --release` 产出的单个可执行文件无需任何外部静态目录即可独立提供 API 与完整 Web UI
- [x] `core/` 下 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全部通过

---

## 3. 推进记录

### 2026-12-15
- 完成项目仓库初始化、开发规范（`AGENTS.md`）、项目定位（[positioning.md](positioning.md)）与初版 MVP 立项规范（[mvp-v1.md](mvp-v1.md)）冻结。
- 建立本进度追踪文档，M1–M5 均处于 `待实现` 状态；环境前提：待本机安装 Rust 工具链（`rustup` / `cargo`）以执行后续后端编译与测试。
- 切出 `feature/m1-config-catalog` 分支并完成 M1 设计定稿与阶段 1–4 全部实现（`src/config.rs`、`src/catalog.rs`）；使用本机 Rust 1.94.0 工具链完成 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与 `cargo test`（19/19 通过），M1 状态更新为 `已完成`。
- 完成 M2（[m2-readonly-api-download](features/m2-readonly-api-download/design.md)）功能设计文档起草与施工记录初始化，M2 状态更新为 `待确认`。

### 2026-12-16
- 切出 `feature/m2-readonly-api-download` 分支并完成 M2 阶段 1–4 全部实现（`src/routes.rs` 6 个只读 API、流式 Store ZIP64 下载及 R1–R7 / D1–D6 集成测试）；全量通过 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与 `cargo test`（32/32 通过），M2 状态更新为 `已完成`。
- 将 MVP 剩余阶段（M3–M5）合并起草统一功能设计文档 [m3-m5-mvp-completion](features/m3-m5-mvp-completion/design.md) 并初始化施工记录，M3–M5 状态更新为 `待确认`。
- 完成阶段 1–3 后端迁移与实现（提交 `d94c8ec`），`core/` 下 `cargo fmt`/`clippy` 零警告、`cargo test` 49/49 通过，M3 状态更新为 `已完成`，M4 进入前端施工。
- 完成阶段 4–5 `web/` Fluent Design 前端工程与全部页面实现（提交 `e1654df`），`pnpm run typecheck` 与 `pnpm run build` 全绿，M4 状态更新为 `已完成`，进入 M5 单二进制发布验收。
- 完成阶段 6–7：`core/` 下 `cargo build --release` 产出 4.23 MB 单二进制 `arcadock.exe` 并通过脱离源码目录的独立冷启动全链路 E2E 验收；新增面向终端用户的根目录 `README.md`，M5 及初版 MVP v1 全部 DoD 标记为 `已完成`。
