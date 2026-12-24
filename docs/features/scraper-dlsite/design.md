# DLsite 刮削源插件（含内嵌 ID 直达与独立截图画廊）设计方案

> 状态：待实现（设计评审中）
> 基线分支：`main`（`dcbda56`），独立 Worktree：`feature/scraper-dlsite`

## 1. 背景与目标

Arcadock 现有内置刮削源为 Steam 与 VNDB。针对日系同人与商业独立游戏场景，本功能新增内置 **DLsite** 刮削源插件，并同步补齐两项通用能力：

1. **DLsite 内置 Lua 插件**：支持按 `RJ`/`VJ` 作品 ID 直达及关键词搜索，拉取结构化元数据、官方封面与作品预览样图。
2. **目录名内嵌外部 ID 自动直达**：解决 `[RJ01234567] 游戏名`、`游戏名 (RJ123456)` 等常见命名在标题清洗前丢失 ID、无法自动直达的问题。
3. **独立的 `screenshot`（游戏预览图集，多图）资产能力**：补齐后端模型、磁盘扫描与分发、管理员增删 API、插件 v1 多图写入契约，以及 Web 详情页画廊灯箱与素材管理区，避免将多张实机样图混入 `hero` / `cover_wide`。

## 2. 范围边界与 Non-Goals

- **作品专区范围**：仅覆盖游戏与视觉小说相关专区：`maniax`、`home`、`pro`、`soft`；**完全排除 `books` / `BJ`**（搜索结果过滤与显式 `BJ` ID 查询均拒绝）。
- **不改 SQLite 表结构**：沿用 Filesystem as SSOT，预览图集以磁盘文件为唯一事实源，启动时从 `<data_dir>/meta/<item_id>/assets/screenshots/` 重建内存索引。
- **不破坏既有 5 槽契约**：保留 `AssetSlot`（`cover_p`、`cover_wide`、`hero`、`logo`、`icon`）单图槽定义与语义不变，现有 `steam` / `vndb` 插件无需修改即可兼容。
- **默认刮削源不变**：保持 `DEFAULT_SCRAPER_PROVIDERS` 仍为 Steam、VNDB，由管理员在控制台按游戏库显式启用与排序。
- **并行开发与最终整合策略**：本分支基于 `main`（`dcbda56`）在独立 worktree 中并行开发，前期不阻塞施工（DLsite 搜索路径编码先在 Lua 侧临时实现，或按最小兼容方式封装）；待会话 `1840951d-f90f-4621-ac1f-7e7c6e9e1341` 的 `feature/scraper-getchu` 完成后，在整合阶段统一收敛复用其通用宿主能力（`arcadock.encoding.percent_encode`、图片请求头 `AssetSource` / `download_image_with_headers` 与同源缩略图代理 `thumb_headers` / `plugin_thumb`），最终将两个功能分支一并合并回 `main`。
- **Non-Goals**：不新增独立的多图排序拖拽、视频预览、用户评论或 `screenshot` 的自动拼贴逻辑；不修改游戏库源目录（严格只读零侵入）；不将 DLsite 电子书/漫画/音频广播剧纳入首版支持范围。

## 3. Jellyfin 对照与刻意差异

参照 [docs/positioning.md](../../positioning.md)「Jellyfin 功能对照参考」：

- **对齐点**：
  - **Dashboard > Plugins**：DLsite 通过内置插件自动发现机制出现在插件列表与独立详情页，配置项由 `plugin.toml` 的 `[[settings]]` 数据驱动渲染。
  - **Library > Metadata / Image Providers**：保持库级刮削源勾选与优先级排序，不强制加入默认源。
  - **Item > Identify / Refresh Metadata**：单项手动识别与自动刮削复用统一匹配引擎与 `FillMissing` / `ReplaceAll` 语义。
  - **Item > Edit Images**：在现有「预配置与素材管理」抽屉（`GameManageDrawer.vue`）中集中管理封面槽位与预览图集。
- **刻意差异与理由**：
  - Jellyfin 面向影音场景，以单张 Primary / Backdrop 图片为主；游戏玩家在决定下载前高度依赖多张实机截图判断画风与玩法，因此独立新增有序多图 `screenshots` 集合并在游戏详情页提供横向/网格画廊与点击放大灯箱预览。
  - 视觉延续 Fluent Design 2（浅/深双主题、Mica/Acrylic），元数据与图集文件统一收口至 `<data_dir>/meta/`，保持单二进制轻量交付。

## 4. 详细技术方案

### 4.1 目录名内嵌 ID 自动直达（通用宿主能力）

**涉及文件**：`core/src/plugin/manifest.rs`、`core/src/plugin/matcher.rs`、`core/src/plugin/scrape.rs`、`core/src/plugin/inspect.rs`。

1. **当前限制**：`PluginManifest::explicit_id` 仅匹配**整串前缀+数字**，而 `build_search_queries` 会先剥离 `folder_name` 首尾括号块再传给插件，导致 `[RJ01234567] 游戏名` 等目录名无法提取显式 ID 直达。
2. **改进方案**：
   - 在 `build_search_queries` 剥离首尾括号之前，先对原始 `folder_name`（以及手动识别输入的原始查询串）按已启用插件的 `id_patterns` 规则执行带词边界与位数约束的扫描（例如 DLsite：`RJ`/`VJ` + 6 位或 8 位 ASCII 数字，大小写不敏感，前缀统一归一化为大写）。
   - **唯一性规则**：
     - 提取出**唯一 1 个**合法外部 ID（重复出现同一 ID 去重后仍算唯一）→ 交给对应插件的显式 ID 直达链路（沿用既有豁免标题阈值逻辑）。
     - 提取出**多个不同**外部 ID → 不自动直达，回退常规标题匹配或交由管理员手动识别。
   - **CLI 一致性**：`core/src/plugin/inspect.rs`（`inspect scrape`）复用同一提取逻辑，确保调试观测与运行态一致。

### 4.2 独立 `screenshot`（预览图集）后端模型、存储与 API

**涉及文件**：`core/src/catalog/{model.rs,meta_io.rs,scanner.rs,storage.rs,index.rs}`、`core/src/api/{catalog.rs,admin_games.rs,mod.rs}`。

1. **数据模型**：
   - 不向 `AssetSlot::ALL` 添加新变体，避免牵连现有按五槽遍历的所有调用点。
   - 在 `GameRecord` 新增独立有序集合 `screenshots`（如 `Vec<ScreenshotAsset>` 或 `BTreeMap<String, PathBuf>`，每项包含稳定 `id` 与已验证 `PathBuf`）。
2. **磁盘布局与容量限制**：
   - 存放路径：`<data_dir>/meta/<item_id>/assets/screenshots/<编号>.<ext>`（如 `01.webp`、`02.jpg`，编号按字典序/数值序排列）。
   - **稳定 ID 原则**：删除某张截图后保留空号、不重排其他文件编号，确保其他截图的 URL 与浏览器缓存不发生漂移；新增截图取当前最大编号 + 1。
   - **上限与校验**：默认单游戏上限 `N = 16`；单图沿用既有 10 MiB 限制与 PNG / JPEG / WebP 文件签名校验。
3. **扫描与缓存协商**：
   - `read_game_meta`（`meta_io.rs`）在调用 `read_game_assets` 后同步扫描 `assets/screenshots/`，仅收录普通文件及合法图片扩展名（按 `png`、`webp`、`jpg`、`jpeg`、`gif`、`avif` 识别）。
   - `from_storage` 启动恢复时沿用“DB 恢复游戏记录 + 磁盘重建图片与截图索引”机制，无需改动 SQLite schema。
   - 将图集的 `id`、扩展名、文件长度与修改时间并入 `asset_digest`（`index.rs`），自动复用现有 `Catalog::hash_game` 变更检测与列表 ETag。
4. **HTTP API 契约**：
   - **游戏列表接口**：保持不变，不返回 `screenshots`，控制列表 payload 体积。
   - **游戏详情接口**（`GET /api/v1/games/{id}`）：新增字段 `screenshots: [{ id, url }]`（无图时返回空数组 `[]`）。
   - **公开读路由**：`GET /api/v1/games/{id}/screenshots/{screenshot_id}`，经游戏库访问权限校验与内存索引 `Catalog` 查表后调用 `serve_asset`（`ServeFile`），严禁基于 URL 拼接磁盘路径；响应头沿用 `Cache-Control: private, max-age=300` 与 `Vary: Cookie`。
   - **管理员接口**：
     - `POST /api/v1/admin/games/{id}/screenshots`：上传并追加单张预览图，在 `edit_game` 库级写锁内校验容量上限 `N` 与文件签名，原子落盘后重读磁盘并刷新 Catalog。
     - `DELETE /api/v1/admin/games/{id}/screenshots/{screenshot_id}`：按 ID 删除对应文件，在 `edit_game` 写锁内刷新 Catalog。

### 4.3 插件 v1 契约扩展与写入语义

**涉及文件**：`core/src/plugin/{writer.rs,scrape.rs}`、`core/src/api/admin_plugins.rs`。

1. **请求与载荷兼容**：
   - 在 `FetchRequest.slots`（手动 `apply_scraper_game` 与自动 `auto_scrape_game` 共用的请求构造处）追加 `"screenshots"`。
   - 约定 `ScrapePayload.assets["screenshots"]` 为字符串数组，**按数组顺序表示多张预览图**（复用既有 `AssetUrls` 反序列化结构，`runtime.rs` 载荷类型无需破坏性变更）。
   - `writer.rs` 在 `AssetSlot::parse` 之前单独拦截处理 `"screenshots"` 键；其余 5 个单图槽继续保持“候选择一”语义。
   - 现有 `steam` / `vndb` 插件均将请求名转为集合并只消费自身认识的键，追加 `"screenshots"` 完全向后兼容。
2. **写入与回滚语义**：
   - 下载前对 URL 去重并截断至上限 `N = 16`；按顺序下载、校验文件签名并暂存至临时目录。
   - **`FillMissing`**：仅在当前游戏图集为空时提交暂存图集。
   - **`ReplaceAll`**：仅在新图集至少成功暂存 1 张时原子替换旧图集；若插件省略 `"screenshots"` 键或全部下载失败，则保留原有图集。
   - 提交阶段在 `edit_game` 库级写锁内复核容量并更新 Catalog。
3. **响应反馈结构**：
   - `ApplyResult` 与刮削 API 响应新增 `updated_screenshots: usize`，独立于既有 `updated_assets: Vec<AssetSlot>`。

### 4.4 DLsite 内置 Lua 插件设计

**新增文件**：`plugins/dlsite/plugin.toml`、`plugins/dlsite/main.lua`。
**同步更新**：`core/src/plugin/mod.rs`（更新 `loads_embedded_plugins_and_reloads_valid_overrides` 内置插件列表断言与依赖下标的断言）。

1. **Manifest（`plugins/dlsite/plugin.toml`）**：
   - `api_version = 1`、`id = "dlsite"`、`name = "DLsite"`、`external_id_key = "dlsite"`、`capabilities = ["metadata", "artwork"]`。
   - `id_patterns`：声明 `rj`、`vj`（`include_prefix = true`，6 位或 8 位数字），不包含 `bj`。
   - `allowed_hosts`：按阶段 0 实测收敛至 DLsite 站点与图片 CDN 域名。
   - `[[settings]]`：提供专区范围选项（默认覆盖 `maniax` / `home` / `pro` / `soft` 游戏与视觉小说，可选仅全年龄或仅 R18）。
2. **Lua 脚本（`plugins/dlsite/main.lua`）**：
   - **ID 规范化与排除**：仅接收 `RJ`/`VJ` + 6 位或 8 位 ASCII 数字，前缀转大写并保留数字前导零（字符串保存）；遇 `BJ` 或 `books` 专区作品直接拒绝。
   - **端点与抓取策略**：阶段 0 实测确认后优先采用纯 JSON 端点（候选：`/{section}/api/=/product.json?workno=...`、`/{section}/product/info/ajax?product_id=...`、`/{section}/fsr/ajax/=/language/{lang}/keyword/{query}`），仅在关键字段缺失且确有收益时做最小 HTML 补充。
   - **编码与多语言**：搜索路径中的关键词由 Lua 执行 UTF-8 百分号编码；按 `ctx.languages` 顺序请求本地化信息并保留日文原名作为 `original_title` 与别名；若实测需要年龄确认 Cookie，显式通过 `Cookie` 请求头传递。
   - **字段与图片映射**：
     - 元数据：`title`（本地化标题）、`original_title`（日文原名）、`developers`（社团/品牌）、`publishers`（仅站点明确区分发行方时填充）、`release_date`、`summary`、`tags`、`external_id`（规范化 `RJ`/`VJ` 号）。
     - 图片：`//img.dlsite.jp/...` 协议相对 URL 统一归一为 `https://...`；官方主图映射至封面槽位，作品样图写入 `assets.screenshots` 数组，不将样图混入 `hero` / `cover_wide`。
   - **连通性探活**：实现可选 `test(ctx)` 返回 `{ ok, message }`。

### 4.5 Web 详情页画廊、灯箱与管理抽屉

**涉及文件**：`web/src/api/games.ts`、`web/src/api/plugins.ts`、`web/src/views/GameDetailView.vue`、`web/src/components/GameManageDrawer.vue`、`web/src/components/GameScrapeDialog.vue`。

1. **详情页画廊与灯箱（`GameDetailView.vue`）**：
   - 在 **Hero 与标题操作区** 下方、**「包含内容」** 上方插入「预览图集」区块；仅在 `detail.screenshots.length > 0` 时渲染。
   - 以缩略图卡片按钮展示图集，点击打开基于现有 `BaseModal.vue` 的灯箱弹窗（封装原生 `showModal()`、Esc 与遮罩关闭），维护当前选中索引，支持上一张/下一张按钮、键盘 `ArrowLeft` / `ArrowRight` 切换及 `当前 / 总数` 页码指示。
2. **素材管理抽屉（`GameManageDrawer.vue`）**：
   - 在固定五槽「艺术图槽位」下方新增独立「预览图集」管理区，显示当前数量 / 上限（如 `3 / 16`）、缩略图列表、单张删除按钮与上传追加按钮（复用现有错误提示与详情刷新链路）。
3. **刮削结果反馈（`GameScrapeDialog.vue`）**：
   - `web/src/api/plugins.ts` 的 `ScrapeApplyResult` 新增 `updated_screenshots?: number`；弹窗结果提示中展示更新的预览图数量。

## 5. 施工阶段划分与验证门禁

- **阶段 0：DLsite 实时接口与图片 CDN 探测**
  - 在联网环境下实测详情 JSON、搜索接口、多语言 `locale`、年龄确认 Cookie、`img.dlsite.jp` 防盗链（无 `Referer` 浏览器预览与服务端下载）与下架/预告作品响应，留存脱敏夹具并确认最终 `allowed_hosts`。
- **阶段 1：宿主通用能力（内嵌 ID 直达 + `screenshot` 全链路）**
  - 完成 `manifest.rs` / `matcher.rs` / `scrape.rs` / `inspect.rs` 内嵌 ID 提取与直达；
  - 完成 `catalog/`、`api/`、`plugin/writer.rs` 独立 `screenshots` 集合、接口与插件写入语义，补齐 Rust 单测。
- **阶段 2：DLsite 内置 Lua 插件**
  - 新增 `plugins/dlsite/{plugin.toml,main.lua}`，更新 `core/src/plugin/mod.rs` 测试断言，基于阶段 0 脱敏夹具编写离线单测（覆盖 6/8 位 `RJ`/`VJ`、拒绝 `BJ`/`books`、跨区、多语言/原名、URL 归一化与样图映射）。
- **阶段 3：Web 详情页画廊、灯箱、素材管理与刮削反馈**
  - 更新 `web/src/api/` 与 3 个视图/组件，支持无图隐藏、灯箱切换、上传追加、单张删除与刮削反馈。
- **阶段 4：等待 `feature/scraper-getchu` 完工、整合通用能力与双分支合流回 `main`**
  - 等待会话 `1840951d-f90f-4621-ac1f-7e7c6e9e1341` 完成 `feature/scraper-getchu` 开发与验证；
  - 合并/变基整合通用宿主能力交集：
    1. 将 `plugins/dlsite/main.lua` 的路径百分号编码收敛至宿主 `arcadock.encoding.percent_encode`；
    2. 将 `screenshots` 多图下载链路与 `feature/scraper-getchu` 的 `AssetSource` / `download_image_with_headers` / `thumb_headers` 统一对接，消除 `core/src/plugin/{runtime,http,writer,mod}.rs` 与 `core/src/api/admin_plugins.rs` 的重复或冲突；
    3. 统一更新 `core/src/plugin/mod.rs` 内置插件断言（同时覆盖 `steam`、`vndb`、`getchu`、`dlsite`）；
  - 合流后执行全量回归验证（`cargo fmt`、`cargo clippy`、`cargo test`、Web 构建、`web-ui-verify` 及 Getchu + DLsite 联网冒烟），验证通过后将两个功能一并合并回 `main` 并清理独立 worktree。
- **验证门禁**：
  - `core/`：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`；
  - `web/`：TypeScript 类型检查与生产构建（`npm run build` / `vue-tsc`）；
  - **Web UI 验收**：按 `.agents/skills/web-ui-verify/SKILL.md` 执行详情页画廊、灯箱、素材管理抽屉与刮削反馈的多模态截图验收；
  - **端到端闭环自验**：执行真实联网 `inspect scrape` 冒烟验证 DLsite 真实作品元信息与样图抓取落盘。
