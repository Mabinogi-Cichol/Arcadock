# M2：只读 API 与实时流式下载 — 施工记录

> 所属里程碑：M2 · 功能设计：[design.md](design.md) · 开发分支：`feature/m2-readonly-api-download`
>
> 当前状态：**已完成**（阶段 1–4 全部实现并通过 `fmt` / `clippy` / `test` 全量校验）。

---

## 变更日志

### 2026-12-15
- **阶段**：功能设计起草
- **完成内容**：
  - 完成 [design.md](design.md) 起草，明确 `src/routes.rs` 的 `AppState` 与 `axum 0.8` 路由组织、6 个只读 API 契约（`libraries`、`health`、`games` 过滤与 `ETag`/`304`、`games/{id}`、`assets/{slot}`）、基于 `spawn_blocking` + 有界通道背压 + `crc32fast` 的零临时文件流式 Store ZIP64 打包下载方案、施工阶段拆分（阶段 1–4）以及 R1–R7 / D1–D6 集成测试用例矩阵；
  - 同步更新 [docs/features/README.md](../README.md) 索引与 [docs/mvp-v1-progress.md](../../mvp-v1-progress.md) 中 M2 状态为 `待确认`。

### 2026-12-16
- **阶段**：阶段 1–4 施工、质检精修与全量验收
- **完成内容**：
  - 从 `main` 切出功能分支 `feature/m2-readonly-api-download`；
  - **阶段 1**：在 `Cargo.toml` 补充轻量运行期依赖（`bytes`、`crc32fast`、`http-body`、`tower`）与测试依赖（`zip`）；在 `src/main.rs` 挂载 `mod routes;`；建立 `AppState`、`ApiError` 与 `api_router` 骨架；
  - **阶段 2**：在 `src/routes.rs` 实现 `GET /api/v1/libraries`、`GET /api/v1/health`、`GET /api/v1/games`（`?library=`/`?q=` 过滤、`ETag`/`If-None-Match`/`304`、`Cache-Control: no-cache`）、`GET /api/v1/games/{id}` 与 `GET /api/v1/games/{id}/assets/{slot}`（槽位校验、常规文件预检、`ServeFile` 分发与 `Cache-Control: public, max-age=300`），并编写 R1–R7 集成测试；
  - **阶段 3**：实现 `StreamingZipWriter`（自适应 ZIP64 Store 模式、64 KiB 分块 + `crc32fast`、有界 `mpsc` 背压流适配器、空子目录保留、符号链接跳过、RFC 5987 UTF-8 与 ASCII 回退 `Content-Disposition`），接入 `GET /api/v1/games/{id}/download`，并编写 D1–D6 集成测试；
  - **质检精修**：修正 `GET /api/v1/health` 中 `scan_errors[].path` 仅截断为文件名的问题，改为直接序列化完整 `Catalog.scan_errors` 以严格对齐 `design.md` 与 `mvp-v1.md` 契约；
  - **阶段 4**：完成全量静态检查与 32 项测试校验，同步更新功能索引与 MVP 进度表。
- **验证命令与结果**：
  - `cargo fetch`：成功拉取 `zip v2.4.2` 等新增依赖；
  - `cargo fmt --all -- --check`：通过（退出码 0）；
  - `cargo clippy --all-targets -- -D warnings`：通过（零警告，退出码 0）；
  - `cargo test -- --nocapture`：通过（32 passed, 0 failed, 0 ignored；耗时 0.15s，涵盖 M1 19 项 + M2 R1–R7 & D1–D6 13 项）；
  - **环境备注**：`routes::tests::d4_skips_symlinks_and_rejects_symlink_root`（及 `catalog::tests::s11`）在当前非特权 Windows 环境下因缺少符号链接创建权限（`os error 1314`）按设计优雅跳过实际软链创建断言，在开启 Windows 开发者模式或 Linux 环境下可完整执行。

---

## 待办与后续

- [x] 经用户确认 [design.md](design.md) 并切出 `feature/m2-readonly-api-download` 分支
- [x] **阶段 1**：补充 `Cargo.toml` 轻量依赖并在 `src/main.rs` 挂载 `mod routes;`、建立 `src/routes.rs` 骨架
- [x] **阶段 2**：实现 `libraries`、`health`、`games`、`games/{id}`、`assets/{slot}` 及集成测试（R1–R7）
- [x] **阶段 3**：实现流式 Store ZIP64 下载及集成测试（D1–D6）
- [x] **阶段 4**：执行 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全量校验并更新进度文档
