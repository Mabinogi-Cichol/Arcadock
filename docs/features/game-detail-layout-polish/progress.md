# 游戏详情页排版与信息架构优化进度

> 状态：**已完成**
> 分支：`feature/game-detail-layout-polish`
> 设计文档：[design.md](design.md)

## 2026-12-28

- 基于用户对游戏详情页宽屏截图的 4 项排版与信息架构反馈完成诊断，并确认方案组合：
  1. 「Steam 入库配置与封面」从正文移除，PC 游戏收进「一键安装至 Steam」弹窗，ROM 游戏在右栏信息卡提供封面下载轻入口；
  2. 「包含内容」单本体游戏直接隐藏，多组件/分卷归档/多碟 ROM 集中收口到顶部下载按钮旁的下拉面板；
  3. 详情页主体取消 `max-width: 1000px` 限制，升级为全宽自适应图集 + 宽屏双栏（左简介主栏、右信息卡片，无简介时信息卡全宽多列）。
- 已从 `main` 创建功能分支 `feature/game-detail-layout-polish`。
- 通过 `codex-worker`（`gpt-6.1-terra`，会话 `01a2bc85-3ca3-7e32-b8d9-d4a2a6cc1b41`）完成代码施工：
  - 修改 [GameDetailView.vue](../../../web/src/views/GameDetailView.vue)：移除常驻 Steam 与包含内容区块，新增 Steam/艺术图弹窗与分项下载下拉面板（复用 `useContextMenu`），升级 `.detail-body` 全宽图集与宽屏双栏/无简介多列自适应信息卡片；
  - 新建 [game-detail-layout.scenario.mjs](../../../web/verify/game-detail-layout.scenario.mjs)：覆盖单本体 PC、Steam 弹窗、分卷归档下拉面板、ROM 艺术图弹窗与无简介边界态；
  - 最小化适配 [archive-source.scenario.mjs](../../../web/verify/archive-source.scenario.mjs) 与 [rom-hosting.scenario.mjs](../../../web/verify/rom-hosting.scenario.mjs) 选择器。
- **验证与自愈**：
  - `pnpm --dir web typecheck && pnpm --dir web build`：通过（`vite build` 1.52s）。
  - `pnpm --dir web verify:ui -- --mode mock --preset default --themes "dark,light" --viewports "desktop,mobile" --scenario ./verify/game-detail-layout.scenario.mjs`：首次运行 4 项硬指标全为 `0`，看图自检发现移动端 `.download-panel` 使用半透明 `--card-fill` 导致透出下方预览图集且触发按钮未对齐；已改为不透明 `--acrylic-fallback`、提升 `z-index` 至 `15` 并补齐 `<= 560px` 下拉按钮撑满对齐，重跑验收后硬指标（`totalShots: 20`、`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`）与深/浅色桌面及移动端截图复检全部通过（报告：`web/.verify-output/2026-12-28T12-06-36-654Z/report.json`）。
- 已更新 [docs/features/README.md](../README.md) 索引状态为 `已完成`。
