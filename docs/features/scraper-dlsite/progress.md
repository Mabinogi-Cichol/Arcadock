# DLsite 刮削源插件（含内嵌 ID 直达与独立截图画廊）施工记录

- **当前状态**：已完成（已整合 `feature/scraper-getchu` 通用宿主能力并合并回 `main`）
- **所在分支**：`feature/scraper-dlsite`（独立 Worktree：`E:/ProjectFiles/Git/Arcadock-dlsite`，基线 `main` `dcbda56`）

## 进度日志

### 2026-12-25：完成只读调研、独立 Worktree 创建与设计落盘

- 调度 Codex（`sol`，只读模式，`thread_id`: `01a2a91e-4aed-7b83-a9ec-b4a2fdaac12b`）完成两轮调研：
  1. 现有插件体系、宿主 API、统一匹配引擎与 DLsite 数据源适配要点调研；
  2. 基于 `main`（`dcbda56`）的独立 `screenshot`（预览图集，多图）资产全链路调研（模型、磁盘扫描、HTTP 分发、管理员编辑、插件 v1 兼容契约与 Web 详情页布局）。
- 确认并锁定关键设计决策：
  1. 基于 `main` 新建独立 worktree `E:/ProjectFiles/Git/Arcadock-dlsite`（分支 `feature/scraper-dlsite`）与 `feature/scraper-getchu` 并行开发；
  2. 首版纳入目录名内嵌 `RJ`/`VJ` 唯一 ID 自动提取直达；
  3. 完全排除 `books` / `BJ`；
  4. 同步新增独立有序 `screenshots` 资产槽，补齐后端存储/分发/管理 API、插件 v1 多图写入与 Web 详情页画廊灯箱及管理抽屉。
- 已落盘 [design.md](design.md)、本文件并更新 [docs/features/README.md](../README.md) 索引，等待用户评审设计方案后再进入代码施工。
- 方案修订：将“等待会话 `1840951d-f90f-4621-ac1f-7e7c6e9e1341` 的 `feature/scraper-getchu` 开发完毕、整合通用宿主能力（`arcadock.encoding.percent_encode`、`AssetSource` / `download_image_with_headers`、`thumb_headers` / `plugin_thumb`）并一并合并回 `main`”纳入设计边界与阶段 4 施工计划。

### 2026-12-25：完成阶段 0 实时接口与图片 CDN 探测

- **详情接口**：`https://www.dlsite.com/maniax/api/=/product.json?workno={id}&locale={locale}` 跨专区通吃 `RJ` 与 `VJ`：
  - 实测 `RJ01636910` 返回 `site_id=maniax`、`work_category=doujin`、`work_type=RPG`、`samples=9`、`intro_s_len=54`；
  - 实测 `VJ013196` 在 `pro` 与 `maniax` 入口下均返回 `site_id=pro`、`work_category=pc`、`work_type=ADV`、`samples=32`、`intro_s_len=102`；
  - 无效 ID `RJ99999999` 返回 `200 OK` 与空数组 `[]`。
  - 核心字段确认：`workno`、`site_id`、`work_category`、`work_type`、`work_name`、`maker_name`、`regist_date`、`intro_s`（优先，其次 `intro` / `introductions`）、`genres[].name`、`image_main.url`、`image_samples[].url`。
- **搜索接口**：
  - 同人游戏：`https://www.dlsite.com/{home|maniax}/fsr/ajax/=/language/jp/work_type_category/game/keyword/{encoded_kw}`；
  - 商业游戏：`https://www.dlsite.com/{soft|pro}/fsr/ajax/=/language/jp/keyword/{encoded_kw}`；
  - 返回 JSON `{ search_result: "<html>", page_info: {...} }`；结果卡包含 `data-list_item_product_id="RJ/VJ..."`、`:thumb-candidates="['//img.dlsite.jp/...']"`、`link="https://www.dlsite.com/..."`、`alt="标题 [社团]"`。
- **图片 CDN 与 Cookie**：`https://img.dlsite.jp/...` 在无 `Referer` 下返回 `200 OK`（`image/jpeg`），无防盗链限制；`allowed_hosts` 收敛为 `["www.dlsite.com", "img.dlsite.jp"]`，接口请求统一附带 `Cookie: adultchecked=1`。

### 2026-12-25：完成阶段 1 宿主通用能力施工

- 调度 Codex（`sol`，`workspace-write`，`thread_id`: `01a2a92e-e038-7f32-9250-41ac9725ef0e`）完成：
  1. 目录名/查询词内嵌外部 ID 自动直达（`manifest.rs`、`matcher.rs`、`scrape.rs`、`inspect.rs`），支持唯一 ID 去重直达、多 ID 歧义回退；
  2. 独立有序 `screenshots` 资产后端全链路（`catalog/{model,meta_io,scanner,storage,tests}.rs`、`api/{catalog,admin_games,admin_plugins,mod}.rs`、`plugin/{runtime,writer,scrape,mod}.rs`），保持 `AssetSlot` 五槽与 SQLite schema 不变，上限 16 张，支持 `FillMissing` / `ReplaceAll` 原子暂存替换与 `updated_screenshots` 计数；
  3. 同步更新 `core/tests/http.rs` 中 `r5_returns_complete_game_detail_or_json_404` 详情字段断言（18 → 19，新增 `screenshots: []`）。
- 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（125 单测 + 64 HTTP 集成测试）全部通过。
- 遗留观察项：`get_screenshot` 当前在 `spawn_blocking` 内持有库级写锁调用 `runtime.block_on(serve_private_asset)`，高并发下存在阻塞线程池风险，待后续按需优化。

### 2026-12-25：完成阶段 2 DLsite 内置 Lua 插件与离线夹具单测

- 调度 Codex（`sol`，`workspace-write`，`thread_id`: `01a2a937-f503-76b3-ac86-a9c801eae04f`）新增 `plugins/dlsite/plugin.toml`、`plugins/dlsite/main.lua` 并更新 `core/src/plugin/mod.rs`（内置插件列表断言 + 真实结构 JSON/HTML 离线夹具单测；既有测试虚拟插件前缀避让 `RJ`/`VJ` 改为 `XJ`/`YJ`）。
- 同步更新 `core/tests/http.rs` 中 `scraper_settings_redact_credentials_and_survive_reload` 的插件列表下标断言（`dlsite`、`steam`、`vndb`）。
- 确认：`DEFAULT_SCRAPER_PROVIDERS` 仍为 Steam、VNDB；完全排除 `books`/`BJ`；`image_samples` 仅写入 `assets.screenshots`，不混入 `cover_wide`/`hero`。
- 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（127 单测 + 64 HTTP 集成测试）全部通过；真实联网 `inspect scrape --online` 验证 `[RJ01636910] ルナと色欲の孤島` 与 `[VJ013196] まいてつ` 均以内嵌 ID 直达精准匹配（`score: 1.0`，486ms）。

### 2026-12-25：完成阶段 3 Web 详情页画廊灯箱、素材管理与刮削反馈

- 调度 Codex（`terra`，`workspace-write`，`thread_id`: `01a2a93d-bad8-78d2-8aaf-34837b9dd3fd`）修改 5 个前端文件：
  - `web/src/api/games.ts`：详情类型新增 `screenshots`，新增上传追加与单张删除请求；
  - `web/src/api/plugins.ts` & `web/src/components/GameScrapeDialog.vue`：接入 `updated_screenshots` 并在刮削成功反馈中展示更新数量；
  - `web/src/views/GameDetailView.vue`：在 Hero 下方、「包含内容」上方新增预览图集画廊与 `BaseModal` 灯箱（支持页码、前后切换与键盘方向键/Esc）；
  - `web/src/components/GameManageDrawer.vue`：在「艺术图槽位」下方新增预览图集管理区（显示数量/16、上传追加与单张删除）。
- 质检清理了 Codex 验证过程中残留的未跟踪 `.pnpm-store/` 目录。
- 验证：`pnpm run typecheck`（`vue-tsc --noEmit`）与 `pnpm run build`（`vite build` 1.55s）全部通过。
- 待办：合流阶段再补齐 `web-ui-verify` Mock 夹具中的 `screenshots` 字段并执行多模态截图验收。

### 2026-12-25：完成阶段 4 通用宿主能力整合与双分支合流回 `main`

- 在 `feature/scraper-dlsite` 发起 `git merge --no-commit --no-ff feature/scraper-getchu`（`9c050ca`），调度 Codex（`sol`，`workspace-write`，`thread_id`: `01a2a941-55d1-7350-b989-afcede714f76`）干净解决 3 处冲突并完成两项通用能力收敛：
  1. `core/src/plugin/mod.rs` 与 `core/tests/http.rs`：保留 Getchu 与 DLsite 双方测试，内置插件断言统一为 `dlsite`、`getchu`、`steam`、`vndb`；
  2. `core/src/plugin/writer.rs`：`screenshots` 多图下载与单图槽统一复用 `AssetSource` 与 `download_image_with_headers`（已验证 `Referer` 传入下载请求）；
  3. `plugins/dlsite/main.lua`：移除手写编码函数，直接调用宿主 `arcadock.encoding.percent_encode(query)`；
  4. `docs/features/README.md`：保留 Getchu 与 DLsite 双行索引，DLsite 标记为 `已完成`。
- 合流后全量回归验证：
  - `core/`：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（135 单测 + 64 HTTP 集成测试 = 199 项全部通过）；
  - `web/`：`pnpm run typecheck` 与 `pnpm run build`（1.39s）全部通过；
  - 真实联网 `inspect scrape --online`：验证 `[RJ01636910]` 内嵌 ID 直达（`score: 1.0`）与日文关键词 `まいてつ` 经 `arcadock.encoding.percent_encode` 编码后真实返回 `VJ013196`、`VJ013944` 等候选，零错误。
- 遗留说明：Web 端 `web-ui-verify` Mock 夹具尚未包含新增 `screenshots` 字段；`get_screenshot` 高并发锁粒度优化按需后续独立处理。

## 待办阶段

- [x] 阶段 0：DLsite 实时接口与图片 CDN 探测（已确认 `product.json`、`fsr/ajax`、`allowed_hosts` 与无 `Referer` 图片下载行为）
- [x] 阶段 1：宿主内嵌 ID 提取直达 + 独立 `screenshot` 模型/存储/API/插件写入
- [x] 阶段 2：DLsite 内置 Lua 插件与离线夹具单测
- [x] 阶段 3：Web 详情页画廊、灯箱、素材管理与刮削反馈
- [x] 阶段 4：等待会话 `1840951d-f90f-4621-ac1f-7e7c6e9e1341`（`feature/scraper-getchu`）完工并整合通用宿主能力
- [x] 双分支合流全量验证并一起合并回 `main`（清理独立 worktree）
- [x] 全链路验证（`core` 199 测试 + `web` 构建 + DLsite 联网冒烟通过；`web-ui-verify` Mock 夹具字段补齐列为遗留项）
