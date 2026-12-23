# 系统性代码质量重构进度（codebase-quality-audit）

> 当前状态：**进行中（分阶段施工）**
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
- [ ] **阶段 3：去 `steam`/`vndb` 特化与插件契约泛化**
  - [ ] `query_id()` 改为插件 manifest `id_patterns` 声明
  - [ ] 通用 `tags` 提升至顶层字段（向后兼容旧 `steam.tags`）
  - [ ] 扩展 `ScrapeMetadata`；`image_extension` 补齐 `ico`/`gif`/`avif`
  - [ ] 统一语言校验并下发权威语言列表与插件元信息；移除 `SCAN_PREVIEW_SLUG` 路由硬编码
- [ ] **阶段 4：后端上帝文件拆分（`api/` 与 `catalog/`）**
  - [ ] 拆分 `core/src/api.rs` → `core/src/api/*.rs` 并收敛元数据/封面单一写通道
  - [ ] 拆分 `core/src/catalog.rs` → `core/src/catalog/*.rs` 并移除领域层 `/api/v1/...` 硬编码
  - [ ] 测试架构瘦身：将 `api.rs` HTTP 集成测试迁出至 `core/tests/`，重构为表驱动 + 精准字段断言并将纯逻辑下沉轻量单测
- [ ] **阶段 5：Web 前端架构瘦身、样式解耦与轮询优化**
  - [ ] 拆分 `ConsoleView.vue` 为 5 个子组件并消除重复 `/admin/libraries` 请求
  - [ ] 拆分 `fluent.css`（回迁页面私有样式至 `<style scoped>`，补齐 Token 消除硬编码色值）
  - [ ] 统一 `BaseModal`/`ConfirmDialog`、`useContextMenu`、`useLibraryActions`、`utils/validation`
  - [ ] 拆分 `api/` 与 `state/{catalog,tasks,toast}.ts`，修复 `bootError` 越界写入
  - [ ] 展开单行工具文件，移除前端插件/语言硬编码，轮询增加 `document.hidden` 暂停与退避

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
