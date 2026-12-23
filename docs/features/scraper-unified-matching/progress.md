# 统一刮削匹配引擎重构（scraper-unified-matching）施工记录

- **状态**：已完成
- **分支**：`feature/scraper-unified-matching`（基于合并 `refactor/codebase-quality-audit` 后的 `main` 切出）
- **设计文档**：[design.md](design.md)

---

## 阶段检查表

- [x] 阶段 1：实现 `shared_core_prefix_score`、`tail_overlap` 并收敛 `MatchScoringConfig` 具名常量
- [x] 阶段 2：升级 `creator_context_matches` 词边界包含匹配与 `search_best` 竞争消歧护栏（`ambiguous_match`）
- [x] 阶段 3：补齐正反例单测与集成测试，完成 `cargo fmt` / `cargo clippy` / `cargo test` 及 `inspect_scrape` 端到端验算

---

## 进展日志

### 2026-12-24
- 核对最新代码结构（确认 `refactor/codebase-quality-audit` 已将匹配引擎收口至 `core/src/plugin/matcher.rs`）。
- 按分支纪律将 `refactor/codebase-quality-audit` 快进合并至 `main`（`559cb25..f28dd14`），并切出 `feature/scraper-unified-matching`。
- 完成方案设计并落盘 `design.md`、`progress.md` 与 `docs/features/README.md` 索引，等待用户确认后启动施工。
- 根据跨品类（非 GAL 英文 3A/独立游戏）普适性复盘，修订 `design.md`：将形态 4 核心前缀门槛细化为纯 ASCII ≥ 6 字符与含非 ASCII 权重 ≥ 8，并补充 `Sekiro` / `Control` 正例验算，等待用户最终确认后施工。
- 阶段 1 完成（Codex `gpt-6.2-sol`，`thread_id: 01a2a46a-f25c-7402-852e-d0b37c8562f7`）：
  - 在 `core/src/plugin/matcher.rs` 新增 `min_cross_ascii_prefix_length`、`min_cross_cjk_prefix_weight`、`cross_base_score`、`cross_coverage_weight`、`tail_overlap_weight` 常量，实现统一的 `shared_core_prefix_score` 与 `tail_overlap`（Token 级 Dice 系数），移除 `prefix_coverage_score` 与 `candidate_subtitle_prefix_score`，并迁移/补充单测（注：`陰陽騎士トワコ` 实为 7 个 CJK 字符、权重 14，按公式得分约为 `0.821`）。
  - 验证通过：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib plugin::matcher`（16 passed, 0 failed）。
- 阶段 2 完成（Codex `gpt-6.2-sol`，`thread_id: 01a2a46f-1941-7b93-b4fd-8fe6a4f8d8e1`）：
  - 在 `core/src/plugin/matcher.rs` 新增 `ambiguity_min_margin`、`min_creator_contains_ascii`、`min_creator_contains_cjk` 常量，升级 `creator_context_matches` 支持带防短词门槛的词边界连续子序列包含匹配，升级 `search_best` 在不同 ID 有效候选分差 `< 0.05` 时拒绝自动绑定并标记 `ambiguous_match`（显式 ID 命中不受歧义拦截），并补充对应单元测试。
  - 验证通过：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib plugin`（46 passed, 0 failed）。
- 阶段 3 完成（Codex `gpt-6.2-sol`，`thread_id: 01a2a472-627f-7910-b49a-9237ee9c9a06`）：
  - 在 `core/src/plugin/matcher.rs` 补齐 `design.md` 第 7 节验算矩阵缺项（`DISCIPLINE`、`FanDisc` 重叠消歧、同分 `ambiguous_match` 等）。
  - 在 `core/src/plugin/mod.rs` 新增两条端到端集成测试，通过 `auto_scrape_game` 与 `inspect_scrape` 验证 `GAL / Lilith / 陰陽騎士トワコ Animation` 自动命中 `v13015`（含上下文加成约 `1.0709`、`matched`）以及同开发商双候选竞争时拒绝绑定（`Unmatched`、不生成 `meta.json`、`rejected / ambiguous_match`）。
  - 全量验证通过：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（`src/lib.rs` 121 passed、`tests/http.rs` 64 passed，共 185 passed, 0 failed；因默认目录 `arcadock.exe` 被占用，Clippy 与测试使用临时 `CARGO_TARGET_DIR` 完成）。
