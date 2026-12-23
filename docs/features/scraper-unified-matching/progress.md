# 统一刮削匹配引擎重构（scraper-unified-matching）施工记录

- **状态**：待实现
- **分支**：`feature/scraper-unified-matching`（基于合并 `refactor/codebase-quality-audit` 后的 `main` 切出）
- **设计文档**：[design.md](design.md)

---

## 阶段检查表

- [ ] 阶段 1：实现 `shared_core_prefix_score`、`tail_overlap` 并收敛 `MatchScoringConfig` 具名常量
- [ ] 阶段 2：升级 `creator_context_matches` 词边界包含匹配与 `search_best` 竞争消歧护栏（`ambiguous_match`）
- [ ] 阶段 3：补齐正反例单测与集成测试，完成 `cargo fmt` / `cargo clippy` / `cargo test` 及 `inspect_scrape` 端到端验算

---

## 进展日志

### 2026-12-24
- 核对最新代码结构（确认 `refactor/codebase-quality-audit` 已将匹配引擎收口至 `core/src/plugin/matcher.rs`）。
- 按分支纪律将 `refactor/codebase-quality-audit` 快进合并至 `main`（`559cb25..f28dd14`），并切出 `feature/scraper-unified-matching`。
- 完成方案设计并落盘 `design.md`、`progress.md` 与 `docs/features/README.md` 索引，等待用户确认后启动施工。
- 根据跨品类（非 GAL 英文 3A/独立游戏）普适性复盘，修订 `design.md`：将形态 4 核心前缀门槛细化为纯 ASCII ≥ 6 字符与含非 ASCII 权重 ≥ 8，并补充 `Sekiro` / `Control` 正例验算，等待用户最终确认后施工。
