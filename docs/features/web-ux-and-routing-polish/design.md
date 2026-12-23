# Web 易用性、视觉打磨与可读路由改造

> 状态：已完成（P1～P5 全部完工并通过前后端与 `/web-ui-verify` 多模态验收）
> 分支：`feature/web-ux-and-routing-polish`
> 基准文档：[docs/positioning.md](../../positioning.md)

---

## 1. 背景与目标

基于对 `web/src/`、`core/src/`、`plugins/` 的全面静态审查，以及 `/web-ui-verify`（Playwright + 本机 Edge）多模态实景截图体检（`default` 预设 9 条路由 × 明暗双主题 × 桌面/移动共 36 张截图 + `overflow` 边界预设 3 条路由共 12 张截图），当前 Web 端在易用性、视觉一致性与可读性上存在多项明确短板：

- 实测 `default` 预设 36 张截图硬指标均为 0 报错（`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`）；
- 实测 `overflow` 预设 12 张截图中**检出 4 处严重横向溢出硬指标失败**（游戏详情页超长无空格标题将视口从 `1440px` 撑宽至 `6245px`，移动端从 `390px` 撑宽至 `4092px`）；
- 同时存在标签无法折叠、内部 ID 暴露在 URL、语言下拉框样式割裂、缺乏第二语言（Fallback）与用户级设置、扫描弹窗阻塞等待不关闭、控制台刮削面板撑毁卡片布局等问题。

本迭代目标是系统性地完成一次 **UX 易用性、Fluent Design 2 视觉一致性与人类可读路由** 打磨，在不破坏文件系统 SSOT、SQLite 混合架构与已有接口兼容性的前提下，全面对齐 Jellyfin 的成熟交互体验。

---

## 2. Jellyfin 对照与刻意差异点

参照 [docs/positioning.md](../../positioning.md)「7. Jellyfin 功能对照参考」：

| 功能域 | 对齐点（参照 Jellyfin） | 刻意差异点及理由 |
| --- | --- | --- |
| 控制台游戏库卡片墙 | 卡片保持等高清爽；刮削/扫描进度以**封面角落圆形进度环 + 百分比**叠加呈现，明细按需弹窗查看，绝不撑开卡片高度。 | 视觉采用 **Fluent Design 2**（浅/深双主题、Mica/Acrylic），不照搬 Jellyfin 皮肤。 |
| 扫描与刮削反馈 | 点击「开始扫描」后立即转入后台执行并**自动关闭弹窗**，无需停留在模态框内等待或跳转页面。 | 除控制台卡片角标外，在**游戏库顶部 Banner 内嵌进度条**并在全站右下角提供**轻量悬浮进度胶囊（悬浮球）**，方便单页应用内跨页面实时观测或取消任务。 |
| 系统设置与个人偏好 | 参照 Jellyfin 将全服默认元数据语言、回退语言等服务端配置归口至管理员控制台侧页签「系统设置」（`/console?tab=settings`），库级配置默认继承服务端系统设置；个人偏好（外观主题）归口右上角头像菜单按用户独立保存。 | 保留库级语言覆盖能力（支持多语种混合收藏）；由于当前按用户隔离的偏好仅有外观主题一项，不保留仅含单个下拉框的独立 `/settings` 页面，直接收口至顶栏主题按钮三态下拉菜单（跟随系统 / 深色 / 浅色），头像菜单不重复放置，后续扩展更多个人偏好时再独立成页。 |
| URL 路由可读性 | 告别纯随机十六进制内部 ID，让链接具备人类可读性。 | 采用 **方案 A（可读 Slug + 稳定标识）**：游戏库 `/libraries/:slug`（兼容旧 `id` 重定向），游戏详情 `/games/:slug~:id`。既保证 URL 可读，又从根因杜绝同名游戏多实例冲突，且游戏改名后旧链接永不失效。 |
| 单库浏览筛选 | 工具栏紧凑简洁，高频筛选可见、低频项折叠，筛选状态同步至 URL。 | 不引入复杂多维查询构建器，坚持克制轻量。 |

---

## 3. 问题清单与根因总览

### 3.1 用户反馈的 6 项核心问题

| 编号 | 问题现象 | 代码位置 | 根因 |
| --- | --- | --- | --- |
| **#1** | 进入游戏库后标签平铺无法折叠，挤占内容 | `web/src/views/LibraryView.vue`、`GameDetailView.vue` | `.chip` 标签无上限 `flex-wrap: wrap` 平铺；`overflow` 预设移动端仅 24 个标签就占满 9 行，把封面墙挤出首屏。 |
| **#2** | Web 链接以数据库/哈希内部 ID 路由，人类不可阅读 | `web/src/router.ts`、`core/src/api.rs`、`core/src/catalog.rs`、`GameCard.vue` | 库默认生成 `lib_<12位hex>`，详情页以 16 位 SHA-256 `item_id` 路由，并附带 `?fromLibrary=lib_...` 脏参数。 |
| **#3** | 元数据语言下拉框样式与其他控件不一致 | `web/src/components/LibraryEditorDialog.vue` | 全站下拉框均为 `<select>`，唯独元数据语言使用了 `<input list>` + `<datalist>`，弹出样式不受主题控制且显示原始代码。 |
| **#4** | 元数据语言缺少第二语言（Fallback），且缺少用户级设置 | `core/src/config.rs`、`core/src/plugin/runtime.rs`、`plugins/steam/main.lua`、`plugins/vndb/main.lua` | 配置与 `PluginContext` 仅含单一 `language`；VNDB 甚至忽略库级语言读取私有 `title_lang`；`users` 表无偏好设置字段。 |
| **#5** | 扫描游戏库弹窗点击后不自动关闭，缺少直观进度展示 | `web/src/components/LibraryScrapeDialog.vue`、`core/src/api.rs`、`web/src/state/catalog.ts` | 后端 `POST /admin/libraries/{id}/rescan` 同步阻塞等待扫描完成；刮削任务轮询写死在 `ConsoleView.vue`，全局不感知。 |
| **#6** | 控制台游戏库管理刮削进度大块内联，严重破坏卡片布局 | `web/src/views/ConsoleView.vue` | `.library-scrape-status` 常驻卡片内部（含标题、时间、`<progress>`、统计与 `<details>`），完成后不隐藏，拉高单张卡片导致网格错位。 |

### 3.2 静态审查与 `/web-ui-verify` 实景发现的 9 项衍生缺陷

| 编号 | 问题现象 | 证据 / 位置 | 根因 |
| --- | --- | --- | --- |
| **E1** | 弹窗体系分裂、关闭体验不一致 | `LibraryEditorDialog.vue`、`LibraryImageDialog.vue`、`LibraryScrapeDialog.vue` | 原生 `<dialog>` 与自定义 `.modal-overlay` 混用；`LibraryEditorDialog` 不响应 `Esc` 与遮罩点击关闭。 |
| **E2** | Fluent Toggle Switch 失真，原生复选框冒充开关 | `ConsoleView.vue`、`PluginDetailView.vue`、`LibraryEditorDialog.vue` | 多处 `<input type="checkbox" role="switch">` 缺失开关样式，实景渲染为系统默认蓝框复选框。 |
| **E3** | 多入口扫描交互割裂 | `HomeView.vue`、`LibraryView.vue`、`ConsoleView.vue` | 主页点“扫描此库”静默直接扫描，游戏库页与控制台则弹模式选择框。 |
| **E4** | 浏览筛选状态刷新或返回即丢失 | `LibraryView.vue` | 仅 `category` 同步到 URL query，`search`、`tag`、`metaFilter` 仅存于内存 `ref`。 |
| **E5** | 右上角 `.topbar-actions` 避让脆弱 | `AppShell.vue`、`fluent.css` | 仅 `.page-heading` 硬编码 `padding-right: 112px`，单库 Banner 与窄屏下存在重叠风险。 |
| **E6** | 未实现占位按钮权重过高 & 内部 ID 噪音 | `GameDetailView.vue`、`ConsoleView.vue` | “一键安装至 Steam”未实现却与主下载按钮并排；控制台库卡片将 `lib_xxx` 置于摘要首位。 |
| **V1** | **游戏详情页超长标题导致 6245px 严重横向溢出（4/4 失败）** | `overflow` 预设 `/games/game-1` | `.detail-copy h1`、`.metadata` 缺 `overflow-wrap: anywhere`；卡片 `.card-title` 无空格长标题右缘硬裁切。 |
| **V2** | **搜索框嵌套双层色块/内框（浅色主题尤为明显）** | `fluent.css` `.search input` | 全局 `input:not([type=checkbox]):not([type=radio])` 特异性 `(0,2,1)` 高于 `.search input` 的 `(0,1,1)`，强行套入内边框与背景色。 |
| **V3** | **移动端详情按钮竖折变形 & 控制台页头异常居中 & 插件空密钥清空高亮** | `fluent.css`、`PluginDetailView.vue` | 移动端 `.actions .button { flex: 1 }` 挤压导致竖折 2～3 行；`.console-heading { align-items: center }` 覆盖移动端左对齐；空密钥时“清空”仍可点击。 |

---

## 4. 详细技术方案

### 模块 A：控制台系统设置（双语言回退继承）与个人外观偏好

> 说明：本节在 P1/P2 初版方案（用户级 `/settings` 同时承载外观主题与元数据语言）的基础上完成职责收口修订（对应 P5 阶段）：默认元数据语言属于全服共享的刮削配置，收口至管理员控制台侧页签；个人偏好仅保留按用户隔离的外观主题。

1. **标准语言码统一与兼容映射**
   - 统一采用 BCP 47 风格标准语言码：`zh-Hans`（简体中文）、`zh-Hant`（繁体中文）、`en`（英语）、`ja`（日语）、`ko`（韩语）。
   - 后端提供统一的归一化函数，自动兼容历史配置值（`schinese` → `zh-Hans`、`tchinese` → `zh-Hant`、`english` → `en`、`japanese` → `ja`、`koreana` → `ko`）。

2. **服务端系统设置存储（`SystemSettings`）**
   - 持久化于 SQLite 既有 `app_meta` 表的 `system_settings` 键（JSON：`{"metadata_language":"zh-Hans","metadata_fallback_language":"en"}`），无需新增表或再次升级 Schema 版本。
   - 首次读取或启动时若 `app_meta` 尚无 `system_settings`，自动从首个主管理员历史 `users.preferences_json` 中的语言字段平滑迁移，确保已有用户配置不丢失。

3. **管理员系统设置 API**
   - 新增 `GET /api/v1/admin/settings`（需管理员鉴权）：返回 `{ metadata_language, metadata_fallback_language }`。
   - 新增 `PUT /api/v1/admin/settings`（需管理员鉴权）：校验并归一化语言码（`metadata_fallback_language` 允许 `""` 表示禁用回退，且与首选相同时归一化为 `""`），持久化后返回更新结果。

4. **用户偏好模型与 API（`users.preferences_json`）**
   - `UserPreferences` 精简为仅保留真正按用户生效的 `theme`（`"system" | "dark" | "light"`），反序列化兼容忽略历史 JSON 中残留的旧语言字段（避免老数据反序列化失败）。
   - `GET /api/v1/auth/status`、`GET /api/v1/auth/me` 及管理员用户列表中 `user` 对象返回精简后的 `preferences`。
   - `PUT /api/v1/auth/preferences`（需登录）仅校验并持久化 `theme`，返回 `{ user }`。

5. **库级语言继承规则（`ScraperConfig`）**
   - `core/src/config.rs` 中 `ScraperConfig` 保持：
     - `language: Option<String>`（`None` 或省略表示继承服务端系统设置首选语言）；
     - `fallback_language: Option<String>`（`None` 或省略表示继承服务端系统设置第二语言；`Some("")` 表示显式禁用回退）。
   - **运行时解析优先级**（简化为清晰的两级 + 兜底，彻底解耦操作者身份）：
     1. 库级显式配置（`Some(val)`）
     2. 服务端全局系统设置（`SystemSettings`）
     3. 最终兜底：首选 `zh-Hans`，第二语言 `en`（若与首选相同则不重复回退）。

6. **插件契约与内置插件适配**
   - `core/src/plugin/runtime.rs` 中 `PluginContext` 保持 `language: String`（向后兼容旧插件，值为解析后的首选语言，如 Steam Store 自动映射为 `schinese` 或由插件映射表转换），同时新增：
     - `fallback_language: Option<String>`（解析后的第二语言）
     - `languages: Vec<String>`（去重后的有序语言链，例如 `["zh-Hans", "en"]`）
   - `plugins/steam/main.lua`：新增标准语言码到 Steam Store `l` 参数的映射（`zh-Hans` → `schinese` 等）；请求首选语言后，若 `short_description`/`about_the_game` 或标题缺失且存在第二语言，自动补发第二语言 `appdetails` 请求仅补齐缺失字段。
   - `plugins/vndb/main.lua`：优先读取 `ctx.languages` 顺序匹配 `row.titles`（并在之后以其余常用语言兜底），不再忽略库级/系统级语言配置。

7. **前端控制台「系统设置」页签、头像菜单主题切换与库编辑表单**
   - `AppShell.vue` 控制台侧栏新增「系统设置」页签（`/console?tab=settings`），与系统概览、游戏库管理、插件、用户管理并列。
   - `ConsoleView.vue` 新增 `settings` 页签面板，提供全服默认首选元数据语言与默认第二语言（回退）两个标准 `<select>`，保存调用 `PUT /api/v1/admin/settings`。
   - 移除独立路由 `/settings`、`web/src/views/SettingsView.vue` 及头像菜单中的「个人设置」入口；将顶栏主题按钮改为支持三态下拉菜单（跟随系统 / 深色 / 浅色，点击即时生效并调用 `PUT /api/v1/auth/preferences` 持久化），头像菜单内不重复放置主题切换。
   - `LibraryEditorDialog.vue` 改为读取系统设置（`GET /api/v1/admin/settings`），彻底移除 `<input list>` 与 `<datalist>`，使用两个标准 `<select>`，默认首项文案更新为 `默认（跟随系统设置：简体中文）` / `默认（跟随系统设置：英语）`。

---

### 模块 B：人类可读 URL 路由（方案 A）

1. **游戏库可读 Slug**
   - `libraries` 表（随 `SCHEMA_VERSION = 2` 迁移）新增唯一可空列 `slug TEXT`（并建唯一索引，空值回退使用 `id`）。
   - 新建游戏库时：未显式指定 `id` 则保留随机唯一 `id`（保障外键与磁盘覆盖目录稳定）或由名称生成安全 slug；冲突时自动追加 `-2`、`-3`。若名称全为特殊字符则回退 `id`。
   - 对已有历史库（如 `lib_a1b2c3d4e5f6`），启动迁移时自动从 `name` 生成可读 `slug`（如 `独立游戏`、`pc-indie`）。
   - `LibraryConfig` / API 输出同时包含 `id` 与 `slug`；`LibraryEditorDialog.vue` 允许管理员查看与修改库 URL 别名（slug）。
   - 后端与前端解析 `/libraries/:slug` 时均兼容按 `slug` 或旧 `id` 查找；前端若检测到地址栏使用的是旧 `id` 且该库存在不同的可读 `slug`，自动执行 `router.replace` 规范化至 `/libraries/<slug>`。

2. **游戏详情可读 Slug + 稳定 ID**
   - 规范路由变更为 `/games/:slug~:id`（例如 `/games/潮汐观测站~3f8a91c0b2e4d5a1`；Slug 由 `title` 规范化去除路径非法字符与 `~`，截断合理长度）。
   - 兼容路由 `/games/:id` 保留 100% 可用：进入后加载游戏详情并自动 `router.replace` 到最新 `/games/:slug~:id`（使用 `~` 作为分隔符，与 `item_id` 的十六进制字符集无冲突）。
   - 同名游戏多实例因末尾 `~<item_id>` 永远唯一；标题修改后旧链接依然可访问并自动跳转至最新规范 URL。

3. **清理 URL 脏参数 & 界面去噪**
   - `GameCard.vue` 与 `GameDetailView.vue` 移除 `?fromLibrary=...` 与 `?from=...`，改用 Vue Router `history.state`（`state: { fromLibrary, from }`）传递返回上下文。
   - `ConsoleView.vue` 游戏库卡片摘要行移除 `lib_xxx` 前缀展示（仅在「管理设置与目录」或系统概览表中以次要样式展示）。

---

### 模块 C：游戏库标签可折叠筛选与状态持久化

1. **标签折叠与快速定位（`LibraryView.vue`）**
   - 标签列表按命中游戏数降序排列，默认仅展示前 **10 个高频标签**（每个标签附带轻量命中计数，如 `动作 12`）。
   - 若标签总数 > 10，末尾展示 `展开全部 (共 N 个) ▾` / `收起 ▴` 按钮。
   - 当前选中的标签若处于折叠区间内，自动置顶显示，确保用户随时可见选中态。
   - 展开状态下若标签总数 > 20，自动在标签区显示一个迷你筛选输入框（按子串过滤可见标签）。
2. **详情页标签折叠（`GameDetailView.vue`）**
   - `.detail-tags` 默认最多展示 **8 个标签**，超出部分折叠为 `+N` 展开按钮。
3. **筛选状态同步至 URL**
   - `LibraryView.vue` 将 `tag`、`meta`（`all` 省略）、`q`（空串省略）与 `category` 统一同步至 `route.query`（使用 `router.replace` 避免污染浏览器历史栈），刷新页面或从游戏详情返回时完整保留筛选态。

---

### 模块 D：异步化扫描弹窗 + 全局进度体系（Banner + 悬浮球）

1. **后端异步化 `POST /api/v1/admin/libraries/{id}/rescan`**
   - 接口收到请求后校验库存在性与参数，立即在后台任务中依次执行：
     1. 目录只读扫描（同步更新该库的 `scanning = true` 状态，完成后置回 `false` 并原子替换内存索引）；
     2. 若未冲突且满足模式条件，自动衔接触发对应的 `ScrapeJob`。
   - HTTP 接口立即返回 **`202 Accepted`** 及 `{ accepted: true, library_id, mode, scanning: true, scrape_job_id?: string | null }`，不再长阻塞等待全库扫描结束。
   - 防止同一库并发重复触发目录扫描（若已在扫描中直接返回当前态或提示正在扫描）。

2. **统一且自动关闭的扫描弹窗（`LibraryScrapeDialog.vue`）**
   - 提交成功后**立即自动关闭弹窗**并弹出轻量 Toast 提示（如 `已开始扫描「独立游戏」`）。
   - 移除“启动后前往游戏库管理查看进度”复选框。
   - 统一 `HomeView.vue`、`LibraryView.vue`、`ConsoleView.vue` 的「扫描此库」入口，全部复用 `LibraryScrapeDialog`。

3. **全局任务状态中心（`web/src/state/catalog.ts`）**
   - 将管理员的 `scrapeJobs` 列表与轮询机制从 `ConsoleView.vue` 提升到全局 `catalog.ts`。
   - 当任意库处于 `scanning === true` 或存在 `queued` / `running` 状态的 `ScrapeJob` 时，每 2 秒自动轮询一次；空闲时 0 请求。
   - 任务刚从活跃态转为完成态时自动调用 `refreshCatalog()` 更新库统计与封面。

4. **双形态直观进度展示**
   - **游戏库顶部 Banner 内嵌进度条**（`LibraryView.vue`）：当前库正在扫描或刮削时，在 Banner 底部渲染细长进度条与紧凑状态栏（目录扫描显示「正在扫描本地目录…」不确定进度条；刮削显示「正在刮削元数据 · 12 / 48 (25%)」+「明细」与「取消」按钮）。
   - **全站右下角悬浮进度胶囊 / 悬浮球**（`AppShell.vue`）：当任意库存在进行中任务时自动浮现，显示环形进度 + 活跃任务数；点击展开轻量 Fluent 亚克力浮层，展示各库进度条、状态统计、取消按钮与明细入口；任务全部结束后保持 5 秒“已完成”提示态（也可手动点击收起）。

---

### 模块 E：控制台游戏库卡片对齐 Jellyfin 圆形角标进度

1. **移除破坏布局的内联状态面板**
   - 移除 `ConsoleView.vue` 卡片底部的 `.library-scrape-status` 大面板与重复的「扫描游戏库」按钮（统一收口至封面右上角 `⋯` 菜单，保持所有卡片严格等高对齐）。
2. **封面右下角 SVG 圆形进度环**
   - 当库正在目录扫描或刮削时，在 `.library-card-media` 右下角叠加带亚克力毛玻璃底衬的 **44×44px SVG 圆形进度环**：
     - 目录扫描阶段：旋转不确定圆弧动画；
     - 刮削阶段：确定进度弧 + 中心紧凑百分比文字（如 `42%`）。
3. **独立刮削记录与明细弹窗**
   - 点击封面右下角圆形进度环，或点击 `⋯` 菜单中的「查看最近刮削记录」，弹出独立的轻量弹窗/抽屉展示最近任务的状态、时间、成功/跳过/未匹配/失败统计、可点击游戏链接的逐项明细及「取消任务」按钮。

---

### 模块 F：Fluent 控件统一、视觉缺陷修复与响应式加固

1. **防横向溢出加固（清零 V1）**
   - 为 `.detail-copy h1`、`.metadata`、`.card-title` 统一添加 `overflow-wrap: anywhere` 与必要的 `min-width: 0`，确保 `overflow` 预设所有截图 `horizontalOverflows === 0`。
2. **修复搜索框 CSS 特异性冲突（修复 V2）**
   - 在 `fluent.css` 中使用 `:where(input:not([type=checkbox]):not([type=radio]), textarea, select)` 降低全局表单默认样式特异性（或提高 `.search input` 特异性），彻底消除深浅双主题下的嵌套双层框。
3. **标准 Fluent 2 控件与弹窗规范（修复 E1、E2）**
   - 为 `input[type="checkbox"][role="switch"]` 实现完整的 Fluent Design 2 Toggle Switch 样式（轨道 + 圆点平移动画 + 焦点环 + 深浅主题适配）。
   - 统一 `<select>` 外观（自定义 SVG 箭头、等高内边距、深浅色主题 `color-scheme` 匹配）。
   - 统一所有弹窗关闭体验：支持 `Esc` 键与点击遮罩关闭（`busy` 时拦截）。
4. **移动端与布局细节修复（修复 E5、E6、V3）**
   - 移动端（`max-width: 560px`）详情页操作区改为清晰的主按钮全宽 + 次按钮合理自适应（`white-space: nowrap`，禁止文字竖折）。
   - 修复 `.console-heading` 在移动端（`max-width: 1023px`）的对齐方式为 `align-items: start`。
   - 收紧移动端双排导航 `.nav-group` 间距，为横向滚动导航条增加右侧边缘渐隐提示。
   - 桌面端控制台侧栏「← 返回游戏库」与「控制台」分组标签之间增加清晰间距。
   - 为非详情页的 `.topbar-actions` 补齐轻量亚克力衬底并确保单库 Banner 右侧安全避让。
   - 详情页未实现的「一键安装至 Steam」降权为次要置灰提示按钮（附「敬请期待」提示），突出主下载按钮。
   - `PluginDetailView.vue` 仅在 `secretConfigured(field.key)` 为真时显示/启用「清空」按钮。

---

## 5. 分阶段施工计划

| 阶段 | 核心交付 | 涉及模块 |
| --- | --- | --- |
| **P1** | 后端数据模型与 API：SQLite v2 迁移（`users.preferences_json`、`libraries.slug`）、标准语言码归一化与用户偏好接口、库级双语言继承与 Steam/VNDB 插件适配、异步 `rescan`（`202 Accepted`）与扫描状态维护 | `core/src/db.rs`、`auth.rs`、`config.rs`、`api.rs`、`plugin/runtime.rs`、`plugins/steam/main.lua`、`plugins/vndb/main.lua` |
| **P2** | 前端个人设置与可读路由：新增 `/settings` 个人设置页与头像菜单入口；库编辑表单改用标准双语言 `<select>`；实现 `/libraries/:slug` 与 `/games/:slug~:id` 规范路由、旧链接自动重定向与 `history.state` 返回上下文 | `web/src/api.ts`、`router.ts`、`state/auth.ts`、`views/SettingsView.vue`、`components/LibraryEditorDialog.vue`、`components/AppShell.vue`、`components/GameCard.vue`、`views/GameDetailView.vue` |
| **P3** | 前端全局进度体系、控制台卡片重塑与标签折叠：异步扫描弹窗立即关闭并统一三处入口；`catalog.ts` 全局轮询；`LibraryView` Banner 进度条 + 标签折叠 + URL 筛选持久化；`AppShell` 右下角悬浮进度胶囊；`ConsoleView` Jellyfin 圆形角标进度 + 独立明细弹窗 | `web/src/state/catalog.ts`、`components/LibraryScrapeDialog.vue`、`components/ProgressRing.vue`、`components/TaskFloatWidget.vue`、`components/LibraryJobDialog.vue`、`views/HomeView.vue`、`views/LibraryView.vue`、`views/ConsoleView.vue` |
| **P4** | Fluent 控件统一、视觉/响应式缺陷全面修复与回归验收：修复搜索框特异性冲突、防溢出、Toggle Switch、移动端排版、插件空密钥按钮状态，执行全量前后端检查与 `/web-ui-verify` 多模态验收 | `web/src/styles/fluent.css`、`views/PluginDetailView.vue`、`views/GameDetailView.vue`、`web/verify/*` |
| **P5** | 信息架构收口：服务端全局 `SystemSettings` 存储与 `/api/v1/admin/settings` 接口、库级语言继承改为系统设置、`UserPreferences` 精简为 `theme`；控制台新增「系统设置」侧页签（`/console?tab=settings`）、移除 `/settings` 空壳页并在头像菜单提供主题持久化、更新库编辑默认项与 `/web-ui-verify` 夹具 | `core/src/{db,auth,config,api}.rs`、`web/src/{api,router}.ts`、`web/src/state/auth.ts`、`web/src/components/{AppShell,LibraryEditorDialog}.vue`、`web/src/views/{ConsoleView,SettingsView}.vue`、`web/verify/*` |

---

## 6. 验收门禁

1. **后端校验**：
   - `cargo fmt --all -- --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test`（覆盖 SQLite v2 迁移、`GET/PUT /api/v1/admin/settings` 与历史主管理员偏好迁移、库级→系统设置两级继承优先级、`PUT /api/v1/auth/preferences` 精简为 `theme`、插件双语言回退、slug 生成与冲突处理、异步 `rescan` 返回与并发保护）
2. **前端校验**：
   - `pnpm --dir web typecheck && pnpm --dir web build`
3. **Web UI 多模态视觉验收（`/web-ui-verify`）**：
   - `default`、`overflow`、`empty` 预设全路由（覆盖 `/console?tab=settings`、`/libraries/:slug`、`/games/:slug~:id` 与头像菜单主题切换，移除 `/settings`），硬指标必须全 0（特别是清零 `overflow` 预设原有的 4 处横向溢出）；
   - 自定义交互剧本覆盖：控制台系统设置保存、头像菜单外观主题切换与持久化、库编辑双语言 `<select>` 下拉、标签展开/收起、扫描弹窗提交即自动关闭、悬浮进度胶囊展开、控制台封面圆形进度环与明细弹窗；
   - `read_file` 逐张核验暗/亮双主题及桌面/移动双视口截图。
