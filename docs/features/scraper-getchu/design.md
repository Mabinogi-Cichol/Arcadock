# Getchu.com 刮削源插件设计方案

> 本文档定义 Arcadock 官方内置刮削源插件 `getchu`（[Getchu.com / げっちゅ屋](https://www.getchu.com/)）以及配套插件宿主通用能力扩展（多字符集编解码、图片下载自定义请求头、防盗链候选缩略图服务端安全代理）的目标、协议约束、架构设计与分阶段验收标准。施工记录见 [progress.md](progress.md)。

---

## 1. 背景、目标与非目标

### 1.1 背景

当前 Arcadock 已内置 `steam` 与 `vndb` 两个官方 Lua 刮削插件（`api_version = 1`）。对于日系美少女游戏（Galgame），VNDB 虽覆盖面广，但在部分新作预约条目、日版实体/包装封面以及官方样本 CG 方面仍有缺口；**Getchu.com**（げっちゅ屋）是日本主流的美少女游戏与相关商品信息站，具备较完整的日版标题、品牌、发售日、作品简介、包装封面与样本 CG。

在实测调研 Getchu.com 后，发现其存在两类老牌日文站点典型约束，现有插件宿主尚不直接具备：
1. **EUC-JP 字符编码**：页面响应与搜索查询参数均使用 `EUC-JP`，而非 UTF-8；
2. **图片 Referer 防盗链**：包装封面与样本 CG 若不携带 `Referer`，服务端直接返回 `403 Forbidden`。

因此本方案在引入 `getchu` 插件的同时，选择在 `core` 插件宿主层补齐通用能力，而非编写一次性特判，后续接入 DLsite、FANZA、ErogameScape 等同类日文站点可直接复用。

### 1.2 目标

1. **补齐插件宿主三项通用能力**：
   - 在 Lua 沙箱注入 `arcadock.encoding`（支持 EUC-JP 等字符集编解码与 RFC 3986 字节级百分比编码）；
   - 扩展 `AssetUrls` 与 `PluginHttpClient` 支持图片下载携带自定义请求头；
   - 新增管理员鉴权的防盗链候选缩略图同源安全代理接口，并对对外候选自动改写，前端零特判。
2. **交付官方内置 Lua 插件 `plugins/getchu/`**（`api_version = 1`）：
   - 支持关键词搜索（EUC-JP 编码）与显式 ID 识别（`getchu:<id>` / `gc:<id>` 等）；
   - 提取标题（可选清理贩售版后缀）、原名、别名、品牌、发售日、简介、可选制作人员标签；
   - 映射包装封面（`cover_p`）与样本 CG（`hero` / `cover_wide`），附带防盗链所需 `Referer` 头；
   - 实现 `test` 连通性探测。
3. **与统一刮削匹配引擎无缝协同**：通过离线 HTML 夹具测试与真实站点端到端冒烟验证。

### 1.3 非目标（Non-Goals）

- 不绕过验证码、WAF 或付费权限。
- **严禁向游戏源目录写入任何文件**，刮削结果统一写入 `<data_dir>/meta/<item_id>/`。
- 不引入无头浏览器。
- **不修改 `DEFAULT_SCRAPER_PROVIDERS`**（保持 `["steam", "vndb"]`）：避免给非 Galgame 游戏库引入额外的日文站点请求噪音。`getchu` 作为官方内置插件开箱可见，由管理员在控制台或库级提供者设置中按需启用与排序。

---

## 2. Jellyfin 功能对照说明

对照 Jellyfin `Dashboard > Plugins` 与库级 Metadata / Image Providers 优先级编排范式：

- **对齐点**：
  - `getchu` 直接融入既有插件管理列表、独立设置页、库级提供者优先级排序与单游戏「识别（Identify）」跨源聚合搜索/应用流程，不新增任何旁路 UI 或专属弹窗。
  - 配置项沿用既有 `plugin.toml` 的 `[[settings]]` Schema（`select` / `boolean`）自动渲染。
- **刻意差异点（及理由）**：
  - 针对日文老站点特有的 **EUC-JP 编码**与 **Referer 防盗链**，在 `core` 宿主层以通用能力补齐（而非前端特判或插件内手写查表），保持单二进制轻量交付与 `web` 层零耦合。

---

## 3. Getchu.com 实测协议约束与解析规范

以下结论均基于 2026-12-25 对 `https://www.getchu.com/` 的实测抓包：

### 3.1 字符编码

- 站点首页、搜索页、详情页响应头均为：`Content-Type: text/html; charset=EUC-JP`。
- 搜索参数 `search_keyword` **必须先转为 EUC-JP 字节序列，再执行百分比编码**：
  - 实测以 `千恋` 搜索：EUC-JP 编码（`%C0%E9%CE%F8`）返回 275 KB 页面、61 条 `soft.phtml?id=...` 链接；
  - UTF-8 编码（`%E5%8D%83%E6%81%8B`）仅返回 124 KB 页面、1 条导航链接，几乎零命中。

### 3.2 年龄确认门禁

- 请求需携带以下头部：
  - `Cookie: getchu_adalt_flag=getchu.com`
  - `User-Agent: Mozilla/5.0`
  - `Referer: https://www.getchu.com/`
- 若响应 HTML 仍停留在年龄确认门禁页（未通过门禁），插件应返回明确中文错误提示，严禁静默返回空结果。

### 3.3 搜索接口

- URL：`https://www.getchu.com/php/search.phtml?genre=<genre>&search_keyword=<euc_jp_encoded>&gc=gc&list_count=30`
- 实测结果列表结构（`<ul class="display">` 下各 `<li>`，包裹于 `<!--作品ループ部分-->` 注释块）：
  - 作品链接与标题：`<A HREF="../soft.phtml?id=<id>" class="blueb">标题</A>`
  - 懒加载缩略图：`data-original="https://www.getchu.com/brandnew/<id>/c<id>package_ss.jpg"`
  - 分类标签：`<span class="orangeb">[PCゲーム・アダルト]</span>`
  - 发售日：`発売日：YYYY/MM/DD`
  - 品牌名：`ブランド名：...`（内含 `<a>` 链接文本）

### 3.4 详情接口

- 规范 URL：`https://www.getchu.com/item/<id>/`（实测旧路径 `soft.phtml?id=<id>` 会返回 `301 Moved Permanently` 并降级跳转至 `http://www.getchu.com/item/<id>/`，触发宿主跨 origin 清空 `Cookie` 策略；直接请求 `https://www.getchu.com/item/<id>/` 直接返回 `200 OK`，且作为图片下载的 `Referer` 同样有效）。
- 实测关键节点：
  - 标题：`id="soft-title"`（兼容 `<h1>` / `<h2>`），剥离末尾 `（このタイトルの関連商品）` 等附加链接文本；
  - 规格表：`id="soft_table"`，按行提取：
    - `ブランド：`（开发者/品牌）
    - `発売日：`（发售日期，规范化 `/` 为 `-`，若含 `予定` 等非精确日期则按原样或合理截取）
    - `ジャンル` / `サブジャンル` / `カテゴリ`（类型标签）
    - `原画：`、`シナリオ：`（可选制作人员标签）
  - 简介区块：`<h3 class="tabletitle ...">` 紧跟 `<div class="tablebody">`，优先提取 `作品紹介` 与 `あらすじ` / `ストーリー` / `商品紹介`；
  - 包装封面大图：`/brandnew/<id>/c<id>package.jpg`（回退 `/brandnew/<id>/rc<id>package.jpg`）；
  - 样本 CG 大图：`/brandnew/<id>/c<id>sample<N>.jpg`（**排除** `_s.jpg` 缩略图并按序号去重）。

### 3.5 图片防盗链

- 实测请求 `https://www.getchu.com/brandnew/<id>/c<id>package.jpg` 及 `c<id>package_ss.jpg`：
  - **不带 `Referer`**：返回 `HTTP/1.1 403 Forbidden`；
  - **携带 `Referer: https://www.getchu.com/soft.phtml?id=<id>`**（或 `https://www.getchu.com/`）：返回 `HTTP/1.1 200 OK`、`Content-Type: image/jpeg`。

---

## 4. 宿主通用能力扩展设计（`core/`）

```mermaid
flowchart LR
    Lua["Lua 插件 (main.lua)"] --> Enc["arcadock.encoding (encoding_rs)"]
    Lua --> Cand["SearchCandidate (thumb_url + thumb_headers)"]
    Lua --> Payload["ScrapePayload (AssetSource: url + headers)"]
    Cand --> Rewrite["LoadedPlugin::tag_candidates 自动改写"]
    Rewrite --> Proxy["GET /api/v1/admin/plugins/{id}/thumb"]
    Payload --> Writer["writer.rs 落盘写入器"]
    Proxy --> Http["PluginHttpClient::download_image_with_headers"]
    Writer --> Http
```

### 4.1 字符编码工具（`arcadock.encoding`）

- 依赖：`core/Cargo.toml` 新增 `encoding_rs = "0.8"`。
- `core/src/plugin/runtime.rs` 在沙箱注入 `arcadock.encoding` 表：
  - `decode(bytes, label)`：使用 `encoding_rs::Encoding::for_label` 解码为 UTF-8 字符串；未知/非法 `label` 返回 Lua 运行时错误。
  - `encode(text, label)`：使用 `encoding_rs` 编码为原始字节串（Lua string）；未知/非法 `label` 返回 Lua 运行时错误。
  - `percent_encode(bytes)`：按 RFC 3986（仅保留 `A-Z`、`a-z`、`0-9`、`-`、`.`、`_`、`~`）将原始字节串编码为 `%XX`（大写十六进制）字符串。

### 4.2 图片下载支持可选请求头

- `core/src/plugin/runtime.rs` 扩展 `AssetUrls`（保持对既有 `String` 与 `Vec<String>` 的完全向后兼容）：
  - 新增 `AssetSource`（`#[serde(untagged)]`）：支持纯 URL 字符串，或 `{ url: String, headers: BTreeMap<String, String> }` 对象。
  - `AssetUrls` 支持单个 `AssetSource` 或 `Vec<AssetSource>`。
- `core/src/plugin/http.rs`：
  - 为 `PluginHttpClient` 新增 `download_image_with_headers(&self, url: &str, headers: BTreeMap<String, String>)`；
  - 原 `download_image(&self, url: &str)` 直接委托 `download_image_with_headers(url, BTreeMap::new())`；
  - 完整复用既有 `allowed_hosts` 白名单校验、`Host` / `Proxy-Authorization` 禁用检查、跨源重定向清空 header、10 MB 大小上限与图片魔数签名校验。
- `core/src/plugin/writer.rs`：
  - 写入艺术图时解包每个 `AssetSource` 的 `url` 与 `headers`，调用 `http.download_image_with_headers(&source.url, source.headers)`。

### 4.3 防盗链候选缩略图安全代理

- `core/src/plugin/runtime.rs`：
  - `SearchCandidate` 新增可选字段 `thumb_headers: BTreeMap<String, String>`（`#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]`）。
- `core/src/plugin/mod.rs`（`LoadedPlugin::tag_candidates`）：
  - 当候选携带非空 `thumb_url` 且 `thumb_headers` 包含 `Referer`（不区分大小写）时，自动将对外返回的 `thumb_url` 改写为同源代理路径：
    `/api/v1/admin/plugins/{plugin_id}/thumb?url=<encoded_url>&referer=<encoded_referer>`
  - 对外序列化前清空 `thumb_headers`，不向前端泄露插件内部请求头。
  - `web/src/components/GameScrapeDialog.vue` 无需任何针对 Getchu 的特判即可直接渲染缩略图。
- `core/src/api/admin_plugins.rs` 与 `core/src/api/mod.rs`：
  - 新增管理员鉴权路由 `GET /api/v1/admin/plugins/{id}/thumb`（查询参数 `url` 与可选 `referer`）。
  - 安全校验：
    1. 插件 `id` 必须存在；
    2. `url` 以及可选 `referer` 均须通过该插件 `allowed_hosts` 白名单校验；
    3. 复用该插件的 `PluginHttpClient::download_image_with_headers` 拉取并校验图片魔数签名与 10 MB 上限；
    4. 根据检测到的扩展名返回准确 `Content-Type` 与 `Cache-Control: private, max-age=300`。

---

## 5. Getchu 插件设计（`plugins/getchu/`）

### 5.1 清单配置（`plugins/getchu/plugin.toml`）

- `api_version = 1`
- `id = "getchu"`
- `name = "Getchu.com"`
- `capabilities = ["metadata", "artwork"]`
- `external_id_key = "getchu"`
- `id_patterns = [{ prefix = "getchu", separators = [":", "=", "-"] }, { prefix = "gc", separators = [":", "=", "-"] }]`
- `allowed_hosts = ["www.getchu.com"]`
- `[[settings]]` 配置项：
  | `key` | `type` | 默认值 | 说明 |
  | --- | --- | --- | --- |
  | `genre` | `select` | `"pc_soft"` | 搜索范围：`pc_soft`（PC 游戏）、`doujin`（同人）、`all`（全部） |
  | `strip_edition_suffix` | `boolean` | `true` | 清理常见贩售版后缀（如「通常版」「初回限定版」「豪華限定版」「抱きまくらカバーセット」等），完整原始标题保留在 `original_title` 与 `aliases` |
  | `include_staff_tags` | `boolean` | `false` | 是否将原画、剧本名收录为标签 |

### 5.2 脚本行为（`plugins/getchu/main.lua`）

- **`M.search(ctx, term)`**：
  - 优先识别显式 ID（`getchu:<id>` / `gc:<id>` 或 `ctx.external_ids.getchu`），命中则直接请求详情页构造高置信度（`confidence = 1`）候选；
  - 否则将 `term` 经 `arcadock.encoding.encode(term, "euc-jp")` + `percent_encode` 构造搜索 URL，请求并解码 EUC-JP 响应；
  - 检测年龄确认门禁页并报错；
  - 解析 `<ul class="display">` 下条目，返回 `id`、`title`、`aliases`（含未剥离后缀的原始标题）、`year`、`developers`、`subtitle`、`thumb_url`、`thumb_headers`（含 `Referer: https://www.getchu.com/`）。
- **`M.fetch(ctx, req)`**：
  - 校验 `req.id` 为纯数字；
  - 单次请求 `https://www.getchu.com/soft.phtml?id=<id>`，解码 EUC-JP 并检测年龄确认门禁/无效页面；
  - 提取 `title`（受 `strip_edition_suffix` 控制）、`original_title`、`developers`、`release_date`、`summary`、`tags`（类型 + 可选原画/剧本）；
  - 按 `req.slots` 映射艺术图并附带 `Referer: https://www.getchu.com/soft.phtml?id=<id>`：
    - `cover_p`：包装封面大图（`c<id>package.jpg` 回退 `rc<id>package.jpg`）
    - `hero` / `cover_wide`：样本 CG 大图列表（排除 `_s.jpg`）
- **`M.test()`**：
  - 请求首页或轻量探测页验证 HTTP 200 与年龄确认 Cookie 可用性，返回 `{ ok, message }`。

---

## 6. 边界、风险与兼容影响

1. **既有单测同步**：`core/src/plugin/mod.rs` 中断言内置插件 ID 列表为 `["steam", "vndb"]` 的测试需同步更新为 `["getchu", "steam", "vndb"]`。
2. **站点改版容错**：非核心字段（原画、剧本、简介、样本图、品牌等）缺失时降级为 `nil` 或空列表，不抛错中断；关键入口（年龄确认门禁、非 200、无效 ID）返回清晰中文错误。
3. **请求频率与超时**：单次 `search` 仅发起 1 次 HTTP 请求，单次 `fetch` 仅发起 1 次 HTML 请求，避免高频触发站点限流。
4. **向后兼容**：`AssetUrls` 与 `SearchCandidate` 的新增字段均向后兼容现有 `steam`、`vndb` 插件及外置第三方插件。

---

## 7. 分阶段实施计划与验收标准

- **阶段 1：宿主通用能力扩展（`core/`）**
  - 引入 `encoding_rs = "0.8"`，在沙箱注入 `arcadock.encoding`（`decode`/`encode`/`percent_encode`）；
  - 扩展 `AssetSource` / `AssetUrls` 与 `PluginHttpClient::download_image_with_headers`，接通 `writer.rs`；
  - 实现 `SearchCandidate.thumb_headers`、`tag_candidates` 自动代理改写与 `GET /api/v1/admin/plugins/{id}/thumb`；
  - 补齐单元测试：编码往返、非法编码报错、带 header 图片下载、代理白名单拒绝非授权域名与魔数校验。
- **阶段 2：`plugins/getchu/` 插件实现与离线测试**
  - 编写 `plugins/getchu/plugin.toml` 与 `plugins/getchu/main.lua`；
  - 基于真实抓取的 EUC-JP 页面片段构建离线夹具测试，覆盖搜索、详情、版本后缀清理、年龄门禁报错、防盗链图片 header 及与统一刮削匹配引擎的协同；
  - 同步更新内置插件列表相关既有测试。
- **阶段 3：验证门禁与端到端冒烟**
  - 通过 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与 `cargo test`；
  - 在真实网络下走通 `test`、`search`、`fetch` 与防盗链图片下载端到端冒烟验证。
