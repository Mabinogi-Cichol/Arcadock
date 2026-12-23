# 系统性代码质量重构进度（codebase-quality-audit）

> 当前状态：**已完成（5 个重构阶段全部验收并提交）**
> 设计文档：[design.md](design.md)
> 工作分支：`refactor/codebase-quality-audit`（基于 `main` `559cb25`）

---

## 阶段检查表

- [x] **阶段 1：基础设施收敛、性能百倍热点优化与低风险解耦**
  - [x] 抽离 `core/src/util.rs`（`format_utc`、`hex_encode`、`LibraryWriteLocks`）
  - [x] 反转 `distribution.rs -> api.rs` 依赖并补齐独立单测
  - [x] `Catalog::reload_game_meta` 改为 O(1) 增量 ETag 并记录千级游戏耗时对比
  - [x] `AuthStore` 会话 `last_used_at` 改为单条 SQLite `UPDATE`；`LoginRateLimiter` 增加 IP 维度隔离
  - [x] `PluginRuntime` 缓存预编译 Lua 字节码
  - [x] 修复 `plugins/vndb/main.lua` 未读取 `title_lang` 死配置与 `jobs.rs` `finish_job` 失败滞留隐患
- [x] **阶段 2：匹配引擎独立化、扫描器加固与去硬编码**
  - [x] 合并匹配与清洗逻辑至 `core/src/plugin/matcher.rs`，清理裸 `#[cfg(test)]`
  - [x] 引入 `unicode-normalization` (NFKC) 替代手写假名映射表，收敛 `MatchScoringConfig`
  - [x] 修复 `starts_with_sequel_number` 英文词误判；支持 Scene 点号分隔与 `:`/` - ` 回退
  - [x] 收紧 `classify_directory` 与 `same_game_name` 误判规则
- [x] **阶段 3：去 `steam`/`vndb` 特化与插件契约泛化**
  - [x] `query_id()` 改为插件 manifest `id_patterns` 声明
  - [x] 通用 `tags` 提升至顶层字段（向后兼容旧 `steam.tags`）
  - [x] 扩展 `ScrapeMetadata`；`image_extension` 补齐 `ico`/`gif`/`avif`
  - [x] 统一语言校验并下发权威语言列表与插件元信息；移除 `SCAN_PREVIEW_SLUG` 路由硬编码
- [x] **阶段 4：后端上帝文件拆分（`api/` 与 `catalog/`）**
  - [x] 拆分 `core/src/api.rs` → `core/src/api/*.rs` 并收敛元数据/封面单一写通道
  - [x] 拆分 `core/src/catalog.rs` → `core/src/catalog/*.rs` 并移除领域层 `/api/v1/...` 硬编码
  - [x] 测试架构瘦身：将 `api.rs` HTTP 集成测试迁出至 `core/tests/`，重构为表驱动 + 精准字段断言并将纯逻辑下沉轻量单测
- [x] **阶段 5：Web 前端架构瘦身、样式解耦与轮询优化**
  - [x] 拆分 `ConsoleView.vue` 为 5 个子组件并消除重复 `/admin/libraries` 请求
  - [x] 拆分 `fluent.css`（回迁页面私有样式至 `<style scoped>`，补齐 Token 消除硬编码色值）
  - [x] 统一 `BaseModal`/`ConfirmDialog`、`useContextMenu`、`useLibraryActions`、`utils/validation`
  - [x] 拆分 `api/` 与 `state/{catalog,tasks,toast}.ts`，修复 `bootError` 越界写入
  - [x] 展开单行工具文件，移除前端插件/语言硬编码，轮询增加 `document.hidden` 暂停与退避

---

## 变更日志

- **2026-12-24**：完成全仓三路只读代码质量审计并落盘 `design.md` 与 `progress.md`，等待用户确认后启动阶段 1。
- **2026-12-24**：补充「测试架构瘦身与集成测试迁出 `core/tests/`」方案及验收目标至 `design.md` 与 `progress.md`。
- **2026-12-24**：完成**阶段 1**（Codex `gpt-6.2-sol`，`thread_id`: `01a2a415-9918-7b91-bb4f-78ea895fc3cc`）：
  - 新建 `core/src/util.rs` 收敛 `format_utc`、`hex_encode` 与 `LibraryWriteLocks`；反转 `distribution.rs -> api.rs` 依赖并补齐单测。
  - `Catalog::reload_game_meta` 改为 O(1) 增量 ETag，实测（debug 构建，各 30 次均值）：100 款游戏 `3.315 ms -> 79.756 µs`（**41.6×**），1,000 款游戏 `32.451 ms -> 89.266 µs`（**363.5×**）。
  - `AuthStore` 会话 `last_used_at` 改为单条 SQLite `UPDATE`；`LoginRateLimiter` 增加 IP 维度隔离；`PluginRuntime` 缓存预编译 Lua 字节码；修复 `plugins/vndb/main.lua` `title_lang` 与 `jobs.rs` `finish_job` 失败释放占用。
  - 验证通过：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（168 项全绿），以及 HTTP ETag/304、ZIP、双回环 IP `429`/`200` 冒烟验证。
- **2026-12-24**：完成**阶段 2**（Codex `gpt-6.2-sol`，`thread_id`: `01a2a422-0287-7b02-a888-35ed95f15af7`）：
  - 新建 `core/src/plugin/matcher.rs`，合并 `plugin/mod.rs` 与 `plugin/writer.rs` 中的标题清洗、评分与筛选逻辑，并将裸 `#[cfg(test)]` 迁入测试区。
  - 引入 `unicode-normalization` (`0.1.25`) 使用 NFKC 归一化替代手写假名映射表，收敛 `MatchScoringConfig` 具名常量。
  - 修复 `starts_with_sequel_number` 误伤 `Mix`/`Div`/`Liv`/`I`；支持 Scene 点号命名（如 `Game.Name.v1.0-CODEX`）与 `:`/` - ` 副标题回退。
  - 收紧 `catalog.rs` 的 `classify_directory`（`.zip`/`.7z`/`www`）与 `same_game_name`（`RPG` 等短分类名不被误折叠）。
  - 验证通过：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（174 项全绿，含 6 项新增回归），以及 CLI `inspect scan` / `inspect scrape` 夹具验证。
- **2026-12-24**：完成**阶段 3**（Codex `gpt-6.2-sol`，`thread_id`: `01a2a42a-a5e8-7372-b3cb-3425c130aa59`）：
  - 移除硬编码 `query_id()`，改为 `plugin.toml` 声明 `id_patterns`（含虚拟插件自定义模式单测），同步最小调整 `matcher.rs`。
  - 通用 `tags` 提升至 `meta.json` 与 `games` 顶层字段，SQLite Schema 保持 v2 并兼容旧 `steam.tags`/`steam_json` 无损读写。
  - 扩展 `ScrapeMetadata`（`developers`/`publishers`/`release_date`/`original_title`）；`image_extension` 补齐 `ico`/`gif`/`avif`。
  - 统一 `config.rs` 与 `api.rs` 语言校验，下沉 `scan-preview` 保留字至 API 层，新增只读 `GET /api/v1/meta`（返回 `languages`、`default_plugins`、`plugins`）。
  - 验证通过：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（177 项全绿），以及隔离服务 HTTP 验证（`GET /api/v1/meta`、`PUT` 405、旧 `steam.tags` 重启后可读回）。
- **2026-12-24**：完成**阶段 4**（Codex `gpt-6.2-sol`，`thread_id`: `01a2a435-b0e6-71e2-9cc0-fb838fbaf25a`）：
  - 拆分 `core/src/api.rs`（7,016 行）→ `core/src/api/`（13 个模块，单文件生产代码 83–441 行）；拆分 `core/src/catalog.rs`（2,967 行）→ `core/src/catalog/`（9 个生产模块，单文件 20–399 行）；精简 `core/src/plugin/mod.rs` 至 232 行（拆出 `registry.rs` 311 / `scrape.rs` 385 / `inspect.rs` 114）。
  - 手工编辑与插件刮削统一经 `catalog/meta_io.rs` 单一写通道落盘 `meta.json` 与图片；目录层移除 `/api/v1/...` 路由前缀硬编码。
  - 新建 `core/src/lib.rs` 供 `main.rs` 复用，将 HTTP 集成测试迁出至 `core/tests/http.rs`（4,112 → 3,568 行，净减 544 行 / 13.2%；未为凑 35%–50% 行数目标而删减任何核心、权限矩阵或并发回归覆盖）。
  - 验证通过：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（114 单元 + 64 集成，全绿），以及本地 TCP 二进制冒烟验证（鉴权、404、扫描、写入、资产 URL、ETag 304、SQLite `user_version = 2` 与重启读取）。
- **2026-12-24**：完成**阶段 5**（Codex `gpt-6.2-sol`，`thread_id`: `01a2a447-9454-7651-a149-bcd5372e81c1`）：
  - 拆分 `ConsoleView.vue`（1,288 → **28 行**）为 5 个独立子组件（`ConsoleOverview` 260、`ConsoleLibraries` 173、`ConsoleUsers` 279、`ConsolePlugins` 204、`ConsoleSettings` 125，均 `< 280` 行），独立维护状态并消除重复 `/admin/libraries` 请求。
  - 瘦身 `web/src/styles/fluent.css`（2,931 → **488 行**），私有样式回迁 `<style scoped>`，补齐 `tokens.css` 遮罩与双主题状态色 Token。
  - 沉淀 `BaseModal`/`ConfirmDialog`、`useContextMenu`/`useLibraryActions`、`utils/validation.ts`；拆分 `api/` 与 `state/{catalog,meta,tasks,toast}.ts`，修复 `bootError` 越界写入；展开 `format.ts`/`steam.ts` 并接入 `GET /api/v1/meta`；后台轮询增加 `document.hidden` 暂停与退避。
  - 补齐 `web/verify/mocks.mjs` 中缺失的 `GET /meta` Mock 夹具（对应阶段 3 新增接口）。
  - 验证通过：`pnpm --dir web run typecheck`、`pnpm --dir web run build`（1.59s），以及 `pnpm --dir web verify:ui` 默认 Mock 双主题桌面/移动全量验收（`20` 张截图，`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`），并经 `read_file` 人工多模态抽查 9 张核心页面截图通过。
