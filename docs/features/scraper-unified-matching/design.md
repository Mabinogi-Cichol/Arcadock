# 统一刮削匹配引擎重构（scraper-unified-matching）设计方案

> 本文档定义 `scraper-unified-matching` 的问题根因、Jellyfin 对照、核心算法推导、防误匹配护栏、正反例验算矩阵与分阶段验收标准。施工记录见 [progress.md](progress.md)，长期架构基线见 [docs/positioning.md](../../positioning.md)。

---

## 1. 背景与问题根因

### 1.1 当前代码结构

在 `codebase-quality-audit` 重构完成后，刮削匹配评分引擎已独立收口至 [matcher.rs](../../../core/src/plugin/matcher.rs)，主要由以下两处调用：

- [scrape.rs](../../../core/src/plugin/scrape.rs)：`auto_scrape_game` 调用 `build_search_queries` + `search_best` 执行自动刮削匹配；`search_game_all` 调用 `effective_score` 对交互式聚合搜索候选排序。
- [inspect.rs](../../../core/src/plugin/inspect.rs)：`inspect_scrape` 复用 `build_search_queries` + `search_best` 提供只读诊断能力。

### 1.2 标题匹配的 4 种形态与盲区

现实中本地文件夹名（清洗后主检索词）与数据库官方标题存在 4 种基础组合：

| 形态 | 本地文件夹名 | 数据库官方标题 | 现状命中机制 |
| --- | --- | --- | --- |
| **形态 1（完全/近似匹配）** | `主标题` | `主标题` | `match_score`（归一化编辑距离）命中 |
| **形态 2（本地带后缀）** | `主标题 + 本地后缀` | `主标题` | `prefix_coverage_score` 命中 |
| **形态 3（官方带副标题）** | `主标题` | `主标题 + 官方副标题` | `candidate_subtitle_prefix_score` 命中 |
| **形态 4（交叉形态）** | **`主标题 + 本地后缀`** | **`主标题 + 官方副标题`** | **盲区**：两个单向前缀函数同时返回 `None`，退回全局编辑距离导致误拒 |

当前实现将形态 2 与形态 3 拆成两个割裂的单向前缀函数（`prefix_coverage_score` 与 `candidate_subtitle_prefix_score`），隐含了“至少一侧必须是纯净主标题”的错误前提。一旦本地带任意发行/媒介后缀、同时官方标题又带副标题，两函数全部失效。

### 1.3 典型暴露现象（仅用于定位根因与回归验算）

> 以下案例仅用于复现底层模型缺陷与回归验算，**严禁针对具体游戏名、开发商名或后缀词典做任何特判**。

- 本地路径：`GAL / Lilith / 陰陽騎士トワコ Animation`
- VNDB 返回唯一候选 `v13015`：`陰陽騎士トワコ～蛇神の淫魔調教～`（开发商 `Black Lilith`）
- 现状三重失效链路：
  1. `prefix_coverage_score("陰陽騎士トワコ Animation", "陰陽騎士トワコ～蛇神の淫魔調教～")` → `None`（官方标题不是本地名的前缀）；
  2. `candidate_subtitle_prefix_score("陰陽騎士トワコ Animation", "陰陽騎士トワコ～蛇神の淫魔調教～")` → `None`（本地名不是官方标题的前缀）；
  3. 退回全局编辑距离 `match_score` 得分 `0.4375 < 0.72`（`low_confidence`），且父目录 `Lilith` 与开发商 `Black Lilith` 因 `creator_context_matches` 严格全等比较失败（`"lilith" != "black lilith"`），最终唯一正主候选被自动刮削拒绝。

---

## 2. Jellyfin 对照与设计原则

| 维度 | Jellyfin 对应范式 | Arcadock 对齐点与适配差异 |
| --- | --- | --- |
| **自动识别保守性** | 高置信度才自动绑定；存在难以区分的同名/派生候选时保持未识别，交由用户通过 Identify 手动确认 | **完全对齐**：新增竞争消歧护栏（`ambiguous_match`），前两名有效候选分差过小时拒绝自动绑定 |
| **目录上下文消歧** | 利用目录层级与附带信息辅助区分同名作品 | **适配游戏场景**：升级 `creator_context_matches` 为“精确匹配 + 词边界连续子序列包含匹配”，适配社团/品牌子厂牌目录归档习惯（如 `Lilith` 归档 `Black Lilith`） |
| **标题匹配模型** | 面向影视标准命名，以规范化标题相似度为主 | **适配差异（引入双向公共前缀）**：PC/Galgame 本地文件夹常见语言/版本/特典后缀，而数据库官方标题常含长副标题；以统一的双向边界公共前缀模型替代割裂的单向前缀特判 |

### 2.1 Non-Goals（明确不做）

- 不编写任何针对具体游戏名、社团名或后缀词（如 `Animation`、`FanDisc`、`Complete`）的硬编码特判或词典。
- 不改动插件契约 `api_version = 1` 与任何 Lua 插件代码。
- 不改动目录扫描器、数据库 Schema、HTTP API 字段或前端 UI。
- 不修改只读游戏源目录。

---

## 3. 核心算法设计：统一双向边界公共前缀模型

用单一函数 `shared_core_prefix_score(primary_query: &str, candidate_name: &str) -> Option<f64>` 取代原有的 `prefix_coverage_score` 与 `candidate_subtitle_prefix_score`。在 `effective_score` 中对 `candidate.title` 与全部 `candidate.aliases` 逐一取：

```rust
match_score(query, name).max(shared_core_prefix_score(primary_query, name).unwrap_or(0.0))
```

### 3.1 Step 1：归一化与边界对齐最长公共前缀提取

1. 两侧字符串先经 `normalize_title`（NFKC 兼容字符归一化 + 连续空白折叠为单个空格并 trim）。
2. 忽略内部空白、按 Unicode 小写展开逐字符同步扫描，仅在展开后的完整字符字节边界对齐处推进，避免把多字符小写展开（如 `ß` → `ss`）截断在半个字符中间。
3. 在扫描过程中记录每一个**合法切分点** `(q_pos, c_pos)`，最终选取**最长的合法切分点**（保证匹配到“主标题 + 完整副标题”的候选严格优于仅匹配到“主标题”的候选）：
   - **官方侧完全消耗（形态 1 / 2）**：`c_pos == candidate.len()`，且 `primary[q_pos..]` 为空或以 `prefix_boundary` 开头。允许保留官方标题末尾的闭合标点（如 `～`、`】`）。
   - **本地侧完全消耗（形态 1 / 3）**：`q_pos == primary.len()`，且 `candidate[c_pos..]` 为空或以 `prefix_boundary` 开头。
   - **双侧均余非空串（形态 4 交叉）**：`primary[q_pos..]` 与 `candidate[c_pos..]` 均以 `prefix_boundary` 开头，且切分点紧贴在**最后一个非边界字符之后**。这样可将共享的开启标点（如 `:`、`～`、` -`）保留在 `tail_q` 与 `tail_c` 头部，防止公共前缀吞掉分隔符而无法校验官方副标题标点与续作号。
4. 若两侧均完全消耗（形态 1），返回 `None`，交由 `match_score` 给出 `1.00`。

> `prefix_boundary(ch)` 沿用现有定义：空白字符、ASCII 标点，以及全角/日文常见分隔标点 `【 】 「 」 ・ 。 、 – — …`（NFKC 后 `～`/`：` 已归一为 `~`/`:`）。

### 3.2 Step 2：核心主标题信息量门槛（短词防护）

令提取出的公共前缀本地切片为 `matched_q = &primary[..q_pos]`，两余串为 `tail_q = &primary[q_pos..]`、`tail_c = &candidate[c_pos..]`。

1. **通用门槛 `eligible_prefix(matched_q)`**：
   - 纯 ASCII 文本：字母数字字符数 `>= MIN_ASCII_PREFIX_LENGTH`（`5`）；
   - 含非 ASCII 文本：非数字字母数 `>= MIN_PREFIX_LETTERS`（`3`）。
2. **字符权重 `prefix_weight(text)`**：
   - CJK 字符（假名、统一表意文字、韩文等）权重为 `CJK_CHAR_WEIGHT = 2`；
   - 其他非空白字符权重为 `OTHER_CHAR_WEIGHT = 1`。
3. **交叉形态额外门槛（形态 4）**：
   - 当 `tail_q` 与 `tail_c` 均非空时，按脚本区分门槛：
     - 若 `matched_q` 为纯 ASCII：要求字母数字字符数 `>= min_cross_ascii_prefix_length`（`6`，放行 `Sekiro`、`Control` 等 6 字母及以上英文主标题，继续阻断 `Story` 等 5 字母英文泛词）；
     - 若 `matched_q` 含非 ASCII：要求 `prefix_weight(matched_q) >= min_cross_cjk_prefix_weight`（`8`，即至少 4 个 CJK 字符，继续阻断 3 字日文泛词双边交叉误撞）。

### 3.3 Step 3：两侧余串合法边界与续作号强隔离

1. **续作号强隔离（两侧对称）**：
   - 若 `!tail_q.is_empty() && starts_with_sequel_number(tail_q)` 或 `!tail_c.is_empty() && starts_with_sequel_number(tail_c)`，直接返回 `None`。
   - `starts_with_sequel_number` 保留大小写敏感的罗马数字解析（`II`、`IV`、`VI`、`XII` 及 NFKC 归一化后的 `Ⅳ`），同时排除单字母 `I` 以及普通英文词（如 `Mix`、`Div`、`Liv`、`Civil`）。
2. **本地侧余串 `tail_q` 非空时**：
   - 计算本地覆盖率：
     $$\text{ratio}_q = \frac{\text{prefix\_weight}(\text{matched\_q})}{\text{prefix\_weight}(\text{matched\_q}) + \text{prefix\_weight}(\text{tail\_q})}$$
   - 要求 $\text{ratio}_q \ge \text{min\_coverage}(\text{matched\_q})$：
     - 当 `matched_q` 含非 ASCII 字母且非数字字母数 `>= MIN_EXTENDED_PREFIX_LETTERS`（`6`）时，门槛为 `MIN_EXTENDED_PREFIX_COVERAGE = 0.38`；
     - 其余情况门槛为 `MIN_COVERAGE = 0.45`。
3. **官方侧余串 `tail_c` 非空时**：
   - 去除前导空白后的首字符必须属于**明确副标题标点集合**：`'-' | ':' | '~' | '～' | '—' | '–' | '(' | '[' | '【' | '「'`（拒绝纯空格后接词，避免将 `Discipline LS` 等派生作误判为副标题）；
   - 剥离前导边界字符后，实质内容必须非空（避免 `Game:` 之类空尾巴误命中）。

### 3.4 Step 4：统一评分公式与余串重叠度 `tail_overlap`

| 形态 | 条件 | 评分公式 | 取值范围 |
| --- | --- | --- | --- |
| **形态 1** | `tail_q` 空、`tail_c` 空 | 交由 `match_score` | `1.00` |
| **形态 2** | `tail_q` 非空、`tail_c` 空 | `PREFIX_BASE_SCORE + PREFIX_COVERAGE_WEIGHT * ratio_q` | `0.84 + 0.14 * ratio_q` ∈ `[0.893, 0.98)` |
| **形态 3** | `tail_q` 空、`tail_c` 非空 | `SUBTITLE_SCORE` | `0.90` |
| **形态 4** | `tail_q` 非空、`tail_c` 非空 | `CROSS_BASE_SCORE + CROSS_COVERAGE_WEIGHT * ratio_q + TAIL_OVERLAP_WEIGHT * tail_overlap(tail_q, tail_c)` | `0.76 + 0.10 * ratio_q + 0.08 * tail_overlap` ∈ `[0.798, 0.94)` |

**`tail_overlap(tail_q, tail_c) -> f64`（Token 级 Dice 系数）**：

- 仅提取余串中的有效词元（小写 NFKC 归一化、无硬编码词典、无字符级编辑距离噪声）：
  - 连续 ASCII 字母数字片段：长度 $\ge 2$ 时作为独立 token；
  - 连续非 ASCII/CJK 字母数字片段：若长度 $\ge 2$，生成全部相邻 2-gram；若长度为 `1`，保留单字 token。
- 去重得到集合 $T_q$ 与 $T_c$。若任一集合为空，返回 `0.0`；否则返回：
  $$\text{tail\_overlap} = \frac{2 \cdot |T_q \cap T_c|}{|T_q| + |T_c|} \in [0.0, 1.0]$$

---

## 4. 竞争消歧护栏（`search_best` 歧义拒绝）

在 `search_best` 对当前 `query` 下全部候选打分后，筛选出所有 `rejection.is_none()` 的有效候选，按 `score` 降序（同分按 `external_id` 升序保持确定性）排列：

1. 若无有效候选：继续尝试下一条降级 `query`。
2. 若第一名是用户/配置显式指定的 ID 精确命中：直接接受，不做歧义拦截。
3. 否则，检查是否存在另一条 `external_id` 不同的有效候选 `second`，满足：
   $$\text{best.score} - \text{second.score} < \text{AMBIGUITY\_MIN\_MARGIN}\ (0.05)$$
   - 若满足（分差过小，无法可靠区分本篇 vs FanDisc 或多条派生作）：
     - **拒绝自动绑定**（不标记任何候选为 `accepted`，当前 `query` 返回未匹配交由人工处理）；
     - 将所有满足 `best.score - candidate.score < AMBIGUITY_MIN_MARGIN` 的有效候选标记为 `rejection = Some("ambiguous_match")`；
     - 其余低分候选标记为 `rejection = Some("lower_rank")`。
   - 若不满足（第一名领先明确）：接受第一名，其余有效候选标记为 `Some("lower_rank")`。

> 该机制直接复用现有 `ScoredCandidate.rejection: Option<&'static str>` 字段，自动刮削警告与 `inspect_scrape` 诊断输出无需改动契约即可直接观测 `ambiguous_match`。

---

## 5. 目录上下文消歧优化（`creator_context_matches`）

保持 `creator_min_score = 0.65` 与 `creator_bonus = 0.25` 不变，升级归一化与匹配规则：

1. **目录层归一化（`layer`）**：
   - NFKC + 小写 + 折叠空白；
   - 循环剥离**成对合法的外层括号**（`()`、`[]`、`（）`、`【】`）；不配对的残缺符号（如 `(Empress]`）保持原样，防止误放行；
   - 按空白切分为 `layer_tokens`。
2. **制作方归一化（`creator`）**：
   - 对候选的 `developers` 与 `publishers` 做 NFKC + 小写 + 剥离成对合法外层括号；
   - 按非字母数字标点与空白切分为 `creator_tokens`（使 `Key (Visual Arts)` 切为 `["key", "visual", "arts"]`，`ブラック・リリス` 切为 `["ブラック", "リリス"]`）。
3. **单向匹配规则（`creator` 匹配 `layer`）**：
   - **规则 A（精确匹配）**：归一化整串相等，要求去空白字符数 $\ge$ `MIN_CREATOR_LENGTH`（`2`）。
   - **规则 B（词边界连续子序列包含匹配）**：`layer_tokens` 非空且为 `creator_tokens` 的连续子切片，同时满足防短词门槛：
     - 至少包含 1 个字母（排除纯数字年份目录如 `2024`）；
     - 若 `layer` 为纯 ASCII：字母数字字符数 $\ge$ `MIN_CREATOR_CONTAINS_ASCII`（`3`）；
     - 若 `layer` 含非 ASCII：非数字字母数 $\ge$ `MIN_CREATOR_CONTAINS_CJK`（`2`）。

---

## 6. 具名常量收敛表（`MatchScoringConfig`）

| 常量字段 | 建议值 | 状态 | 设计理由 |
| --- | --- | --- | --- |
| `threshold` | `0.72` | 保留 | 常规长度查询的最低自动接受置信度 |
| `short_query_threshold` | `0.92` | 保留 | 短查询提高接受门槛，防误撞 |
| `short_query_max` | `6` | 保留 | 非 ASCII 短查询字符数上限 |
| `short_ascii_query_max` | `8` | 保留 | 纯 ASCII 短查询字符数上限 |
| `min_ascii_prefix_length` | `5` | 保留 | 公共前缀纯 ASCII 最低字母数字数 |
| `min_prefix_letters` | `3` | 保留 | 公共前缀含非 ASCII 最低字母数 |
| `min_extended_prefix_letters` | `6` | 保留 | 触发放宽覆盖率门槛的非 ASCII 字母数 |
| `min_coverage` | `0.45` | 保留 | 本地侧常规最低覆盖率 |
| `min_extended_prefix_coverage` | `0.38` | 保留 | 长非 ASCII 主标题的最低覆盖率 |
| `prefix_base_score` | `0.84` | 保留 | 形态 2 基础分 |
| `prefix_coverage_weight` | `0.14` | 保留 | 形态 2 覆盖率加成权重 |
| `cjk_char_weight` | `2` | 保留 | CJK 信息密度高于拉丁字符 |
| `other_char_weight` | `1` | 保留 | 其他非空白字符基础权重 |
| `subtitle_score` | `0.90` | 保留 | 形态 3（本地纯主标题 + 官方明确副标题）得分 |
| `min_cross_ascii_prefix_length` | `6` | **新增** | 形态 4 纯 ASCII 最低字母数字数，兼容 6 字母英文主标题并阻断 5 字母泛词 |
| `min_cross_cjk_prefix_weight` | `8` | **新增** | 形态 4 含非 ASCII 最低主标题权重，约 ≥4 个 CJK 字符 |
| `cross_base_score` | `0.76` | **新增** | 形态 4 基础分（确保低重叠交叉仍能过 `0.72` 但严格低于单向命中） |
| `cross_coverage_weight` | `0.10` | **新增** | 形态 4 本地覆盖率权重 |
| `tail_overlap_weight` | `0.08` | **新增** | 形态 4 余串 Token 重叠度权重，用于本篇/FanDisc 区分 |
| `ambiguity_min_margin` | `0.05` | **新增** | 前两名不同 `external_id` 候选的最小安全分差 |
| `creator_min_score` | `0.65` | 保留 | 叠加目录上下文加分的最低标题分 |
| `creator_bonus` | `0.25` | 保留 | 命中目录上下文时的消歧加分 |
| `min_creator_length` | `2` | 保留 | 精确匹配制作方名的最短去空白长度 |
| `min_creator_contains_ascii` | `3` | **新增** | 词边界包含匹配的纯 ASCII 最短字母数字数 |
| `min_creator_contains_cjk` | `2` | **新增** | 词边界包含匹配的含非 ASCII 最短字母数 |

---

## 7. 正反例验算矩阵

| 场景类别 | 本地（`category_path / folder`） | 候选（`title` / `creator`） | 关键中间量 | 预期结论 |
| --- | --- | --- | --- | --- |
| **形态 1（完全匹配）** | `Hades` | `Hades` | `match_score = 1.00` | 通过（`1.00`） |
| **形态 2（本地后缀）** | `堕ちる人妻 Animation` | `堕ちる人妻` | `P` 权重 `10`，`R_q` 权重 `9`，`ratio_q = 10/19 = 0.526 ≥ 0.45` | 通过（`0.914`） |
| **形态 2（后缀过长反例）** | `堕ちる人妻 Complete Edition` | `堕ちる人妻` | `P` 权重 `10`，`R_q` 权重 `15`，`ratio_q = 10/25 = 0.40 < 0.45` | 拒绝（`None`） |
| **形态 2（长 CJK 放宽）** | `牝教師 ～淫辱の教室～ 追加収録と 未公開資料の同梱版` | `牝教師～淫辱の教室～` | 非 ASCII 字母数 `≥ 6`，适用 `0.38` 门槛 | 通过（`∈ [0.893, 0.903)`） |
| **形态 3（官方副标题）** | `Empress / DISCIPLINE` | `Discipline -The Record of a Crusade-` (`Empress`) vs `Discipline LS` (`Empress`) vs `Discipline` (`Other`) | `0.90+0.25 = 1.15` vs `0.833+0.25 = 1.083` vs `1.00`；前两名分差 `0.067 ≥ 0.05` | 命中 `v114`（`1.15`） |
| **形态 3（纯空格反例）** | `Discipline` | `Discipline LS` | `tail_c` 以空格接词而非副标题标点 | 不触发副标题规则 |
| **形态 4（核心回归案例）** | `GAL / Lilith / 陰陽騎士トワコ Animation` | `陰陽騎士トワコ～蛇神の淫魔調教～` (`Black Lilith`) | `P` 权重 `16 ≥ 8`，`R_q` 权重 `9`，`ratio_q = 16/25 = 0.64 ≥ 0.45`，`tail_overlap = 0.0`，`title_score = 0.76 + 0.064 = 0.824 ≥ 0.72`，`Lilith` 命中 `Black Lilith` `+0.25` | **通过（`1.074`）** |
| **形态 4（英文非 GAL）** | `Sekiro Repack` | `Sekiro: Shadows Die Twice` | 纯 ASCII 长度 `6 ≥ 6`，`ratio_q = 6/12 = 0.50 ≥ 0.45`，`tail_overlap = 0.0`，`title_score = 0.76 + 0.05 = 0.81` | **通过（`0.81`）** |
| **形态 4（英文余串重叠）** | `Control Ultimate` | `Control: Ultimate Edition` | 纯 ASCII 长度 `7 ≥ 6`，`ratio_q = 7/15 = 0.467 ≥ 0.45`，`tail_overlap = 2/3 = 0.667`，`title_score = 0.76 + 0.047 + 0.053 = 0.86` | **通过（`0.86`）** |
| **形态 4（余串重叠消歧）** | `陰陽騎士トワコ FanDisc` | A: `陰陽騎士トワコ～FanDisc～` vs B: `陰陽騎士トワコ～蛇神の淫魔調教～` | A `overlap = 1.0` → `0.904`；B `overlap = 0.0` → `0.824`；分差 `0.08 ≥ 0.05` | 命中 A（`0.904`） |
| **竞争消歧（无区分度）** | `GAL / Lilith / 陰陽騎士トワコ Animation` | A: `陰陽騎士トワコ～蛇神の淫魔調教～` (`Black Lilith`) vs B: `陰陽騎士トワコ～外伝～` (`Black Lilith`) | A/B 均为 `1.074`，分差 `0.0 < 0.05` | **拒绝绑定（均标 `ambiguous_match`）** |
| **续作强隔离（本地侧）** | `裏教師 2` | `裏教師 ～副題～` | `tail_q` 含续作号 `2` | 拒绝（`None`） |
| **续作强隔离（官方侧）** | `Long Title` | `Long Title: II` | `tail_c` 含续作号 `II` | 拒绝（`None`） |
| **续作强隔离（交叉侧）** | `Long Title Animation` | `Long Title 2 ～副題～` | `tail_c` 含续作号 `2` | 拒绝（`None`） |
| **英文词防误伤** | `Long Title Mix` | `Long Title` | `Mix`/`Div`/`Liv`/`I` 不判定为罗马数字 | 通过 |
| **短词防护（形态 4）** | `Story A` | `Story: The Beginning` | 纯 ASCII 长度 `5 < 6` | 拒绝（`None`） |
| **短词防护（CJK 2 字）** | `物語 未知` | `物語：異聞` | 字母数 `2 < 3` | 拒绝（`None`） |
| **短词防护（编辑距离）** | `UKIE` | `Yukie` (`Studio`) | 无上下文时 `0.80 < 0.92`；有 `Studio` 上下文时 `0.80 + 0.25 = 1.05` | 无上下文 `short_query` 拒绝；有上下文通过 |
| **开发商词边界（正例）** | `Lilith` / `Key` / `リリス` | `Black Lilith` / `Key (Visual Arts)` / `ブラック・リリス` | 连续子序列 token 命中且满足长度与含字母门槛 | 返回 `true` |
| **开发商词边界（反例）** | `Art` / `PC` / `2024` / `B` / `Empress Works` / `(Empress]` | `Party Soft` / `PC Games` / `2024 Studio` / `B C` / `Empress` / `Empress` | 非词边界、过短、纯数字、反向包含、残缺括号 | 返回 `false` |

---

## 8. 改动清单与分阶段施工及验收标准（DoD）

### 8.1 预计改动文件

- [core/src/plugin/matcher.rs](../../../core/src/plugin/matcher.rs)：核心实现与单元测试矩阵。
- [core/src/plugin/mod.rs](../../../core/src/plugin/mod.rs)：核对并按需补充集成测试（如 `ambiguous_match` 与交叉形态自动刮削用例）。

零数据库 Schema 变更、零 HTTP API 契约变更、零前端与插件变更。

### 8.2 分阶段施工计划与 DoD

| 阶段 | 范围 | 验收标准（DoD） |
| --- | --- | --- |
| **阶段 1：统一双向公共前缀引擎与常量收敛** | 在 `matcher.rs` 新增 `shared_core_prefix_score`、`tail_overlap` 及对应具名常量，移除 `prefix_coverage_score` 与 `candidate_subtitle_prefix_score` | 形态 1～4 与续作强隔离、短词防护全部收敛到单一函数；代码结构简洁无冗余双轨分支 |
| **阶段 2：词边界上下文消歧与竞争消歧护栏** | 升级 `creator_context_matches` 支持词边界连续子序列包含；在 `search_best` 增加 `AMBIGUITY_MIN_MARGIN` 与 `ambiguous_match` 拒绝逻辑 | `Lilith` → `Black Lilith`、`Key` → `Key (Visual Arts)`、`リリス` → `ブラック・リリス` 命中，反例全部拒绝；同分差 `< 0.05` 候选被拒绝并标记 `ambiguous_match` |
| **阶段 3：测试矩阵、定向校验与端到端诊断验算** | 补齐全部正反例单测与集成测试；运行 `cargo fmt`、`cargo clippy`、`cargo test` 与 `inspect_scrape` 验算 | `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与受影响测试全绿；`GAL / Lilith / 陰陽騎士トワコ Animation` 回归案例及多候选竞争案例均产出预期评分与原因 |
