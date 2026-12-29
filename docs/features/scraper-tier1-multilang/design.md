# 第一梯队多语言刮削源（ScreenScraper / GOG / Bangumi / IGDB）与插件 API 引导设计方案

> 状态：待实现（设计评审中）
> 基线分支：`main`，功能分支：`feature/scraper-tier1-multilang`

## 1. 背景与目标

Arcadock 现有内置刮削源为 `steam`、`vndb`、`dlsite`、`getchu`。结合已落地的多平台 ROM 托管能力与“优先支持多语言”的目标，本功能一次立项补完**第一梯队 4 个核心多语言刮削源**，并同步建设插件 API 凭据配置与获取引导能力：

1. **Bangumi 内置刮削插件（`bangumi`）**：免 Key 开箱即用（可选填 Access Token 解锁 NSFW/R18 条目），全平台覆盖（PC + 主机/掌机 ROM），提供高质量简体中文译名、简介与社区标签。
2. **GOG 内置刮削插件（`gog`）**：免 API Key，聚焦 PC 免安装 / DRM-Free / 老 PC 游戏，支持多 `locale` 原生标题、简介、标签与官方封面/截图画廊。
3. **IGDB 内置刮削插件（`igdb`）**：行业最全结构化全平台游戏总库，支持 Twitch OAuth2 自动换 Token、多语言本地化标题/分区封面与全平台映射，适合作为跨平台兜底骨架。
4. **ScreenScraper 内置刮削插件（`screenscraper`）**：复古主机/掌机/街机 ROM 首选主力，原生多语言标题/简介/分区封面，支持卡带类单文件 ROM 哈希（CRC32 + 文件大小）精确直达。
5. **插件 API 配置项与获取引导（通用宿主 + Web 端）**：扩展 `plugin.toml` 的 `[[settings]]` Schema，在插件详情页清晰展示必填/可选徽标、未配置提醒与官方申请链接引导，并配合「保存并测试连接」闭环验证。

## 2. 范围边界与 Non-Goals

- **不改变既有默认刮削源列表**：维持默认行为稳定，由管理员在控制台按游戏库显式勾选启用与排序。
- **不破坏现有插件契约**：`plugin.toml` 与 `PluginContext` 新增字段均为可选且向后兼容（`api_version` 保持 `1`），现有 `steam`、`vndb`、`dlsite`、`getchu` 插件无需改动即可继续运行。
- **不改 SQLite 表结构**：继续沿用现有 `plugin_settings` 持久化与 `<data_dir>/meta/` 存储结构；ROM 文件指纹在刮削阶段按需计算，不改动扫描器与数据库 Schema。
- **Non-Goals**：
  - 本期不拆分独立 `SteamGridDB` 插件，也不接入第二/第三梯队数据源（`Switch TitleDB`、`Epic Games Store`、`TheGamesDB`、`MobyGames` 等另行立项）；
  - 不在宿主中实现 OAuth2 交互式浏览器登录授权流或代办第三方账号注册；
  - 不引入全局多语言翻译引擎或第三方机翻服务。

## 3. Jellyfin 对照与刻意差异

参照 [docs/positioning.md](../../positioning.md)「Jellyfin 功能对照参考」：

- **对齐点**：
  - **Dashboard > Plugins**：4 个新源通过内置插件自动发现机制出现在插件列表与独立详情页，配置项由 `plugin.toml` 的 `[[settings]]` 数据驱动渲染。
  - **Library > Metadata / Image Providers**：保持按游戏库勾选与优先级排序，支持多源互补编排（例如 PC 库 `Steam → GOG → Bangumi → IGDB`，ROM 库 `ScreenScraper → Bangumi → IGDB`）。
  - **Item > Identify / Refresh Metadata**：复用统一匹配引擎、`FillMissing` / `ReplaceAll` 语义及手动识别抽屉。
- **刻意差异与理由**：
  - Jellyfin 插件说明多为自由文本，缺乏结构化的必填标识与申请引导链接；Arcadock 在 `PluginSettingSchema` 上增加 `required`、`help_url`、`help_label`，在插件详情页提供未配置警示、安全外链与测试连接闭环。
  - 针对 ScreenScraper 严格限流与 IGDB 的 OAuth2 Token 复用需求，宿主提供最小化的按域名保守限流与进程内 TTL 缓存（`arcadock.cache`）。
  - 针对 ROM 哈希精确匹配场景，仅在刮削阶段对 ≤ 64 MiB 的单文件 ROM 按需计算 `crc32`，避免全库扫描拖慢或侵入数据库。
  - 视觉延续 Fluent Design 2，保持单二进制轻量交付。

## 4. 详细技术方案

### 4.1 插件 API 配置项与获取引导（通用宿主 + Web 端）

**涉及文件**：`core/src/plugin/manifest.rs`、`web/src/api/plugins.ts`、`web/src/views/PluginDetailView.vue`。

1. **Manifest Schema 扩展（向后兼容）**：
   - 在 `PluginSettingSchema` 新增三个可选字段：
     - `required: bool`（默认 `false`）；
     - `help_url: Option<String>`（在 `PluginManifest::parse` 中严格校验必须为合法的 `https://` URL，拒绝 `http://`、`javascript:` 等不安全协议）；
     - `help_label: Option<String>`（外链文案，缺省时前端使用默认文案）。
2. **Web 插件详情页渲染（`PluginDetailView.vue`）**：
   - `web/src/api/plugins.ts` 的 `PluginSettingSchema` 同步新增 `required?: boolean`、`help_url?: string | null`、`help_label?: string | null`。
   - 对配置项展示「必填」/「可选」徽标。
   - 当存在未填写的必填 `string` 或 `secret` 配置项时，展示醒目的配置引导提示，说明填写完成后可点击「保存并测试连接」验证。
   - 当配置项存在 `help_url` 时，在说明区渲染安全新标签页外链（`target="_blank" rel="noopener noreferrer"`），配合 `description` 中的分步申请说明引导用户获取凭据。

### 4.2 面向第一梯队源的最小通用宿主能力

**涉及文件**：`core/src/plugin/runtime.rs`、`core/src/plugin/http.rs`、`core/src/plugin/registry.rs`、`core/src/plugin/outbound.rs`、`core/src/plugin/scrape.rs`。

1. **进程内插件临时缓存（`arcadock.cache`）**：
   - 提供按插件 ID 隔离的轻量进程内存 TTL 缓存：`arcadock.cache.get(key)`、`arcadock.cache.set(key, value, ttl_secs)`（可选 `delete(key)`）。
   - 不落盘、限制单插件条目数与值大小上限，主要用于 IGDB 缓存 Twitch OAuth2 Bearer Token，避免批量刮削重复换取 Token 触发限流。
2. **按域名保守限流（`outbound.rs`）**：
   - 在 `OutboundLimits::for_url` 中为 `api.screenscraper.fr` 配置保守限流（如 `1 req/s`、`in_flight = 1`），防止免费账号并发超限返回 `429`/`430`。
   - IGDB 沿用既有默认 `4 req/s`，与官方限额一致。
3. **ROM 文件指纹提示（`PluginContext.rom_file`，按需计算）**：
   - 在 `PluginContext` 新增可选字段 `rom_file: Option<RomFileHint>`（包含 `file_name`、`file_size`、`crc32`）。
   - 仅当目标游戏为单文件 ROM（非目录/非多碟聚合）且文件大小不超过阈值（默认 ≤ `64 MiB`）时，在刮削调用前按需流式计算 `crc32` 传入；超过阈值的光盘镜像（如 PS2/Switch 等）跳过哈希，自动走名称 + 平台搜索。
   - 不改动扫描器与 SQLite 表结构，保持实现克制。

### 4.3 Bangumi 内置刮削插件

**新增文件**：`plugins/bangumi/plugin.toml`、`plugins/bangumi/main.lua`。

1. **Manifest（`plugins/bangumi/plugin.toml`）**：
   - `api_version = 1`、`id = "bangumi"`、`name = "Bangumi"`、`external_id_key = "bangumi"`；
   - `capabilities = ["metadata", "artwork"]`；
   - `supported_platforms = []`（全平台 PC + 主机/掌机 ROM）；
   - `id_patterns = [{ prefix = "bgm", separators = [":", "="] }]`；
   - `allowed_hosts = ["api.bgm.tv", "lain.bgm.tv"]`。
2. **多语言策略**：
   - 调用 Bangumi OpenAPI v0（`POST /v0/search/subjects` 限定 `filter.type = [4]` 游戏分类，`GET /v0/subjects/{id}`），携带规范 `User-Agent`。
   - 中文库优先 `name_cn`（回退 `name`）；日文库优先 `name`；始终保留 `original_title`。
   - 解析 `summary`、`date` → `release_date`、`meta_tags`/`tags` → `tags`、`infobox`（开发商/发行商/别名）及 `images.large`/`common` → `cover_p`。
3. **配置与引导**：
   - 基础查询**免 Key 开箱即用**。
   - `access_token`（`secret`, `required = false`, `help_url = "https://next.bgm.tv/demo/access-token"`, `help_label = "前往 Bangumi 生成访问令牌"`）解锁 NSFW/R18 条目。
   - `include_nsfw`（`boolean`, 默认 `false`）。
   - 实现 `test(ctx)` 验证基础连通性，若已填 `access_token` 则同步验证令牌有效性。

### 4.4 GOG 内置刮削插件

**新增文件**：`plugins/gog/plugin.toml`、`plugins/gog/main.lua`。

1. **Manifest（`plugins/gog/plugin.toml`）**：
   - `api_version = 1`、`id = "gog"`、`name = "GOG"`、`external_id_key = "gog"`；
   - `capabilities = ["metadata", "artwork"]`；
   - `supported_platforms = ["pc"]`；
   - `id_patterns = [{ prefix = "gog", separators = [":", "="] }]`；
   - `allowed_hosts` 在阶段 0 实测收敛（候选：`catalog.gog.com`、`api.gog.com`、`*.gog-statics.com`）。
2. **多语言策略**：
   - **免 API Key**；通过公开 Catalog 搜索与 Product 详情接口按 `ctx.language`（映射 `zh-Hans`/`zh-Hant`/`ja-JP`/`en-US` 等）请求原生多语言标题、HTML 清洗后简介、开发商/发行商、发售日与标签；缺失字段按 `ctx.fallback_language` 回退。
   - 图片映射：`coverVertical` → `cover_p`、`coverHorizontal` → `cover_wide`、`backgroundImage` → `hero`、`logo` → `logo`、`screenshots` → `screenshots`（复用现有独立截图画廊）。
3. **配置项与探活**：
   - `country_code`（`select`, 默认 `CN`, 选项 `CN`/`HK`/`US`/`JP`/`GB`）与 `test(ctx)` 连通性检查。

### 4.5 IGDB 内置刮削插件

**新增文件**：`plugins/igdb/plugin.toml`、`plugins/igdb/main.lua`。

1. **Manifest（`plugins/igdb/plugin.toml`）**：
   - `api_version = 1`、`id = "igdb"`、`name = "IGDB"`、`external_id_key = "igdb"`；
   - `capabilities = ["metadata", "artwork"]`；
   - `supported_platforms = []`（全平台覆盖 PC 与 32 个内置主机/掌机平台映射）；
   - `id_patterns = [{ prefix = "igdb", separators = [":", "="] }]`；
   - `allowed_hosts = ["id.twitch.tv", "api.igdb.com", "images.igdb.com"]`。
2. **认证与多语言策略**：
   - 使用 `client_id` + `client_secret` 通过 `POST https://id.twitch.tv/oauth2/token`（`grant_type=client_credentials`）自动换取 Bearer Token，并写入 `arcadock.cache` 缓存复用。
   - 通过 Apicalypse 查询 `games`、`game_localizations`（优先匹配库语言对应地区如中国/台湾/香港/日本/全球的本地化标题与本地化封面）、`alternative_names`（提取多语言别名供搜索匹配与 `original_title`）、`involved_companies`（区分 developer/publisher）、`genres`/`themes`、`cover`/`artworks`/`screenshots`（`t_cover_big` / `t_1080p` / `t_screenshot_big`）。
   - 在说明中明确标注简介（`summary`）以英文为主，推荐与 Bangumi / GOG 编排互补。
3. **配置与引导**：
   - `client_id`（`string`, `required = true`, `help_url = "https://dev.twitch.tv/console/apps"`, `help_label = "前往 Twitch 开发者控制台创建应用"`）。
   - `client_secret`（`secret`, `required = true`）。
   - 在描述中附带分步申请说明；实现 `test(ctx)` 校验凭据有效性（未配置时返回明确引导错误，不发无效请求）。

### 4.6 ScreenScraper 内置刮削插件

**新增文件**：`plugins/screenscraper/plugin.toml`、`plugins/screenscraper/main.lua`。

1. **Manifest（`plugins/screenscraper/plugin.toml`）**：
   - `api_version = 1`、`id = "screenscraper"`、`name = "ScreenScraper"`、`external_id_key = "screenscraper"`；
   - `capabilities = ["metadata", "artwork"]`；
   - `supported_platforms` 覆盖内置复古主机/掌机/街机平台（映射到 ScreenScraper `systemeid`）；
   - `id_patterns = [{ prefix = "ss", separators = [":", "="] }]`；
   - `allowed_hosts = ["api.screenscraper.fr", "neoclone.screenscraper.fr", "media.screenscraper.fr"]`（阶段 0 实测收敛）。
2. **匹配与多语言策略**：
   - 存在 `ctx.rom_file`（CRC32 + 文件大小）时优先调用 `jeuInfos.php` 哈希精确直达；否则（或未命中时）调用 `jeuRecherche.php` 按标题 + `systemeid` 搜索。
   - **原生多语言**：按库语言优先级回退提取标题（`noms`）、简介（`synopsis`，支持 `zh`/`ja`/`en` 等）、分类（`genres`）、开发商/发行商、发售日。
   - 分区媒体映射：`box-2D` → `cover_p`、`fanart` → `hero`、`wheel`/`wheel-hd` → `logo`、`ss`/`sstitle` → `screenshots`。
3. **配置与引导**：
   - 提供 `dev_id`（`string`, `required = true`）、`dev_password`（`secret`, `required = true`）、`user_id`（`string`, `required = false`）、`user_password`（`secret`, `required = false`）配置项（具体必填边界在阶段 0 实测确认）。
   - 附带 `https://www.screenscraper.fr/membreinscription.php` 注册与开发者凭据申请引导外链及说明。
   - 实现 `test(ctx)` 凭据/配额校验（未填必填凭据时返回清晰引导错误，不发无效请求）。

## 5. 分阶段实施计划

- **阶段 0：四大源实时接口与 CDN 探测、认证/多语言字段核实与脱敏夹具留存**
  - **范围**：联网实测 Bangumi、GOG、IGDB、ScreenScraper 接口文档/公开端点与 CDN 域名、认证字段边界与限流响应。
  - **产出**：确认最终 `allowed_hosts`、多语言参数与脱敏夹具，记录结论至 `progress.md`。
  - **验证标准**：4 个源的请求路径、响应结构与必填凭据边界均已核实。

- **阶段 1：宿主与插件页通用能力补强**
  - **范围**：`core/src/plugin/{manifest,runtime,http,registry,outbound,scrape}.rs`、`web/src/api/plugins.ts`、`web/src/views/PluginDetailView.vue`。
  - **核心改动**：Manifest 引导字段与 `https://` 校验；`arcadock.cache` 内存 TTL 缓存；`api.screenscraper.fr` 保守限流；按需计算的 `PluginContext.rom_file` 指纹提示；Web 插件详情页必填/可选徽标、未配置提示与安全外链渲染。
  - **验证标准**：对应 Rust 单测（Manifest URL 校验、TTL 缓存、限流策略、ROM 指纹阈值）与 `web/` 类型检查通过。

- **阶段 2：Bangumi 内置刮削插件实现与离线单测**
  - **范围**：`plugins/bangumi/{plugin.toml,main.lua}` 及离线单测。
  - **核心改动**：实现搜索、`bgm:`/`bgm=` ID 直达、多语言标题与 `infobox` 解析、可选 `access_token` 与 `test(ctx)`。
  - **验证标准**：离线单测覆盖中文/日文优先、原名保留、NSFW 过滤、封面映射与无 Key/有 Key 探活。

- **阶段 3：GOG 内置刮削插件实现与离线单测**
  - **范围**：`plugins/gog/{plugin.toml,main.lua}` 及离线单测。
  - **核心改动**：实现多 `locale` 搜索与详情、语言回退、HTML 清洗、`gog:`/`gog=` ID 直达、五槽及 `screenshots` 映射与 `test(ctx)`。
  - **验证标准**：离线单测覆盖多语言回退、封面与截图画廊映射及错误状态处理。

- **阶段 4：IGDB 内置刮削插件实现与离线单测**
  - **范围**：`plugins/igdb/{plugin.toml,main.lua}` 及离线单测。
  - **核心改动**：实现 Twitch OAuth2 Token 换取与 `arcadock.cache` 缓存、Apicalypse 查询、`game_localizations` 与 `alternative_names` 多语言提取、全平台映射与未配置凭据引导。
  - **验证标准**：离线单测覆盖 Token 缓存复用、本地化标题/封面优先、别名提取与未填凭据引导报错。

- **阶段 5：ScreenScraper 内置刮削插件实现与离线单测 + 内置插件断言更新**
  - **范围**：`plugins/screenscraper/{plugin.toml,main.lua}`、`core/src/plugin/mod.rs`。
  - **核心改动**：实现 `rom_file` CRC32 哈希直达与名称搜索回退、平台 `systemeid` 映射、多语言 `noms`/`synopsis` 与分区媒体映射、凭据引导与 `test(ctx)`，更新 `core/src/plugin/mod.rs` 内置插件列表断言。
  - **验证标准**：离线单测覆盖哈希直达、无哈希搜索、多语言回退、分区媒体映射与未填凭据引导报错。

- **阶段 6：全量验证门禁与端到端闭环自验**
  - **范围**：全仓库检查、Web UI 多模态截图验收与真实联网冒烟。
  - **验证标准**：
    - `core/`：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全部通过；
    - `web/`：TypeScript 类型检查与生产构建通过；
    - **Web UI 验收**：按 `.agents/skills/web-ui-verify/SKILL.md` 核验插件详情页的必填/可选徽标、未配置引导提示、安全外链与免 Key 插件渲染；
    - **端到端闭环自验**：对免 Key 的 Bangumi 与 GOG 执行真实联网 `inspect scrape` 冒烟；对 IGDB 与 ScreenScraper 验证未填凭据时的友好引导报错（若环境提供凭据则补充联网冒烟）。

## 6. 验收标准

1. **内置插件就绪**：控制台插件列表自动发现 `bangumi`、`gog`、`igdb`、`screenscraper` 四个新插件，既有 `steam`、`vndb`、`dlsite`、`getchu` 保持正常。
2. **多语言能力达标**：Bangumi 支持中文译名/简介优先与原名保留；GOG 支持多 `locale` 请求与回退；IGDB 支持 `game_localizations`/`alternative_names` 多语言标题与分区封面；ScreenScraper 支持原生多语言 `noms`/`synopsis`/分区媒体。
3. **API 配置与引导闭环**：需要 API 凭据的配置项清晰标注必填/可选，未填必填凭据时给出醒目引导提示，附带 `https://` 安全申请外链与「保存并测试连接」验证。
4. **宿主能力克制且可靠**：`arcadock.cache` 有效复用 OAuth2 Token；`api.screenscraper.fr` 限流生效；ROM 文件仅在 ≤ 64 MiB 单文件时按需计算 CRC32。
5. **验证门禁全绿**：`cargo fmt`、`cargo clippy`、`cargo test`、`web` 类型检查与构建、`web-ui-verify` 及冒烟验证全部通过并记入 `progress.md`。
