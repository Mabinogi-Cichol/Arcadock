# 第一梯队多语言刮削源（ScreenScraper / GOG / Bangumi / IGDB）与插件 API 引导施工记录

> 状态：已完成
> 关联设计：[design.md](design.md)
> 分支：`feature/scraper-tier1-multilang`

## 阶段检查表

- [x] 阶段 0：四大源实时接口与 CDN 探测、认证/多语言字段核实与脱敏夹具留存
- [x] 阶段 1：宿主与插件页通用能力补强（Manifest 引导字段、`arcadock.cache` 内存 TTL 缓存、ScreenScraper 限流、ROM 文件指纹提示、Web 插件详情页引导渲染）
- [x] 阶段 2：Bangumi 内置刮削插件实现与离线单测
- [x] 阶段 3：GOG 内置刮削插件实现与离线单测
- [x] 阶段 4：IGDB 内置刮削插件实现与离线单测
- [x] 阶段 5：ScreenScraper 内置刮削插件实现与离线单测 + `core/src/plugin/mod.rs` 内置插件断言更新
- [x] 阶段 6：全量验证门禁（`cargo fmt/clippy/test`、Web 构建、`web-ui-verify` 截图验收与真实联网 `inspect scrape` 冒烟）
- [x] 阶段 7：移除 `igdb` 与 `screenscraper`（含清理 `outbound.rs` 专属限流与更新测试断言）
- [x] 阶段 8：实现 `libretro` 免 Key 复古 ROM 刮削插件与离线单测
- [x] 阶段 9：实现 `nintendo-switch` 免 Key 多语言 Switch 刮削插件与离线单测
- [x] 阶段 10：实现 `hasheous` 免 Key ROM 哈希识别插件与离线单测
- [x] 阶段 11：全量验证门禁（`cargo fmt/clippy/test`、9 个免 Key 内置插件断言、真实联网 `inspect scrape` 冒烟与归档）

## 进展日志

### 2026-12-29
- 根据用户确认，将立项范围修正为「第一梯队」4 个多语言刮削源：`ScreenScraper`、`GOG`、`Bangumi`、`IGDB`，并同步重命名分支为 `feature/scraper-tier1-multilang`。
- 完成旧目录清理、新 [design.md](design.md) 与本进度文档落盘及 [docs/features/README.md](../README.md) 索引更新。
- 当前处于方案评审阶段，**未修改任何业务代码**；等待用户确认设计方案后再进入阶段 0 施工。
- 用户确认启动全部阶段分批施工（每阶段完成后提交 Git）。
- **阶段 0 实测结论（已通过）**：
  - **Bangumi**（`api.bgm.tv`、`lain.bgm.tv`）：`POST /v0/search/subjects?limit=3`（携带 `User-Agent` 与 `filter.type=[4]`）正常返回 `data[].{id, name, name_cn, date, images}`；`GET /v0/subjects/{id}` 正常返回 `summary`、`meta_tags`、`tags`、`images.{small,grid,large,medium,common}` 与 `infobox`（含 `中文名`、`别名`、`平台`、`游戏类型`、`开发`、`发行`、`发行日期` 等）。
  - **GOG**（`catalog.gog.com`、`api.gog.com`、`images.gog-statics.com`、`*.gog-statics.com`）：`GET /v1/catalog?query=Witcher&productType=in:game,pack&locale=zh-Hans&countryCode=CN&limit=2` 正常返回简体中文 `title`、`releaseDate`（`YYYY.MM.DD`）、`developers`、`publishers`、`coverVertical`、`coverHorizontal`、`screenshots`；`GET /products/{id}?expand=description,screenshots&locale=zh-Hans` 返回 `description.{lead,full}`（HTML）、`images.{background,logo,logo2x,icon,sidebarIcon}`（协议相对 `//images-[1-4].gog-statics.com/...`）与 `screenshots[].formatted_images[].image_url`。
  - **IGDB**（`id.twitch.tv`、`api.igdb.com`、`images.igdb.com`）：`POST /oauth2/token` 返回 HTTP `400`（缺凭据，端点可达）；`POST /v4/games` 返回 HTTP `401`（未鉴权，端点可达）。
  - **ScreenScraper**（`api.screenscraper.fr`、`neoclone.screenscraper.fr`、`media.screenscraper.fr`）：`GET /api2/jeuInfos.php?output=json&romtype=rom&romnom=test.nes` 返回 HTTP `400`（`Champ systemeid obligatoire si aucun CRC`，端点可达）。
- **阶段 1 完成（Codex 会话 `01a2c248-f21d-7b80-b65e-93037a4b2a9f`）**：
  - `manifest.rs`：新增 `required`、`help_url`（校验 `https://` 与非空 host）、`help_label`。
  - `runtime.rs` / `registry.rs`：提供按插件 ID 隔离的进程内 TTL 缓存 `arcadock.cache.{get,set,delete}`（64 条/插件、16 KiB/值上限）。
  - `outbound.rs`：配置 `api.screenscraper.fr` 保守限流 `(1, 1s, 1)`。
  - `runtime.rs` / `scrape.rs`：新增可选 `PluginContext.rom_file` 指纹提示（仅对 ≤64 MiB 的单文件 `SourceKind::Rom` 流式计算 `crc32`，同次刮削跨 provider 复用）。
  - `web/src/api/plugins.ts` / `PluginDetailView.vue`：同步字段并渲染必填/可选徽标、未填必填凭据提示与安全 HTTPS 外链。
  - 验证：`cargo test --lib plugin::` 87 项通过、`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过；`web/` 当前 `node_modules/.pnpm/vite@6.4.6` 入口缺失，留待阶段 6 修复依赖后统一执行构建与截图验收。
- **阶段 2 完成（Codex 会话 `01a2c252-a343-7311-ab64-a882b6061a00`）**：
  - 新增 `plugins/bangumi/{plugin.toml,main.lua}`，支持免 Key 查询全年龄游戏、中文库优先 `name_cn` 并保留 `original_title`、`bgm:`/`bgm=` ID 直达、`infobox` 开发/发行商解析、标签去重、`cover_p` 映射、可选 `access_token`（带生成引导链接）与 `include_nsfw` 开关及 `test(ctx)`。
  - 更新 `core/src/plugin/mod.rs` 内置插件断言并补充 `MockTransport` 离线单测。
  - 验证：`cargo test --lib plugin::` 88 项通过、`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过。
- **阶段 3 完成（Codex 会话 `01a2c257-7751-7732-937b-371b50fa8890`）**：
  - 新增 `plugins/gog/{plugin.toml,main.lua}`，支持免 Key 多 `locale` 搜索与详情、`fallback_language` 回退补齐标题/简介、HTML 标签清洗、`gog:`/`gog=` ID 直达、协议相对 URL 归一化、五槽封面与最多 16 张 `screenshots` 截图画廊及 `test(ctx)`。
  - 更新 `core/src/plugin/mod.rs` 内置插件断言并补充 GOG `MockTransport` 离线单测。
  - 验证：`cargo test --lib plugin::` 89 项通过、`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过。
- **阶段 4 完成（Codex 会话 `01a2c25c-6e12-7872-a947-ec276cd44e10`）**：
  - 新增 `plugins/igdb/{plugin.toml,main.lua}`，支持 Twitch OAuth2 自动换取并缓存 Token（复用 `arcadock.cache`）、32 个内置平台映射、`igdb:`/`igdb=` 直达、`game_localizations` 中文地区标题与封面优先、`alternative_names` 别名去重、公司角色解析、`civil_from_days` 日期格式化、16 张截图上限、必填凭据引导外链及 `test(ctx)`。
  - 更新 `core/src/plugin/mod.rs` 内置插件断言并补充 2 项 `MockTransport` 离线单测。
  - 验证：`cargo test --lib plugin::` 91 项通过、`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过。
- **阶段 5 完成（Codex 会话 `01a2c261-7989-70c0-bdb2-d9c493ada3da`）**：
  - 新增 `plugins/screenscraper/{plugin.toml,main.lua}`，覆盖 30 个合法复古平台 ID（核对 `mastersystem`、`pcengine` 等正式 ID）、`ss:`/`ss=` 直达、基于 `ctx.rom_file` CRC32 与文件大小的精确直达 + 标题搜索回退、原生多语言 `noms`/`synopsis`/`genres` 与分区媒体映射、必填/可选凭据与申请引导外链及 `test(ctx)`（零泄漏校验）。
  - 更新 `core/src/plugin/mod.rs` 内置 8 插件列表断言并补充 3 项 `MockTransport` 离线单测。
  - 验证：`cargo test --lib plugin::` 94 项通过、`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过。
- **阶段 6 完成（全量门禁、UI 多模态验收与联网冒烟）**：
  - 修正 `core/tests/http.rs` 中旧的 4 插件列表断言与下标 `[2]` 取 `steam` 断言（改为完整 8 插件列表与按 ID 查找）；`web/src/views/PluginDetailView.vue` 为 `help_url` 外链补充 `.plugin-help-link` 强调色与下划线。
  - 重建 `web/node_modules` 后验证：`pnpm --dir web typecheck && pnpm --dir web build` 通过。
  - `cargo fmt --manifest-path core/Cargo.toml --all -- --check`、`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 通过；独立 `CARGO_TARGET_DIR` 下 `core` 集成测试 `tests/http.rs` 74 项（首次 73/74，修正断言后重跑通过）及 `plugin::` 94 项单测通过。
  - `web-ui-verify`（Mock 模式，覆盖 `/console/plugins/igdb` 与 `/console/plugins/bangumi`，`dark,light` × `desktop,mobile`）两轮硬指标全为 `0`（`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`），经 `read_file` 看图核验通过。
  - 真实联网冒烟（`arcadock.exe inspect scrape --online`）：`plugin_load_errors: []`（8 个内置插件全加载）；`bangumi` 精确匹配 `塞尔达传说 缩小帽`（ID `718`，`score: 1.0`）并返回 `巫师2：国王刺客` 等中文候选；`gog` 返回 `巫师2：国王刺客加强版` 等中文候选；`igdb` 与 `screenscraper` 未配置凭据时均在 `0 ms` 零请求返回清晰中文引导提示。
  - 后续可观测优化：`gog` 在用英文关键词查询返回中文译名时可进一步补充 `slug`/英文原名作为候选 `aliases` 以提升跨语言自动匹配命中率。

### 2026-12-30（方案调整评审）
- 用户要求：删除 2 个需要 API Key 的源（`igdb`、`screenscraper`），并实现免 Key ROM 源插件（`Libretro Thumbnails`、`Switch TitleDB/官方目录`、`Hasheous`）。
- 前置只读实测结论：
  - **Libretro Thumbnails**：`thumbnails.libretro.com` 的 GBA `Named_Boxarts/` 索引返回 HTTP `200`（约 `1.07 MB`，小于 4 MiB 限制），可解析 HTML 索引按区域匹配并直接构造 PNG URL。
  - **Switch 官方目录 / TitleDB**：`blawar/titledb` 的 `HK.zh.json` 高达 `57.5 MB`（超宿主 4 MiB 限制），`tinfoil.media` 为 SPA 空壳页；改用轻量实测可用的三大免 Key 端点：`www.nintendo.com/hk/data/json/switch_software.json`（`521 KB`）、`raw.githubusercontent.com/blawar/titledb/master/CN.zh.json`（`264 KB`）、`search.nintendo.jp/nintendo_soft/search.json`（官方实时搜索 API，含简介与 `img-eshop.cdn.nintendo.net` 封面）。
  - **Hasheous**：`/api/v1/MetadataProxy/IGDB/*` 需 Key（`401`），`/api/v1/Lookup/ByHash/crc/{crc}?returnAllSources=true` 与 `/api/v1/Healthcheck` 完全免 Key（实测 `D445F698` 返回 HTTP `200`，含 `name`、`AIDescription` 与 `Logo` 图片 ID）。
- 已完成 [design.md](design.md)、本进度文档与 [docs/features/README.md](../README.md) 更新；**本轮未修改任何业务代码**，等待用户确认后再开始阶段 7~11 施工。
- **阶段 7 完成（Codex 会话 `01a2c292-f91f-7710-a1eb-7c1a132ecfae`）**：
  - 删除 `plugins/igdb/` 与 `plugins/screenscraper/`；清理 `core/src/plugin/outbound.rs` 中 `api.screenscraper.fr` 专属限流与单测（保留阶段 1 通用能力）。
  - 更新 `core/src/plugin/mod.rs`（移除 5 项离线单测，断言 6 个内置插件）与 `core/tests/http.rs`（断言 6 个内置插件）。
  - 验证：`cargo test --lib plugin::` 88 项通过、`scraper_settings_redact_credentials_and_survive_reload` 通过、`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过。
- **阶段 8 完成（Codex 会话 `01a2c296-7674-7c12-ba9e-cbb35ae87eb0`）**：
  - 新增 `plugins/libretro/{plugin.toml,main.lua}`，覆盖 26 个已核实复古平台 ID，解析 `Named_Boxarts/` HTML 索引、按语言区域偏好排序、剥离括号清洗标题、映射 `cover_p`（`Named_Boxarts`）与 `screenshots`（`Named_Snaps`/`Named_Titles`）及 `test(ctx)`。
  - 更新 `core/src/plugin/mod.rs`（断言 7 插件 + 2 项离线单测）与 `core/tests/http.rs`（断言 7 插件）。
  - 验证：`cargo test --lib plugin::` 90 项通过、`scraper_settings_redact_credentials_and_survive_reload` 通过、`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过。
- **阶段 9 完成（Codex 会话 `01a2c29c-1224-7283-b2c3-c913752df0be`）**：
  - 新增 `plugins/nintendo-switch/{plugin.toml,main.lua}`，组合国行简中 TitleDB（`CN.zh.json`）、港台繁中官方目录（`switch_software.json`）与日区官方实时搜索 API（`search.nintendo.jp`），支持按语言自动排序检索、`nsuid:`/TitleID 直达、`cn:`/`hk:`/`jp:` 区域 ID、按请求筛选封面与截图及 `test(ctx)`。
  - 更新 `core/src/plugin/mod.rs`（断言 8 插件 + 离线单测）与 `core/tests/http.rs`（断言 8 插件）。
  - 验证：`cargo test --lib plugin::` 91 项通过、`scraper_settings_redact_credentials_and_survive_reload` 通过、`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过。
  - 备注：宿主自动匹配当前以裸 `nsuid` 比较带区域前缀的候选 ID（后续可优化为剥离区域前缀或在 `id_patterns` 侧统一归一化）。
- **阶段 10 完成（Codex 会话 `01a2c2a1-29e2-7dd2-81e3-d9b7559c1d67`）**：
  - 新增 `plugins/hasheous/{plugin.toml,main.lua}`，覆盖 26 个已核实复古平台 ID，仅使用免 Key 公开端点 `/api/v1/Lookup/ByHash/crc/{crc}` 与 `/api/v1/Healthcheck`，按手动 `crc:` / `external_ids.hasheous` / `ctx.rom_file.crc32` 顺序精确识别（无 CRC 零请求返回空），映射 `AIDescription` 与 `Logo`。
  - 更新 `core/src/plugin/mod.rs`（断言全部 9 个免 Key 内置插件 + 离线单测）与 `core/tests/http.rs`（断言 9 插件）。
  - 验证：`cargo test --lib plugin::` 92 项通过、`scraper_settings_redact_credentials_and_survive_reload` 通过、`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过。
- **阶段 11 完成（全量门禁与真实联网冒烟）**：
  - 独立 `CARGO_TARGET_DIR` 下通过：`cargo fmt --manifest-path core/Cargo.toml --all -- --check`、`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings`、`cargo test --manifest-path core/Cargo.toml`（含 `tests/http.rs` 74/74 全过与 `plugin::` 92 项单测）以及 `cargo build --bin arcadock`。
  - 真实联网冒烟（`arcadock.exe inspect scrape --online`）：`plugin_load_errors: []`（9 个免 Key 内置插件全加载），`errors: []`：
    - GBA 库（`hasheous` + `libretro` + `bangumi`）：`hasheous` 占位 ROM 平滑未命中；`libretro` 命中 `Legend of Zelda, The - The Minish Cap`（USA/Europe）；`bangumi` 命中 `718 塞尔达传说 缩小帽`。
    - Switch 库（`nintendo-switch`）：同时命中港台繁中官方目录（`hk:70010000034768`、`hk:70010000009162`）与日区官方实时搜索 API（`jp:70010000084617`、`jp:70010000028021`）。
    - PC 库（`bangumi` + `gog`）：均返回简体中文 `巫师2` 候选。
  - 至此，Arcadock 内置 9 个刮削源（`bangumi`、`dlsite`、`getchu`、`gog`、`hasheous`、`libretro`、`nintendo-switch`、`steam`、`vndb`）实现 **0 个强制要求 API Key** 开箱即用。
- **跨源匹配优化完成**：
  - `plugins/nintendo-switch/main.lua`：显式 `nsuid[:=]<14位数字>` 直达时返回裸 14 位 ID（与宿主 `id_patterns` 归一化对齐，命中自动匹配豁免逻辑），未指定区域时按 `preferred_region(ctx)` 顺序检索。
  - `plugins/gog/main.lua`：在 `catalog` 搜索候选中将 `row.slug` 规范化为英文 `aliases`（零额外 HTTP 请求，提升中文库下英文目录名匹配得分）。
  - `core/src/plugin/mod.rs`：补充对应断言；`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib plugin::` 全绿。
