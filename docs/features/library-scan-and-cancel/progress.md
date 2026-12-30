# 游戏库管理加载优化、扫描提速与分阶段进度、任务即时取消修复 — 施工记录

> 当前状态：已完成

## 阶段进度

- [x] 阶段 1：后端解耦探活、增量扫描复用、并发提速、分阶段进度与全链路取消
- [x] 阶段 2：Web 前端管理页解耦加载、分阶段进度展示与取消交互
- [x] 阶段 3：端到端闭环自验与文档收口

## 2026-12-30（阶段 3 收口）

- 端到端闭环核验：
  - 后端 271 项测试（197 项单元测试 + 74 项 HTTP 集成测试）覆盖：`GET /api/v1/admin/libraries` 零外部盘探活与独立 `GET /api/v1/admin/libraries/health` 并发探活/缓存失效；扫描 `discovering`/`scanning` 两阶段进度、`mtime` 增量复用与 `ReplaceAll` 强制重测；扫描中途取消跳过 DB/Catalog 写入与自动刮削；刮削中途取消释放悬挂本地 HTTP 连接并持久化 `cancelled`。
  - 前端 `vue-tsc --noEmit`、`vite build` 与 `web-ui-verify`（桌面/移动端 × 深/浅主题，8 张截图，0 错误/0 溢出）全部通过。
  - 清理临时任务单/输出文件，确认工作区仅剩文档收口改动。
- 本分支全部 3 个阶段已完成并逐阶段提交，等待用户审阅或指示合并回 `main`。

## 2026-12-30（SMB 扫描瓶颈追加修复）

- 现场排查真实 `.local/debug/data/arcadock.db` 与 `//NAS453Dmini/BackUp/Game/3DS`（270 个平铺 `.zip` 文件，0 个子目录，原扫描耗时 **101,905 ms**）：
  - `os.scandir` 仅 2.257s，但 20 次 `realpath` 耗时 19.391s（~970ms/次）、20 次 `lstat` 耗时 14.326s（~716ms/次）；
  - 根因是 `emit_game` 对每个文件串行调用 `compute_item_id` -> `fs::canonicalize`，`measure_game`/`scan_game` 重复调用 `fs::symlink_metadata`，且批量 `emit_game` 期间未上报进度导致前端停在 `已扫描 0 个目录，发现 0 款游戏`。
- 由 Codex（`gpt-6.2-sol`，会话 `01a2c713-318b-7853-9c70-f11dd7ee0842`）完成优化：
  - `core/src/catalog/paths.rs`：新增 `join_normalized_path` 与 `compute_item_id_from_normalized`，仅对库根路径执行 1 次 `normalize_path` 向下透传拼接（非 symlink 普通条目与原 `compute_item_id` 逐字节一致）。
  - `core/src/catalog/discovery.rs`、`scanner.rs`：采集并复用 `DirEntry::metadata()` 的文件大小与目录 `mtime`（缺失时回退 `symlink_metadata`）；在库根返回后与 `emit_game` 内按 120ms 节流上报发现进度。
  - `core/src/catalog/tests/{scan_basic,rom,index_inspect}.rs`：补充 ID 一致性、元数据复用与批量发现进度测试。
- 修正 `core/src/api/admin_scan.rs` 中 `replace_all_remeasures_a_directory_even_if_its_top_level_mtime_matches` 对 Windows NTFS `FindNextFileW` 与 `fs::metadata` 亚毫秒同步差的脆弱全等断言（改为 `<=`，保留 `Incremental`/`FillMissing` 复用为 3 与 `ReplaceAll` 重测为 11 的核心断言）。
- 验证结果：
  - `cargo fmt --manifest-path core/Cargo.toml --all -- --check`（通过）
  - `cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings`（通过）
  - 定向与全量测试：`replace_all_remeasures_a_directory_even_if_its_top_level_mtime_matches` 通过（0.07s），其余 199 项全部通过
  - **真实 SMB 实测对比**：`arcadock.exe inspect scan` 扫描 `Nintendo 3DS` 全部 270 款游戏耗时由 **101,905 ms 降至 1,050 ms**（总进程 **1,110 ms**，**提速约 97 倍**）。

## 2026-12-30（阶段 2 完成）

- 由 Codex（`gpt-6.1-terra`，会话 `01a2c31f-bf51-7d92-a42e-fff3431aa8d0`）完成前端与 Mock 夹具改动（9 个文件，+120/-30）：
  - `web/src/api/libraries.ts`：扩展 `ScanProgress` / `AdminLibraryPath`，新增 `adminLibrariesHealth()` 与 `cancelLibraryScan()`。
  - `web/src/utils/libraryPath.ts`、`ConsoleLibraries.vue`、`ConsoleLibraryCards.vue`、`LibraryEditorDialog.vue`：管理页复用 `catalog.libraries` 占位渲染与加载态，异步调用 `/health` 回填路径健康状态（探测完成前显示“检测中…”，绝不误判为离线）。
  - `web/src/state/tasks.ts`、`LibraryJobDialog.vue`、`TaskFloatWidget.vue`：适配分阶段扫描进度文案与取消状态，新增扫描取消按钮，取消后主动刷新状态，移除 `LibraryJobDialog` 取消中禁止关闭弹窗的逻辑。
  - `web/verify/mocks.mjs`：补充 `GET /api/v1/admin/libraries/health` 与 `POST /api/v1/admin/libraries/:id/scan/cancel` 夹具。
- 验证通过：
  - `pnpm --dir web typecheck && pnpm --dir web build`（通过，`vite build` 1.89s）
  - `pnpm --dir web verify:ui -- --mode mock --preset default --routes "/,/console?tab=libraries" --themes "dark,light" --viewports "desktop,mobile"`（8 张截图，硬指标 `pageErrors/consoleErrors/failedRequests/horizontalOverflows` 全为 0，已 `read_file` 人工核对游戏库管理页桌面/移动明暗主题截图）
  - `git diff --check`（通过）
- 接下来进入阶段 3：端到端闭环自验与文档收口。

## 2026-12-30（阶段 1 完成）

- 由 Codex（`gpt-6.2-sol`，会话 `01a2c311-c5ba-7bf0-9f4e-37fa2c26ea62`）完成后端全部改动及测试：
  - 解耦库列表与路径磁盘探活：主接口 `GET /api/v1/admin/libraries`、`admin_get_library` 与增删改响应仅读 15 秒内存缓存（零外部盘 I/O）；新增独立 `GET /api/v1/admin/libraries/health`（上限 8 并发探活）并在配置变更时失效对应缓存。
  - 扫描分阶段进度、增量复用与并发提速：扩展 `ScanPhase` / `ScanProgress` 与内存 `root_mtime`；发现与测量各最多 4 线程并发且保持原有分类与确定性排序；增量/补齐扫描按 `mtime` 复用未变目录统计，仅重读 `meta.json`，`ReplaceAll` 强制重测。
  - 扫描与刮削全链路即时取消：每次扫描分配独立取消令牌，提交前取消跳过 DB 写入、Catalog 发布与自动刮削；刮削侧在排队与在途 `LocalSet` 中监听取消并释放悬挂 HTTP 请求，`persist_results` 取消后立即收尾为 `cancelled`。
- 验证通过：
  - `cargo fmt --all -- --check`（通过）
  - `cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings`（通过）
  - `cargo test --manifest-path core/Cargo.toml`（197 项单元测试 + 74 项 HTTP 集成测试全部通过）
  - `git diff --check`（通过）
- 接下来进入阶段 2：Web 前端管理页解耦加载、分阶段进度展示与取消交互。

## 2026-12-30

- 从 `main` 创建修复分支 `fix/library-scan-and-cancel`。
- 完成三个问题的源码根因排查：
  1. 管理页首屏空库：`admin_libraries.rs` 的 `library_rows()` 串行探活路径；`ConsoleLibraries.vue` 初始空数组且未复用 `catalog.libraries` 或渲染加载态。
  2. 扫描发现阶段无进度且慢：`scanner.rs` 直到 `discover_games()` 结束后才首次回调进度；`discovery.rs` 与 `measure_directory()` 均为单线程串行 I/O。
  3. 扫描/刮削取消无反应：扫描链路缺少取消令牌与取消接口；刮削 `cancel_job()` 未中断在途 `scrape_item` worker 且 `persist_results()` 仍阻塞等待已派发任务返回。
- 落盘 [design.md](design.md) 与本进度文件，并更新 `docs/features/README.md` 索引。
- 按用户要求完成“治标 vs 治本”二次深度审查并升级 [design.md](design.md)：
  1. 子方案 A 升级为彻底解耦：`GET /api/v1/admin/libraries` 零外部盘 I/O（只读 SQLite + 内存 `Catalog`），路径探活拆出为独立异步接口 `GET /api/v1/admin/libraries/health` 并带短 TTL 缓存，前端先出卡片再异步回填“检测中… / 在线 / 离线”。
  2. 子方案 B 补充治本提速：增量/补齐扫描通过比对顶层目录 `mtime` 直接复用未变目录的 `(size_bytes, file_count, components)`，仅重读 `meta.json`（`ReplaceAll` 仍全量重测），再叠加受控并发与发现阶段节流进度回调。
  3. 子方案 C 补齐取消死角：每次扫描使用独立 `Arc<AtomicBool>` 令牌并深入目录/每 256 项文件循环，自动刮削前二次检查防竞态；刮削侧在排队等待、provider 循环与 `LocalSet` 内 `tokio::select!` 全链路中断；移除 `LibraryJobDialog.vue` 取消中禁止关闭弹窗的锁死逻辑。
- 按仓库开发规则继续停下等待用户确认方案，确认后进入阶段 1 施工。
