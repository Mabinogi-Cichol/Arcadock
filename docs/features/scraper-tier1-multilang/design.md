# 多语言免 Key 刮削源（Bangumi / GOG / Libretro / Switch / Hasheous）与插件 API 引导设计方案

> 状态：设计评审中（方案调整：移除需 Key 的 `igdb` / `screenscraper`，改接 3 个 100% 免 Key ROM 源）
> 基线分支：`main`，功能分支：`feature/scraper-tier1-multilang`

## 1. 背景与目标

本分支在前期已完成阶段 0 ~ 阶段 6（宿主通用能力、`bangumi`、`gog`、`igdb`、`screenscraper`）。结合用户最新确认——**希望全部内置源开箱免 Key 可用，不强制要求用户申请 API 凭据**——本轮在当前未合并分支上调整方案：

1. **保留已完成的通用能力与免 Key 源**：
   - 阶段 1 的通用宿主与插件页 API 引导能力（`required`/`help_url`/`help_label`、`arcadock.cache`、`PluginContext.rom_file` CRC32）全部保留（仅移除 `outbound.rs` 中不再使用的 `api.screenscraper.fr` 专属限流）；
   - 阶段 2 `bangumi`（免 Key + 可选 `access_token`）与阶段 3 `gog`（免 Key）全部保留。
2. **移除 2 个强制要求 API Key 的源**：
   - 移除 `plugins/igdb/` 与 `plugins/screenscraper/` 及对应离线单测，实现 **全部内置刮削源 0 个强制要求 API Key**。
3. **新增 3 个 100% 免 Key 的 ROM 刮削源（均经阶段 0/调整前实时接口探测与 4 MiB 宿主限制核实）**：
   - **`libretro`**（Libretro Thumbnails）：免 Key、无限流，覆盖全复古主机/掌机/街机盒装封面与实机截图；
   - **`nintendo-switch`**（Switch 官方目录与 TitleDB）：免 Key，组合港台繁中官方目录、国行简中 TitleDB 与日区官方实时搜索 API，支持原生简繁日多语言与 TitleID 直达；
   - **`hasheous`**（Hasheous ROM 哈希精确识别源）：免 Key，复用 `ctx.rom_file.crc32` 或 `crc:` 直达，补齐复古 ROM 哈希精确识别、简介与封面。

## 2. 范围边界与 Non-Goals

- **全部内置源零强制 Key**：移除后内置 9 个插件（`bangumi`、`dlsite`、`getchu`、`gog`、`hasheous`、`libretro`、`nintendo-switch`、`steam`、`vndb`）全部可开箱使用（仅 `steam`、`bangumi` 保留可选增强凭据）。
- **不改变既有默认刮削源列表**：由管理员在控制台按游戏库显式勾选启用与排序。
- **不改宿主 4 MiB HTTP 响应上限与 32 MiB Lua 内存上限**：所有新增免 Key 源均严格筛选在宿主限制内的轻量接口。
- **不改 SQLite 表结构**：沿用既有 `plugin_settings` 与 `<data_dir>/meta/` 存储结构。
- **Non-Goals**：
  - 不接入需要 Client API Key 的 Hasheous `/api/v1/MetadataProxy/IGDB/*` 端点（实测返回 `401 Unauthorized`）；
  - 不直接拉取 `blawar/titledb` 57.5 MB 的 `HK.zh.json`（超出宿主 4 MiB 响应与 Lua 内存限制）；
  - 不抓取 `tinfoil.media`（实测为 SPA 空壳页）。

## 3. Jellyfin 对照与刻意差异

参照 [docs/positioning.md](../../positioning.md)「Jellyfin 功能对照参考」：

- **对齐点**：
  - **Dashboard > Plugins**：所有免 Key 新源通过内置插件自动发现机制呈现，配置项由 `plugin.toml` 的 `[[settings]]` 数据驱动渲染。
  - **Library > Metadata / Image Providers**：按游戏库勾选与优先级排序，支持多源互补编排（例如复古 ROM 库：`Hasheous` → `Bangumi` → `Libretro`，Switch 库：`Switch 官方目录与 TitleDB` → `Bangumi`）。
  - **Item > Identify / Refresh Metadata**：复用统一匹配引擎、`FillMissing` / `ReplaceAll` 语义及手动识别抽屉。
- **刻意差异与理由**：
  - 保留通用 `required` / `help_url` / `help_label` API 引导能力，便于 `steam`/`bangumi` 的可选增强凭据及未来第三方外置插件复用。
  - 针对 ROM 哈希精确识别，仅在刮削阶段对 ≤ 64 MiB 单文件 ROM 按需计算 `crc32` 传入 `PluginContext.rom_file`，零侵入扫描器与数据库。

## 4. 详细技术方案

### 4.1 移除 `igdb` 与 `screenscraper`（清理强制 Key 源）

- 删除 `plugins/igdb/{plugin.toml,main.lua}` 与 `plugins/screenscraper/{plugin.toml,main.lua}`。
- 清理 `core/src/plugin/outbound.rs` 中针对 `api.screenscraper.fr` 的专属限流分支与对应单测，保留通用 `OutboundLimits` 逻辑不变。
- 更新 `core/src/plugin/mod.rs` 与 `core/tests/http.rs` 中的内置插件列表断言及对应单测。

### 4.2 Libretro Thumbnails 免 Key 复古 ROM 插件（`plugins/libretro/`）

1. **Manifest（`plugins/libretro/plugin.toml`）**：
   - `api_version = 1`、`id = "libretro"`、`name = "Libretro Thumbnails"`；
   - `capabilities = ["metadata", "artwork"]`、`external_id_key = "libretro"`；
   - `allowed_hosts = ["thumbnails.libretro.com"]`；
   - `supported_platforms`：覆盖内置复古主机/掌机/街机平台（映射到 Libretro 官方系统目录名，如 `gba` → `"Nintendo - Game Boy Advance"`、`nes` → `"Nintendo - Nintendo Entertainment System"`、`snes` → `"Nintendo - Super Nintendo Entertainment System"`、`psx` → `"Sony - PlayStation"` 等，施工时逐一核对 `core/src/catalog/platform.rs` 正式平台 ID）。
   - 配置项：可选区域偏好 `region_priority`（默认随库语言自动选择）。
2. **核心实现（实测约束）**：
   - 实测 `https://thumbnails.libretro.com/Nintendo%20-%20Game%20Boy%20Advance/Named_Boxarts/` 返回 HTTP `200`，HTML 索引约 `1.07 MB`（安全小于宿主 `4 MiB` 限制）。
   - `M.search(ctx, query)`：根据 `ctx.platform` 定位系统目录，拉取 `Named_Boxarts/` 目录索引 HTML，解析 `<a href="*.png">`，执行关键词匹配并按语言偏好区域排序（如中文库优先 `(China)` / `(Taiwan)` / `(Hong Kong)` / `(Japan)` / `(USA)` / `(World)` / `(Europe)`）；返回最多 10 条候选（`id` 为 `系统名/文件名不含.png` 或完整文件名，`thumb_url` 指向对应 `Named_Boxarts` PNG）。
   - `M.fetch(ctx, req)`：按 `req.want_artwork` 与 `req.slots` 映射：
     - `cover_p` → `Named_Boxarts/<name>.png`
     - `screenshots` → `Named_Snaps/<name>.png`、`Named_Titles/<name>.png`
     - 并返回清洗后的规范化 `title`（剥离尾部区域括号块）。
   - `M.test(ctx)`：对默认系统 `Named_Boxarts/` 发起轻量化检查验证连通性。

### 4.3 Switch 官方目录与 TitleDB 免 Key 插件（`plugins/nintendo-switch/`）

1. **Manifest（`plugins/nintendo-switch/plugin.toml`）**：
   - `api_version = 1`、`id = "nintendo-switch"`、`name = "Switch (eShop / TitleDB)"`；
   - `capabilities = ["metadata", "artwork"]`、`supported_platforms = ["switch"]`；
   - `external_id_key = "nintendo_switch"`；
   - `id_patterns = [{ prefix = "nsuid", separators = [":", "="] }]`；
   - `allowed_hosts = ["www.nintendo.com", "raw.githubusercontent.com", "search.nintendo.jp", "img-eshop.cdn.nintendo.net", "assets.nintendo.com"]`（阶段 9 施工前核实港台目录图片域名并最终收敛）。
2. **多源轻量组合（实测结论）**：
   - `https://www.nintendo.com/hk/data/json/switch_software.json`（HTTP `200`，约 `521 KB`，港台繁中官方软件目录）；
   - `https://raw.githubusercontent.com/blawar/titledb/master/CN.zh.json`（HTTP `200`，约 `264 KB`，国行简中 TitleDB，含 16 位 TitleID 精确直达、简介、图标、Banner 与截图）；
   - `https://search.nintendo.jp/nintendo_soft/search.json?q=...&limit=10&opt_hard=1_HAC`（HTTP `200`，日区官方实时搜索 API，实测返回 `id`、`title`、`maker`、`pdate`、`genre`、`text` 完整简介、`iurl` 封面哈希 `https://img-eshop.cdn.nintendo.net/i/{iurl}.jpg`）。
   - 配合 `arcadock.cache` 避免单次批量刮削重复拉取 HK/CN 静态 JSON（受 16 KiB 单值限制，仅按需缓存命中摘要或直接依赖轻量请求）。
3. **多语言策略**：
   - 中文库（`zh-Hans` / `zh-Hant`）优先匹配国行简中 `CN.zh.json` 与港台繁中 `switch_software.json`，未命中时回退日区 `search.nintendo.jp` 实时搜索；日文库优先 `search.nintendo.jp`。
   - 支持 `nsuid:<id>` / `nsuid=<id>` 或 16 位 TitleID 精确直达。
   - `M.test(ctx)`：探测日区搜索 API（`limit=1`）连通性。

### 4.4 Hasheous 免 Key ROM 哈希精确识别插件（`plugins/hasheous/`）

1. **Manifest（`plugins/hasheous/plugin.toml`）**：
   - `api_version = 1`、`id = "hasheous"`、`name = "Hasheous"`；
   - `capabilities = ["metadata", "artwork"]`、`external_id_key = "hasheous"`；
   - `id_patterns = [{ prefix = "crc", separators = [":", "="] }]`；
   - `allowed_hosts = ["hasheous.org"]`；
   - `supported_platforms`：复古单文件 ROM 平台（排除 `pc`）。
2. **核心实现（实测结论）**：
   - 实测 `GET /api/v1/Lookup/ByHash/crc/D445F698?returnAllSources=true` **完全免 Key 返回 HTTP `200`**，包含 `id`、`name`、`publisher`、`platform`、`attributes`（含 `AIDescription` 游戏简介、`Logo` 图片 ID `518097...` 对应 `/api/v1/images/<id>`）；而 `/api/v1/MetadataProxy/IGDB/*` 需 Key（401），明确不使用。
   - `M.search(ctx, query)`：
     - 优先使用 `crc:<8位hex>` / `crc=<8位hex>` 或 `ctx.rom_file.crc32` 调用 `GET https://hasheous.org/api/v1/Lookup/ByHash/crc/{crc}?returnAllSources=true`；
     - 命中即返回 `{ id = crc, title = data.name, thumb_url = logo_url, confidence = 1 }`；
     - 无 `crc32` 时平滑返回空列表 `{}`（不报错、不发无效请求）。
   - `M.fetch(ctx, req)`：按 CRC32 查询并返回 `name`、`summary`（`attributes` 中 `AIDescription`）、`publishers` 及 `cover_p`（`Logo` 图片 URL）。
   - `M.test(ctx)`：调用 `GET https://hasheous.org/api/v1/Healthcheck` 校验连通性。

## 5. 分阶段实施计划

> 阶段 0 ~ 阶段 6 已完成并提交；以下延续编号执行方案调整与免 Key 新源落地：

- **阶段 7：移除 `igdb` 与 `screenscraper`（含清理 `outbound.rs` 专属限流与更新测试断言）**
  - **范围**：删除 `plugins/igdb/`、`plugins/screenscraper/`；修改 `core/src/plugin/{outbound,mod}.rs`、`core/tests/http.rs`。
  - **验证标准**：`cargo test --manifest-path core/Cargo.toml --lib plugin::`、`cargo test --test http scraper_settings_redact_credentials_and_survive_reload` 通过。

- **阶段 8：实现 `libretro` 免 Key 复古 ROM 刮削插件与离线单测**
  - **范围**：新建 `plugins/libretro/{plugin.toml,main.lua}`；修改 `core/src/plugin/mod.rs`。
  - **验证标准**：离线单测覆盖 HTML 索引解析、区域偏好排序、剥离括号标题及 `cover_p` / `screenshots` 映射。

- **阶段 9：实现 `nintendo-switch` 免 Key 多语言 Switch 刮削插件与离线单测**
  - **范围**：先实测确认港台目录 JSON 字段与图片域名，再新建 `plugins/nintendo-switch/{plugin.toml,main.lua}`；修改 `core/src/plugin/mod.rs`。
  - **验证标准**：离线单测覆盖国行 `CN.zh.json`、港台 `switch_software.json`、日区 `search.nintendo.jp`、`nsuid:` 直达与封面/简介映射。

- **阶段 10：实现 `hasheous` 免 Key ROM 哈希识别插件与离线单测**
  - **范围**：新建 `plugins/hasheous/{plugin.toml,main.lua}`；修改 `core/src/plugin/mod.rs`（更新最终 9 个免 Key 内置插件断言）。
  - **验证标准**：离线单测覆盖 `ctx.rom_file.crc32` 精确直达、`crc:` 查询、无 CRC 平滑返回空、`AIDescription`/`Logo` 映射及 `/api/v1/Healthcheck` 探活。

- **阶段 11：全量验证门禁与真实联网冒烟归档**
  - **范围**：全量 `cargo fmt`、`cargo clippy`、`cargo test`、更新 `progress.md` / `README.md` 与 Git 提交。
  - **验证标准**：
    - `core/`：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿；
    - 真实联网 `arcadock.exe inspect scrape --online` 冒烟：确认 9 个内置插件零错误加载，`bangumi`、`gog`、`libretro`、`nintendo-switch`、`hasheous` 均可免 Key 正常探活与查询。

## 6. 验收标准

1. **零强制 API Key**：内置 9 个刮削插件（`bangumi`、`dlsite`、`getchu`、`gog`、`hasheous`、`libretro`、`nintendo-switch`、`steam`、`vndb`）无任何强制要求 API Key 的源，`igdb` 与 `screenscraper` 已彻底移除。
2. **多语言与 ROM 覆盖**：`bangumi`（全平台中文）、`gog`（PC 多语言）、`nintendo-switch`（简繁日官方/TitleDB）、`libretro`（全复古封面/截图）、`hasheous`（CRC32 精确识别）均通过离线单测与联网冒烟。
3. **验证门禁全绿**：`cargo fmt`、`cargo clippy`、`cargo test` 与真实联网冒烟全部通过并记录至 `progress.md`。
