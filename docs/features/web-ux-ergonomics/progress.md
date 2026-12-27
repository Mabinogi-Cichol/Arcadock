# Web 人机交互简便性与反直觉摩擦专项优化进度（web-ux-ergonomics）

> 当前状态：**已完成**
> 设计文档：[design.md](design.md)
> 工作分支：`feature/web-ux-ergonomics`

---

## 阶段检查表

- [x] **阶段 1：P0 核心阻断、状态丢失与界面碰撞清零**
  - [x] **1.1（P0-1 短期过渡）**：`GameDetailView.vue` 保留「一键安装至 Steam」预告态入口锚点并新增面向全体有权限用户的只读「Steam 入库配置与封面」面板；`GameManageDrawer.vue` 剥离冗余整行复制按钮
  - [x] **1.2（P0-2）**：`App.vue`、`HomeView.vue`、`LibraryView.vue`、`router.ts` 启用 `<KeepAlive>` 与精确 `scrollY` 恢复（含后台缓存防误刷保护）；`GameDetailView.vue` 透传 `history.state` 并优先 `router.back()`
  - [x] **1.3（P0-3）**：`AppShell.vue` 将外观主题与账户菜单回迁侧栏底栏（桌面）/ 顶栏首行右侧（移动）；`ToastHost.vue` 移除 `top: 76px` 覆盖规则并优化任务面板展开避让
  - [x] **1.4（P0-4）**：`ConfirmDialog.vue` 支持 `confirmText`/`danger` props；`UserEditorDialog.vue` 默认全部游戏库、空选库校验与密码显隐切换；`ConsoleUsers.vue` 禁用二次确认与移动端 `2 × 2` 等宽操作网格
  - [x] **1.5（P0-5）**：`core/src/plugin/{settings.rs,registry.rs}`、`core/src/api/admin_plugins.rs` 支持可选 `proxy_url` 更新不丢失原凭据并补单测；同步更新 `web/src/api/plugins.ts`、`web/verify/mocks.mjs` 与 `ConsoleNetworkSettings.vue`
  - [x] 完成阶段 1 `core/` 门禁、`web/` 构建与 `web-ui-verify` 多模态验收
- [x] **阶段 2：表单、弹窗与多卷分发顺手度（P1-2～P1-6、P2-3）**
- [x] **阶段 3：触控适配、移动导航定位、巡检闭环与确认一致性（P1-7～P1-9、P2-1～P2-2）**
- [x] **阶段 4：前台全局搜索与 `GameCard` 右键 / `⋯` 快捷菜单（P1-1）**

---

## 变更日志

- **2026-12-27**：基于 `main` @ `839f005`（已合入 `feature/archive-source-support`）完成 `web/` 人机交互简便性专项双轨审查，结合用户对「一键安装至 Steam」的目标校准（终态为网页一键触发轻量本地助手自动下载 + 添加 Steam 启动项 + 设置艺术图）与优先推进阶段 1 的确认，落盘 [design.md](design.md) 与本进度文件，并更新 [docs/features/README.md](../README.md) 索引。
- **2026-12-27（阶段 1 完成）**：通过 `codex-worker`（`gpt-6.2-sol`，`thread_id: 01a2b618-ecf1-7be3-b617-0533c0239a3d`）完成阶段 1.1～1.5 全部 18 个白名单文件改动并提交（`4177b2e`）。验证结果：`cargo fmt --check`、`cargo clippy -D warnings`、`cargo test plugin`（81 项）及 `pnpm --dir web typecheck && pnpm --dir web build` 全部通过；`web-ui-verify` 运行 `archive-source.scenario.mjs`（6 张）及阶段 1 专项剧本（`default` 20 张 + `guest` 1 张）全部硬指标为 `0`，经 `read_file` 看图核验通过（注：既有 `ux-polish.scenario.mjs` 因 `mocks.mjs` 的 `languages` 夹具缺少 `de` 的历史差异失败，未改动无关文件）。
- **2026-12-27（阶段 2 完成）**：通过 `codex-worker`（`gpt-6.2-sol`，`thread_id: 01a2b627-934e-7431-8dd7-639804e67970`）完成阶段 2（P1-2～P1-6、P2-3）全部 9 个白名单文件改动并提交（`2fdcfe5`）。验证结果：`pnpm --dir web typecheck && pnpm --dir web build` 通过；`web-ui-verify` 运行 `archive-source.scenario.mjs`（6 张）、阶段 2 专项剧本（5 张）与 `overflow` 详情页标题截断（1 张）全部硬指标为 `0`，经 `read_file` 逐张核验通过。
- **2026-12-27（阶段 3 完成）**：通过 `codex-worker`（`gpt-6.2-sol`，`thread_id: 01a2b631-2ea6-7631-bee6-57d46967ed81`）完成阶段 3（P1-7～P1-9、P2-1～P2-2）全部 14 个白名单文件改动并提交（`6a04882`）。验证结果：`pnpm --dir web typecheck && pnpm --dir web build` 通过；`web-ui-verify` 运行 `archive-source.scenario.mjs`（6 张）、阶段 3 专项剧本（3 张）与 `empty` 空态（1 张）全部硬指标为 `0`，经 `read_file` 看图核验通过。
- **2026-12-27（阶段 4 完成并收官）**：通过 `codex-worker`（`gpt-6.2-sol`，`thread_id: 01a2b638-8f6c-74f0-b358-003484ac2815`）完成阶段 4（P1-1）全部 4 个白名单文件改动并提交（`8c41e8d`）。验证结果：`pnpm --dir web typecheck && pnpm --dir web build` 与 `cargo test --manifest-path core/Cargo.toml plugin`（81 项）均通过；`web-ui-verify` 运行阶段 4 专项（`default` 5 张 + `guest` 1 张）、`archive-source.scenario.mjs`（6 张）及全量核心路由矩阵（20 张，`dark/light` × `desktop/mobile`）共 32 张截图全部硬指标为 `0`，经 `read_file` 逐张核验通过。全阶段 1～4 均已完成实施与验收。
