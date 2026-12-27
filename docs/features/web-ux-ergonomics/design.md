# Web 人机交互简便性与反直觉摩擦专项优化（web-ux-ergonomics）

> 状态：**已完成**
> 分支：`feature/web-ux-ergonomics`
> 基准文档：[docs/positioning.md](../../positioning.md)
> 关联进度：[progress.md](progress.md)

---

## 1. 背景与目标

基于 `main` @ `839f005`（已合入 `feature/archive-source-support` 压缩包归档源支持）开展的 `web-ui-verify` 多模态截图与 `web/src/`、`core/src/api/` 状态机双轨审查显示，当前 Web 端存在若干影响核心动线的阻断性摩擦与反直觉交互：

1. **详情页核心入库能力对普通用户完全锁死，且存在语义失真的假按钮**（P0-1）；
2. **列表进入详情页返回后滚动位置 100% 丢失、筛选面板收起，且左上角返回按钮追加历史栈形成后退死循环**（P0-2）；
3. **全局右上角 `position: fixed` 悬浮头像/主题胶囊与控制台页头主操作按钮重叠，任务面板展开时 Toast 直接遮死主按钮**（P0-3）；
4. **新建普通用户默认产出“零游戏库权限”废号且无校验；禁用用户零确认断流；移动端用户卡片红色「删除」撑成通栏大按钮**（P0-4）；
5. **通用网络设置代理框明文显示当前地址却用 `type="password"` 置空并强制重输，阻断单独修改请求超时**（P0-5）；
6. 以及目录选择器、表单固定底栏与脏拦截、归档开关层级、多卷下载拦截提示、Steam Deck 混合输入悬停陷阱、移动顶栏激活项截断、巡检断头路、列表页快捷操作菜单等 P1/P2 问题。

### 核心产品目标锚定

- 网页端「一键安装至 Steam」的目标终态是由**轻量本地助手**一键完成“下载至本地 + 解压 + 添加 Steam 启动项 + 设置 Steam 艺术图”。
- 在本地助手（`arcadock://` 协议客户端）尚未独立立项落地前：
  - **保留「一键安装至 Steam」作为语义诚实的预告态入口锚点**（明确告知即将由轻量本地助手支持）；
  - **同时面向全体有权限用户公开只读「Steam 入库配置与封面」面板**，提供即用的启动参数一键复制与 5 类封面中文名直下兜底。

---

## 2. Jellyfin 功能对照与刻意差异点

参照 [docs/positioning.md](../../positioning.md)「7. Jellyfin 功能对照参考」：

| 功能域 | 对齐点（参照 Jellyfin） | 刻意差异点及理由 |
| --- | --- | --- |
| 详情页动作与入库信息 | 对齐 Jellyfin Item Detail 向所有授权用户公开媒体信息与下载动作，管理员元数据编辑收口至独立编辑抽屉。 | 面向 PC / Steam Deck 非 Steam 游戏侧载场景，保留「一键安装至 Steam」入口锚点（预告态）并直接提供只读启动路径 / Proton / `LaunchOptions` 一键复制与 5 类 Steam 艺术图中文名直下；管理抽屉剥离输入框下方重复的复制按钮，实现读写彻底分离。 |
| 列表浏览与详情返回 | 对齐 Jellyfin Web 从媒体墙进入详情页后返回时原位保留滚动位置、展开筛选面板且不污染浏览器历史栈。 | 通过 `<KeepAlive>` 缓存列表视图 + `onBeforeRouteLeave` / `onActivated` 精确恢复 `window.scrollY`，配合详情页优先 `router.back()` 消除 `history.length` 膨胀。 |
| 导航壳层与账户 / 主题入口 | 对齐 Jellyfin 控制台与主视图页头操作区清爽无遮挡的原则。 | 视觉沿用 **Fluent Design 2**：桌面端将主题与账户入口收口至左侧固定 `240px` 边栏底部（菜单向上弹出），移动端合入顶栏首行右侧（菜单向下右对齐弹出），并调整展开任务面板时的 Toast 避让位置。 |
| 本地用户权限与高危防呆 | 对齐 Jellyfin `Dashboard > Users` 新建用户默认勾选允许访问全部库（`Enable access to all libraries`），切换为指定库时校验非空。 | 增加初始密码明文显隐切换、禁用活跃用户二次确认提示吊销会话/中断下载风险，移动端操作区收敛为 `2 × 2` 等宽网格防止误触通栏红色删除按钮。 |
| 目录选择器、插件配置与卡片菜单（后续阶段） | 对齐 Jellyfin 目录浏览器路径回显与面包屑、`Dashboard > Plugins` 配置测试直觉以及 `Item ⋯` 列表页就地识别/编辑菜单。 | 结合 Arcadock 归档源与 Steam Deck 触屏特点，补齐 `@media (any-pointer: coarse)` 混合设备适配、多卷分卷已触发标记与直链复制。 |

---

## 3. 分阶段实施蓝图（阶段 1～阶段 4）

### 阶段 1（首轮优先实施）：P0 核心阻断、状态丢失与界面碰撞清零

#### 1.1 详情页一键安装预告态校准 + 公开只读 Steam 入库辅助面板 & 抽屉读写分离（P0-1）

- **`web/src/views/GameDetailView.vue`**：
  - 保留「一键安装至 Steam」按钮作为未来本地助手自动入库的入口锚点，补充清晰的预告态标识（轻量徽标或状态说明）。
  - 点击展开的提示文案更新为：“一键自动下载、添加 Steam 启动项与设置艺术图即将由轻量本地助手支持；当前可直接使用下方配置与封面手动入库。”
  - 新增面向**全体有权限用户（普通用户与管理员通用）**的只读「Steam 入库配置与封面」区块（当存在任意非空 `launch.exe` / `launch.working_dir` / `steam.proton.tool` / 计算出的 `LaunchOptions`，或存在任一已就绪的 `cover_p` / `cover_wide` / `hero` / `logo` / `icon` 艺术图时渲染）：
    - 一键复制非空字段：`启动程序路径`（当 `source_kind === 'archive'` 时补充提示“解压归档后按此相对路径添加非 Steam 游戏”）、`工作目录`、`推荐兼容层 (Proton)`、`启动选项 (LaunchOptions)`（复用 `buildLaunchOptions`）；
    - 按中文名称（`竖版海报` / `横版封面` / `顶部英雄图` / `透明徽标` / `图标`）提供已有艺术图的一键 `<a download>` 下载按钮。
- **`web/src/components/GameManageDrawer.vue`**：
  - 移除 `launch.exe`、`working_dir`、`Proton 工具` 输入框下方冗余的整行复制按钮（保留 `LaunchOptions 实时预览` 复制与底部高级路径复制），使管理抽屉回归纯粹的管理员编辑定位。

#### 1.2 列表返回滚动位置与展开态恢复 & 历史栈防死循环（P0-2）

- **`web/src/views/HomeView.vue`、`web/src/views/LibraryView.vue`、`web/src/App.vue`、`web/src/router.ts`**：
  - 为 `HomeView` 与 `LibraryView` 声明 `defineOptions({ name: 'HomeView' })` 与 `defineOptions({ name: 'LibraryView' })`。
  - 在 `App.vue` 的 `<AppShell>` 分支 `<RouterView>` 内启用 `<KeepAlive :include="['HomeView', 'LibraryView']">`（保持 `<Transition name="page-fade" mode="out-in">` 在外、`<KeepAlive>` 在内）。
  - **后台缓存路由保护**：`LibraryView.vue` 被缓存在后台期间（如位于 `/games/...` 或 `/console`），严禁因 `route.name` 不再是 `'library'` 而将 `libraryId` 误判为空串 `''` 触发 `load()` 重拉全量游戏、清空 `tagsExpanded`/`tagSearch` 或触发 slug 规范化 `router.replace`；仅在激活于列表路由且目标库确实切换（或 `catalog.revision` 变化）时刷新数据。
  - **精确滚动恢复**：在 `router.ts` 配置 `scrollBehavior`（新前进导航且无 hash 时滚至 `{ top: 0 }`）；在 `HomeView.vue` / `LibraryView.vue` 使用 `onBeforeRouteLeave` 记录离开时的 `fullPath` 与 `window.scrollY`，在 `onActivated`（等待 `nextTick` / 过渡挂载后）返回同一列表路径时精确恢复 `window.scrollTo({ top: savedY, behavior: 'instant' })`，`HomeView` 激活时同步调用 `updateAllScrollStates()`。
- **`web/src/views/GameDetailView.vue`**：
  - URL 规范化 `router.replace({ path, query, hash: route.hash, state: window.history.state })` 显式透传 `history.state`，防止抹除来源上下文。
  - 左上角 `.back-link` 保留 `<a>` 链接语义（支持中键新标签打开 `backTarget`）；左键普通点击时若 `window.history.state?.back` 是合法站内路径（以 `/` 开头且非 `/login`、`/setup`），优先调用 `router.back()` 避免历史栈膨胀；无站内前驱时回退 `router.push(backTarget)`。
  - 当 `history.state.back` 以 `/console` 开头时，`backLabel` 显示为「返回控制台」。

#### 1.3 账户与外观主题入口回迁侧栏底栏 / 移动顶栏 & Toast 避让修复（P0-3）

- **`web/src/components/AppShell.vue`**：
  - 移除 `<main>` 内 `position: fixed` 的 `.topbar-actions`，迁入 `<aside class="sidebar">` 底部的 `.nav-bottom` 容器：
    - 桌面端（`>=1024px`）：固定在左侧 `240px` 边栏底部（`margin-top: auto`），展示紧凑账户按钮（头像圆标 + 用户名单行省略 + 指示箭头）与主题切换图标按钮；下拉菜单**向上弹出**（`bottom: calc(100% + 8px)`），确保不超出边界。
    - 移动端（`<=1023px`）：位于顶部 `.sidebar` 第一行右侧（`grid-column: 2; grid-row: 1`），与左侧品牌同行对齐；下拉菜单**向下右对齐弹出**（`top: calc(100% + 8px); right: 0`），不超出 `390px` 屏幕。
- **`web/src/components/ToastHost.vue`**：
  - 移除 `body:has(.task-float-panel) .toasts { top: 76px; bottom: auto; }`，改为在展开后台任务面板时向左或向上合理避让，绝不遮挡控制台右上角主操作按钮。

#### 1.4 用户管理默认权限、空选库校验、禁用确认与移动端防误触（P0-4）

- **`web/src/components/ConfirmDialog.vue`**：
  - 新增可选 props `confirmText = '确认删除'` 与 `danger = true`（`danger` 为真用 `danger-button`，否则用 `primary`），保持既有调用方兼容。
- **`web/src/components/UserEditorDialog.vue`**：
  - 新建用户默认 `accessMode` 改为 `'all'`（允许访问全部游戏库）。
  - `submit()` 增加校验：`role === 'user' && accessMode === 'selected' && selectedLibraryIds.length === 0` 时报错拦截并提示用户至少勾选一个游戏库或切换为「全部游戏库」。
  - 初始密码框增加明文显示 / 隐藏切换按钮。
- **`web/src/components/console/ConsoleUsers.vue`**：
  - 点击「禁用」（`!user.disabled`）前弹出 `ConfirmDialog`（`confirm-text="确认禁用"`），提示禁用后无法登录且当前活跃会话将被立即吊销（中断正在进行的下载）；「启用」保持一键执行。
  - 移动端（`<=560px`）`.user-card-actions` 改为 `display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); width: 100%;`，消除红色「删除」独占第二行撑成通栏大按钮的误触风险。

#### 1.5 通用网络设置代理免重输即可修改请求超时（P0-5）

- **后端（`core/src/plugin/{settings.rs,registry.rs}`、`core/src/api/admin_plugins.rs`）**：
  - 新增可选字段更新请求 `UpdateNetworkSettingsRequest`（`#[serde(default, deny_unknown_fields)] pub struct UpdateNetworkSettingsRequest { pub proxy_url: Option<String>, pub request_timeout_secs: Option<u64> }`）：
    - `proxy_url: None` → 保留当前 `settings.network().proxy_url` 原值（含未脱敏凭据）；
    - `proxy_url: Some("")` → 清空代理；
    - `proxy_url: Some(url)` → 更新为新代理地址；
    - `request_timeout_secs: Some(secs)` → 更新超时；`None` → 保留当前超时；
    - 组装目标 `NetworkSettings` 后执行既有 `validate()`、更新 `transport` 并落库返回 `redacted()`。
  - 100% 兼容既有全量 `{"proxy_url": "...", "request_timeout_secs": 20}` 请求负载，并补充单元测试验证仅更新超时时不会丢失含认证凭据的原代理 URL。
- **前端与 Mock（`web/src/api/plugins.ts`、`web/verify/mocks.mjs`、`web/src/components/console/ConsoleNetworkSettings.vue`）**：
  - `updatePluginSettings` 负载类型扩展为 `{ proxy_url?: string; request_timeout_secs: number }`；`mocks.mjs` 支持 `body().proxy_url === undefined` 时保留原 `network.proxy_url`。
  - `ConsoleNetworkSettings.vue` 移除强制重输代理地址的阻断报错；留空且未勾选清空时不传 `proxy_url`（保持现有代理不变，仅保存超时）；输入框改为默认 `type="text"` 并附轻量显隐切换按钮，文案清晰说明“留空保存将保持当前代理不变；输入新地址可替换，或勾选清空代理”。

---

### 阶段 2（后续批次）：表单、弹窗与多卷分发顺手度（P1-2～P1-6、P2-3）

- **`DirPickerDialog`（P1-2）**：传入 `:initial-path` 定位当前已填目录；顶部补齐可点击分段面包屑 / 路径栏与当前目录即时过滤框；每个可读目录行右侧增加「选定」按钮免钻入大目录内部；关闭按钮统一为 `.icon-button`。
- **`LibraryEditorDialog` 与 `GameManageDrawer`（P1-3）**：改为三段式 Flex 布局（固定 Header + 独立滚动 Body + 固定 Sticky Footer）；将「扫描压缩包归档」开关上移至扫描模式紧下方；增加 `isDirty` 未保存 `Esc` / 遮罩拦截；编辑已有库仅修改刮削配置保存时提示或提供「保存并立即扫描补全」。
- **`GameScrapeDialog`（P1-4）**：`autofocus` 从右上角 `×` 移至搜索输入框并回填首次 `searchResult.query`；无 `warnings` 应用成功时自动关闭弹窗并弹 Toast，有 `warnings` 时将 `external_ids` 等内部字段名映射为可读中文。
- **多卷归档下载反馈（P1-5）**：在「下载全部分卷」后提示浏览器地址栏拦截放行指引；记录 `triggeredVolumes` 在分卷行显示「已触发 / 重新下载」状态标记；提供「复制全部分卷直链」。
- **`PluginDetailView` 测试连接（P1-6）**：存在未保存草稿时，点击「测试连接」自动先保存再测试（文案提示为「保存并测试连接」）。
- **弹窗滚动穿透与超长标题（P2-3）**：全局增加 `:root:has(dialog[open]) body { overflow: hidden; }` 与 `.modal-surface { overscroll-behavior: contain; }`；详情页超长标题应用 `-webkit-line-clamp: 3` + `:title="game.title"`；仅剩 1 个游戏库时保留禁用态「删除游戏库」并附 `title` 说明原因。

---

### 阶段 3（后续批次）：触控适配、移动导航定位、巡检闭环与确认一致性（P1-7～P1-9、P2-1～P2-2）

- **Steam Deck 混合输入触控适配（P1-7）**：用 `@media (any-pointer: coarse)` 替代单一 `@media (hover: none)`，确保首页库卡片 `⋯` 与有溢出时的货架翻页箭头在触屏 + 触控板混合设备上可见，并扩大 `.card-menu-trigger` / `.paths-toggle-btn` / 插件排序按钮点击热区至 `36～40px`。
- **移动端顶栏激活项自动定位（P1-8）**：`AppShell.vue` 监听 `route.fullPath` 并在 `nextTick` 对 `.library-nav a.selected` 执行 `scrollIntoView({ inline: 'center', block: 'nearest' })`。
- **巡检与异常恢复闭环（P1-9）**：`ConsoleOverview`「目录源异常」增加 `管理目录 →` 直开对应库编辑窗；`GameDetailView` 关闭抽屉时 `router.replace` 剥离 `?manage=1`；`GameScrapeDialog` 插件报错附带跳转 `/console?tab=plugins` 或 `/console/plugins/:id` 链接；`/all` 空态复用 `HomeView` 角色感知文案与 CTA。
- **危险操作确认一致性（P2-1）**：`GameManageDrawer` 预览图集删除与 `LibraryImageDialog` 恢复自动拼贴补充行内二次确认；`GameScrapeDialog` 在 `mode === 'replace_all'` 下禁用双击候选直接覆盖或增加确认拦截。
- **初始化衔接与后台轮询告警（P2-2）**：`/setup` 初始化成功且零库可写时直跳 `/console?tab=libraries&create=1`；`TaskFloatWidget` 折叠胶囊在 `tasks.taskError` 非空时显示警告色点或提示文案。

---

### 阶段 4（后续批次）：前台全局搜索与 `GameCard` 右键 / `⋯` 快捷菜单（P1-1）

- **`HomeView`**：页头补充全局搜索框（提交跳转 `/all?q=...`）。
- **`GameCard`**：海报 / 宽幅 / 列表三态补齐对标 Jellyfin 的 `⋯` 与桌面右键快捷操作菜单（普通用户支持直接下载；管理员支持就地呼出 `GameScrapeDialog` 与 `GameManageDrawer` 并局部更新列表项）。

---

## 4. 改动边界与架构约束

- 不升级 SQLite `SCHEMA_VERSION`（保持 `2`），不修改或写入只读游戏库源目录。
- 保持 `/api/v1/*` 向后兼容（阶段 1 的 `P0-5` 仅将 `PUT /api/v1/admin/plugins/settings` 请求字段改为可选，完全兼容全量 payload）。
- 本方案聚焦服务端内嵌 `web/` 与必要的最小契约微调；远期「一键安装至 Steam」轻量本地助手（`arcadock://` 协议客户端）按 [docs/positioning.md](../../positioning.md) 独立仓库与独立立项推进。

---

## 5. 验证与验收标准

1. **Rust `core/` 门禁**（涉及 `core/` 改动时）：
   - `cargo fmt --manifest-path core/Cargo.toml --all -- --check`
   - `cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings`
   - 新增与受影响单元测试通过（如 `PUT /api/v1/admin/plugins/settings` 仅更新超时不丢失原代理凭据）。
2. **前端静态与构建门禁**：
   - `pnpm --dir web typecheck && pnpm --dir web build`
3. **`web-ui-verify` 多模态截图门禁**：
   - 按各阶段覆盖范围跑 `default` / `guest` / `empty` / `overflow` 预设（`dark,light` × `desktop,mobile`）与临时动态交互剧本（验完立即清理临时剧本）。
   - 核实 `report.json` 全部硬指标为 `0`（`pageErrors` / `consoleErrors` / `failedRequests` / `horizontalOverflows`）。
   - 使用 `read_file` 逐张检视关键截图，并针对阶段 1 重点实测：
     - 侧栏底栏 / 移动顶栏账户与主题菜单展开不越界、控制台页头主按钮与 Toast 零遮挡；
     - 普通用户详情页可见只读「Steam 入库配置与封面」且「一键安装至 Steam」呈现诚实预告态；
     - 列表滚至中部进详情点返回后 `scrollY` 精确恢复且 `history.length` 不递增；
     - 新建用户默认勾选「全部游戏库」、移动端用户卡片 `2 × 2` 按钮布局、禁用弹出确认框；
     - 网络设置留空代理即可单独保存请求超时。
