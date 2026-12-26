# 压缩包归档源支持进度（archive-source-support）

> 当前状态：**已完成（阶段 1–4 全部验收通过）**
> 设计文档：[design.md](design.md)
> 工作分支：`feature/archive-source-support`

---

## 阶段检查表

- [x] **阶段 1：数据模型、配置与 SQLite 持久化**
  - [x] `core/src/catalog/model.rs`：`SourceKind` 新增 `Archive`，`ScanPreviewItem` 新增 `source_kind`
  - [x] `core/src/config.rs`：`ScanConfig` 新增 `include_archives: bool`（默认 `true`）
  - [x] `core/src/db.rs`：补充 `source_kind` 的 `"archive"` 读写映射（保持 `SCHEMA_VERSION = 2`）
- [x] **阶段 2：归档发现、分卷聚合与扫描器**
  - [x] `core/src/catalog/classification.rs`：支持单/复合扩展名识别与 5 类分卷组归类
  - [x] `core/src/catalog/discovery.rs`：在 `Flat` / `FixedDepth` / `Auto` 与库根目录支持归档发现、包裹式归档目录识别（保留外层 `root_path` 与 `folder_name`），兼容 `exclude_patterns` 与 `include_archives = false`
  - [x] `core/src/catalog/scanner.rs`：构建直铺单文件、直铺多卷与包裹式归档（单文件 `kind = "archive"` / 多卷 `kind = "volume"`）的 `GameRecord`
  - [x] `core/src/catalog/tests.rs`：同步既有 `ZipTools` 等夹具预期，并补齐归档识别、分卷聚合、包裹式归档、`include_archives = false` 与 `exclude_patterns` 单测
- [x] **阶段 3：归档 Range 断点续传分发与 API 集成**
  - [x] `core/src/distribution.rs`：新增 `canonical_game_file` 与 `download_file`（基于 `ServeFile` 支持 `GET`/`HEAD`/`Range`）
  - [x] `core/src/api/{catalog,admin_games,mod}.rs`：单文件归档（含包裹式单文件）与多卷单卷走直传，多卷缺省 `?component=` 返回 `400 Bad Request`；扩展 `GET /games`（含 `archive_format`）、`GET /games/{id}`（过滤包裹式单文件内部槽、返回 `source_file_name`/`archive_format`）与 `scan-preview`；归档 `executables` 返回空列表
  - [x] `core/tests/http.rs`：补齐 HTTP Range 206/416、中文 `Content-Disposition`、符号链接拒绝、包裹式单文件直传、多卷缺省 `400` 与单卷直传集成测试
- [x] **阶段 4：Web 前端集成、Mock 夹具与端到端闭环验收**
  - [x] `web/src/api/games.ts` 与 `libraries.ts`：补充 `source_kind`、`source_file_name`、`archive_format`、`include_archives` 类型
  - [x] `web/src/components/GameCard.vue`：海报/宽幅卡片大小旁追加 `· <FORMAT>`，列表视图展示 `<FORMAT>` 胶囊
  - [x] `web/src/components/LibraryEditorDialog.vue`：扫描规则新增「扫描压缩包归档」开关（默认开启，关闭时摘要提示）与扫描预览可读中文标签（`title` 保留原始 `matched_by`）
  - [x] `web/src/views/GameDetailView.vue`：区分源形态元信息、单文件下载归档按钮、多卷「下载全部分卷（共 N 卷）」逐卷触发下载与「包含内容」单卷直下
  - [x] `web/src/components/GameManageDrawer.vue`：归档源直接隐藏「自动发现可执行文件」下拉框与「刷新候选」按钮并展示手动填写提示
  - [x] 通过 `typecheck`、`build`、`web-ui-verify` 多模态截图验收与本地实机 HTTP Range 206 抽验

---

## 变更日志

- **2026-12-27**：创建功能分支 `feature/archive-source-support`，完成需求调研并落盘 `design.md` 与 `progress.md`，更新 `docs/features/README.md` 索引。
- **2026-12-27**：根据人机交互审阅意见修订 `design.md` 与 `progress.md`：`include_archives` 改为默认开启（`true`）；单目录包单归档升级为包裹式归档（保留外层 `root_path` 与标题，分发直传原文件）；移除多卷二次套娃流式 ZIP 打包（缺省 `?component=` 返回 `400`，前端主按钮改为原生逐卷下载）；补充 `GameCard` 格式标识、扫描预览中文标签及 `GameManageDrawer` 隐藏自动发现控件。等待用户确认后启动阶段 1。
- **2026-12-27**：完成阶段 1 施工（Codex `gpt-6.1-terra`，`thread_id: 01a2b375-edd2-7011-a72b-df26b7933cf0`）：新增 `SourceKind::Archive`、`ScanPreviewItem.source_kind`、`ScanConfig.include_archives`（默认 `true`）及 SQLite `source_kind = "archive"` 读写映射（保持 `SCHEMA_VERSION = 2`）。通过 `cargo fmt --manifest-path core/Cargo.toml --all -- --check`、`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 与 `config::`（17 项）、`db::`（16 项）、`catalog::`（28 项）单测。
- **2026-12-27**：完成阶段 2 施工（Codex `gpt-6.2-sol`，`thread_id: 01a2b379-b91e-7863-afca-62eb08c5bac5`）：实现 12 种单/复合归档扩展名识别、5 类分卷自然排序聚合、三种 `ScanMode` 与库根目录归档发现、包裹式归档（保留外层 `root_path` 与 `folder_name`）、4 种归档形态 `GameRecord` 构建与 `inspect_scan()` 适配。通过 `cargo fmt --manifest-path core/Cargo.toml --all -- --check`、`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 与 `cargo test --manifest-path core/Cargo.toml --lib`（161 通过、0 失败；Windows 无符号链接权限时既有 symlink 断言按错误 1314 跳过）。
- **2026-12-27**：完成阶段 3 施工（Codex `gpt-6.2-sol`，`thread_id: 01a2b383-396c-79e3-8fd9-17d76a02fb1d`；Codex 完成代码与测试并通过后在收尾输出阶段长时间无进展，已终止并由本地完成 diff 质检与全量复跑确认）：实现 `canonical_game_file` 与 `download_file`（支持 `GET`/`HEAD`/`Range` 206/416/`If-Range`、MIME 映射与保留原扩展名的 UTF-8 `Content-Disposition`）、多卷缺省 `?component=` 返回 `400 Bad Request`、`/games` 与 `/games/{id}` 契约扩展及包裹式内部槽过滤、归档 `/executables` 空列表。通过 `cargo fmt --manifest-path core/Cargo.toml --all -- --check`、`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 与 `cargo test --manifest-path core/Cargo.toml --test http`（68 通过、0 失败）。
- **2026-12-27**：完成阶段 4 施工与全阶段收官验收（Codex `gpt-6.2-sol`，`thread_id: 01a2b392-af78-7e40-84cf-cfc3c2bc7eb3`）：完成 API 类型、`GameCard` 格式标识与胶囊、`LibraryEditorDialog` 默认开启的「扫描压缩包归档」开关与预览中文标签、`GameDetailView` 单文件/多卷源信息与逐卷下载、`GameManageDrawer` 隐藏自动发现控件及 `web/verify/{mocks.mjs,archive-source.scenario.mjs}` 更新（并顺带修复 `mocks.mjs` 缺少 `screenshots: []` 导致的既有详情页报错）。验证结果：`pnpm --dir web typecheck` 与 `pnpm --dir web build` 通过；`web-ui-verify` 两轮验收（核心路由 20 张 + 归档专项剧本 24 张）`pageErrors` / `consoleErrors` / `failedRequests` / `horizontalOverflows` 全部为 `0` 且逐张看图通过；本地实机 `arcadock.exe`（内嵌最新 `web/dist`）走通 3 类归档识别、包裹式单文件详情、`HEAD` 200、`Range` 206（`bytes 0-15/64`）、多卷缺省参数 `400`、单卷 `Range` 206 及归档 `/executables` 空列表闭环。
