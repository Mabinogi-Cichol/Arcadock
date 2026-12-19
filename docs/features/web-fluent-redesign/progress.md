# Web 前端 Fluent Design 2 视觉与动效重设计 — 施工记录

> 当前状态：**已完成实现与构建验证**（待浏览器视觉与交互验收）

## 阶段记录

### 2026-12-19 — 前端施工与质检（`codex-worker`）

- **执行方式**：通过 `codex-worker` 调度 `gpt-6.1-terra`（`thread_id: 01a28d7b-e2f0-7512-9398-5203228b33f4`）按 [design.md](design.md) 完成全部 `web/src/` 改造。
- **改动文件**：
  - 样式拆分与材质/动效实现：新增 `web/src/styles/{tokens,materials,motion}.css`，重写 `web/src/styles/fluent.css`，更新 `web/src/main.ts` 按序导入。
  - 图标与壳层组件：新增 `web/src/components/FluentIcon.vue`，改造 `App.vue`、`AppShell.vue`、`GameCard.vue`、`GameManageDrawer.vue`、`ToastHost.vue`。
  - 页面视图：改造 `LibraryView.vue`、`GameDetailView.vue`、`OpsView.vue`。
- **质检与精修**：
  - `git status --short` 与基线快照比对：100% 落在指定改动边界内，零越界修改，未触碰 `core/`、`package.json` 或业务/API 契约。
  - 抽查 `materials.css` 发现 Acrylic 双层 alpha 叠加过厚（等效 97%～99% 不透明）且伪元素覆盖在滚动容器自身上；已外科手术式精修 `tokens.css` 与 `materials.css`（调优 `acrylic-bg` + `luminosity` 比例并将明度压平层与微噪点平铺至 `background-image` 多层背景，彻底解决透光与滚动覆盖问题）。
- **验证命令与结果**：
  - `pnpm run typecheck`（Codex 沙盒内执行）：通过，0 错误。
  - `pnpm --dir web run build`（本地执行，精修前/后各一次）：均通过，产出 `web/dist/`（精修后 1s 内完成）。
- **缺陷修复（切换侧边栏游戏库海报墙闪烁）**：
  - 根因：`LibraryView.vue` 切换库时将整个海报墙卸载为骨架屏；`GameCard.vue` 默认 `loaded = false` 导致已缓存封面挂载时先闪透明再淡入。
  - 修复：仅首次加载（`!hasLoaded`）展示骨架屏，切换库时原地更新卡片（超过 `180ms` 才轻微降低透明度 `is-fetching`）；`GameCard.vue` 在 `onMounted` 及 URL 变更后检查 `img.complete && naturalWidth > 0`，命中缓存立即显示。
  - 验证：在 `web/` 运行 `pnpm run typecheck` 与 `pnpm run build` 均通过。
- **下一步**：启动本地服务进行浅色/深色主题、Acrylic 五层透光、Mica 失焦回退与动效手感的浏览器人工验收。

### 2026-12-19 — 准备与设计阶段

- **分支创建**：从 `main` 创建功能分支 `feature/web-fluent-redesign`。
- **参考 Skill 安装（项目级 `.agents/skills/`）**：
  - `emil-design-eng`（来自 `emilkowalski/skills`，仅安装该 skill，未安装 `apple-design`）
  - `fixing-motion-performance`（来自 `ibelick/skills`；原 `ibelick/ui-skills` 仓库已迁移至 `ibelick/skills`）
  - `impeccable`（来自 `pbakaus/impeccable`）
- **设计定稿**：
  - 结合微软 Fluent Design 2 材料手册（Materials、Acrylic、Mica）及上述三个 Skill 规范，完成 [design.md](design.md) 编写；
  - 明确了 Mica / Mica Alt / Layer / Acrylic / Smoke 分层边界、浅/深高级中性色令牌表、全站微交互与 GPU 合成动效护栏及模块化样式拆分方案。
- **设计深化（材质光学配方升级）**：
  - 根据用户补充反馈，进一步明确不仅要纠正材质分层，更要逼近 Fluent Design 2 官方的材质渲染效果；
  - 在 [design.md](design.md) 中补齐 **Acrylic 五层官方合成配方**（模糊+饱和度保真、`TintLuminosityOpacity` 明度压平层、色调覆盖+边缘内折射高光、静态微噪点消除色带、`FallbackColor` 回退）、**Mica / Mica Alt 多图层哑光质感与窗口失焦回退**（`focus`/`blur` 切换 `data-window-inactive`）、**Layer on Mica 与 Control Elevation Border 方向性立体光源描边**及 **WinUI 3 输入框底部 2px Accent 强调线**，并同步补强验收标准。
- **下一步**：等待用户审阅并确认升级后的 `design.md` 后，进入 `web/src/` 代码改造与验证阶段。
