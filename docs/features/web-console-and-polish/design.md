# Web 管理员控制台、游戏库管理与全站体验打磨设计方案

> 关联分支：`feature/web-console-and-polish` · 状态：待确认 · 对应规范：[docs/positioning.md](../../positioning.md)、[docs/mvp-v1.md](../../mvp-v1.md)

---

## 1. 背景、目标与范围边界

### 1.1 背景

在对当前 `web/` 前端与 `core/` 后端的系统性排查对比中，发现两类核心问题：

1. **核心控制台与游戏库管理能力缺失**：
   - Web 端仅提供了一个精简的 `/ops` 运维状态页，缺少面向管理员的统一控制台入口与共享鉴权状态；`Admin Token` 被迫在 `/ops` 与游戏管理抽屉两处分别输入。
   - 后端仅支持启动时只读加载 `arcadock.toml`，缺少游戏库配置写回与只读目录浏览 API；`GET /api/v1/libraries` 甚至未返回目录路径，导致 Web 端既无法查看目录源，也无法增删游戏库或调整目录绑定。
2. **既有交互、图标与细节缺陷**：
   - 侧边栏「运维状态」的 `settings` 图标与「切换浅色」的 `sun` 图标在 `FluentIcon.vue` 中几乎完全相同，深色模式下左下角出现两个太阳图标。
   - 仍存在多处设计已要求但未落地的细节（如启动核心字段缺少复制按钮、无简介仍显示空区块、缺少会话暂存勾选框）以及一批交互与样式 Bug（Token 逐字触发 `401`、缺少前端 404 兜底路由、返回库上下文丢失、筛选计数不更新、输入框聚焦抖动、模板单行压缩等）。

### 1.2 In-Scope（本期必做）

- **后端（`core/`）**（零新增第三方 crate 依赖，复用现有 `toml = "0.8"`、`serde` 与 `axum`）：
  - `FileConfig` / `LibraryConfig` 支持安全序列化写回 `arcadock.toml`（仅更新 `libraries` 字段，原子替换，保留 `listen`、`data_dir`、`admin_token` 原值且绝不向 HTTP 层泄露敏感令牌）。
  - `GET /api/v1/health` 向后兼容新增 `admin_enabled: bool`。
  - 新增 6 个管理员 API（全部复用 `require_admin` Bearer Token 鉴权中间件；写操作统一经 `run_admin` + `rescan_lock` 串行化）：
    - `GET /api/v1/admin/session`
    - `GET /api/v1/admin/libraries`
    - `POST /api/v1/admin/libraries`
    - `PUT /api/v1/admin/libraries/{id}`
    - `DELETE /api/v1/admin/libraries/{id}`
    - `GET /api/v1/admin/fs/dirs?path=<dir>`
  - 目录源有效性检查（`exists` / `is_dir` / `readable`）与 `--repo-dir` 单目录模式的只读兼容处理。
- **前端（`web/`）**：
  - 将 `/ops` 升级为统一管理员控制台 `/console`（保留 `/ops` → `/console` 路由重定向），采用**左侧边栏 Tab 导航**（进入 `/console` 时侧边栏切换为控制台模式，包含 **「返回游戏库」** 入口及 **「系统概览」「游戏库管理」** 两个垂直导航 Tab；重新扫描与异常诊断整合进「系统概览」）。
  - 建立统一的管理员解锁状态与 `AdminAuthBanner` 交互，共享给控制台与 `GameManageDrawer.vue`。
  - 提供游戏库可视化新增、编辑、删除弹窗（`LibraryEditorDialog.vue`）以及服务端只读文件夹选择器弹窗（`DirPickerDialog.vue`）。
  - 新增前端 404 兜底页面（`NotFoundView.vue`）。
  - 系统性修复全量 16 项已排查的图标、交互、状态与样式细节问题，并将单行压缩的 `.vue` 模板规范化展开。

### 1.3 Out-of-Scope（本期不做）

- 多用户账号与 RBAC 权限控制（规划于 Phase 3）。
- Lua 刮削插件管理界面与任务调度（规划于 Phase 2）。
- Web 端上传、编辑或删除游戏本体文件（始终坚持**游戏库源目录严格只读零污染**）。
- 通过 Web 端修改 `listen`、`admin_token`、`data_dir` 等需重启进程才能生效的底层启动参数。

---

## 2. 后端核心设计（`core/`）

### 2.1 配置持久化与模式兼容（`core/src/config.rs`）

1. **结构体序列化支持**：
   - 为 `FileConfig` 与 `LibraryConfig` 派生 `Serialize`（保留 `#[serde(deny_unknown_fields)]`）。
2. **拆分原始读取与路径展开**：
   - 新增内部函数 `read_raw_config_file(path: &Path) -> Result<FileConfig, ConfigError>`，读取并反序列化 `arcadock.toml`，**不**对 `paths` 与 `data_dir` 做 `base.join(...)` 展开，也**不**抹除 `listen`、`data_dir`、`admin_token` 原值。
   - 现有 `read_config_file(path)` 复用 `read_raw_config_file(path)` 后再执行校验与相对路径展开，保持既有加载行为完全不变。
3. **仅更新 `libraries` 的原子写回**：
   - 新增方法 `AppConfig::save_libraries(&self, libraries: Vec<LibraryConfig>) -> Result<Vec<LibraryConfig>, ConfigError>`：
     - 当 `self.source` 为 `ConfigSource::SingleRepo(_)` 时，返回只读错误（API 层映射为 `409 Conflict` / `CONFIG_READONLY`）。
     - 当 `self.source` 为 `ConfigSource::File(path)` 时：
       1. 先对传入的 `libraries` 执行复用校验 `validate_libraries(&mut normalized)`：
          - `id` 必须匹配 `^[a-z0-9][a-z0-9_-]*$` 且在配置内唯一；
          - `name` 去除首尾空白后非空；
          - `paths` 至少包含 1 个非空路径，并按原顺序去重；
          - 全局至少保留 1 个游戏库。
       2. 调用 `read_raw_config_file(path)` 读取磁盘上的完整原始配置，仅替换 `file.libraries = normalized.clone()`，完整保留 `listen`、`data_dir`、`admin_token` 原值。
       3. 通过 `toml::to_string_pretty(&file)` 序列化为 TOML 文本。
       4. 写入同目录临时文件（如 `arcadock.toml.tmp`）并执行 `fs::rename` 原子替换（Windows 下若目标文件已存在且 `rename` 报冲突，则做安全替换处理，并在失败时清理临时文件）。
       5. 返回基于配置文件所在目录完成路径展开后的 `Vec<LibraryConfig>`，供 API 层直接送入 `catalog::scan` 重建内存索引。
4. **运行模式辅助方法**：
   - `AppConfig::config_mode(&self) -> &'static str`：`ConfigSource::File(_)` 返回 `"file"`，`ConfigSource::SingleRepo(_)` 返回 `"single_repo"`。
   - `AppConfig::is_writable(&self) -> bool`：仅 `ConfigSource::File(_)` 返回 `true`。
   - `AppConfig::read_raw_libraries(&self) -> Result<Vec<LibraryConfig>, ConfigError>`：文件模式下返回原始未展开路径列表（便于前端在 `raw` 与 `resolved` 中区分相对路径与绝对路径）；单目录模式下返回默认单库。

> **安全边界**：`save_libraries` 仅允许写入启动时确定的 `ConfigSource::File(path)`，绝不接受请求体指定配置文件路径；任何错误信息与 HTTP 响应均严禁泄露 `admin_token`。

### 2.2 新增与扩展 HTTP API（`core/src/api.rs`）

#### A. 扩展现有只读接口

| 方法与路径 | 变更内容 |
| --- | --- |
| `GET /api/v1/health` | 响应体向后兼容新增 `"admin_enabled": bool`（即 `state.admin_digest.is_some()`），便于前端冷启动即区分「服务端未开启管理模式」与「需要管理员输入 Token 解锁」。 |

#### B. 新增管理员接口（全部挂载在 `require_admin` 中间件下）

所有写接口均通过现有 `run_admin` + `rescan_lock` 串行化，并在配置保存成功后立即在锁外执行 `catalog::scan` 并原子替换 `Catalog`。

| 方法与路径 | 关键行为与响应契约 |
| --- | --- |
| `GET /api/v1/admin/session` | 校验 Bearer Token 有效性，返回 `200 OK`：<br>`{ "authenticated": true, "config_mode": "file" \| "single_repo", "config_writable": bool, "data_dir": "<display_path>" }`<br>用于前端显式解锁登录并展示真实的 `data_dir` 目录路径。 |
| `GET /api/v1/admin/libraries` | 返回管理员视角的完整库配置列表（`200 OK`），合并内存索引中的 `game_count` / `error_count` 与磁盘目录健康探测结果：<br>`{ "config_mode": "...", "config_writable": bool, "libraries": [{ "id": "...", "name": "...", "game_count": 35, "error_count": 1, "paths": [{ "raw": "...", "resolved": "...", "exists": true, "is_dir": true, "readable": true }] }] }` |
| `POST /api/v1/admin/libraries` | 请求体：`{ "id": string, "name": string, "paths": string[] }`。<br>校验顺序：单目录模式 → `409 CONFIG_READONLY`；ID 已存在 → `409 LIBRARY_EXISTS`；字段非法/空路径 → `400 INVALID_LIBRARY`。<br>保存配置并重扫索引成功后返回 `201 Created`，响应体含最新 `libraries` 与扫描摘要（`library_count`、`game_count`、`scanned_at`、`duration_ms`、`etag`、`scan_errors`）。 |
| `PUT /api/v1/admin/libraries/{id}` | 请求体：`{ "name": string, "paths": string[] }`。<br>`id` 作为稳定定位键保持不变，**防止 `item_id` 哈希变化导致既有 `<data_dir>/meta/<item_id>/` 元数据与封面断链**（如需更改 ID 应新建游戏库）。<br>目标库不存在 → `404 NOT_FOUND`；单目录模式 → `409 CONFIG_READONLY`；字段非法 → `400 INVALID_LIBRARY`。<br>保存并重扫后返回 `200 OK` 及最新 `libraries` 与扫描摘要。 |
| `DELETE /api/v1/admin/libraries/{id}` | 仅移除配置中的游戏库定义与内存索引，**严禁删除磁盘上的游戏源目录或 `data/meta/` 文件**。<br>单目录模式 → `409 CONFIG_READONLY`；目标库不存在 → `404 NOT_FOUND`；若为最后一个游戏库 → `400 LAST_LIBRARY_FORBIDDEN`。<br>保存并重扫后返回 `200 OK` 及最新 `libraries` 与扫描摘要。 |
| `GET /api/v1/admin/fs/dirs?path=<dir>` | 供控制台「浏览目录」弹窗使用的只读服务端目录枚举接口（`200 OK`）：<br>- `path` 缺省或为空时：Unix 返回 `/` 及常见挂载根；Windows 枚举当前存在的盘符（`A:\`–`Z:\`）。<br>- `path` 非空时：返回 `{ "current": "...", "parent": "..." \| null, "entries": [{ "name": "...", "path": "...", "readable": bool }] }`。<br>- 仅列举常规子目录（忽略普通文件、悬空或不可解析的符号链接），按名称字典序排序，单次最多返回 `500` 条防止超大目录拖垮响应。<br>- 路径不存在或非目录返回 `404 DIR_NOT_FOUND`。 |

#### C. 错误码扩展表

| HTTP 状态码 | `error.code` | 触发场景 |
| --- | --- | --- |
| `400 Bad Request` | `INVALID_LIBRARY` | 游戏库 ID 格式非法、名称为空、目录列表为空或含空白路径 |
| `400 Bad Request` | `LAST_LIBRARY_FORBIDDEN` | 尝试删除最后一个游戏库 |
| `404 Not Found` | `DIR_NOT_FOUND` | 目录浏览接口传入的路径不存在或不是目录 |
| `409 Conflict` | `CONFIG_READONLY` | 当前为 `--repo-dir` 单目录模式，禁止修改游戏库配置 |
| `409 Conflict` | `LIBRARY_EXISTS` | 新增游戏库时 ID 与现有库冲突 |
| `500 Internal Server Error` | `CONFIG_SAVE_FAILED` | 写回 `arcadock.toml` 失败（保留内存旧索引与原文件） |

---

## 3. 前端管理员控制台架构设计（`web/`）

### 3.1 路由与导航演进

| 路由 | 组件 / 行为 | 说明 |
| --- | --- | --- |
| `/` | `LibraryView.vue` | 首页游戏库切换与封面墙（保持不变） |
| `/games/:id` | `GameDetailView.vue` | 详情页；支持 `?fromLibrary=<id>` 保留返回来源库上下文，支持 `?manage=1` 自动打开侧滑管理面板 |
| `/console` | `ConsoleView.vue` | 统一管理员控制台，支持 `?tab=overview\|libraries` 直达对应子视图 |
| `/ops` | 重定向至 `/console` | 兼容旧书签与历史链接 |
| `/:pathMatch(.*)*` | `NotFoundView.vue` | 404 兜底视图，提供清晰的错误提示与「返回游戏库」按钮，消除 SPA fallback 白屏 |

- **`AppShell.vue` 双模式侧边栏设计**（参考 Jellyfin / Windows 11 设置，避免双层宽侧边栏挤压 Steam Deck `1280×800` 视口）：
  - **游戏库模式（`/`、`/games/:id`）**：展示游戏库列表 + 底部「控制台」入口（`to="/console"`，使用修复后的标准齿轮 SVG 图标，彻底与 `sun` 图标区分；保留 `scan_errors.length` 异常数量徽标）+ 主题切换。
  - **控制台模式（`/console`）**：侧边栏平滑切换为控制台导航——顶部提供 **「← 返回游戏库」** 链接（`back` 图标），中部为「控制台」分组下的 2 个垂直侧栏 Tab（全部配备专属 `FluentIcon` SVG 图标，复用 Fluent 左侧 3px 竖向指示条）：
    - `系统概览`（`dashboard` 仪表盘图标 + 右侧异常数量徽标，聚焦健康统计、索引重扫与异常诊断）
    - `游戏库管理`（`folder` 目录/库管理图标，聚焦游戏库增删改与目录源配置）
    底部仅保留主题切换（管理态退出操作统一收口至控制台右上角，避免重复）；`< 1024px` 窄屏自动收敛为顶部横向滚动胶囊切换条。
  - 若 `catalog.bootError` 非空，在侧边栏下方或主区域显示醒目的服务连接异常条与「重试」按钮，避免首次加载静默白板。

### 3.2 统一管理员鉴权流（`state/catalog.ts` + `AdminAuthBanner.vue`）

在 `web/src/state/catalog.ts` 中扩展轻量响应式状态（不引入 Pinia）：
- `adminEnabled: boolean | null`（来自 `GET /api/v1/health` 的 `admin_enabled`）
- `adminVerified: boolean`（调用 `GET /api/v1/admin/session` 成功后置为 `true`）
- `adminSession: { config_mode: 'file' | 'single_repo'; config_writable: boolean; data_dir: string } | null`
- `bootError: string`（首次加载 `refreshCatalog()` 失败时的可读错误）
- 统一方法：`verifyAdminToken(token?: string)`、`lockAdmin()`（清空内存与可选 `sessionStorage` 中的 Token 并重置 `adminVerified`）。

交互规则：
1. 若 `health.admin_enabled === false`：在控制台与管理抽屉直接提示“服务端未配置 `ARCADOCK_ADMIN_TOKEN`，当前管理功能已禁用”，不展示无意义的密码输入框。
2. 若尚未验证：渲染统一的 `AdminAuthBanner` 验证卡片，包含密码输入框、「仅在本次浏览器会话暂存（`sessionStorage`）」勾选框、以及显式 **「验证令牌」** 按钮；**禁止**监听密码输入逐字发请求触发 `401`。
3. 若页面刷新时 `sessionStorage` 中已存在暂存 Token，则在进入控制台或打开管理抽屉时静默校验一次 `GET /api/v1/admin/session`，失败则回落未验证态并清理失效状态。
4. 验证通过后，状态同步共享给控制台全部 Tab 与 `GameManageDrawer.vue`，并在控制台主内容区右上角展示简洁的 **「退出管理」** 按钮（点击即可清除当前会话令牌）。

### 3.3 控制台两大子视图（`ConsoleView.vue`）

```text
+-----------------------+-----------------------------------------------------------+
| [侧边栏 240px·控制台]  | [主内容区 · 右侧自适应滚动]                                 |
|                       |                                                           |
|  Arcadock             |  系统概览（当前子视图标题）                      [ 退出管理 ] |
|  ← 返回游戏库          |-----------------------------------------------------------|
|                       |  Tab 1: 系统概览                                           |
|  控制台               |  +-------------+ +-------------+ +-------------+ +-------+ |
|  ▎ [仪表] 系统概览 [1]|  | 服务: 含异常 | | 游戏库数: 2 | | 总游戏数: 42| | 异常:1| |
|    [目录] 游戏库管理  |  +-------------+ +-------------+ +-------------+ +-------+ |
|                       |  配置模式: arcadock.toml · 数据目录: /data · 最近扫描: ...   |
|                       |  [游戏库概览表（点击行跳转对应库，异常列高亮）] [ ↻ 立即重扫 ]|
|                       |  (扫描反馈: 耗时 xx ms · ETag: ...)                        |
|                       |  扫描异常诊断 (1)                                          |
|                       |  +-------------------------------------------------------+ |
|                       |  | [元数据异常] [pc-main] a3f9c102...       [ 前往修正 → ]| |
|                       |  | 路径: data/meta/a3f9c102.../meta.json                  | |
|                       |  | 原因: invalid JSON at line 4 column 12                 | |
|                       |  +-------------------------------------------------------+ |
|                       |-----------------------------------------------------------|
|                       |  Tab 2: 游戏库管理                          [ + 新建游戏库 ]|
|                       |  +-------------------------------------------------------+ |
|                       |  | PC 游戏 (pc-main) · 35 款 · 1 异常     [ 编辑 ] [ 删除 ]| |
|                       |  |   ● /mnt/disk1/pc-games (在线)                         | |
|                       |  |   ● /mnt/disk2/missing  (离线 / 不存在)                 | |
|                       |  +-------------------------------------------------------+ |
|-----------------------|                                                           |
|  ◐ 切换浅色            |  (窄屏 < 1024px：侧栏收敛为顶部「返回」+ 横向滚动 Tab 胶囊) |
+-----------------------+-----------------------------------------------------------+
```

1. **Tab 1：系统概览**（未解锁时也允许只读查看基础健康状态、库统计与异常列表）
   - 4 张统计卡片（服务状态、游戏库数、总游戏数、扫描异常数），当异常数 `> 0` 时对状态与异常数字应用 `--warning` / `--danger` 语义色高亮。
   - 展示最近扫描时间、配置模式与 `data_dir`（已解锁时展示真实路径）。
   - 游戏库统计表点击行直接跳转到对应游戏库视图，异常列 `> 0` 语义高亮。
   - 集成 **「立即重新扫描」** 按钮与扫描结果反馈（展示上次扫描耗时 `duration_ms`、`ETag` 与最新错误数；未解锁时提示先解锁）。
   - 下方内联 **扫描异常诊断区**（`scan_errors`）：无异常时紧凑展示一行「所有游戏库与元数据均扫描正常」提示；存在异常时按是否存在 `item_id` 区分「元数据异常」与「目录源异常」徽标，含 `item_id` 的条目提供 **「前往修正 →」** 按钮（跳转 `/games/:id?manage=1`，自动打开侧滑管理面板修复损坏的 `meta.json`）。
2. **Tab 2：游戏库管理**（需解锁；未解锁时展示 `AdminAuthBanner`）
   - **单目录模式（`config_mode === 'single_repo'`）**：顶部展示信息横幅「当前以 `--repo-dir` 单目录模式运行，游戏库配置为只读；改用 `arcadock.toml` 启动后即可在此增删游戏库与目录」，只读展示当前目录路径，禁用新建/编辑/删除按钮。
   - **配置文件模式**：
     - 右上角「+ 新建游戏库」按钮；
     - 每个游戏库卡片展示 `name`、`id`、`game_count`、`error_count` 与全部绑定目录源（逐条展示 `raw` / `resolved` 及在线/离线状态圆点）；
     - 「删除」按钮在仅剩 1 个库时禁用并给出 tooltip/说明；点击删除弹出二次确认框，明确说明 **“仅从配置中移除游戏库，不会删除硬盘上的游戏文件或元数据”**。
   - **新建/编辑游戏库弹窗（`LibraryEditorDialog.vue`）**：
     - 采用 Fluent 2 **Smoke 遮罩 + Acrylic 浮层**（遵守现有材质规范）；
     - 新建时填写 `id`（前端同步校验 `^[a-z0-9][a-z0-9_-]*$`）、`name` 与至少 1 条目录路径；
     - 编辑时 `id` 只读并提示“保持 ID 稳定以保护既有元数据与封面关联”；
     - 每条目录行支持手动输入路径、点击 **「浏览目录」** 打开 `DirPickerDialog.vue`、以及删除行；底部提供「+ 添加目录」。
   - **服务端目录选择器弹窗（`DirPickerDialog.vue`）**：
     - 调用 `GET /api/v1/admin/fs/dirs`，展示当前路径面包屑/文本、返回上级按钮、以及子目录列表（Windows 支持切换盘符根）；
     - 不可读目录置灰标记「无读取权限」，点击「选择当前目录」回填至 `LibraryEditorDialog.vue`。

---

## 4. 全站 Web 细节与交互系统性修复清单（16 项）

| # | 问题 | 涉及文件 | 修复方案 | 验收标准 |
| --- | --- | --- | --- | --- |
| 1 | `settings` 与 `sun` 图标撞车，左下角出现两个太阳 | `web/src/components/FluentIcon.vue` | 重绘标准齿轮 SVG 作为 `settings` 图标，并补齐控制台侧栏 Tab 与操作所需的 `dashboard`、`folder`、`trash`、`edit`、`lock`、`unlock`、`alert`、`server`、`check-circle` 等轻量描边图标 | 「控制台」与「切换浅色」图标清晰可辨，所有控制台侧栏 Tab 均配专属图标且语义准确 |
| 2 | 管理抽屉缺少 `launch.exe`、`working_dir`、`steam.proton.tool` 复制按钮 | `web/src/components/GameManageDrawer.vue` | 为上述 3 个字段补齐统一的「复制」按钮，复用 `copyText` | 点击后剪贴板内容正确并弹出「已复制」Toast |
| 3 | `meta` 路径复制的是字面占位符 `<data_dir>/meta/<id>/` | `web/src/components/GameManageDrawer.vue` | 优先使用 `catalog.adminSession?.data_dir` 拼接真实目录路径，未解锁时才回退为占位说明 | 解锁后复制结果为实际 `data_dir` 下路径 |
| 4 | 详情页无 `summary` 时仍渲染空「关于此游戏」区块 | `web/src/views/GameDetailView.vue` | 仅当 `game.summary` 非空时渲染「关于此游戏」区块；源目录名移至元信息区域或随简介区合理展示 | 无简介的游戏详情页不出现空标题区块 |
| 5 | Token 逐字监听触发疯狂 `401`；管理抽屉缺「会话暂存」开关；「拉取候选文件」按钮逻辑别扭 | `web/src/components/GameManageDrawer.vue` | 移除逐字 `watch(adminToken)`，接入统一 `adminVerified` 解锁流与「会话暂存」勾选框；改为解锁后自动拉取一次 + 提供始终可用的「刷新候选」按钮；监听 `props.game` 同步表单状态 | 输入 Token 过程零 `401` 请求，解锁后自动加载候选并支持手动刷新 |
| 6 | 缺少前端 404 兜底路由，未知路径白屏 | `web/src/router.ts`、`web/src/views/NotFoundView.vue` | 新增 `/:pathMatch(.*)*` 路由及友好 404 页面 | 访问 `/unknown` 或 `/foo/bar` 显示 404 提示与返回按钮 |
| 7 | 详情页「返回游戏库」写死 `/` 丢失来源库 | `web/src/components/GameCard.vue`、`web/src/views/GameDetailView.vue` | 卡片跳转附带来源库查询参数或回退使用 `game.library_id`，返回链接跳回对应库视图 | 从某库进入详情再点返回，仍停留在该游戏库 |
| 8 | 无效 `?library=` 参数导致标题误显示「全部游戏 0」 | `web/src/views/LibraryView.vue` | 校验 `library` 是否存在于 `catalog.libraries`；不存在时展示「该游戏库不存在或已移除」空态与「查看全部游戏」按钮 | 访问 `/?library=not-exist` 给出准确错误空态 |
| 9 | 搜索或标签筛选后顶部计数未同步更新 | `web/src/views/LibraryView.vue` | 有筛选条件时显示 `filtered.length / games.length`，无筛选时显示 `games.length` | 输入关键词或点选标签后标题旁数字实时反映命中数 |
| 10 | 首次加载 `refreshCatalog()` 静默吞错 | `web/src/App.vue`、`web/src/state/catalog.ts`、`web/src/components/AppShell.vue` | 捕获错误写入 `catalog.bootError`，在界面顶部/主区域展示连接失败提示与「重试」按钮 | 后端不可达时能看到明确错误提示并可点击重试 |
| 11 | 艺术图上传 `busy` 态未禁用输入；删除艺术图无二次确认 | `web/src/components/GameManageDrawer.vue` | `<input type="file">` 添加 `:disabled="busy"` 与上传按钮禁用态样式；删除按钮改为内联「确认删除 / 取消」二次确认 | 上传期间不可重复触发；误点删除不会直接删图 |
| 12 | 深/浅色主题切换未持久化 | `web/src/components/AppShell.vue` | 使用 `localStorage`（key: `arcadock.theme`）持久化用户主题选择，初始化时优先读取缓存再回退 `prefers-color-scheme` | 切换主题后刷新页面保持不变 |
| 13 | 运维/控制台异常统计与表格缺乏语义色；异常项无法跳转修正 | `web/src/views/ConsoleView.vue` | 对「含异常」及异常数 `> 0` 的卡片/单元格应用 `--warning` / `--danger` 语义色；含 `item_id` 的异常提供「前往修正 →」跳转 `/games/:id?manage=1` | 异常高亮一目了然，点击可直接跳到对应游戏管理抽屉 |
| 14 | 详情页 `assets.icon` 缺少加载失败降级 | `web/src/views/GameDetailView.vue` | 增加 `iconFailed` 状态与 `@error="iconFailed = true"` | `icon` 图片损坏时不显示浏览器破图图标 |
| 15 | 输入框聚焦 1px 高度抖动；亮色 Hero 图上 `.back-link` 对比度不足 | `web/src/styles/fluent.css` | 聚焦态改用 `box-shadow: inset 0 -2px 0 var(--accent)`（不改变 `border-bottom-width`）；为 `.back-link` 增加半透明胶囊底托与 `backdrop-filter` / 柔和描边 | 聚焦输入框无任何布局抖动；任何 Hero 背景下返回按钮都清晰可读 |
| 16 | 多个 `.vue` 文件 `<template>` 被压缩为单行 | `AppShell.vue`、`LibraryView.vue`、`GameDetailView.vue`、`GameCard.vue`、`GameManageDrawer.vue` | 按标准缩进格式化展开全部模板结构，不改变无关样式或逻辑 | 文件结构清晰易读，便于后续审查与维护 |

---

## 5. 分阶段施工计划与验收标准

### 5.1 施工阶段拆分

| 阶段 | 内容 | 关键产出 |
| --- | --- | --- |
| **阶段 1：后端配置持久化与控制台 API** | 在 `core/src/config.rs` 实现 `Serialize`、`read_raw_config_file` 与 `save_libraries`；在 `core/src/api.rs` 扩展 `health.admin_enabled` 并实现 6 个 `/api/v1/admin/*` 新接口；补齐单测与集成测试（配置写回保真、单目录只读 `409`、增删改库与即时重扫、最后一个库拒删、目录浏览边界） | `core/` 下 `fmt` / `clippy` / `test` 全绿 |
| **阶段 2：前端统一鉴权与控制台视图** | 扩展 `web/src/api.ts` 与 `web/src/state/catalog.ts`；新增 `AdminAuthBanner.vue`、`LibraryEditorDialog.vue`、`DirPickerDialog.vue`、`ConsoleView.vue`、`NotFoundView.vue`；更新 `AppShell.vue` 双模式侧边栏与 `router.ts`（`/console`、`/ops` 重定向、`404` 兜底） | 控制台侧栏 Tab 导航、两大子视图与游戏库增删改查链路打通 |
| **阶段 3：全站 16 项细节与图标修复** | 更新 `FluentIcon.vue`、`AppShell.vue`、`LibraryView.vue`、`GameDetailView.vue`、`GameManageDrawer.vue`、`GameCard.vue`、`App.vue` 与 `fluent.css`，并展开压缩模板 | 全部 16 项清单逐项关闭 |
| **阶段 4：构建、联调与全量验收** | 前端 `pnpm run typecheck` + `pnpm run build`；后端 `cargo fmt --all -- --check` + `cargo clippy --all-targets -- -D warnings` + `cargo test`；单二进制打包与浏览器端全流程验收 | 全绿通过并更新 `progress.md` |

### 5.2 验收标准

1. **后端门禁**：`core/` 下 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全部通过；写回 `arcadock.toml` 后 `listen`、`data_dir`、`admin_token` 保持原样，且 `single_repo` 模式下所有写库接口返回 `409 CONFIG_READONLY`。
2. **前端门禁**：`web/` 下 `pnpm run typecheck` 与 `pnpm run build` 0 错误通过。
3. **浏览器实测核对**：
   - 左下角「控制台」图标为齿轮，与主题切换「太阳/月亮」图标明显区分。
   - `/ops` 自动重定向至 `/console`，未知路径展示 404 页面。
   - 进入 `/console` 时侧边栏正确切换为控制台 Tab 导航（含「返回游戏库」与「系统概览」「游戏库管理」两个垂直 Tab，均带专属图标），支持一键返回游戏库，窄屏自动收敛为横向胶囊条。
   - 控制台统一解锁后，可新建游戏库、通过服务端目录选择器添加目录、编辑库名与目录、删除非最后一个库（且磁盘源文件完好无损）。
   - 全站 16 项细节修复项逐条核验通过，深色/浅色主题与 Fluent 2 材质分层表现一致。
