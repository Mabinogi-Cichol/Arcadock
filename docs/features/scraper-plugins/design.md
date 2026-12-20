# 插件化多源刮削体系（Lua 脚本插件）设计方案

> 本文档定义 Arcadock Phase 2「刮削插件体系（`scraper-plugins`）」的目标、架构、插件契约、配置模型、落盘策略、HTTP API、Web 交互与分阶段验收标准。施工记录见 [progress.md](progress.md)。

---

## 1. 背景、目标与非目标

### 1.1 背景

当前 Arcadock 已完成多游戏库扫描、自适应目录结构识别、独立 `<data_dir>/meta/<item_id>/` 存储与人工编辑面板，但元数据与 5 类封面素材（`cover_p`、`cover_wide`、`hero`、`logo`、`icon`）仍需管理员手工录入或上传。参考 Jellyfin 的插件化元数据与提供者编排理念，同时保持 Arcadock **无数据库、单二进制、文件系统即唯一事实来源（SSOT）**的核心约束，需要引入轻量、安全、可扩展的 Lua 刮削插件体系。

### 1.2 目标

1. **内嵌 Lua 插件宿主与沙箱（`core/src/plugin/`）**：在 `core` 单一 Rust Crate 内通过 `mlua` 运行受限 Lua 5.4 脚本，支持内置插件内嵌与外置目录覆盖加载。
2. **稳定插件契约 v1（`api_version = 1`）**：规范 `plugin.toml` 清单、宿主注入能力（HTTP/JSON/HTML 清洗/日志）与导出钩子（`search`、`fetch`、可选 `test`），为后续扩展 VNDB、DLsite、Bangumi、IGDB 等数据源奠定基础。
3. **官方内置双插件（`plugins/steam/` 与 `plugins/vndb/`）**：交付 `steam`（PC 通用游戏：Steam Store 元数据 + Steam CDN 官方图 + 可选 SteamGridDB 艺术图增强）与 `vndb`（Galgame / 视觉小说：VNDB Kana API v2，开箱免 Key），在首期即完整验证多插件注册与按库优先级编排能力。
4. **Jellyfin 式两档落盘策略**：提供 `fill_missing`（仅补缺失，默认）与 `replace_all`（全量覆盖）两种模式，原子化写入 `<data_dir>/meta/<item_id>/` 并即时刷新内存索引与 `ETag`。
5. **整库批量刮削异步任务**：支持同库防重入、单游戏互斥、低并发限流、取消与进度查询。
6. **端到端 Web 管理与匹配 UI**：在控制台、游戏库编辑器与游戏详情/管理抽屉中提供完整的插件配置、库级编排、单游戏搜索匹配与整库批量刮削交互。

### 1.3 非目标（Non-Goals）

- 不引入 SQLite、PostgreSQL 或任何外部数据库/缓存中间件。
- **严禁向游戏源目录写入任何文件**，刮削产物统一落盘至 `<data_dir>/meta/<item_id>/`。
- 不做在线插件商店自动下载安装或远程代码热拉取。
- 不做定时 Cron 自动刮削。
- 不引入无头浏览器、验证码识别或任何反爬/访问控制绕过机制。

---

## 2. 整体架构与数据流

### 2.1 模块职责

遵循仓库 `core/` 单 Crate 模块划分规范，不提前拆分 Cargo workspace：

```text
Arcadock/
├── core/src/
│   ├── plugin/
│   │   ├── mod.rs          # ScraperManager 门面：插件注册表、编排调用、并发互斥锁
│   │   ├── manifest.rs     # plugin.toml 解析、api_version 与字段校验
│   │   ├── runtime.rs      # mlua Lua 5.4 沙箱构建、标准库裁剪、内存与超时限制
│   │   ├── http.rs         # reqwest 客户端、代理配置、allowed_hosts 白名单、SSRF 防护与图片魔数校验
│   │   ├── settings.rs     # <data_dir>/plugins/settings.json 原子读写与 secret 脱敏
│   │   ├── writer.rs       # 文件夹名清洗、相似度判定、两档合并策略、原子落盘与索引刷新
│   │   └── jobs.rs         # 内存态 ScrapeJobSnapshot、批量任务调度、低并发限流与取消令牌
│   ├── config.rs           # LibraryConfig 新增可选 ScraperConfig（[libraries.scraper]）
│   ├── catalog.rs          # 复用既有 Catalog::reload_game_meta 与 RawMetaFile 结构
│   └── api.rs              # 挂载 /api/v1/admin/plugins/*、单游戏刮削与批量任务路由
└── plugins/
    ├── steam/
    │   ├── plugin.toml     # 插件清单（api_version = 1）
    │   └── main.lua        # Steam Store 搜索/详情 + Steam CDN + 可选 SteamGridDB 增强
    └── vndb/
        ├── plugin.toml     # 插件清单（api_version = 1）
        └── main.lua        # VNDB Kana API v2 搜索/详情、多语言标题与封面/截图映射
```

### 2.2 插件发现与覆盖规则

- **内置插件**：Release 与 Debug 构建时通过 `rust-embed` 将 `../plugins` 下的官方插件内嵌进 `arcadock` 二进制，确保单二进制零外部依赖即可开箱使用。
- **外置插件**：服务端启动与调用 `POST /api/v1/admin/plugins/reload` 时，额外扫描 `<data_dir>/plugins/<plugin_id>/`（须同时包含 `plugin.toml` 与 `main.lua`，忽略符号链接逃逸）。
- **覆盖优先级**：外置插件与内置插件 `id` 相同时，优先加载外置版本并在插件列表中标注 `source: "external"`（内置为 `"builtin"`）。单个插件清单或脚本损坏时记录加载错误，不阻断其他插件与主服务启动。

### 2.3 核心数据流

```mermaid
flowchart LR
    UI["Web 管理端"] --> API["core/src/api.rs"]
    API --> Mgr["ScraperManager (plugin/)"]
    Mgr --> RT["Lua 5.4 沙箱 (mlua)"]
    RT --> HTTP["受控 HTTP 客户端 (reqwest)"]
    HTTP --> Ext["外部数据源 (Steam / SteamGridDB)"]
    Mgr --> Writer["原子合并写入器 (writer.rs)"]
    Writer --> Meta["data/meta/<item_id>/"]
    Writer --> Cat["Catalog::reload_game_meta"]
```

1. **单游戏搜索匹配**：前端提交搜索词（省略时由宿主清洗游戏文件夹名生成默认词）→ `ScraperManager` 并发调用库配置中已启用来源的 `search(ctx, query)` → 按来源配置顺序合并候选，独立返回失败来源。库配置未包含可用来源时搜索所有已启用插件。传入 `plugin_id` 时只搜索指定插件。
2. **单游戏应用/自动刮削**：用户选定候选（或由自动刮削按相似度阈值选取最佳候选）→ 插件执行 `fetch(ctx, req)` → 宿主下载并校验图片 → 按 `fill_missing` / `replace_all` 原子写入 `<data_dir>/meta/<item_id>/` → 调用 `Catalog::reload_game_meta` 即时更新内存索引、所属库 `preview_covers` 与 `ETag`。
3. **整库批量刮削**：创建内存态异步任务 `ScrapeJobSnapshot` → 按游戏库 `[libraries.scraper]` 配置的 `providers` 优先级顺序依次尝试 → 对每个游戏获取单游戏互斥锁执行自动匹配与落盘 → 实时更新任务统计（`succeeded` / `skipped` / `unmatched` / `failed`）与明细日志。

---

## 3. 配置与存储模型（无数据库）

### 3.1 全局插件配置（`<data_dir>/plugins/settings.json`）

全局网络设置与各插件参数统一持久化于 `<data_dir>/plugins/settings.json`，写入采用「同目录临时文件 + 原子重命名（`tmp + rename`）」：

```json
{
  "schema_version": 1,
  "network": {
    "proxy_url": "",
    "request_timeout_secs": 15
  },
  "plugins": {
    "steam": {
      "enabled": true,
      "values": {
        "region": "cn",
        "steamgriddb_api_key": ""
      }
    }
  }
}
```

- **敏感字段（`type = "secret"`）处理**：
  - 所有 API 响应严禁返回明文值，改为返回 `{ "has_value": true | false }`。
  - 保存配置时：请求中**省略该键或传 `null`** 表示保留原值；传 `""`（空字符串）或显式带 `clear: true` 表示清空；传非空字符串表示更新。
  - 写入日志与错误信息时严禁打印 secret 或带认证信息的 `proxy_url`。
- `request_timeout_secs` 约束范围为 `3..=60` 秒，默认 `15` 秒。

### 3.2 游戏库级刮削编排配置（`arcadock.toml`）

在 `LibraryConfig` 中新增可选字段 `scraper: ScraperConfig`（对应 TOML 中 `[[libraries]]` 下的 `[libraries.scraper]`）：

```toml
[[libraries]]
id = "pc-main"
name = "PC 游戏"
paths = ["/mnt/disk1/pc-games"]

[libraries.scraper]
enabled = true
providers = ["steam", "vndb"]
default_mode = "fill_missing" # 可选："fill_missing" | "replace_all"
language = "schinese"

[[libraries]]
id = "galgame"
name = "Galgame"
paths = ["/mnt/disk2/galgame"]

[libraries.scraper]
enabled = true
providers = ["vndb", "steam"]
default_mode = "fill_missing"
language = "schinese"
```

| 字段 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `enabled` | `bool` | `true` | 是否允许对该库执行批量刮削（单游戏手动刮削仍可选用已启用的插件） |
| `providers` | `Vec<String>` | `["steam", "vndb"]` | 按优先级排列的插件 ID 列表，须非空去重且符合 ID 格式规则 |
| `default_mode` | `ScrapeMode` | `fill_missing` | `fill_missing`（仅补缺失）或 `replace_all`（全量覆盖） |
| `language` | `String` | `"schinese"` | 传给插件的首选元数据语言标识（如 `schinese`、`tchinese`、`english`、`japanese`） |

- `single_repo`（`--repo-dir`）只读快捷模式下，内存默认合成上述默认值（`enabled = true`、`providers = ["steam", "vndb"]`、`default_mode = "fill_missing"`、`language = "schinese"`），无需写回配置文件。

---

## 4. Lua 运行时选型与安全沙箱

### 4.1 依赖选型

- **`mlua`**：启用 `["lua54", "vendored", "async", "serialize"]`。使用 `vendored` 将 Lua 5.4 C 源码静态编译进二进制，避免目标 NAS/容器缺少系统 `liblua`。
- **`reqwest`**：启用 `["rustls-tls", "json", "gzip", "socks"]`（禁用 `default-features` 以避免 OpenSSL 交叉编译依赖），支持 HTTP/HTTPS/SOCKS5 代理。

### 4.2 沙箱隔离边界

每次执行插件钩子时构建或重置受限 Lua VM：

1. **标准库裁剪**：仅加载 `StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE`；**彻底禁用** `io`、`os`、`package`、`debug`、`loadfile`、`dofile`。
2. **资源上限**：
   - Lua 内存上限：`32 MiB`（`lua.set_memory_limit(32 * 1024 * 1024)`）。
   - 单次钩子执行超时：默认 `45s`（通过 `tokio::time::timeout` 与 Lua hook/异步取消协同收口）。
   - 单次 HTTP 响应体上限：JSON/HTML 文本 `4 MiB`，图片下载复用 `core/src/api.rs` 中的 `MAX_IMAGE_BYTES`。

### 4.3 出站网络安全（SSRF 防护）

- **域名白名单强制校验**：插件每次发起 `arcadock.http.request / get` 时，宿主解析 URL 的 `scheme`（仅允许 `http`/`https`）与 `host`，必须匹配 `plugin.toml` 中声明的 `allowed_hosts`（支持精确匹配 `api.steampowered.com` 与通配子域 `*.steamstatic.com`）。
- **直连私网拦截**：未配置代理时，解析目标域名 IP 并拒绝回环（`127.0.0.0/8`、`::1`）、私网（`10.0.0.0/8`、`172.16.0.0/12`、`192.168.0.0/16`、`fc00::/7`）、链路本地（`169.254.0.0/16`、`fe80::/10`）及未指定地址；重定向逐跳重复执行白名单与 IP 校验（最多 5 跳）。
- **显式代理模式**：当管理员在 `settings.json` 显式配置 `proxy_url` 时，流量经由代理转发，仍强制执行 `allowed_hosts` 与 `scheme` 校验。
- **图片下载校验**：仅允许 HTTP `2xx`，校验字节数不超过 `MAX_IMAGE_BYTES`，并校验文件头魔数（PNG / JPEG / WebP），按真实格式确定落盘扩展名。

---

## 5. 插件契约规范（v1）

### 5.1 `plugin.toml` 清单 Schema

```toml
api_version = 1
id = "steam"
name = "Steam"
version = "1.0.0"
description = "开箱免 Key 获取 Steam Store 元数据与官方封面，可选填写 SteamGridDB API Key 增强社区高清艺术图。"
author = "Arcadock"
capabilities = ["metadata", "artwork"]
external_id_key = "steam"
allowed_hosts = [
  "store.steampowered.com",
  "cdn.akamai.steamstatic.com",
  "shared.akamai.steamstatic.com",
  "shared.fastly.steamstatic.com",
  "cdn.cloudflare.steamstatic.com",
  "www.steamgriddb.com",
  "cdn2.steamgriddb.com",
]

[[settings]]
key = "region"
label = "商店区域（cc）"
type = "select"
default = "cn"
options = [
  { value = "cn", label = "中国区 (cn)" },
  { value = "hk", label = "港区 (hk)" },
  { value = "us", label = "美区 (us)" },
  { value = "jp", label = "日区 (jp)" },
]

[[settings]]
key = "steamgriddb_api_key"
label = "SteamGridDB API Key"
type = "secret"
default = ""
description = "可选。留空即免 Key 使用 Steam 官方元数据与封面；如需社区高清艺术图，可在 steamgriddb.com 个人设置免费生成个人 API Key 填入（第三方工具按官方 API 规范需各自申请）。"
```

**字段约束**：
- `api_version`：当前固定为 `1`；版本不匹配时拒绝加载并记录错误。
- `id`：匹配 `^[a-z0-9][a-z0-9_-]*$`，与所在目录名一致。
- `capabilities`：取值集合为 `["metadata", "artwork"]`（至少一项），保留该声明以支持未来多源独立扩展（如 VNDB、DLsite、Bangumi、IGDB 等），而强关联同一生态的艺术图辅助源（如 SteamGridDB）优先整合在同一个生态插件内。
- `settings[].type`：支持 `"string"` | `"secret"` | `"boolean"` | `"select"`。

### 5.2 宿主注入 API（`arcadock` 全局表）

| 函数 | 说明 |
| --- | --- |
| `arcadock.http.get(url, opts?)` | 发起 GET 请求，`opts` 支持 `{ headers?, query?, timeout_secs? }`，返回 `{ status, headers, body }` |
| `arcadock.http.post(url, opts?)` | 发起 POST 请求，`opts` 支持 `{ headers?, query?, body?, timeout_secs? }`，方便 VNDB 等 POST JSON 接口调用 |
| `arcadock.http.request(req)` | 通用请求，`req` 支持 `{ method, url, headers?, query?, body?, timeout_secs? }` |
| `arcadock.json.decode(str)` / `encode(tbl)` | 基于 `serde_json` 的 JSON 编解码 |
| `arcadock.html.strip_tags(str)` | 移除 HTML 标签并解码常见实体，保留换行语义，用于清洗游戏简介 |
| `arcadock.log.info/warn/debug(msg)` | 输出结构化日志（自动附带 `plugin_id`） |

### 5.3 插件导出钩子

插件脚本末尾需 `return` 一个包含以下函数的模块表：

```lua
local M = {}

-- 搜索候选（必填）
-- ctx: { language = "schinese", settings = { ... }, external_ids = { ... } }
-- query: string
-- 返回: Candidate[]
function M.search(ctx, query)
  return {
    {
      id = "1145360",            -- 外部来源 ID（字符串，必填）
      title = "Hades",           -- 展示标题（必填）
      aliases = {"黑帝斯"},      -- 可选标题别名数组，用于自动匹配
      subtitle = "2020",         -- 可选副标题（如发行年份/开发商）
      thumb_url = "https://...", -- 可选候选缩略图 URL
      year = "2020",             -- 可选年份
      confidence = 0.95,         -- 可选插件自评置信度（0..1）
    }
  }
end

-- 获取详情与图片候选（必填）
-- req: { id = "1145360", want_artwork = true, slots = { "cover_p", "cover_wide", "hero", "logo", "icon" } }
-- 返回: ScrapePayload
function M.fetch(ctx, req)
  return {
    external_id = "1145360",
    metadata = {
      title = "Hades",
      sort_title = "Hades",
      summary = "...",
      tags = { "Roguelike", "Action" },
      -- version 仅在来源明确提供发行版本时返回；通常留空以保留本地目录/手工版本
    },
    -- 每个槽位支持单个 URL 字符串或按优先级排列的候选 URL 数组
    assets = {
      cover_p = { "https://..." },
      cover_wide = { "https://..." },
      hero = { "https://..." },
      logo = { "https://..." },
      icon = { "https://..." },
    },
  }
end

-- 连通性测试（可选）
function M.test(ctx)
  return { ok = true, message = "Steam Store 连接正常" }
end

return M
```

---

## 6. 官方内置插件设计

### 6.1 官方 `steam` 插件（PC 通用游戏）

官方 `plugins/steam/` 插件将元数据与艺术图增强统一封装：

1. **搜索（`search`）**：
   - 若 `query` 为纯数字字符串（如 `"1145360"`）或 `ctx.external_ids.steam` 已存在（自动刮削场景），直接按 AppID 调用 `appdetails` 构造高置信度候选。
   - 否则调用 `https://store.steampowered.com/api/storesearch/?term=<query>&l=<language>&cc=<region>`，返回前 10 个 `type == "app"` 候选条目（包含 `id`、`name`、`tiny_image`）。
2. **元数据提取（`fetch`）**：
   - 调用 `https://store.steampowered.com/api/appdetails?appids=<id>&l=<language>&cc=<region>`。
   - `title` 取 `data.name`；`summary` 取 `data.short_description`（缺失时回退 `about_the_game` 并经 `arcadock.html.strip_tags` 清洗）；`tags` 合并去重 `genres[].description` 与精选 `categories[].description`。
   - `external_id` 写入 `meta.json` 的 `external_ids.steam`。
3. **封面素材获取与平滑降级**：
   - **默认 Steam 官方 CDN 候选**：
     - `cover_p`：`https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/library_600x900_2x.jpg` → `library_600x900.jpg`
     - `cover_wide`：`data.header_image` → `https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/header.jpg`
     - `hero`：`https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/library_hero.jpg`
     - `logo`：`https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/logo.png`
     - `icon`：Steam 官方 CDN 无统一稳定公开直链，留空或由 SteamGridDB 补齐。
   - **可选 SteamGridDB 增强**：当配置了非空 `steamgriddb_api_key` 时，携带 `Authorization: Bearer <key>` 请求 `https://www.steamgriddb.com/api/v2/`：
     - 通过 `/games/steam/{id}` 换取 SGDB `game_id`；
     - 并行/顺序查询 `grids`（竖版 `600x900` → `cover_p`，横版 `920x430`/`460x215` → `cover_wide`）、`heroes` → `hero`、`logos` → `logo`、`icons` → `icon`；
     - 将 SGDB 优选图片排在候选数组首位，保留 Steam CDN URL 作为 fallback；若 SGDB 返回 401/404/429/超时，仅记录 `warn` 日志并自动降级使用 Steam 官方 CDN 图片，不阻断整个刮削流程。
4. **连通性测试（`test`）**：
   - 请求轻量接口校验 Steam Store 可达性；若启用了 SteamGridDB 且填了 Key，同时校验 SGDB Key 有效性并在 `message` 中分别给出结果。

### 6.2 官方 `vndb` 插件（Galgame / 视觉小说）

官方 `plugins/vndb/` 插件基于 **VNDB Kana API v2**，官方公开免费、**开箱免 API Key**，可直接用于 Galgame 游戏库实测与多插件优先级编排验证。

- **清单要点（`plugin.toml`）**：
  - `id = "vndb"`、`capabilities = ["metadata", "artwork"]`、`external_id_key = "vndb"`
  - `allowed_hosts = ["api.vndb.org", "t.vndb.org"]`
- **可配置项（`[[settings]]`）**：

| 参数键 | 类型 | 默认值 | 可选值与说明 |
| --- | --- | --- | --- |
| `title_lang` | `select` | `"zh-Hans"` | `"zh-Hans"` / `"zh-Hant"` / `"ja"` / `"en"`；优先展示标题语言，缺失时按 `zh-Hans → zh-Hant → ja → en → 默认 title` 依次回退 |
| `max_sexual_level` | `select` | `"2"` | `"0"` 全年龄 / `"1"` 轻度 / `"2"` 全部；过滤封面与截图的 `sexual` 分级上限 |
| `max_violence_level` | `select` | `"1"` | `"0"` / `"1"` / `"2"`；过滤暴力分级上限 |
| `tag_spoiler_level` | `select` | `"0"` | `"0"` 无剧透 / `"1"` 轻度剧透 / `"2"` 全部；控制导入 `steam.tags` 的标签剧透等级上限 |

1. **搜索（`search`）**：
   - 若 `query` 匹配 `^v?\d+$`（如 `"v17"` 或 `"17"`）或 `ctx.external_ids.vndb` 已存在（自动刮削场景），直接按 `["id", "=", "v..."]` 精确查询 `POST https://api.vndb.org/kana/vn`。
   - 否则按 `["search", "=", query]` 调用 `POST https://api.vndb.org/kana/vn`，请求字段 `id,title,alttitle,released,titles{lang,title,official,main},image{url,sexual,violence}`，返回前 10 条候选（优先展示 `title_lang` 对应译名，副标题附带发行年份与日文原名 `alttitle`）。
   - 候选的 `aliases` 收集 `title`、`alttitle` 和 `titles[].title` 中所有非空标题并去重。
2. **元数据与图片提取（`fetch`）**：
   - 调用 `POST https://api.vndb.org/kana/vn` 查询详情字段：`id,title,alttitle,released,description,titles{lang,title,official,main},developers{name,original},tags{name,rating,spoiler},image{url,sexual,violence},screenshots{url,sexual,violence,thumbnail}`。
   - **元数据映射**：
     - `title`：按 `title_lang` 偏好从 `titles` 选取（主标题 / 官方译名优先，回退 `alttitle` / `title`）。
     - `summary`：清洗 VNDB 简介中的轻量 BBCode（`[url=...]...[/url]`、`[b]`/`[i]`/`[spoiler]` 等）为纯文本。
     - `tags`：筛选 `spoiler <= tag_spoiler_level` 且按 `rating` 降序取前 12 个高分标签（可选附带首个开发商名便于筛选）。
     - `external_id`：写入 `meta.json` 的 `external_ids.vndb`（格式如 `"v17"`）。
   - **封面与图片映射**：
     - `cover_p`：主封面 `image.url`（当 `sexual <= max_sexual_level` 且 `violence <= max_violence_level` 时入选）。
     - `hero` / `cover_wide`：从符合分级阈值的 `screenshots[].url` 中选取（优先选横屏高清截图作为 `hero` 与 `cover_wide` 候选）。
     - `logo` / `icon`：VNDB 不提供透明 Logo 与方形图标，留空（若库配置了 `["vndb", "steam"]`，可由后续插件按需补全）。
3. **连通性测试（`test`）**：
   - 调用 `GET https://api.vndb.org/kana/stats` 校验 VNDB API 可达性。

---

## 7. 落盘合并策略、原子事务与索引刷新

### 7.1 名称清洗与自动匹配阈值

- 宿主提供确定性的轻量文件夹名清洗函数 `clean_search_query(folder_name)`：
  - 剥离末尾括号中的常见版本号、日期与打包标识（如 `(v1.0.9)`、`[Build 12345]`、`v2.3.1`、`Portable` 等），折叠多余空白与下划线。
  - 若清洗后为空则回退原 `folder_name`。
- 自动刮削（单游戏 `auto` 与整库批量）时，优先直接使用既有 `external_ids[plugin.external_id_key]`。对搜索候选分别计算展示标题和各别名的规范化名称相似度（大小写与标点归一化后的精确匹配与编辑距离比值），取最高分。候选置信度达到 `0.99` 时直接用置信度计分，上限为 `1.0`。所有候选低于阈值（默认 `0.72`）时标记为 `unmatched`。

### 7.2 两档合并策略（参考 Jellyfin）

写入目标严格限定在 `<data_dir>/meta/<item_id>/`：

| 字段 / 资产 | `fill_missing`（仅补缺失，默认） | `replace_all`（全量覆盖） |
| --- | --- | --- |
| `title` / `sort_title` | 仅在 `meta.json` 缺失或为空时写入 | 使用刮削返回非空值覆盖 |
| `summary` | 仅在为空时写入 | 使用刮削返回非空值覆盖 |
| `steam.tags` | 仅在原列表为空时写入 | 使用刮削返回非空列表覆盖 |
| `version` | 仅在原值为空且来源提供时写入 | 仅在来源明确提供非空值时覆盖（否则保留） |
| `external_ids[k]` | 仅在该 `k` 不存在时写入 | 按键更新本次 `k`（不清空其他来源 ID） |
| `launch.*` / `steam.proton.*` | **始终保留本地配置，不覆盖** | **始终保留本地配置，不覆盖** |
| `assets/<slot>` | 仅在该槽位当前无文件时下载写入 | 下载成功时覆盖写入并清理同槽位旧扩展名文件；下载失败时保留旧文件 |

### 7.3 原子落盘与索引刷新

1. 所有文件写入使用同目录临时文件 + `flush` + `rename`，避免并发读取或异常中断产生半截 `meta.json` 或损坏图片。
2. `replace_all` 覆盖封面时，仅在新文件完成魔数校验与 `rename` 成功后，再删除同槽位其他扩展名的旧文件（如原有 `cover_p.png` 被新 `cover_p.jpg` 替换时清理 `cover_p.png`）。
3. 落盘完成后立即调用 `catalog::load_single_game_meta`（或复用现有单游戏元数据重载辅助）与 `Catalog::reload_game_meta`，同步更新内存索引、库 `preview_covers` 与 `ETag`，无需触发全库重扫。

---

## 8. 批量刮削任务调度与 HTTP API 契约

### 8.1 批量任务调度（`jobs.rs`）

- 任务状态仅驻留内存（`VecDeque<ScrapeJobSnapshot>` 保留最近 20 条已完成任务），遵循无数据库原则。
- 启动后台扫描的每个库、后台单库扫描和管理员全量重扫在更新索引后自动检查刮削。已启用刮削的库仅将 `has_metadata == false` 的游戏加入 `fill_missing` 任务。待刮削列表为空或同库已有活跃任务时跳过。
- **状态机**：`queued` → `running` → `completed` | `cancelled` | `failed`。
- **并发与限流**：
  - 同库防重入：同一 `library_id` 同时只允许存在 1 个未完成批量任务（手动创建任务冲突时返回 `409 Conflict`）。
  - 单游戏互斥锁：`ScraperManager` 维护按 `item_id` 的异步互斥表，防止单游戏手动刮削与整库批量任务并发写同一个 `meta.json`。
  - 并发度默认 `2`（固定低并发），遇到 HTTP `429` 或瞬时 `5xx` 时执行短退避重试（最多 2 次）。
- **取消机制**：支持随时调用取消接口触发 `CancellationToken`（`tokio::sync::watch`），已完成的游戏结果保留，剩余条目停止调度并标记为 `cancelled`。

### 8.2 HTTP API 契约

以下路由全部挂载于 `admin_routes`，继承 `require_auth` + `require_admin` + `csrf_protect` 保护。

| 方法与路径 | 说明 | 关键请求/响应 |
| --- | --- | --- |
| `GET /api/v1/admin/plugins` | 获取全局网络配置、已加载插件列表（含设置项 schema 与脱敏值）与加载错误 | `200`: `{ network, plugins, errors }` |
| `PUT /api/v1/admin/plugins/settings` | 更新全局网络配置（`proxy_url`、`request_timeout_secs`） | `200`: `{ network }`；非法代理 URL 返回 `400` |
| `PUT /api/v1/admin/plugins/{id}` | 更新指定插件启停状态与参数值 | 请求 `{ enabled?, values? }`；`secret` 键省略保留、传 `""` 清空 |
| `POST /api/v1/admin/plugins/{id}/test` | 执行插件 `test(ctx)` 连通性测试 | `200`: `{ ok, message, duration_ms }` |
| `POST /api/v1/admin/plugins/reload` | 重新扫描加载内置与 `<data_dir>/plugins/` 外置插件 | `200`: `{ plugins, errors }` |
| `POST /api/v1/admin/libraries` / `PUT /api/v1/admin/libraries/{id}` | 扩展现有库 CRUD，支持读写 `scraper` 字段 | 沿用现有契约，返回含 `scraper` 的库配置 |
| `POST /api/v1/admin/games/{id}/scrape/search` | 单游戏搜索候选 | 请求 `{ plugin_id?, query? }` → `200` 返回 `{ query, candidates, errors }`。候选沿用原字段并附带 `plugin_id`、`plugin_name`，聚合搜索的失败条目包含 `plugin_id`、`plugin_name`、`message`。 |
| `POST /api/v1/admin/games/{id}/scrape/apply` | 应用用户选定的候选 | 请求 `{ plugin_id, external_id, mode?, want_artwork? }` → `200`: `{ game, updated_fields, updated_assets, warnings }` |
| `POST /api/v1/admin/games/{id}/scrape/auto` | 按指定插件或库默认优先级自动匹配并落盘 | 请求 `{ plugin_id?, mode? }` → `200`: `{ status, plugin_id?, matched_id?, game?, warnings }` |
| `POST /api/v1/admin/libraries/{id}/rescan` | 单库扫描并按颗粒度自动联动刮削 | 可选请求 `{ mode?: "incremental" \| "fill_missing" \| "replace_all" }`（默认 `incremental` 仅补全未刮削游戏）；响应在原字段基础上新增 `scrape_job` 与 `scrape_conflict`（已有活跃任务时目录扫描仍返回 `200`） |
| `POST /api/v1/admin/libraries/{id}/scrape` | 创建整库批量刮削异步任务（兼容保留） | 请求 `{ mode?, plugin_ids? }` → `202`: `{ job }`；同库已有任务返回 `409` |
| `GET /api/v1/admin/scrape/jobs` | 列出活跃与最近完成的批量任务 | `200`: `{ jobs }` |
| `GET /api/v1/admin/scrape/jobs/{job_id}` | 查询单个任务详情与每条游戏结果 | `200`: `{ job }`（含 `items` 明细） |
| `POST /api/v1/admin/scrape/jobs/{job_id}/cancel` | 请求取消运行中的批量任务 | `200`: `{ job }` |

---

## 9. Web 前端交互设计（Fluent Design 2）

保持与既有 Fluent Design 2 视觉风格一致，最小化改动范围：

1. **控制台侧栏独立「插件」页签与专属设置页（`AppShell.vue`、`ConsoleView.vue`、`PluginDetailView.vue`、`router.ts`）**：
   - 刮削能力由 `core` 提供，插件仅作为数据源/扩展能力提供者。控制台侧栏（`AppShell.vue`）新增独立「插件」导航项（`/console?tab=plugins`），系统概览页顶部不再插入「刮削插件」入口按钮。
   - **插件列表页（`ConsoleView.vue` `tab=plugins`）**：仅展示插件卡片网格（名称、版本、描述、来源标签 `内置`/`外置`、能力标签 `元数据`/`艺术图`、基础启停开关、进入设置页按钮）；顶部仅保留「网络设置」（打开代理/超时弹窗）与「重新加载插件」按钮；加载异常提示条保持可见。
   - **插件专属设置页（`/console/plugins/:id`，`PluginDetailView.vue`）**：承载该插件的基础信息、允许访问域名、参数表单（支持 `string`/`boolean`/`select`/`secret` 脱敏保留与清空）、保存、启停开关与连通性测试，并由 `router.ts` 的管理员权限守卫统一覆盖所有 `/console/*` 路由（拦截普通用户）。
2. **游戏库编辑器（`LibraryEditorDialog.vue`）新增「元数据刮削」区块**：
   - 沿用现有可折叠配置区模式，提供：启用开关、插件优先级排序、默认策略（`仅补全缺失` / `全量覆盖`）、首选元数据语言。
3. **统一扫描游戏库入口与卡片内嵌进度（`ConsoleView.vue`、`LibraryScrapeDialog.vue`、`LibraryView.vue`）**：
   - 参考 Jellyfin，游戏库管理卡片（主按钮与右上角菜单）及 `LibraryView.vue` 操作栏均统一为单一「扫描游戏库」/「扫描此库」入口，不再拆分“扫描”和“刮削”两个按钮。
   - 点击弹出统一扫描弹窗（`LibraryScrapeDialog.vue`），提供三档颗粒度：`incremental`（增量扫描，扫描新增并补全未刮削游戏，默认）、`fill_missing`（补全缺失元数据，扫描目录并补全全库缺失项）、`replace_all`（全量刷新元数据，覆盖全库元数据与封面但保留本地 `launch`/`proton`）。未启用刮削时仍允许执行目录扫描并明确提示。
   - **刮削进度直接内嵌在对应游戏库卡片上**：活跃任务在封面底部叠加细进度条、禁用该库重复触发按钮并显示实时计数；卡片内同步展示状态标题、进度条、统计计数（成功/跳过/未匹配/失败）、取消按钮及可折叠明细列表。
4. **单游戏刮削弹窗（`GameScrapeDialog.vue`）**：
   - 从 `GameDetailView.vue` 与 `GameManageDrawer.vue` 均可一键打开「在线刮削」。
   - 加载库配置后自动聚合搜索。可修改游戏名或输入 Steam AppID、VNDB ID 重搜，使用「全部」和来源 Chip 即时筛选 Jellyfin 式 2:3 海报墙。
   - 卡片显示来源徽章、标题、年份/副标题和外部 ID，图片缺失或加载失败时用标题首字占位。部分来源失败时在网格上方显示提示，其余候选仍可应用。
   - 点击卡片选中，双击或点击「应用所选」时使用该候选的插件和外部 ID。底部保留 `仅补全缺失` / `全量覆盖` 策略和按库配置执行的「一键自动匹配」。
   - 成功后立即刷新详情页/抽屉数据与封面缓存版本参数，并展示更新字段与 warnings 提示。

---

## 10. 分阶段施工计划与验收标准（DoD）

| 阶段 | 范围 | 验收标准 |
| --- | --- | --- |
| **阶段 1：配置模型与 Lua 沙箱宿主** | 引入 `mlua` 与 `reqwest`；扩展 `LibraryConfig.scraper`；实现 `plugin/manifest.rs`、`plugin/settings.rs`、`plugin/http.rs`、`plugin/runtime.rs` 及单测 | 沙箱禁用 `io`/`os`/`package` 验证通过；内存/超时限制生效；`allowed_hosts` 与私网 IP 拦截生效；`settings.json` 原子读写与 secret 脱敏单测通过 |
| **阶段 2：官方 `steam` / `vndb` 插件与原子落盘** | 编写官方 `plugins/steam/{plugin.toml,main.lua}` 与 `plugins/vndb/{plugin.toml,main.lua}` 并通过 `rust-embed` 内嵌；实现 `plugin/writer.rs`（清洗、相似度、`fill_missing`/`replace_all`、原子写入与 `Catalog::reload_game_meta`）与 `plugin/mod.rs` | 模拟 HTTP 响应覆盖 Steam 搜索/详情/HTML 清洗、SteamGridDB 增强与失败降级，以及 VNDB 搜索/多语言标题回退/BBCode 清洗/分级过滤；两档合并策略保护 `launch`/`proton` 验证通过；封面替换旧扩展名清理正确 |
| **阶段 3：HTTP API 与整库批量任务** | 实现 `plugin/jobs.rs`（防重入、单游戏互斥、低并发限流、取消）；在 `core/src/api.rs` 挂载全部插件与刮削路由 | 集成测试覆盖鉴权/CSRF、插件 CRUD/测试/重载、库 `scraper` 配置读写、单游戏搜索/应用/自动匹配、批量任务并发冲突 `409` 与取消流程 |
| **阶段 4：Web 前端全链路 UI** | 扩展 `web/src/api.ts`；新增 `GameScrapeDialog.vue`；更新 `ConsoleView.vue`、`LibraryEditorDialog.vue`、`LibraryView.vue`、`GameDetailView.vue`、`GameManageDrawer.vue` | `npm --prefix web run typecheck` 与 `npm --prefix web run build` 零错误通过 |
| **阶段 5：联调验证与文档收尾** | 完整 `cargo fmt`/`clippy`/`test` 与单二进制 release 构建检查；更新 `progress.md` 与必要的用户使用文档 | `core/` 全部检查与测试通过；独立二进制内嵌官方 `steam` 插件且无需外部插件目录即可加载 |

### 10.1 完成定义（DoD）

1. 游戏源目录全程只读零污染，所有刮削写入严格收口于 `<data_dir>/meta/<item_id>/`。
2. 无数据库依赖，插件配置与凭据持久化于 `<data_dir>/plugins/settings.json` 且 API 严格脱敏。
3. 官方内置 `steam` 与 `vndb` 双插件均开箱可用，支持不同游戏库独立配置提供者优先级；`steam` 支持元数据 + 官方封面，并在填写可选 SteamGridDB API Key 时自动增强 5 类素材且失败平滑降级，`vndb` 免 Key 支持多语言标题回退、BBCode 清洗与分级过滤。
4. `fill_missing` 与 `replace_all` 两种策略均严格保护 `launch.*` 与 `steam.proton.*` 本地运行配置。
5. `core/` 通过 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`；`web/` 通过类型检查与生产构建。
