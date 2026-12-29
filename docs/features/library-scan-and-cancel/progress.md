# 游戏库管理加载优化、扫描提速与分阶段进度、任务即时取消修复 — 施工记录

> 当前状态：待实现（方案待确认）

## 阶段进度

- [ ] 阶段 1：后端扫描并发提速、分阶段进度与扫描/刮削即时取消
- [ ] 阶段 2：Web 前端管理页加载优化、分阶段进度展示与取消交互
- [ ] 阶段 3：端到端闭环自验与文档收口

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
