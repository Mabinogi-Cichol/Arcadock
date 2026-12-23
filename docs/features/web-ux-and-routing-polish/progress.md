# Web 易用性、视觉打磨与可读路由改造 — 施工进度

> 当前状态：**已完成（P1～P5 全部完工并通过前后端与 `/web-ui-verify` 多模态验收）**
> 设计文档：[design.md](design.md)
> 特性分支：`feature/web-ux-and-routing-polish`

---

## 2026-12-23：全面排查与方案落盘

- **已完成**：
  - 完成 `web/src/`、`core/src/`、`plugins/` 的静态审查，定位用户指出的 6 项核心问题根因及 6 项衍生问题（E1～E6）。
  - 执行 `/web-ui-verify` 多模态实景截图体检（Playwright + 本机 Edge）：
    - `default` 预设 9 条路由 × 深浅双主题 × 桌面/移动共 36 张截图：`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`。
    - `overflow` 预设 3 条路由 × 深浅双主题 × 桌面/移动共 12 张截图：**检出 4 处严重横向溢出**（`/games/game-1` 桌面端 `scrollWidth: 6245px`、移动端 `4092px`）。
    - 看图额外定位搜索框 CSS 特异性双层内框、移动端详情按钮竖折、移动端控制台页头异常居中、插件空密钥清空按钮仍可点击等实景缺陷（V1～V3）。
  - 与用户对齐全部 3 项关键设计决策：
    1. URL 可读路由采用 **方案 A**（库 `/libraries/:slug`，游戏 `/games/:slug~:id`）；
    2. 双语言回退统一在 Steam/VNDB 生效，并新增**用户级个人设置界面（`/settings`）**，库级默认继承用户级设置；
    3. 合并为单一完整迭代方案并落盘。
  - 从 `main` 切出特性分支 `feature/web-ux-and-routing-polish`，清理临时目录 `web/web/`，落盘 `design.md`、`progress.md` 并更新 `docs/features/README.md` 索引。
- **待办里程碑**：
  - [x] **P1**：后端数据模型与 API（SQLite v2 迁移、用户偏好与语言继承、插件双语言回退、库 Slug、异步 `rescan`）
  - [x] **P2**：前端个人设置页（`/settings`）、双语言标准 `<select>` 与可读 Slug 路由重构
  - [x] **P3**：异步扫描弹窗自动关闭、全局任务轮询、Banner 进度条、悬浮进度胶囊、控制台 Jellyfin 圆形角标进度与标签折叠筛选
  - [x] **P4**：Fluent 控件统一（Toggle Switch / `<select>` / 弹窗规范）、视觉与响应式缺陷修复（搜索框、6245px 溢出、移动端布局等）及 `/web-ui-verify` 全量回归验收
  - [x] **P5**：系统设置收口至控制台侧页签（`/console?tab=settings`）、精简个人偏好为外观主题并移除独立 `/settings` 页面

---

## 2026-12-23：P1 后端数据模型与 API 完工

- **Codex 会话**：`gpt-6.2-sol` / `thread_id: 01a29eda-564c-7342-8339-4cde1af99809`
- **已完成**（12 个文件，均在 `core/src/` 与 `plugins/{steam,vndb}/main.lua` 边界内）：
  - `db.rs`、`auth.rs`：SQLite `SCHEMA_VERSION` 升至 2，幂等迁移存量 v1 库（`users.preferences_json`、`libraries.slug` 及唯一索引），新增 `UserPreferences` 持久化与管理员偏好查询。
  - `config.rs`、`catalog.rs`、`main.rs`：统一标准语言码归一化（兼容 `schinese`/`tchinese`/`english`/`japanese`/`koreana`），支持可继承双语言配置（库级 → 当前用户 → 首个启用管理员 → 系统兜底），实现库可读 `slug` 生成、校验与冲突后缀处理。
  - `api.rs`、`plugin/jobs.rs`：新增 `PUT /api/v1/auth/preferences` 并在 auth 响应返回 `preferences`；单库查询与管理路由兼容 `slug` 与旧 `id`；`POST /api/v1/admin/libraries/{id}/rescan` 异步化立即返回 `202 Accepted`，同库并发重复触发返回 `409 Conflict`，库详情暴露 `scanning` 状态。
  - `plugin/mod.rs`、`plugin/runtime.rs`、`plugin/writer.rs`、`plugins/steam/main.lua`、`plugins/vndb/main.lua`：`PluginContext` 保留 `language` 向后兼容并新增 `fallback_language`、`languages`；Steam 缺失字段按需补发第二语言请求补齐，VNDB 按 `ctx.languages` 顺序选标题。
- **验证结果**：
  - `cargo fmt --all -- --check`：通过
  - `cargo clippy --all-targets -- -D warnings`：通过
  - `cargo test`：**156 项通过，0 失败**
  - 本机 HTTP 冒烟验证：偏好保存与重启恢复、按 `id` / `slug` 查询同一库、`rescan` 返回 `202` 与后台扫描落库重启可读均通过。
- **前端联动待接续（P2/P3）**：`LibraryEditorDialog` 仍对可空 `language` 直接调用 `.trim()`，扫描弹窗仍按旧同步响应解析，将分别在 P2 与 P3 阶段完成适配。

---

## 2026-12-23：P2 前端个人设置页、双语言 `<select>` 与可读 Slug 路由完工

- **Codex 会话**：`gpt-6.2-sol` / `thread_id: 01a29ee9-9bd0-7bd1-89b5-b8e9218467f3`
- **已完成**（14 个文件：11 改 + 3 新增，均在授权边界内）：
  - `web/src/api.ts`、`web/src/state/auth.ts`、`web/src/utils/theme.ts`：接入 `PUT /api/v1/auth/preferences`，同步 `slug`、`scanning` 与可空双语言类型，登录或恢复会话时自动应用用户主题。
  - `web/src/views/SettingsView.vue`（新建）、`web/src/router.ts`、`web/src/components/AppShell.vue`：新增需登录的 `/settings` 页面与头像下拉菜单入口，支持三种主题实时预览持久化及五种标准语言（回退可禁用且不与首选重复）。
  - `web/src/components/LibraryEditorDialog.vue`、`web/src/utils/language.ts`（新建）：移除 `<input list>` / `<datalist>`，改用标准 `<select>` 并动态展示用户继承语言，区分 `null` 继承与 `""` 禁用回退，新增 `slug` 查看/编辑项并修复可空 `language.trim()` 问题。
  - `web/src/utils/slug.ts`（新建）、`web/src/views/HomeView.vue`、`web/src/views/LibraryView.vue`、`web/src/components/GameCard.vue`、`web/src/views/GameDetailView.vue`、`web/src/views/ConsoleView.vue`：统一生成 `/libraries/:slug` 与 `/games/:slug~:id` 规范链接，旧 `id` 与过期 `slug` 自动 `router.replace`，返回上下文迁至 `history.state`，移除控制台库卡片摘要行 `lib_xxx` 前缀。
- **验证结果**：
  - `pnpm --dir web typecheck`：通过（Codex 沙箱与本地均通过）
  - `pnpm --dir web build`：本地通过（Codex 沙箱内 `esbuild spawn EPERM` 受限，已在本地补跑通过，1.69s）
  - Codex Node 进程内模拟验证：覆盖登录拦截、偏好保存、主题预览撤回、库别名与双语言载荷、旧链接规范化与返回上下文。

---

## 2026-12-23：P3 全局进度体系、控制台圆形角标与标签折叠筛选完工

- **Codex 会话**：`gpt-6.2-sol` / `thread_id: 01a29ef1-d2fa-7b20-89a9-df5c8fb6be05`
- **已完成**（12 个文件：9 改 + 3 新增，均在授权边界内）：
  - `web/src/api.ts`、`web/src/state/catalog.ts`：适配 `202 Accepted` 异步扫描响应；将管理员 `scrapeJobs`、扫描状态感知、取消任务与 2 秒自动轮询（空闲 0 请求、活跃转完成自动 `refreshCatalog()`）提升至全局 `catalog.ts`。
  - `web/src/components/LibraryScrapeDialog.vue`、`web/src/views/HomeView.vue`：提交成功即自动关闭弹窗并弹出 Toast 提示，移除跳转复选框，统一主页/游戏库/控制台三处扫描入口。
  - `web/src/components/ProgressRing.vue`（新建）、`web/src/components/TaskFloatWidget.vue`（新建）、`web/src/components/AppShell.vue`：挂载全站右下角悬浮进度胶囊（活跃浮现、点击展开亚克力浮层、全部结束后保持 5 秒完成提示态）。
  - `web/src/views/ConsoleView.vue`、`web/src/components/LibraryJobDialog.vue`（新建）、`web/src/styles/fluent.css`：移除控制台卡片底部大块 `.library-scrape-status` 与重复按钮（收口至 `⋯` 菜单），封面右下角叠加 44×44px 圆形进度角标，点击圆环或菜单弹出独立刮削明细弹窗。
  - `web/src/views/LibraryView.vue`、`web/src/views/GameDetailView.vue`：Banner 底部内嵌扫描/刮削进度条；库标签按命中降序默认展示前 10 个（选中置顶、展开 > 20 显示迷你筛选框）；`tag`/`meta`/`q`/`category` 统一 `router.replace` 同步 URL；详情页标签默认展示 8 个支持 `+N` 展开收起。
- **验证结果**：
  - `pnpm --dir web typecheck`：通过（Codex 沙箱与本地均通过）
  - `pnpm --dir web build`：本地通过（Codex 沙箱内 `esbuild spawn EPERM` 受限，已在本地补跑通过，1.74s）
  - Codex 内联 Node 验证：9 个 Vue 组件编译通过，模拟覆盖 `202` 自动关闭与 Toast、空闲停轮询、5 秒完成态、标签折叠与筛选持久化。

---

## 2026-12-23：P4 Fluent 控件统一、视觉缺陷修复与全量 UI 验收完工

- **Codex 会话**：`gpt-6.1-terra` / `thread_id: 01a29efc-4543-76f2-9285-c488389d3f35`
- **已完成**（10 个文件：9 改 + 1 新增，均在授权边界内）：
  - `web/src/styles/fluent.css`：为 `.detail-copy h1` / `.metadata` / `.card-title` 添加 `overflow-wrap: anywhere` 与 `min-width: 0` 清零横向溢出；使用 `:where(...)` 降低全局表单默认特异性消除搜索框双层内框；补齐 Fluent 2 Toggle Switch、统一 `<select>` 自定义箭头与 `color-scheme`；修复移动端详情按钮竖折、`.console-heading` 对齐、双排导航间距与右侧渐隐、控制台侧栏间距、`.topbar-actions` 亚克力衬底；看图复验后追加 `body:has(.task-float-panel) .toasts { top: 76px; bottom: auto; }` 避让展开态悬浮进度面板。
  - `web/src/components/{LibraryEditorDialog,LibraryImageDialog,LibraryScrapeDialog,LibraryJobDialog}.vue`：统一支持 `Esc` 键与点击遮罩关闭（`busy` 状态拦截）。
  - `web/src/views/GameDetailView.vue`、`web/src/views/PluginDetailView.vue`：「一键安装至 Steam」降权为置灰敬请期待按钮；插件「清空」按钮按 `secretConfigured(field.key)` 控制显示/启用。
  - `web/verify/{mocks.mjs,run.mjs,ux-polish.scenario.mjs}`：更新偏好设置、可读路由、`202 Accepted` 异步扫描夹具与交互验收剧本；本地补齐 `mocks.mjs` 中 `findLibrary` 兼容按 `slug` 查找。
- **验证结果**：
  - `pnpm --dir web typecheck` 与 `pnpm --dir web build`：均通过（1.64s）
  - `/web-ui-verify`（Playwright + 本机 Edge）4 套共 **64 张截图全部 0 报错**：
    - `default`（24 张，含 `/settings`、`/libraries/indie`、`/games/潮汐观测站~game-1`、`/console`）：`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`
    - `overflow`（12 张）：`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`（原有 4 处 6245px / 4092px 横向溢出彻底清零）
    - `empty`（16 张）：`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`
    - `ux-polish.scenario.mjs`（12 张）：`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`
  - `read_file` 看图复验：确认原右下角 Toast 与展开态悬浮进度面板重叠已修复（Toast 自动避让至右上角），深浅双主题与桌面/移动视口均无异常。

---

## 2026-12-24：方案修订（系统设置归口控制台侧页签）

- **修订原因**：初版将默认首选/回退元数据语言与外观主题一并归入用户级 `/settings` 与 `users.preferences_json`，导致全服共享的刮削默认语言错位到个人偏好下（普通用户不可刮削且无独立元数据）。
- **核心改动点（对应新增 P5 里程碑）**：
  - 后端新增基于 `app_meta` 表 `system_settings` 键的全局 `SystemSettings` 与 `GET/PUT /api/v1/admin/settings`（首次自动从首个主管理员历史 `users.preferences_json` 平滑迁移）；`ScraperConfig` 语言继承简化为“库级 → 系统设置 → 系统兜底”；`UserPreferences` 精简为仅保留 `theme`（反序列化兼容忽略旧语言字段）。
  - 前端控制台侧栏新增「系统设置」页签（`/console?tab=settings`）承载全局默认双语言；移除独立 `/settings` 路由与 `SettingsView.vue`；顶栏主题按钮升级为三态下拉菜单（跟随系统 / 深色 / 浅色）并持久化，头像下拉菜单不重复放置主题切换；库编辑弹窗改为读取系统设置。
- **Codex 会话**：`gpt-6.2-sol` / `thread_id: 01a2a3ab-3bb5-79f3-b66c-13e8499fc742`
- **已完成**（15 个文件：14 改 + 1 删，均在授权边界内）：
  - `core/src/{db,auth,config,api}.rs`：在 SQLite 既有 `app_meta` 表的 `system_settings` 键新增全局 `SystemSettings` 持久化（首次自动从首个启用主管理员历史 `users.preferences_json` 平滑迁移）；新增需管理员鉴权的 `GET/PUT /api/v1/admin/settings`；`UserPreferences` 与 `PUT /api/v1/auth/preferences` 精简为仅保留 `theme`（反序列化兼容忽略旧语言字段）；`ScraperConfig` 语言继承简化为“库级 → 系统设置 → 系统兜底”；补充权限、校验、迁移与继承优先级测试。
  - `web/src/api.ts`、`web/src/router.ts`、`web/src/utils/theme.ts`、`web/src/views/SettingsView.vue`（删除）：接入系统设置 API，移除独立 `/settings` 路由与页面。
  - `web/src/components/AppShell.vue`、`web/src/views/ConsoleView.vue`、`web/src/components/LibraryEditorDialog.vue`、`web/src/styles/fluent.css`：控制台侧栏新增「系统设置」页签（`/console?tab=settings`）承载全局默认双语言；头像下拉菜单内嵌三态外观主题切换并与顶栏明暗快捷切换同步持久化；库编辑弹窗改为读取服务端系统设置。
  - `web/verify/{mocks,run,ux-polish.scenario}.mjs`：同步系统设置与精简主题 Mock，将 `/settings` 替换为 `/console?tab=settings` 与头像菜单主题切换剧本。
- **验证结果**：
  - `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`：通过
  - `cargo test --quiet`：**159 项通过，0 失败**
  - `pnpm --dir web typecheck` 与 `pnpm --dir web build`（本地补跑，1.95s）：均通过
  - `/web-ui-verify`（Playwright + 本机 Edge）：
    - `default` 预设（24 张，含 `/console?tab=settings`）：`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`
    - `ux-polish.scenario.mjs`（28 张，含系统设置保存、头像菜单主题切换、库编辑双语言下拉）：`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`
  - `read_file` 看图抽检：桌面/移动端深浅双主题「系统设置」页签、头像菜单三态主题按钮与库编辑「默认（跟随系统设置：日语）」下拉均正常无异常。

---

## 2026-12-24：体验细化（侧栏优先级、20 语种元数据支持与任务弹窗分区）

- **改动内容**：
  1. **控制台侧栏与网络设置收口**：`AppShell.vue` 将「系统设置」提前至「系统概览」之后（第 2 位）；`ConsoleView.vue` 将「通用网络设置」内联收纳至系统设置页（独立卡片），插件页头部保留跳转至系统设置的快捷入口并移除原弹窗。
  2. **元数据语言扩展至 20 种常见游戏语种**：前后端与插件统一对齐 BCP-47 语种表（中繁英日韩 + 德/法/西/拉美西/俄/巴西葡/葡/意/波/土/荷/乌/泰/越/印尼）：
     - `core/src/config.rs` 扩展 `normalize_language` 与单测（含 `zh-cn`/`zh-tw`/`zh-hk`/`korean` 等别名）；
     - `web/src/utils/language.ts` 同步扩展 `metadataLanguages`；
     - `plugins/steam/main.lua` 补全 `store_languages` 全 20 语种映射；
     - `plugins/vndb/main.lua` 将 `title.lang` 比较改为大小写不敏感以兼容 `pt-br` 等小写地区码。
  3. **任务进度与历史记录弹窗分区重构**：`LibraryJobDialog.vue` 标题改为「任务进度与记录」，拆分为独立的「当前进行中」与「上次刮削记录」两个区块；历史已完成/已取消/失败任务不再渲染满格进度条，扫描进行中时历史明细默认折叠并支持一键展开/收起；`fluent.css` 补充 Fluent 2 分区样式。
  4. **验收剧本更新**：`web/verify/ux-polish.scenario.mjs` 增加侧栏顺序、新增语种、内联网络设置以及「扫描中 + 历史记录」折叠/展开双态校验。
- **验证结果**：
  - `cargo fmt --manifest-path core/Cargo.toml --all -- --check`、`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings`：通过
  - `cargo test --manifest-path core/Cargo.toml config::tests`：**15 项通过，0 失败**（含 20 语种标准码及别名校验）
  - `pnpm --dir web typecheck` 与 `pnpm --dir web build`：均通过（2.02s）
  - `/web-ui-verify`（Playwright + 本机 Edge）：
    - `default` 预设（`/console?tab=settings`、`/console?tab=plugins`、`/console?tab=libraries`，12 张）：`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`
    - `ux-polish.scenario.mjs`（18 张，含侧栏第 2 位断言、新增语种与内联网络设置、任务弹窗「当前进行中」与「上次刮削记录」折叠/展开双态）：`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`
  - `read_file` 看图自检：发现并修复 `.library-job-section` 与 `.library-job-status-pill.is-running` 误用未定义/错位 CSS 变量导致深浅主题边框与徽标对比度不足的问题，改用 `tokens.css` 真实变量后复验通过。
- **系统设置页 Fluent 2 设置行布局优化**：
  - 按 Windows 11 / Fluent 2 设置行规范重构 `ConsoleView.vue` 的 `tab === 'settings'` 视图与 `fluent.css` 样式：撑宽至 `max-width: 960px`，外置分组标题与说明，卡片内采用「左文（名称 + 说明）右控（克制宽度控件）」行布局与细分割线，底部操作条右对齐保存按钮，移动端自动折为上下堆叠。
  - 验证：`pnpm --dir web typecheck && pnpm --dir web build` 通过（`2.02s`）；Playwright 默认路由（4 张，`dark,light` × `desktop,mobile`）与 `ux-polish.scenario.mjs`（9 张，`dark` × `desktop`）均为 `pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`，看图确认桌面与移动端排版、对比度与间距均正常。
