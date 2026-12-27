# 多平台游戏 ROM 托管（multi-platform-rom-hosting）施工记录

> 当前状态：**待实现**
> 分支：`feature/multi-platform-rom-hosting`
> 设计文档：[design.md](design.md)

---

## 2026-12-27：立项调研与方案落盘

- 已基于 `main`（`b3b472b`）创建并切换至规范功能分支 `feature/multi-platform-rom-hosting`。
- 已完成现有 `core/`（`config.rs`、`db.rs`、`catalog/`、`distribution.rs`、`plugin/`、`api/`）与 `web/`（`LibraryEditorDialog.vue`、`LibraryView.vue`、`GameCard.vue`、`GameDetailView.vue`、`GameManageDrawer.vue`）源码调研，并与 [archive-source-support](../archive-source-support/design.md) 的 `SourceKind`、内部单文件组件槽及 `ServeFile` HTTP `Range` 直传底座对齐复用。
- 已落盘设计方案 [design.md](design.md) 并更新 [功能索引](../README.md)。遵循 `AGENTS.md`「设计与施工分轮」规范，本轮未修改任何 `core/` 或 `web/` 代码，停下等待用户确认方案后再进入施工。

---

## 分阶段施工清单

- [ ] 阶段 1：标准平台注册表、配置模型与 SQLite Schema v3 迁移
- [ ] 阶段 2：ROM 扫描发现、多轨光盘（`.cue+.bin`/`.gdi`/`.mds`）与多碟/多包聚合引擎
- [ ] 阶段 3：No-Intro / Redump / Switch 命名清洗与刮削平台上下文扩展
- [ ] 阶段 4：ROM HTTP `Range` 直传分发与 API 契约集成
- [ ] 阶段 5：Web 前端交互适配、Mock 夹具与端到端闭环验收
