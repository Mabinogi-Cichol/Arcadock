# 嵌入式 SQLite 混合架构重构 — 施工记录

> 当前状态：**已实现（待验收）**（阶段 1～5 全部完成，待本地 `debug-local.bat` 实机二次启动秒开抽验）。

## 2026-12-20

- **分支准备**：经用户确认，将 `feature/scraper-plugins` 合并至 `main`（`34a4b57`），并从 `main` 创建 `feature/sqlite-storage` 分支。
- **调研完成**：盘点 `core/Cargo.toml`、`core/src/{main,config,auth,catalog}.rs` 与 `core/src/plugin/{mod,settings,writer,jobs}.rs` 现有持久化结构。
- **设计起草**：编写 [design.md](design.md)，明确 `rusqlite`（bundled）选型、混合存储边界、`arcadock.toml` 同步规则、v1 表结构 Schema、启动秒开 vs 按需扫描策略、并发与事务策略、规范文档修订草案与分阶段施工计划。
- **方案修订（方案 B）**：根据评审反馈，将架构调整为更贴合 Jellyfin 的三层混合架构——保留 `<data_dir>/meta/<item_id>/meta.json` 与 `assets/` 图片文件（支持手改、删库重建无损恢复及未来同目录模式演进），SQLite 作为高速索引、元数据查询镜像与运行态主存储（账户、插件设置、任务历史）；编辑/刮削先写 `meta.json` 再更新 SQLite，扫描时读回 `meta.json` 同步入库。
- **方案补充（去内部 ID 展示）**：排查 `web/src/` 后，在 [design.md](design.md) 补充第 8 节与阶段 4——数据库表不新增冗余列，改为在 `ScanError` / `ScrapeJobItem` 的 API 响应中通过 `item_id` 关联带出游戏标题，前端控制台（刮削任务明细、扫描异常列表）与游戏管理抽屉不再直接裸露 `item_id` / `library_id` 作为主展示信息。
- **下一步**：交由用户最终评审确认 `design.md`，确认后再开始阶段 1 编码及正式修订 `docs/positioning.md`。

## 2026-12-21

- **规范审阅与修订**：对照最新 `AGENTS.md` 与 `docs/positioning.md` 审阅并更新 [design.md](design.md)：
  - 补充 **3.1 节 Jellyfin 对照分析**（三层混合存储、按需扫描、`meta.json` ↔ SQLite 同步规则、前端去内部 ID 化的对齐点与刻意差异理由）。
  - 修正 **第 10 节** 修订指向：删除对 `AGENTS.md` 的修改计划，全部归位到 `docs/positioning.md`（补齐 **5.3 节**长期架构约束与模块清单并修正行号）。
  - 明确 **`arcadock.toml` 仅首次初始化导入一次**（后续以 SQLite 为准，避免删库复活），并补充 `StoredGameComponent` 持久化 `root_path` 约束、`Catalog` 启动重建与 `ETag` 一致性顺序。
  - 补充 **数据库损坏显式报错退出**（严禁静默删库重建）与 **同库并发扫描/元数据编辑写序互斥**条款。
- **下一步**：待用户最终确认修订后的 [design.md](design.md)，再进入阶段 1 编码及正式修订 `docs/positioning.md`。
- **设计定稿**：用户确认最终方案，开始按 5 个阶段依次施工、验收与分阶段提交。
- **阶段 1 完成（`gpt-6.2-sol`，`thread_id: 01a2945b-dbf7-7800-9190-b5ea1de1163c`）**：
  - 改动：`core/Cargo.toml` 引入 `rusqlite = { version = "0.32", features = ["bundled"] }`并更新 `core/Cargo.lock`；`core/src/main.rs` 仅声明 `mod db;`；新建 `core/src/db.rs` 实现 Schema v1（含 `app_meta`）、`StoredGameComponent`、事务化 CRUD、任务中断收敛与历史裁剪，以及 11 个单元测试。
  - 验证：由质检方补拉依赖后跑通 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`（零警告）与 `cargo test db::`（11 passed）。
- **阶段 2 完成（`gpt-6.2-sol`，`thread_id: 01a29463-bf89-7053-b3e3-109de884fb46`）**：
  - 改动：`core/src/{main,config,catalog,api,db}.rs` 接入 SQLite 启动加载与秒开、`arcadock.toml` 首次初始化导入（`libraries_seeded`）、`--repo-dir` 覆盖、扫描事务双写与同库写序互斥、元数据编辑双写同步，以及 `ScanError` 响应关联带出可读标题；保留 `GameComponent.root_path` 的 `#[serde(skip)]`。
  - 验证：Codex 跑通 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与 `cargo test`（136 passed）。
- **阶段 3 完成（`gpt-6.2-sol`，`thread_id: 01a2946f-6307-79c2-848a-5319d98163d9`）**：
  - 改动：`core/src/{auth,db,main,api}.rs` 与 `core/src/plugin/{mod,settings,jobs,writer}.rs` 将账户会话、插件网络/单插件配置、刮削任务历史迁入 SQLite（无旧 JSON 迁移代码）；刮削落盘按“原子写文件 → 单次 SQLite 事务 → 更新内存 `Catalog`”执行并复用同库写序锁；任务明细 API 关联带出可读 `item_title`（已移除回退“已移除的游戏”）。
  - 验证：Codex 跑通 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与 `cargo test`（136 passed）。
- **阶段 4 完成（`gpt-6.1-terra`，`thread_id: 01a29478-ba24-7893-a5ed-4cc9e24f6729`）**：
  - 改动：`web/src/api.ts` 为 `ScrapeJobItem`/`ScanError` 补充可选 `item_title`；`web/src/views/ConsoleView.vue` 展示游戏库名称与可读标题；`web/src/components/GameManageDrawer.vue` 顶部展示相对分类与文件夹名，将 ID 与元数据路径收纳至底部 `<details>` 折叠区。
  - 验证：Codex 跑通 `npm run typecheck`，质检方补跑 `npm --prefix web run build` 通过（1.79s）。
- **阶段 5 完成**：
  - 按 [design.md](design.md) 第 10 节同步修订 [docs/positioning.md](../../positioning.md)（第 2、3、5.1、5.2、5.3、6 节），未修改 `AGENTS.md`。
  - 验证汇总：沿用本次会话已完成且未再修改代码的验证结果——`core/` 通过 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（136 passed）；`web/` 通过 `npm run typecheck` 与 `npm run build`。
  - 待人工实机抽验：运行 `debug-local.bat` 验证第二次启动从 `arcadock.db` 秒开不重扫。
