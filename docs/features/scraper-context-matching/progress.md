# 刮削搜索与目录上下文消歧匹配施工记录

> 当前状态：**待实现**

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
- [ ] 阶段 1：扩展 `SearchCandidate`（`developers` / `publishers`），补齐 `plugins/vndb/main.lua` 搜索字段与副标题，实现统一消歧评分（`candidate_subtitle_prefix_score`、`creator_context_matches`、`effective_score`）、交互式搜索解耦 `external_ids` 短路与评分排序，并补齐单元测试。
- [ ] 阶段 2：实现 `auto_scrape_game` 多源命中即止与 `replace_all` 清理过期异源 `external_ids`，并补齐集成测试。
- [ ] 阶段 3：更新 `web/src/api.ts` 与 `web/src/components/GameScrapeDialog.vue`，支持「当前绑定」角标与默认检索词提示。
- [ ] 阶段 4：完成 `cargo fmt`、`cargo clippy`、`cargo test`、`npm --prefix web run typecheck && build`、`cargo build --release` 及真实目录结构端到端自验。
