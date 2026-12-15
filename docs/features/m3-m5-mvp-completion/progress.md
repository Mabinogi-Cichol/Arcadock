# M3–M5：MVP 剩余阶段统一交付施工记录

> 对应设计文档：[design.md](design.md) · 对应立项规范：[docs/mvp-v1.md](../../mvp-v1.md) · 规划分支：`feature/m3-m5-mvp-completion`
>
> 当前状态：**待实现**（设计文档已起草，待用户确认后进入施工）

---

## 1. 阶段进度总览

| 阶段 | 内容 | 状态 | 更新日期 |
| --- | --- | --- | --- |
| 阶段 0：统一功能设计 | 编写 `design.md`、初始化 `progress.md` 并更新索引，等待确认 | 待确认 | 2026-12-16 |
| 阶段 1：工程迁移至 `core/` | 将根目录 `Cargo.toml`/`Cargo.lock`/`src/` 迁入 `core/`，拆分 `distribution` 与 `api`，验证 32/32 零回归 | 待实现 | — |
| 阶段 2：管理鉴权、`rescan` 与元数据修正接口（M3） | 扩展 `AppState`，实现 `rescan` 与 4 个 `/api/v1/admin/games/{id}/*` 人工修正接口及 A1–A6、M1–M6 测试 | 待实现 | — |
| 阶段 3：静态内嵌与服务闭环（M3 + M4） | 新增 `core/build.rs`，实现 `core/src/embed.rs`（`../web/dist`）与 `core/src/main.rs` 启动/优雅退出闭环及 W1–W5 测试 | 待实现 | — |
| 阶段 4：Web 前端工程与 Fluent 基础框架（M4） | 初始化 `web/`（Vue 3 + Vite + TS + vue-router），搭建 Fluent 样式、API 封装与导航骨架 | 待实现 | — |
| 阶段 5：Web 前端核心页面实现（M4） | 实现首页封面墙、沉浸式游戏详情页（含自解析与人工修正侧滑管理面板）与运维状态页 | 待实现 | — |
| 阶段 6：单二进制发布构建与端到端验收（M5） | 生产构建 `web/dist/` + `core/` 下 `cargo build --release`，脱离源码目录冷启动与全量验收 | 待实现 | — |
| 阶段 7：用户文档与进度收尾（M5） | 更新根目录 `README.md` 与项目进度追踪文档 | 待实现 | — |

---

## 2. 施工日志

### 2026-12-16
- 完成 M3–M5 统一功能设计文档 [design.md](design.md) 起草与本施工记录初始化，状态置为 `待实现`（设计待确认）。
- 根据用户反馈，在 [design.md](design.md) 中补充 Web 前端 UX 线框示意图（桌面/Steam Deck 与窄屏的首页、详情页、运维页）与 UX 交互流程图（全局导航、首页检索筛选、详情页 Steam 辅助复制、运维页鉴权 `rescan` 闭环）。
- 根据用户反馈重构游戏详情页 UX：艺术图（`hero`/`cover_p`/`logo`/`icon`）自然融入沉浸式主视图；操作栏保留「下载游戏 (ZIP)」与同级预留的「一键安装至 Steam」（承接 Phase 3 核心层/客户端自动下载+安装+入库+配封面，移除冗余手动向导浮窗），并将类 Jellyfin 管理侧滑面板（`GameManageDrawer.vue`）升级为「自解析 + 人工修正 + 实时预览」入口（新增 4 个鉴权管理接口读写独立的 `<data_dir>/meta/<item_id>/` 并热更新内存索引，游戏源目录仍保持只读零污染）。
- 精简重构 [design.md](design.md) 第 3.5 节 UX 流程图：剥离底层实现噪音，收敛为 3 张按视角分层的清晰流程图（页面导航结构、玩家找游戏与获取路径、管理员预配置修正与全局重扫路径）。
- 按 [docs/positioning.md](../../positioning.md) 第 5 节同步对齐 `core/` + `web/` 职责分离目录结构，并在 [design.md](design.md) 中补充完整的既有 Rust 工程迁入 `core/` 迁移方案（阶段 1，施工总计 7 个阶段）。
- 待用户确认设计方案后，从 `main` 切出 `feature/m3-m5-mvp-completion` 分支按阶段 1–7 统一迁移与施工。

---

## 3. 验证记录

（待施工阶段逐步补充）

---

## 4. 待办与遗留问题

- 等待用户审阅并确认 [design.md](design.md)。
