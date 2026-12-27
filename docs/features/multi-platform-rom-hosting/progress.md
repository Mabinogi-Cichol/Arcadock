# 多平台游戏 ROM 托管（multi-platform-rom-hosting）施工记录

> 当前状态：**已完成（阶段 1–5 全部验收通过）**
> 分支：`feature/multi-platform-rom-hosting`
> 设计文档：[design.md](design.md)

---

## 2026-12-27：立项调研与方案落盘

- 已基于 `main`（`b3b472b`）创建并切换至规范功能分支 `feature/multi-platform-rom-hosting`。
- 已完成现有 `core/`（`config.rs`、`db.rs`、`catalog/`、`distribution.rs`、`plugin/`、`api/`）与 `web/`（`LibraryEditorDialog.vue`、`LibraryView.vue`、`GameCard.vue`、`GameDetailView.vue`、`GameManageDrawer.vue`）源码调研，并与 [archive-source-support](../archive-source-support/design.md) 的 `SourceKind`、内部单文件组件槽及 `ServeFile` HTTP `Range` 直传底座对齐复用。
- 已落盘设计方案 [design.md](design.md) 并更新 [功能索引](../README.md)。遵循 `AGENTS.md`「设计与施工分轮」规范，本轮未修改任何 `core/` 或 `web/` 代码，停下等待用户确认方案后再进入施工。
- **2026-12-27（阶段 1 完成，提交 `6219070`）**：经 Codex Worker（`gpt-6.2-sol`，`thread_id: 01a2b68f-5a28-7480-ae72-3d9865979430`）完成标准平台注册表（32 个平台、`core/src/catalog/platform.rs`）、库级 `content_type` / `platform` 配置归一化校验、`SourceKind::Rom` 枚举、`GameRecord` / `LibrarySnapshot` 平台字段与 `meta.json` `platform` 覆盖（联动 `Catalog` ETag），以及幂等 SQLite Schema `v2 -> v3` 迁移与存量 PC 游戏回填 `'pc'`。验证结果（临时副本逐字节对齐工作区执行）：`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过、`config::`（18 通过）、`db::`（18 通过）、`catalog::`（36 通过）、`m2_saves_meta_and_immediately_updates_detail_and_etag`（1 通过）。
- **2026-12-27（阶段 2 完成，提交 `7ce20da`）**：经 Codex Worker（`gpt-6.2-sol`，`thread_id: 01a2b69b-dbf2-7e62-87a8-5148913b0628`）新增 `core/src/catalog/rom.rs` 并接入 `discovery.rs`、`scanner.rs`、`admin_libraries.rs`、`inspect.rs`，实现光盘描述文件（`.cue`/`.gdi`/`.mds`/`.ccd`）轨道吸纳（拒绝跨目录引用）、`.m3u` 与 Redump `(Disc N)` 多碟聚合、包裹式 ROM 与 Switch/3DS/PKG 同游戏多包聚合（`base`/`update`/`dlc`/`rom_part`）、四级平台推断及 `.md` Markdown 附件与 Mega Drive ROM 区分。验证结果：`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过、`catalog::`（41 通过、0 失败）。
- **2026-12-27（阶段 3 完成，提交 `a9beea7`）**：经 Codex Worker（`gpt-6.2-sol`，`thread_id: 01a2b6a7-2052-7fa3-a8db-8ed80e45a9f4`）完成 `core/src/plugin/matcher.rs` 四项 ROM 命名清洗（前导序号/年份双查询、ROM 元标签识别与单字/纯数字标题保护、主机序列号与 Scene 尾缀剥离、No-Intro 倒装冠词还原），保持 `api_version = 1` 扩展 `PluginContext.platform`/`source_kind`、`SearchCandidate.platforms` 同平台优先消歧（空数组保持原分值不变）、`PluginManifest.supported_platforms` 校验与能力输出，并在 `plugins/{vndb,dlsite,getchu}/plugin.toml` 中标注 `supported_platforms = ["pc"]`。验证结果：`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过、`plugin::`（82 通过、0 失败）。
- **2026-12-27（阶段 4 完成，提交 `909dbb2`）**：经 Codex Worker（`gpt-6.2-sol`，`thread_id: 01a2b6b6-03c7-7a00-a918-3776efe05b3d`）完成 `/api/v1/meta` 32 个标准平台输出、库 `content_type`/`platform` CRUD 与重扫触发、`scan-preview` 平台归一化校验、`/api/v1/games?platform=`（含 `unassigned`/`none`）筛选与 `scoped_etag` 区分、单文件及多组件 ROM `GET`/`HEAD`/`Range` `206`/`416`/`If-Range` 直传与原始文件名 `Content-Disposition`（多组件缺省 `?component=` 返回 `400`）、`/executables` 对 ROM/非 PC 短路空数组、`PUT /meta` `platform_override` 设置/清除与校验，以及 `core/tests/http.rs` 集成测试。验证结果：`cargo fmt --all -- --check` 通过、`cargo clippy --all-targets -- -D warnings` 通过、`cargo test --manifest-path core/Cargo.toml`（178 单测 + 74 HTTP 集成测试全部通过；Windows 无符号链接权限时逃逸用例按错误 1314 跳过）。
- **2026-12-27（实机缺陷修复，提交 `857695e`）**：在实机端到端闭环自验中发现混合 ROM 库下仅含 1 款游戏/多碟组的标准平台分类目录（如 `PS1/`、`GBA/`）会被误折叠为包裹目录导致 `platform` 丢失。已修复 `core/src/catalog/discovery.rs` 的 `visit_rom` 平台目录判定、补齐解压态 Wii U 平台推断 `"wiiu"`，并在 `core/src/catalog/tests.rs` 补充回归单测。验证结果：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --manifest-path core/Cargo.toml`（179 单测 + 74 HTTP 集成测试）全部通过。
- **2026-12-27（阶段 5 完成与全阶段收官，提交 `848a446`）**：经 Codex Worker（`gpt-6.2-sol`，`thread_id: 01a2b6e4-9159-7c30-8a37-61a031222c62`）完成 Web 前端多平台 ROM 全链路适配与验收剧本，并在多模态看图自检中补齐 3 处 UX 精修（`GameCard` 平台短名与格式同名去重如 `GBA`、`HomeView` 混合 ROM 货架展示平台短名、`LibraryEditorDialog` 扫描预览自动滚入视口）。验收结果：
  - `pnpm --dir web typecheck` 与 `pnpm --dir web build` 通过；
  - `web-ui-verify` 两轮验收（核心路由 20 张 + ROM 专项剧本 28 张，桌面/移动端 × 深/浅主题）全部通过且逐张看图确认无缺陷（`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`）；
  - 实机 `arcadock.exe`（内嵌最新 `web/dist`）7 项端到端闭环断言全部 `[PASS]`（`/api/v1/meta` 32 平台、混合 ROM 准确识别 `gba`/`psx`/`switch` 无音轨裂变、`?platform=gba` 过滤、单文件 `.gba` `HEAD 200` + `Range 206` + 保留 `.gba` 文件名、多组件 PS1 缺省参数 `400` + 单轨 `Range 206`、`/executables` 空数组、`PUT /meta` 设置与清除 `platform_override` 闭环）。

---

## 分阶段施工清单

- [x] 阶段 1：标准平台注册表、配置模型与 SQLite Schema v3 迁移（`6219070`）
- [x] 阶段 2：ROM 扫描发现、多轨光盘（`.cue+.bin`/`.gdi`/`.mds`）与多碟/多包聚合引擎（`7ce20da`，单游戏平台目录修复 `857695e`）
- [x] 阶段 3：No-Intro / Redump / Switch 命名清洗与刮削平台上下文扩展（`a9beea7`）
- [x] 阶段 4：ROM HTTP `Range` 直传分发与 API 契约集成（`909dbb2`）
- [x] 阶段 5：Web 前端交互适配、Mock 夹具与端到端闭环验收（`848a446`）
