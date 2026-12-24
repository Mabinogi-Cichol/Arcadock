# Getchu.com 刮削源插件施工记录

- **状态**：进行中（阶段 2 已完成）
- **关联分支**：`feature/scraper-getchu`
- **设计方案**：[design.md](design.md)

## 2026-12-25

### 阶段 2：`plugins/getchu/` 插件实现与离线测试（已完成）
- 通过 `codex-worker`（`gpt-6.2-sol`，`thread_id`: `01a2a925-9d49-72a1-978e-5d53b840f04c`）新建与实现：
  - `plugins/getchu/plugin.toml`：注册 `getchu` 内置插件（`api_version = 1`）、`id_patterns`、`allowed_hosts = ["www.getchu.com"]` 与 `genre`/`strip_edition_suffix`/`include_staff_tags` 三个设置项；
  - `plugins/getchu/main.lua`：实现 `EUC-JP` 搜索编码、年龄确认门禁检测、显式 ID 直查、元数据与包装封面/样本 CG（携带防盗链 `Referer`）提取及 `test` 连通性探测；
  - `core/src/plugin/mod.rs`：同步内置插件断言并新增 3 项基于 EUC-JP HTML 夹具的离线集成测试。
- 质检与补齐：`core/tests/http.rs` 中 `scraper_settings_redact_credentials_and_survive_reload` 按固定下标假设首个内置插件为 `steam`（新增字母序靠前的 `getchu` 后 `steam` 移至下标 `1`），已更新该测试的两处断言并复测通过。
- 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、3 项 Getchu 定向测试、129 项单元测试及 64 项 HTTP 集成测试（补修后复测通过）均通过。

### 阶段 1：宿主通用能力扩展（已完成）
- 通过 `codex-worker`（`gpt-6.2-sol`，`thread_id`: `01a2a91e-32f9-7163-8b22-d220b9204657`）完成并质检放行：
  - `core/Cargo.toml` / `core/Cargo.lock`：引入 `encoding_rs = "0.8"`；
  - `core/src/plugin/runtime.rs`：沙箱注入 `arcadock.encoding`（`decode`/`encode`/`percent_encode`），扩展向后兼容的 `AssetSource` / `AssetUrls`（支持 `{ url, headers }`）及 `SearchCandidate.thumb_headers`；
  - `core/src/plugin/http.rs` / `core/src/plugin/writer.rs`：新增 `download_image_with_headers` 并在艺术图写入时透传自定义请求头；
  - `core/src/plugin/mod.rs`：`LoadedPlugin::tag_candidates` 自动将带 `Referer` 的候选缩略图改写为同源代理 URL 并清空对外 `thumb_headers`；
  - `core/src/api/admin_plugins.rs` / `core/src/api/mod.rs`：新增管理员鉴权路由 `GET /api/v1/admin/plugins/{id}/thumb`（严格校验 `allowed_hosts`、`Content-Type` 与 `Cache-Control: private, max-age=300`）。
- 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --manifest-path core/Cargo.toml`（126 项单元测试 + 64 项 HTTP 集成测试，0 失败）、`git diff --check` 全部通过。

### 前期调研与立项
- 完成 Getchu.com 实测协议调研：
  - 确认响应与搜索参数编码均为 `EUC-JP`（UTF-8 搜索几乎零命中）；
  - 确认年龄确认 Cookie（`getchu_adalt_flag=getchu.com`）与 `Referer` 约束；
  - 确认搜索页 `<ul class="display">` 列表结构与详情页 `id="soft-title"` / `id="soft_table"` / `tabletitle`+`tablebody` 结构；
  - 确认包装封面与样本 CG 无 `Referer` 返回 `403 Forbidden`，携带 `Referer` 返回 `200 OK` + `image/jpeg`。
- 完成分支整理：将 `feature/scraper-unified-matching` 快进合并回 `main`，并从 `main` 创建干净分支 `feature/scraper-getchu`。
- 落盘设计方案 [design.md](design.md) 并更新 [功能索引](../README.md)。

### 待办
- 等待用户确认 `design.md` 后，依次实施：
  1. 阶段 1：宿主通用能力扩展（`arcadock.encoding`、图片下载自定义请求头、同源缩略图安全代理）与单测；
  2. 阶段 2：`plugins/getchu/` 插件实现与离线夹具测试；
  3. 阶段 3：`cargo fmt` / `clippy` / `test` 验证门禁与真实站点端到端冒烟验证。
