# 刮削搜索与目录上下文消歧匹配施工记录

> 当前状态：**已实现（待验收）**

## 2026-12-21

### 已完成
- 完成问题根因排查（以 `Empress / DISCIPLINE` 为例）：
  1. 默认打开「在线刮削」弹窗时，`search_game_all` 透传旧 `game.external_ids`，导致 `vndb` / `steam` 插件直接按 ID 精确查询 1 条并短路，隐藏了关键词检索的完整候选。
  2. `GameRecord.category_path` 未参与刮削与匹配，`SearchCandidate` 缺少 `developers` / `publishers`（VNDB `search_fields` 未拉取 `developers{name,original}`），且 `prefix_coverage_score` 只支持单向「本地带后缀 → 官方主标题」，不支持反向「本地主标题 → 官方带标点副标题」。
  3. `auto_scrape_game` 在 `fill_missing` 模式下命中首个来源后仍继续用标题盲搜后续未绑定来源，容易导致跨源误绑。
- 与用户对齐关键设计决策：
  1. 独立新建 `docs/features/scraper-context-matching/` 功能目录，不混入一期 `scraper-plugins` 文档。
  2. 多源自动刮削按库优先级命中首个来源后即停止对后续未绑定来源的标题盲搜（无法保证跨源同名结果是同一款游戏）。
  3. 交互式搜索直接按统一消歧评分模型 `effective_score` 稳定降序排列，不再另做硬编码置顶逻辑。
- 完成 [design.md](design.md) 起草并更新 [docs/features/README.md](../README.md) 索引；本轮未修改任何业务代码。

### 待办（设计确认后执行）
- [x] 阶段 1：扩展 `SearchCandidate`（`developers` / `publishers`），补齐 `plugins/vndb/main.lua` 搜索字段与副标题，实现统一消歧评分（`candidate_subtitle_prefix_score`、`creator_context_matches`、`effective_score`）、交互式搜索解耦 `external_ids` 短路与评分排序，并补齐单元测试。
- [x] 阶段 2：实现 `auto_scrape_game` 多源命中即止与 `replace_all` 清理过期异源 `external_ids`，并补齐集成测试。
- [x] 阶段 3：更新 `web/src/api.ts` 与 `web/src/components/GameScrapeDialog.vue`，支持「当前绑定」角标与默认检索词提示。
- [x] 阶段 4：完成 `cargo fmt`、`cargo clippy`、`cargo test`、`npm --prefix web run typecheck && build`、`cargo build --release` 及真实目录结构端到端自验。

### 阶段记录
- **阶段 1–2（后端消歧评分、交互搜索解耦与多源命中即止，Codex `gpt-6.2-sol` / `01a29520-8aaf-7120-b54c-f7d28938a806`，commit `de8612a`）**：
  - 改动：`core/src/plugin/runtime.rs`（`SearchCandidate` 新增可选 `developers`/`publishers`）、`plugins/vndb/main.lua`（`search_fields` 增加 `developers{name,original}`，去重填充并在副标题附带首个开发商）、`core/src/plugin/mod.rs`（默认搜索不再被旧 `external_ids` 短路，新增 `is_current`，实现 `candidate_subtitle_prefix_score`、`creator_context_matches` 与统一 `effective_score`，驱动 `search_best`/`inspect_scrape`/`search_game_all` 排序，并实现多源自动刮削命中即止）、`core/src/plugin/writer.rs`（`ReplaceAll` 清理异源旧 `external_ids` 并同步移除 JSON 旧键，`FillMissing` 只增不删）、`core/src/api.rs`（同步集成测试断言）。
  - 验证：`cargo fmt --manifest-path core/Cargo.toml --all -- --check` 通过；`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 通过；`cargo test --manifest-path core/Cargo.toml` 通过（150 passed, 0 failed）。
- **阶段 3（前端弹窗适配，Codex `gpt-6.1-terra` / `01a29526-fab7-7771-98b5-c7b9c5bc3e91`，commit `4b12ab7`）**：
  - 改动：`web/src/api.ts`（`ScrapeCandidate` 补充可选 `is_current`、`developers`、`publishers`）、`web/src/components/GameScrapeDialog.vue`（候选卡片详情区展示「当前绑定」角标，展示后端实际检索词 `searchResult.query`，保持后端排序不重排）。
  - 验证：`npm --prefix web run typecheck` 通过（Codex 执行）；`npm --prefix web run build` 通过（主调度端补跑，1.34s；Codex 沙盒受 esbuild `spawn EPERM` 限制）。
- **阶段 4（全量 Release 构建与真实联网端到端自验）**：
  - Release 单二进制：`cargo build --manifest-path core/Cargo.toml --release` 通过（39.74s，内嵌最新 `web/dist` 与 `plugins/vndb/main.lua`）。
  - 真实联网 VNDB 消歧自验（`arcadock.exe inspect scrape --online`）：
    - `Active / DISCIPLINE`（`v114` 在 VNDB 的真实 `developers` 为 `Active`）：`v114`（`Discipline -The Record of a Crusade-`）得分 **`1.15`**（`0.90` 副标题前缀 + `0.25` 开发商匹配），成功压过同名撞车项 `v31935`（`1.0`）和 `v1793`（`0.8333`）精准胜出。
    - `Empress / DISCIPLINE` 实测发现（外部数据边界说明）：`v114` 在 VNDB 上的 `developers` 为 `Active`（アクティブ），其全部 16 个关联 `release.producers` 中亦不包含 `Empress`（`v1793` 为 `Kururi Active`，`v31935` 为 `CINAMON, Inc.`）。因此该样本的父目录名 `Empress` 与 VNDB 官方社团元数据本身不一致，未触发开发商加分；遵循通用机制原则，代码层不做样本硬编码映射。
  - 待人工验收：浏览器内打开「在线刮削」弹窗核验视觉样式（「当前绑定」角标、默认检索词提示、开发商副标题与排序）。
