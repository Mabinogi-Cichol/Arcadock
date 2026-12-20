# 插件化多源刮削体系（Lua 脚本插件）施工记录

> 当前状态：**已实现（待验收）**

## 2026-12-20

### 已完成
- 完成现状调研：
  - 审查 `core/Cargo.toml`、`core/src/config.rs`、`core/src/catalog.rs`、`core/src/api.rs` 与 `web/src/`，确认现有元数据存储（`<data_dir>/meta/<item_id>/`）、`Catalog::reload_game_meta` 即时重载能力与管理员路由结构。
- 与用户对齐 3 项核心设计决策：
  1. 官方首批插件将 **Steam Store 元数据 + Steam CDN 官方图 + 可选 SteamGridDB 艺术图增强**整合在同一个 `plugins/steam/` Lua 插件内，而非将 SteamGridDB 拆分为独立插件；
  2. 参考 Jellyfin 提供 **`fill_missing`（仅补缺失，默认）** 与 **`replace_all`（全量覆盖）** 两档落盘策略，始终保留本地 `launch.*` / `steam.proton.*` 运行配置；
  3. 首期交付完整端到端范围：后端插件宿主与沙箱 + 官方 `steam` 插件 + Web 插件/库配置 + 单游戏搜索匹配 + 整库批量刮削异步任务。
- 起草 [design.md](design.md) 并更新 [docs/features/README.md](../README.md) 索引；本轮未修改任何业务代码。
- 根据用户补充需求，将面向 Galgame / 视觉小说的官方内置插件 **`vndb`（VNDB Kana API v2，开箱免 Key）** 纳入设计方案（同步补充 `arcadock.http.post` 快捷 API、多库编排示例、多语言标题回退、BBCode 清洗与分级过滤规则）。

### 待办（设计确认后执行）
- [x] 阶段 1：`core/` 引入 `mlua` 与 `reqwest`，扩展 `LibraryConfig.scraper`，实现 `plugin/manifest.rs`、`plugin/settings.rs`、`plugin/http.rs`、`plugin/runtime.rs` 并补齐单测。
- [x] 阶段 2：编写官方 `plugins/steam/{plugin.toml,main.lua}` 与 `plugins/vndb/{plugin.toml,main.lua}` 并通过 `rust-embed` 内嵌，实现 `plugin/writer.rs`（名称清洗、相似度判定、两档合并策略、原子落盘与索引刷新）与 `plugin/mod.rs` 并补齐单测。
- [x] 阶段 3：实现 `plugin/jobs.rs`（同库防重入、单游戏互斥、低并发限流、取消），在 `core/src/api.rs` 挂载插件与刮削 API 路由并补齐集成测试。
- [x] 阶段 4：`web/` 实现控制台「刮削插件」面板、`LibraryEditorDialog.vue` 刮削编排区、批量刮削入口与 `GameScrapeDialog.vue` 单游戏搜索匹配弹窗。
- [x] 阶段 5：完成 `core/`（`cargo fmt`、`cargo clippy`、`cargo test`）与 `web/`（`typecheck`、`build`）全量校验及单二进制内嵌核验，更新文档状态。

### 阶段记录
- **阶段 1（配置模型与 Lua 沙箱宿主，Codex `gpt-6.2-sol` / `01a28ff2-8e08-75a1-ac4c-c830cbaf89fb`，commit `cec892f`）**：
  - 改动：`core/Cargo.toml` 与 `core/Cargo.lock`（新增 `mlua`、`reqwest`、`url`）、`core/src/config.rs`（`ScrapeMode`、`ScraperConfig`、`validate_scraper_config` 与 `LibraryConfig.scraper`）、`core/src/main.rs`（声明 `mod plugin;`）、`core/src/catalog.rs` 与 `core/src/api.rs`（补齐字面量默认字段）、新建 `core/src/plugin/{mod,manifest,settings,http,runtime}.rs`。
  - 备注：Codex 沙盒无外网未拉取依赖，主调度端执行 `cargo fetch` 后仅修正 `core/src/config.rs` 两处测试 `write_config(&dir, ...)` 参数类型。
  - 验证：`cargo fmt --manifest-path core/Cargo.toml --all -- --check` 通过；`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 通过；`cargo test --manifest-path core/Cargo.toml` 通过（109 passed, 0 failed）。
- **阶段 2（官方 `steam` / `vndb` 插件与原子落盘，Codex `gpt-6.2-sol` / `01a28ffd-9687-7ce0-be9b-fdf8febb69e8`，commit `2500418`）**：
  - 改动：`core/Cargo.toml`（启用 `rust-embed` 的 `debug-embed`）、`core/build.rs`（监听 `../plugins`）、`plugins/steam/{plugin.toml,main.lua}`、`plugins/vndb/{plugin.toml,main.lua}`、`core/src/plugin/mod.rs`（内置/外置覆盖加载、`ScraperManager` 门面与按 `item_id` 互斥）、`core/src/plugin/writer.rs`（清洗、相似度、两档合并策略、原子落盘、旧封面清理与即时刷新）、`core/src/plugin/{runtime,http}.rs`（支持 `allow_error = true` 供 SteamGridDB 失败平滑降级，以及 `#[cfg(test)]` mock HTTP）、`core/src/catalog.rs`（开放必要字段可见性）。
  - 验证：`cargo fmt --manifest-path core/Cargo.toml --all -- --check` 通过；`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 通过；`cargo test --manifest-path core/Cargo.toml` 通过（116 passed, 0 failed）。
- **阶段 3（HTTP API 与整库批量任务，Codex `gpt-6.2-sol` / `01a2900c-6751-70e2-aec5-c9ac918645c9`，commit `b71815d`）**：
  - 改动：新建 `core/src/plugin/jobs.rs`（内存态批量任务调度、同库防重入、并发度 2、`429`/`5xx` 短退避重试最多 2 次、`watch` 取消与最近 20 条终态淘汰）、修改 `core/src/api.rs`（挂载 12 个受 `require_auth` + `require_admin` + `csrf_protect` 保护的刮削管理路由并扩展 `admin/libraries` 读写校验 `scraper` 字段）、`core/src/plugin/{mod,http,runtime,settings}.rs` 与 `core/src/main.rs`（结构化透传可重试 HTTP 状态、脱敏插件输出与代理 URL 凭据、启动注入）。
  - 验证：`cargo fmt --manifest-path core/Cargo.toml --all -- --check` 通过；`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 通过；`cargo test --manifest-path core/Cargo.toml` 通过（123 passed, 0 failed）。
- **阶段 4（Web 前端全链路 UI，Codex `gpt-6.2-sol` / `01a2901a-e6f3-71c2-a012-abda94cd8cd6`，commit `bdad98b`）**：
  - 改动：`web/src/api.ts`、`web/src/views/ConsoleView.vue`（「刮削插件」分区、代理与超时设置、插件启停/参数/测试/重载、任务进度轮询取消与明细）、`web/src/components/LibraryEditorDialog.vue`（可折叠「元数据刮削」配置区）、新建 `web/src/components/LibraryScrapeDialog.vue` 与 `web/src/views/LibraryView.vue`（整库批量刮削入口）、新建 `web/src/components/GameScrapeDialog.vue` 与 `web/src/views/GameDetailView.vue` / `web/src/components/GameManageDrawer.vue`（单游戏在线刮削弹窗与即时刷新）、`web/src/components/FluentIcon.vue`。
  - 备注：后端暂未在任务摘要返回 `mode` 字段，前端不强行猜测并省略该标签；自动匹配与手动应用各自按真实响应字段展示结果。
  - 验证：`npm --prefix web run typecheck` 通过（零错误）；`npm --prefix web run build` 通过（1.26s）。
- **阶段 5（全量联调验证与文档收尾）**：
  - 验证：`npm --prefix web run build` 通过（1.26s）；`cargo fmt --manifest-path core/Cargo.toml --all -- --check` 通过；`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 通过；`cargo test --manifest-path core/Cargo.toml` 沿用阶段 3 通过结果（123 passed, 0 failed，阶段 4/5 未改动后端代码）；`cargo build --manifest-path core/Cargo.toml --release` 通过（52.65s，单二进制已内嵌 `web/dist` 与 `plugins/{steam,vndb}`）。
  - 待用户实测：配置真实 Steam 游戏库（可选填写 SteamGridDB API Key）与 Galgame 库（`vndb` 免 Key）进行端到端刮削与浏览器画面验收。
- **默认配置优化与端到端实机验收（Codex `gpt-6.2-sol` / `01a2902d-e718-7310-a5d0-10e5b9f89c5b` + 主调度端实机验证）**：
  - 改动：`core/src/config.rs`、`web/src/api.ts`、`web/src/components/LibraryEditorDialog.vue` 将默认 `providers` 更新为 `["steam", "vndb"]`（两个官方内置插件开箱即默认开启）；`plugins/steam/{plugin.toml,main.lua}` 移除多余的 `use_steamgriddb` 开关，留空即免 Key 使用 Steam 官方元数据与 4 类封面，填入个人 API Key 自动启用 SteamGridDB 艺术图增强并补充说明；同步更新 `core/src/plugin/mod.rs`、`core/src/api.rs` 单测及 `design.md`。
  - 编译与测试：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（123 passed, 0 failed）、`npm --prefix web run typecheck`、`npm --prefix web run build`（1.18s）、`cargo build --release`（17.03s）全部通过。
  - 真实联网端到端实机验证（启动 `core/target/release/arcadock.exe` 独立监听 `127.0.0.1:18089`，未手写 `[libraries.scraper]`）：
    - `GET /api/v1/admin/plugins`：`steam`（`enabled: true`，已无 `use_steamgriddb`）与 `vndb`（`enabled: true`）均内置加载成功，`errors: []`。
    - `GET /api/v1/admin/libraries`：`pc` 与 `gal` 两库默认均为 `enabled: true, providers: ["steam", "vndb"], default_mode: "fill_missing", language: "schinese"`。
    - 连通性测试：Steam Store 直连 `779ms` 成功，VNDB API 直连 `1309ms` 成功。
    - Steam 实测（`Hades`）：搜索返回 10 条，应用成功（4 个字段 + `cover_p`/`cover_wide`/`hero`/`logo` 4 类官方图，0 警告），`cover_p` 返回 HTTP `200`（`185,833` 字节 JPEG）。
    - VNDB 实测（`Steins;Gate`）：搜索返回 10 条（首条 `v2002: 命运石之门`），应用成功（4 个字段 + `cover_p`/`cover_wide`/`hero`，0 警告），`cover_p` 返回 HTTP `200`（`168,405` 字节 JPEG）。
    - 批量任务：`POST /api/v1/admin/libraries/pc/scrape` 启动并完成（`scrape-0000000000000001`，`processed: 1/1`, `status: "completed"`）。
    - 内嵌前端响应：`GET /` 与 `GET /console` 均返回 HTTP `200`。
    - 浏览器画面检查：本机 Chrome 未开启远程调试（缺失 `DevToolsActivePort`），暂未执行真实浏览器渲染截图检查。
- **日文 Galgame 实机问题修复与自动联动刮削验收（Codex `gpt-6.2-sol` / `01a29251-68fe-79f3-a0c5-4e39129d93cb` + 主调度端实机验证）**：
  - 问题定位（结合用户实机截图与 `.local/debug/`）：① 扫描完成后未自动联动刮削；② `vndb` 默认返回 `zh-Hans`/`en` 作为 `title`，日文原名文件夹跨语种编辑距离过低导致 `unmatched`；③ `vndb` 默认 `max_sexual_level = "0"` 过滤掉了商业 Galgame 封面与截图。
  - 改动：`core/src/plugin/runtime.rs`（`SearchCandidate` 新增 `aliases`）、`plugins/vndb/main.lua`（收集并去重多语言标题填入 `aliases`）、`core/src/plugin/mod.rs`（`auto_scrape_game` 取 `title` 与 `aliases` 最高匹配分，置信度 `>= 0.99` 直接采用）、`plugins/vndb/plugin.toml`（`max_sexual_level` 默认改为 `"2"`）、`core/src/plugin/jobs.rs`（新增 `start_auto_scrape_if_needed` 仅针对 `has_metadata == false` 触发 `FillMissing`，无待刮削项或有活跃任务时静默跳过）、`core/src/main.rs` 与 `core/src/api.rs`（在启动后台扫描、单库扫描与全量 `rescan` 完成后自动联动刮削）、`docs/features/scraper-plugins/design.md` 同步更新。
  - 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（124 passed, 0 failed）、`cargo build --release`（41.16s）全部通过。
  - 真实日文 Galgame 自动联动端到端实机验证（启动 `arcadock.exe` 独立监听 `127.0.0.1:18090`，不手写 `[libraries.scraper]`、不手动触发刮削）：
    - 启动扫描完成后自动创建并完成 `scrape-0000000000000001`（`processed: 2/2`, `status: "completed"`, 0 警告）。
    - `俺嫁！？` → 命中 `vndb: v20679`，自动写入 `meta.json` + `cover_p`（`63,597` 字节 JPEG, HTTP `200`）/ `cover_wide` / `hero`。
    - `百機夜行` → 命中 `vndb: v11164`，自动写入 `meta.json` + `cover_p`（`49,117` 字节 JPEG, HTTP `200`）/ `cover_wide` / `hero`。
- **Jellyfin 式跨源聚合海报墙识别升级（Codex `gpt-6.2-sol` / `01a2926c-6256-77a1-b53a-b58dbd608e6b`）**：
  - 改动：`core/src/api.rs`（`ScrapeSearchRequest.plugin_id` 改为可选）、`core/src/plugin/mod.rs`（新增 `search_game_all` 按库优先级并发聚合所有启用来源，单源失败记录 `errors` 不阻断其他源；统一返回带 `plugin_id`/`plugin_name` 的候选结构并向后兼容单源调用）、`plugins/steam/main.lua`（搜索缩略图升级为高清竖版 `library_600x900.jpg`）、`web/src/api.ts` 与 `web/src/components/GameScrapeDialog.vue`（打开即自动并发搜索、去掉“先选插件”下拉、新增来源 Chip 筛选与 2:3 竖版海报网格，缺图/裂图首字占位，点击选中、双击或按钮直接按候选自带 `plugin_id` 应用）、`docs/features/scraper-plugins/design.md` 同步更新。
  - 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（125 passed, 0 failed）、`npm --prefix web run typecheck`、`npm --prefix web run build`（1.70s）、`cargo build --release`（23.10s）全部通过。
- **控制台信息架构与插件交互解耦**：
  - 改动：`web/src/components/FluentIcon.vue`（新增 `puzzle` 图标）、`web/src/router.ts`（新增 `/console/plugins/:id` 路由并将管理员守卫扩展至 `/console/` 子路径）、`web/src/components/AppShell.vue`（侧栏新增独立「插件」导航项并高亮子路由）、新建 `web/src/views/PluginDetailView.vue`（承载单插件基础信息、允许访问域名、启停开关、参数表单含 `secret` 脱敏保留/清空、保存与连通性测试）、`web/src/views/ConsoleView.vue`（移除顶部「刮削插件」入口按钮、插件页改为卡片网格 + 顶部「网络设置」弹窗与「重新加载插件」、将「批量刮削任务」面板归位到 `tab=libraries` 下方 `#scrape-jobs` 并在单库扫描/手动启动时刷新进度）、`web/src/components/LibraryScrapeDialog.vue`（跳转目标改为 `/console?tab=libraries#scrape-jobs` 并新增 `started` 事件）、`web/src/components/GameScrapeDialog.vue`（更新空态提示文案）；同步更新 `docs/features/scraper-plugins/design.md` 第 9 节。
  - 验证：`npm --prefix web run typecheck` 通过（零错误）；`npm --prefix web run build` 通过（1.70s）；本次未改动 `core/` 后端代码，无需重跑 Rust 校验。
- **游戏库管理卡片内嵌刮削进度 + 统一分级扫描入口（参考 Jellyfin）**：
  - 改动（`core/`）：`core/src/plugin/jobs.rs`（新增 `start_library_scrape_with_mode` 支持指定 `ScrapeMode` 与 `missing_only`，原 `start_auto_scrape_if_needed` 委托复用）、`core/src/api.rs`（扩展 `POST /api/v1/admin/libraries/{id}/rescan` 支持可选 `{ mode?: "incremental" | "fill_missing" | "replace_all" }`，扫描完成后自动联动对应颗粒度的刮削任务并返回 `scrape_job`/`scrape_conflict`，新增集成测试 `rescan_library_supports_incremental_fill_missing_replace_all_and_rejects_invalid_mode`）。
  - 改动（`web/`）：`web/src/api.ts`（新增 `LibraryScanMode` 与 `libraryScanModeLabels`，扩展 `rescanLibrary` 与响应类型）、`web/src/components/LibraryScrapeDialog.vue`（升级为统一「扫描游戏库」弹窗，支持三档模式并在未启用刮削时仍允许纯目录扫描）、`web/src/views/ConsoleView.vue`（合并卡片菜单与主按钮为统一「扫描游戏库」入口，移除底部独立 `#scrape-jobs` 面板，在对应游戏库卡片封面底部叠加活跃进度条并内嵌状态/进度/计数/取消/明细）、`web/src/views/LibraryView.vue`（合并顶部「扫描此库」和「刮削元数据」为单一「扫描此库」按钮）。
  - 改动（`docs/`）：同步更新 `docs/features/scraper-plugins/design.md` 第 8.2 节与第 9 节。
  - 验证：`cargo fmt --manifest-path core/Cargo.toml --all -- --check` 通过；`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 通过（9.74s）；`cargo test --manifest-path core/Cargo.toml` 通过（126 passed, 0 failed, 13.30s）；`npm --prefix web run typecheck` 通过（零错误）；`npm --prefix web run build` 通过（1.98s）。
