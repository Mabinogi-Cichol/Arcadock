# 多平台 ROM 刮削可靠性、性能与中文匹配专项改造施工记录

状态：**已实现（待验收）**（分支：`nintendo_scraper_debug_performance`）

## 阶段检查表

- [x] 阶段 1：宿主 Lua 空表反序列化契约修复与内置插件空数组清理
- [x] 阶段 2：刮削性能止血与前后端 supported_platforms 防呆
- [x] 阶段 3：中文主机/掌机 ROM 标题清洗与多 Query 生成增强
- [x] 阶段 4：打分模型续作编号冲突保护、短标题解耦与 Bangumi 平台感知

---

## 推进记录

### 2026-12-30（阶段 4 完成）

- **Codex 会话**：`gpt-6.2-sol`（`thread_id`: `01a2c75f-6d58-7e22-a1b2-f068fec0c8b4`）
- **前置实网抽检**：确认 Bangumi `POST /v0/search/subjects` 返回项 `row.platform` 固定为 `"游戏"`，真实平台标签位于 `row.meta_tags`；带 `filter.meta_tags: ["3DS"]` 查 `勇者斗恶龙8` 时首条精准命中 3DS 版（`id=134629`，无过滤时首条为 PS2 版 `id=1342`）。
- **核心改动**：
  - `core/src/plugin/matcher/score.rs`：新增续作/版本维度冲突拦截（在模糊评分与作者加分前生效），短标题判定改为按 `prefix_weight`（CJK 字权 2、ASCII 权 1）评估以解耦 `short_query` 与 `subtitle_score`，收紧低覆盖率衍生作吸附（`< 50%` 归零防缩短 query 误吸）。
  - `plugins/bangumi/main.lua`：解析 `row.meta_tags` 映射为标准 `platforms` 数组（无匹配省略字段），已知平台优先带 `filter.meta_tags` 搜索，返回 0 条时去掉平台条件回退重搜一次。
  - `core/src/plugin/matcher/tests.rs` & `core/src/plugin/tests/bangumi.rs`：补充 4 组续作/版本冲突反例、4 组官方副标题正例、低覆盖率回归及 Bangumi 平台映射/过滤回退单测。
- **验证结果**：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib plugin`（109 项通过，0 失败）、`git diff --check` 全部通过。
- **待验收项**：待在本地 debug 环境重启服务端并对 `Nintendo 3DS` 全库重跑刮削（同时抽检 `GAL` 库无回归），记录实机成功率与耗时对比。

### 2026-12-30（阶段 3 完成）

- **Codex 会话**：`gpt-6.2-sol`（`thread_id`: `01a2c75a-0364-70c2-b6fd-132c89a171ea`）
- **核心改动**：
  - `core/src/plugin/matcher/clean.rs` & `core/src/plugin/matcher/mod.rs`：实现尾部非噪声括号别名提取、中间括号别名去括号候选、裸中文汉化/补丁/版本后缀剥离、以及中英混排按有效长度拆分备选 query（均使用通用规则，保留既有主 query 顺序）。
  - `core/src/plugin/matcher/tests.rs`：补齐 4 类中文 ROM 命名模式及 `3D`/`RPG` 防误拆回归用例。
- **验证结果**：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib plugin`（105 项通过，0 失败）、`git diff --check` 全部通过。

### 2026-12-30（阶段 2 完成）

- **Codex 会话**：`gpt-6.2-sol`（`thread_id`: `01a2c74b-f387-7171-adb8-fc2e8ad9efe2`）
- **核心改动**：
  - `core/src/plugin/manifest.rs` & `core/src/plugin/scrape.rs`：新增 `supports_platform` 并在自动刮削主循环与聚合搜索按平台过滤（保留显式绑定 `external_id` 与手动单源例外）；新增 `needs_rom_hash` 惰性触发 ROM CRC32 并跳过压缩归档外壳。
  - `core/src/plugin/runtime/sandbox.rs`：静态目录缓存单值上限提至 `2 MiB`、单插件总字节上限 `4 MiB` FIFO 淘汰；`allow_error` 捕获异常返回 `status = 0` 时输出 `tracing::debug!`。
  - `plugins/libretro/main.lua`、`plugins/nintendo-switch/main.lua`、`plugins/hasheous/{plugin.toml,main.lua}`：静态 HTML/JSON 目录接入 1800s 跨游戏缓存；仅 Hasheous 启用 `needs_rom_hash`；`allow_error` 请求收敛为 `timeout_secs = 8`。
  - `web/src/components/{LibraryEditorDialog,LibraryScraperSettingsSection}.vue`：未选中不兼容插件按平台隐藏，历史已选不兼容插件保留并展示行内胶囊警示徽章（复验看图发现 `.notice` 换行错位后已微调为行内胶囊样式）。
  - `core/src/plugin/runtime/tests.rs` & `core/src/plugin/tests/core_engine_matching.rs`：补齐大值缓存、4 MiB FIFO 淘汰、平台过滤与惰性哈希单测。
- **验证结果**：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib plugin`（104 项通过）；`npm --prefix web run typecheck`、`npm --prefix web run build`（2.66s）通过；`web-ui-verify`（`dark,light` × `desktop`，0 报错/0 溢出）截图自检通过。

### 2026-12-30（阶段 1 完成）

- **Codex 会话**：`gpt-6.2-sol`（`thread_id`: `01a2c743-f1fa-7f73-8883-1aadfe43170c`）
- **核心改动**：
  - `core/src/catalog/model.rs`：新增共享 `deserialize_lua_vec`（兼容 sequence、`null`/`nil` 与空 map `{}` → `Vec::new()`，非空 map 仍报错），挂载至 `GameMetadataFields` 的 `developers` / `publishers`。
  - `core/src/plugin/runtime/models.rs`：挂载至 `SearchCandidate` 四个数组字段、`ScrapeMetadata.tags` 及 `AssetUrls::Multiple`。
  - `plugins/{bangumi,nintendo-switch,gog,dlsite,getchu,steam,vndb}/main.lua`：空数组时改为省略或返回 `nil`。
  - `core/src/plugin/runtime/tests.rs` & `core/src/plugin/tests/bangumi.rs`：补齐空表、空值、正常数组、非空 map 拒绝与 Bangumi 缺失厂商/标签回归单测。
- **验证结果**：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib plugin`（102 项通过，0 失败）、`git diff --check` 全部通过。

### 2026-12-30（立项）

- **背景与基线快照**：
  - 本地 debug 任务 `scrape-000000000000000f`（`Nintendo 3DS` 库，264 款）总耗时 **1155 秒**（4.38 秒/款，8 并发下折合单款端到端 ~35 秒）。
  - 结果分布：`succeeded 21 (8.0%)`、`failed 116 (43.9%)`（全部为 `bangumi.fetch` 的 Lua 空表反序列化崩溃）、`unmatched 127 (48.1%)`（`low_confidence 68`、`short_query 51`、`ambiguous_match 5`、全源无结果 `3`）。
  - 对照组 `GAL` 库任务 `scrape-000000000000000c`（212 款，933 秒）：成功率 **97.6%（207/212）**。
- **方案落盘**：已新建 [design.md](design.md)、本文件并更新 [docs/features/README.md](../README.md)。
- **当前状态**：方案已落盘，等待用户确认后开始阶段 1 施工。
