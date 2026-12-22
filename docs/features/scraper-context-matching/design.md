# 刮削搜索与目录上下文消歧匹配（scraper-context-matching）设计方案

> 本文档定义 `scraper-context-matching` 的问题根因、Jellyfin 对照、核心机制、接口与前端调整及分阶段验收标准。施工记录见 [progress.md](progress.md)，长期架构基线见 [docs/positioning.md](../../positioning.md)。

---

## 1. 背景与问题根因

以 `Empress / DISCIPLINE` 为典型案例（方案面向通用机制，不做样本特判），现有刮削与匹配链路暴露出三类通用问题：

1. **默认打开“在线刮削”弹窗被旧 `external_ids` 锁死**：
   - 前端打开弹窗时传 `query: undefined`，后端 `search_game_all` 在无显式 `query` 时会将游戏已存的 `game.external_ids` 透传给插件。
   - `vndb` 与 `steam` 插件只要看到 `ctx.external_ids` 有值，就直接按 ID 精确查询 1 条并短路返回，导致一旦曾经误绑，默认界面就只能看到 1～2 个错误条目；而手动输入关键词检索却能查到完整候选。
2. **目录层级与制作方上下文完全缺失**：
   - 扫描器已在 `GameRecord.category_path` 中保留父目录层级（如 `["Empress"]`），但搜索与自动刮削链路未将其作为上下文使用。
   - `SearchCandidate` 缺少 `developers` / `publishers` 字段，VNDB 插件在搜索阶段的 `search_fields` 也未请求 `developers{name,original}`。
   - 自动匹配仅依赖纯标题编辑距离；现有的 `prefix_coverage_score` 只支持单向「本地目录名带后缀 → 官方主标题」，不支持反向「本地主标题 → 官方带标点副标题」。遇到短标题撞车时，无关同名项容易拿 `1.0` 满分压过带副标题的正主。
3. **多源自动刮削跨源串扰**：
   - `auto_scrape_game` 在 `fill_missing` 模式下命中首个来源后，仍继续拿标题去盲搜后续未绑定 `external_id` 的来源，容易在 Galgame 库撞上 Steam 同名无关游戏（或反之），并将错误的 `external_id` 写入 `meta.json`。

---

## 2. Jellyfin 对照与设计原则

| 维度 | Jellyfin 对应范式 | Arcadock 对齐点与适配差异 |
| --- | --- | --- |
| **手动识别（Identify）** | 打开 Identify 弹窗时默认按名称返回完整候选列表，不会因为条目已有 Provider ID 而截断为 1 条；仅显式输入某个 Provider ID 时才按 ID 精确查 | **完全对齐**：交互式搜索默认始终走关键词检索，对已绑定候选仅通过徽标高亮标识，不隐藏其他候选 |
| **上下文消歧** | 主要依赖目录/文件名中的年份与路径层级辅助消除同名歧义 | **适配游戏场景**：PC/Galgame 常见按「社团 / 发行商 / 制作组」分目录归档，利用已有的 `category_path` 与候选 `developers` / `publishers` 做统一消歧加权，而不将父目录硬拼进主搜索词 |
| **多源自动刮削优先级** | 按库级 Metadata Providers 优先级顺序编排 | **适配差异（避免跨源误绑）**：按优先级命中首个可靠来源后即停止对后续未绑定来源做标题盲搜，不做跨源“碰运气”补图（因为无法保证其他源同名条目是同一款游戏） |

---

## 3. 目标与非目标

### 3.1 目标

1. 交互式搜索默认返回完整候选列表，并清晰标识当前已绑定条目与默认检索词。
2. 建立统一的「标题相似度 + 目录上下文（开发商/发行商）」消歧评分模型，**同时驱动自动匹配决策与交互式搜索结果排序**。
3. 多源自动刮削按库优先级命中即止，并在 `replace_all` 重新识别应用时清理非当前来源的过期 `external_ids`。
4. 保持插件契约 `api_version = 1` 向后兼容，现有及第三方插件无需修改即可继续工作。

### 3.2 非目标

- 不针对具体游戏、社团或关键词编写特判、枚举补丁或硬编码词典。
- 不在 Steam 搜索阶段为前 10 条候选逐个额外请求 `appdetails` 接口（避免限流与延迟恶化）。
- 不修改游戏源目录（保持只读零污染）。
- 不升级插件 `api_version` 或破坏现有插件钩子签名。

---

## 4. 核心机制设计

### 4.1 交互式搜索与已绑定 ID 解耦

涉及模块：`core/src/plugin/mod.rs`、`web/src/components/GameScrapeDialog.vue`。

- `search_game_all` 与 `search_game` 在未传显式 `query`（即默认打开弹窗）时，**不再透传 `game.external_ids` 给插件做短路查询**，而是始终使用 `build_search_queries(&game.folder_name)` 的主检索词发起关键词检索，返回完整候选列表。
- 仅在以下两种场景下按 ID 精确查询：
  1. 用户显式输入 ID（如 `v114`、`appid:1145360`）；
  2. 文件夹名清洗后为空（如纯哈希目录名），此时回退使用已存 `external_ids` 兜底。
- 在 `AggregatedSearchCandidate` 中新增只读字段 `is_current: bool`：当候选 `id` 等于该游戏当前已存的 `external_ids[plugin.external_id_key]` 时为 `true`。
- 前端海报卡在 `candidate.is_current === true` 时展示「当前绑定」角标，并在弹窗内清晰提示当前实际使用的检索词（`searchResult.query`）。

### 4.2 插件契约扩展与内置插件补齐

涉及模块：`core/src/plugin/runtime.rs`、`plugins/vndb/main.lua`、`plugins/steam/main.lua`。

- `SearchCandidate` 新增两个可选字段（默认空数组，序列化为空时省略，向后兼容）：
  ```rust
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub developers: Vec<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub publishers: Vec<String>,
  ```
- **`plugins/vndb/main.lua`**：
  - `search_fields` 增加 `developers{name,original}`（复用单次 `/kana/vn` 请求，零额外 HTTP 开销）。
  - 将每个开发商的 `name` 与 `original` 去重填入 `candidate.developers`。
  - `subtitle` 附带首个开发商名（如 `2002 · Empress · DISCIPLINE...`），方便在海报墙中直观区分同名作品。
- **`plugins/steam/main.lua`**：
  - Steam `storesearch/` 接口不返回开发商/发行商，保持 `developers` 与 `publishers` 为空，不额外发 `appdetails`。

### 4.3 统一消歧评分模型（同时驱动自动匹配与搜索排序）

涉及模块：`core/src/plugin/mod.rs`、`core/src/plugin/writer.rs`。

1. **标题基础分 `title_score`**：
   对候选的 `title` 与全部 `aliases` 逐一计算以下三项最大值：
   - `match_score(query, name)`（归一化编辑距离相似度）
   - `prefix_coverage_score(primary_query, name)`（已有能力：本地目录名带版本/特典后缀 → 官方主标题）
   - `candidate_subtitle_prefix_score(query, name)`（新增对称能力：本地主标题 → 官方带标点副标题）

2. **新增 `candidate_subtitle_prefix_score(query, candidate_name)`**：
   - 归一化后的 `candidate_name` 以 `query` 为完整前缀；
   - 紧随前缀之后的是**明确副标题标点分隔符**（如 ` -`、`: `、`：`、` ～`、` ~`、` —`、` –`、` (`、` [` 等），**不匹配纯空格后接词**（避免将 `Discipline LS` 等派生作误判为副标题）；
   - 后缀不以续作编号开头（复用 `starts_with_sequel_number`，排除 `Game 2`、`Game II` 等续作）；
   - `query` 满足最小有效长度（ASCII ≥ 5 字符，非 ASCII ≥ 3 字符），避免极短词误触发；
   - 满足以上条件时给予固定基础分 **`0.90`**（高于一般编辑距离，低于无副标题精确匹配 `1.0`）。

3. **目录上下文匹配 `creator_context_matches(category_path, candidate)`**：
   - 对 `game.category_path` 各层目录名做统一归一化（剥离外层括号、折叠空白、全半角与大小写折叠）。
   - 若任一有效目录层（归一化长度 ≥ 2）与候选的 `developers` 或 `publishers` 任一项归一化后精确匹配，则返回 `true`。

4. **综合得分 `effective_score`**：
   - 若 `creator_context_matches == true` 且 `title_score >= 0.65`（确保标题本身确实相关，防止同社团下其他作品误命中）：
     - `effective_score = title_score + 0.25`
     - 视为已通过短词消歧，不再因 `short_query` 被误拒。
   - 否则：
     - `effective_score = title_score`
     - 沿用原有阈值（`DEFAULT_MATCH_THRESHOLD = 0.72`）与 `short_query` 门禁。

5. **`Empress / DISCIPLINE` 验算效果（仅作为模型校验示例）**：

   | 候选 | 开发商 | `title_score` | 命中父目录 `Empress` | `effective_score` |
   | --- | --- | --- | --- | --- |
   | `Discipline -The Record of a Crusade-` (`v114`) | `Empress` | `0.90`（主标题 + `-` 副标题） | 是（`+0.25`） | **`1.15`（胜出）** |
   | `Discipline LS` (`v1793`) | `Empress` | `0.833`（纯空格不触发副标题规则，走编辑距离） | 是（`+0.25`） | `1.083` |
   | `Discipline` (`v31935`) | 其他社团 | `1.00`（同名撞车） | 否 | `1.00` |

6. **交互式搜索直接复用同一套评分排序**：
   - `search_game_all` 在非显式 ID 查询时，对聚合候选直接计算同一套 `effective_score` 并按降序排列。
   - 同分时按库配置的 `providers` 优先级与插件原始返回顺序稳定排序，使「全部」与单来源筛选视图天然由统一评分驱动排序，无需维护两套逻辑。

### 4.4 多源自动刮削命中即止与误绑清理

涉及模块：`core/src/plugin/mod.rs`、`core/src/plugin/writer.rs`。

- **按优先级命中即止**：`auto_scrape_game` 遍历库配置的 `providers` 时，一旦某个来源成功匹配并应用，即停止向后续**未预置 `external_id`** 的来源做标题盲搜。仅当游戏已明确存在某后续来源的 `external_id` 时，才按精确 ID 补齐缺失槽位。
- **`replace_all` 清理过期 `external_ids`**：管理员手动选中新候选并以 `replace_all`（全量覆盖）应用时，清理非本次所选插件的其他旧 `external_ids`，防止之前误绑的来源 ID 残留；`fill_missing` 仍保持只增不删。

---

## 5. 接口与前端变更清单

| 层级 | 文件 | 变更内容 |
| --- | --- | --- |
| 后端插件契约 | `core/src/plugin/runtime.rs` | `SearchCandidate` 新增可选 `developers`、`publishers` 字段 |
| 后端内置插件 | `plugins/vndb/main.lua` | `search_fields` 补充 `developers{name,original}`，填充 `developers` 并在 `subtitle` 展示首个开发商 |
| 后端评分与编排 | `core/src/plugin/mod.rs` | 交互式搜索解耦 `external_ids` 短路；新增 `is_current`；实现 `candidate_subtitle_prefix_score`、`creator_context_matches` 与统一 `effective_score`；`search_game_all` 按评分稳定降序；`auto_scrape_game` 命中即止 |
| 后端落盘合并 | `core/src/plugin/writer.rs` | `replace_all` 应用时清理非当前来源的过期 `external_ids` |
| 前端类型与弹窗 | `web/src/api.ts`、`web/src/components/GameScrapeDialog.vue` | 扩展候选类型（`is_current`、`developers`、`publishers`）；卡片展示「当前绑定」角标；提示默认检索词 `searchResult.query` |

---

## 6. 分阶段施工计划与验收标准（DoD）

| 阶段 | 范围 | 验收标准 |
| --- | --- | --- |
| **阶段 1：契约扩展、VNDB 字段补齐与统一消歧评分/排序** | `core/src/plugin/runtime.rs`、`core/src/plugin/mod.rs`、`plugins/vndb/main.lua` 及单测 | VNDB 搜索能解析 `developers` 与开发商副标题；`candidate_subtitle_prefix_score` 与 `creator_context_matches` 覆盖正反例与续作排除；`search_game_all` 默认不被旧 `external_ids` 短路并按 `effective_score` 稳定降序排列 |
| **阶段 2：多源自动匹配命中即止与过期 ID 清理** | `core/src/plugin/mod.rs`、`core/src/plugin/writer.rs` 及集成测试 | 前序来源命中后不再用标题盲搜后续未绑定来源；已有明确 `external_id` 的后续来源仍可补齐；`replace_all` 清理旧的异源 `external_ids`，`fill_missing` 保留不变 |
| **阶段 3：前端弹窗适配** | `web/src/api.ts`、`web/src/components/GameScrapeDialog.vue` | 类型检查与生产构建零错误；卡片正确显示「当前绑定」角标与默认检索词提示 |
| **阶段 4：全量校验与端到端自验** | `core/` + `web/` 全量校验 + 实机目录验证 | `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`、`npm --prefix web run typecheck && build`、`cargo build --release` 通过；以 `Empress / DISCIPLINE` 类父目录结构实测默认搜索返回完整候选、正主排首位且自动匹配不会跨源误绑 Steam |
