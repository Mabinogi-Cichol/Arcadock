# 代码结构治理与超大文件模块化拆分（codebase-structure-modularization）设计方案

> 本文档基于 2026-12-30 对全仓（`core/`、`web/`、`plugins/` 及测试目录）的只读专项排查结果制定，聚焦**超大文件模块化拆分、测试目录化与夹具收敛、以及核心插件引擎去硬编码**。施工记录见 [progress.md](progress.md)，长期架构基线见 [docs/positioning.md](../../positioning.md)，文件规模与测试组织规范见 [docs/coding-standards.md](../../coding-standards.md)。
>
> 当前分支：`feature/codebase-structure-modularization`（基于 `main`）

---

## 1. 背景与目标

### 1.1 专项排查基线（2026-12-30）

全仓共扫描源码与测试文件 **114+ 个**（跳过 `target/`、`node_modules/`、`dist/` 等构建产物），识别出 **25 个超过 500 行**的文件，其中：

- **P0 项（5 个）**：
  1. `core/tests/http.rs`（4395 行，单一集成测试文件超 800 行上限 5.5 倍，74 个测试混杂 8+ 业务域及两套夹具 `Fixture` / `AdminFixture`）。
  2. `core/src/plugin/mod.rs`（3657 行，内联 `#[cfg(test)]` 占 **3360 行 / 91.9%**，`mod tests` 3313 行，9 个内置插件契约测试与大段 HTML/JSON Mock 集中堆砌）。
  3. `core/src/db.rs`（2321 行，生产 **1271 行** + 测试 **1050 行**，混杂 Schema/迁移/库/游戏/认证/插件/任务 7 域）。
  4. `core/src/catalog/tests.rs`（2110 行，超 800 行上限 2.6 倍，37 个测试混杂 6 个扫描与索引子域）。
  5. `core/src/plugin/scrape.rs`（656 行，生产代码硬编码 `"vndb"`（L107/111/121/540）及 `matches!(id, "steam" | "dlsite" | "getchu")`（L494），直接违反插件引擎隔离红线）。
- **P1 项（9 个）**：
  - 后端生产与内联测试双超标：`core/src/plugin/matcher.rs`（1716 行：生产 934 / 测试 782）、`core/src/auth.rs`（1516 行：生产 1166 / 测试 350）、`core/src/plugin/runtime.rs`（1276 行：生产 941 / 测试 335）。
  - 后端总行数与内联测试超标：`core/src/plugin/http.rs`（1362 行：生产 721 / 测试 641）、`core/src/config.rs`（1312 行：生产 747 / 测试 565）、`core/src/plugin/jobs.rs`（1209 行：生产 612 / 测试 597）、`core/src/plugin/writer.rs`（1193 行：生产 681 / 测试 512）。
  - 前端超大组件：`web/src/views/LibraryView.vue`（1022 行）、`web/src/components/LibraryEditorDialog.vue`（847 行）。
- **重复脚手架与隐性耦合**：
  - 后端：`library()`、`mkdir()` / `meta_dir()`、`write_config()`、`scoped_etag()` 在多个文件重复定义；`core/tests/http.rs` 内并存两套夹具及两个同名不同签名的 `wait_for_library_scan`。
  - 前端：`openGameEditor` / `onGameUpdated` / `openScanLibrary` 在 `HomeView.vue` 与 `LibraryView.vue` 重复；`openImageDialog` / `openImageFromEditor`、`isPathOnline` 跨组件重复。

### 1.2 量化目标

严格遵循 [docs/coding-standards.md](../../coding-standards.md)，在**不改变任何外部行为、API 契约、数据存储格式及测试覆盖率**的前提下达成：

1. **生产代码**：拆分涉及的每个 Rust / Vue 单文件均 ≤ **800 行**（建议 ≤ **600 行**）。
2. **内联测试**：拆分涉及的源码文件内联 `#[cfg(test)]` ≤ **300 行**（外置为 `tests.rs` 或 `tests/` 目录模块）。
3. **单一测试文件**：`core/tests/` 与各模块 `tests/` 下每个单一测试文件均 ≤ **800 行**。
4. **插件引擎零硬编码**：`core/src/plugin/scrape.rs` 生产代码中零具体插件 ID 硬编码判断，改为由 `plugin.toml` manifest 能力字段声明驱动。
5. **覆盖率与回归保护**：全部既有测试用例 100% 迁移保留，测试用例总数不少于改造前基线，不削弱任何断言强度。

---

## 2. Jellyfin 对照与架构边界

### 2.1 Jellyfin 对照说明

本次属于**纯工程架构与代码组织专项改造**，不改变任何面向用户的交互范式、信息架构或视觉体系：
- 前台浏览、库管理、元数据编辑、插件管理、账户与权限等全部既有对标 Jellyfin 的交互流程保持 100% 一致；
- 视觉继续保持 Fluent Design 2（浅/深双主题、Mica/Acrylic）；
- 底层插件引擎去硬编码化后，更符合 Jellyfin 通过 Provider 能力声明与宿主解耦的架构理念。

### 2.2 架构与改动边界（明确不做）

1. **保持单 Crate 架构**：遵循 [docs/positioning.md](../../positioning.md) §5.3，维持 `core/` 单一 Rust Crate，**不拆 Cargo workspace，不引入多层 Service/Repository/Factory 样板抽象**。
2. **零外部行为变更**：不改变 `/api/v1/*` 接口契约、SQLite Schema v3、`meta.json` 格式与 CLI 参数。
3. **不删减测试与断言**：严禁为凑行数删除有效测试用例、合并弱化断言或跳过边界检查。
4. **不做无关功能/视觉改动**：不在拆分过程中顺手重构无关逻辑、调整 UI 样式或改版交互。
5. **暂不处理范围**：
   - 历史元数据兼容字段（如 `core/src/plugin/writer.rs` 中的 `document["steam"]["tags"]`、`core/src/api/catalog.rs` 中的 `"steam": {"tags": ..., "proton": ...}`）及默认配置常量 `DEFAULT_SCRAPER_PROVIDERS`（`core/src/config.rs`）保持现状与清晰注释，避免破坏 v1/v2 兼容性。
   - **P2 预警文件**（516–856 行但尚未触及硬上限的其余文件，如 `core/src/api/catalog.rs`、`core/src/distribution.rs`、`web/src/views/HomeView.vue`、`GameDetailView.vue`、`AppShell.vue`、`GameManageDrawer.vue` 等）本轮不主动拆分，遵守「止血优先原则」；其中 `HomeView.vue` / `ConsoleLibraries.vue` / `ConsoleLibraryCards.vue` 仅在收敛共享编排/工具时做最小引用替换。

---

## 3. 整体技术方案

### 3.1 测试目录化与夹具收敛

#### 1) `core/src/plugin/mod.rs`（3657 行）→ 剥离全部内联测试至 `core/src/plugin/tests/`

`core/src/plugin/mod.rs` 仅保留 ~300 行生产协调代码与 `#[cfg(test)] mod tests;`：

```text
core/src/plugin/
├── mod.rs                # 仅留生产代码 + #[cfg(test)] mod tests;
└── tests/
    ├── mod.rs            # 共享测试辅助（seed_test_library、response、context_matching_library 等）
    ├── core_engine.rs    # 设置/匹配/内嵌 ID/覆盖加载/并发写入/inspect（原 L359-1352, L3070-3161, L3603-3657）
    ├── loopback_job.rs   # 回环批量任务集成单测（原 L3162-3446）
    ├── bangumi.rs        # Bangumi mock + 契约测试（原 L1361-1506）
    ├── gog.rs            # GOG mock + 契约测试（原 L1507-1688）
    ├── nintendo_switch.rs# Nintendo Switch mock + 契约测试（原 L1689-1905）
    ├── rom_providers.rs  # Hasheous + Libretro mock + 契约测试（原 L1906-2225）
    ├── steam.rs          # Steam mock + 契约测试（原 L2226-2472）
    ├── dlsite.rs         # DLsite mock + 契约测试（原 L2473-2728）
    ├── getchu.rs         # Getchu HTML 夹具 + 契约测试（原 L2729-3069）
    └── vndb.rs           # VNDB mock + 契约测试（原 L3447-3602）
```

#### 2) `core/tests/http.rs`（4395 行）→ 单入口集成测试目录模块 `core/tests/http/`

保持单一测试二进制链接开销，消除重复的 `Fixture` / `AdminFixture` 公共辅助及两个同名 `wait_for_library_scan` 函数，统一复用 `core` 既有 ETag 计算逻辑（或通过 `pub(crate)`/共享 helper 避免复制漂移）：

```text
core/tests/http/
├── main.rs            # 声明 mod common 及各业务子模块
├── common.rs          # 统一 Client、Fixture、AdminFixture、assert_*、wait_for_* 工具
├── catalog_read.rs    # r1-r7 目录/详情/ETag/资源 Range（原 L327-626）
├── downloads.rs       # d1-d6 目录流式下载 + ROM/压缩包单/多组件下载与软链防护（原 L660-817, L1846-2275）
├── scraper.rs         # 插件设置、搜索聚合、刮削任务与代理测试（原 L922-1565）
├── sources_rom.rs     # 分类、压缩包、ROM 平台过滤与扫描预览（原 L1566-1845, L2276-2516）
├── libraries.rs       # 控制台库 CRUD、SQLite 恢复、目录浏览、封面、Slug/并发重扫（原 L2517-3173, L4078-4395）
├── metadata.rs        # 游戏元数据/可执行文件/图片上传删除、系统语言与偏好（原 L3174-3663）
└── auth.rs            # 初始化、Cookie/CSRF、登录限流、权限隔离、改密与过渡 token（原 L3664-4077）
```

#### 3) `core/src/catalog/tests.rs`（2110 行）→ 目录模块 `core/src/catalog/tests/`

```text
core/src/catalog/tests/
├── mod.rs             # 共享测试夹具（library、mkdir、meta_dir 等）
├── scan_basic.rs      # s1-s12 基础多库扫描、元数据与软链保护（原 L956-1416）
├── adaptive.rs        # 自适应层级发现与混合结构（原 L499-955）
├── archives.rs        # 压缩包与分卷识别（原 L202-498）
├── rom.rs             # ROM 平台、光盘描述符、播放列表与封装分组（原 L1728-2110）
└── index_inspect.rs   # 扫描诊断、截图指纹、快照、增量 ETag 与单库进度（原 L15-201, L1417-1727）
```

---

### 3.2 后端核心 God File 拆分（对外零破坏）

所有拆分模块均通过 `mod.rs` 中的 `pub use` 100% 保持原模块路径与对外导出符号不变。

#### 1) `core/src/db.rs`（2321 行）→ `core/src/db/`

```text
core/src/db/
├── mod.rs                     # Db 结构体、DbError、open()、事务/元数据/公共行解码 helper
├── schema.rs                  # SCHEMA 常量、版本常量、migrate_v2/v3、initialize_system_settings
├── models.rs                  # StoredLibrary / StoredGame / StoredJob 等持久化数据结构
├── catalog.rs                 # impl Db：libraries / games / scan_errors 读写与替换事务
├── auth.rs                    # impl Db：users / sessions CRUD 与 save_auth 同步
├── plugins.rs                 # impl Db：plugin_network / plugin_settings / jobs & pruning
└── tests/
    ├── mod.rs                 # 共享 DB 夹具（library/game/scan_error builders）
    ├── schema_migration.rs    # 初始化、v1/v2/v3 迁移、回滚与损坏库检测
    ├── catalog.rs             # 库/游戏/压缩包/ROM 持久化与级联更新
    └── auth_plugins_jobs.rs   # 用户会话、插件设置、任务历史与裁剪
```

#### 2) `core/src/auth.rs`（1516 行）→ `core/src/auth/`

```text
core/src/auth/
├── mod.rs          # AuthStore 核心实现与 pub use 重导出
├── models.rs       # 角色、权限、User/Session DTO 与 AuthError
├── rate_limit.rs   # LoginRateLimiter 限流实现
├── crypto.rs       # Argon2、SHA-256、输入校验与 Session 辅助工具
└── tests.rs        # 原 L1167-1516 内联测试外置
```

#### 3) `core/src/config.rs`（1312 行）→ `core/src/config/`

```text
core/src/config/
├── mod.rs          # AppConfig / LibraryConfig / ScraperConfig / ScanConfig 与加载入口
├── cli.rs          # CliArgs / Command / InspectArgs 解析与只读 inspect 加载
├── language.rs     # METADATA_LANGUAGES、normalize_language、normalize_fallback_language
├── validation.rs   # Slug 生成、路径/平台/刮削/扫描配置校验
└── tests.rs        # 原 L81-136 及 L804-1312 内联测试外置
```

---

### 3.3 插件引擎去硬编码与子模块减重

#### 1) 解耦 `core/src/plugin/scrape.rs` 生产硬编码

将具体插件 ID 判断上移为 `PluginManifest` 的可选声明式能力字段（默认 `false`，外部插件完全向后兼容）：
- 在 `core/src/plugin/manifest.rs` 的 `PluginManifest` 中新增可选能力字段（具体字段名与序列化策略在施工时保持最小、清晰）：
  - `reuse_search_http: bool`（默认 `false`）：声明插件支持在同一刮削流程中复用搜索 HTTP 响应；在 `plugins/steam/plugin.toml`、`plugins/dlsite/plugin.toml`、`plugins/getchu/plugin.toml` 中开启，替代 `scrape.rs` L494 的 `matches!(id, "steam" | "dlsite" | "getchu")`。
  - `batch_fetch: bool`（默认 `false`）：声明插件支持批量预取（`fetch_batch` / `fetch_with_row`）；在 `plugins/vndb/plugin.toml` 中开启，替代 `scrape.rs` L107/111/121/540 的 `"vndb"` 硬编码，并将 `VndbBatch` 泛化为通用 `ProviderBatch`。
  - 批量抓取时的外键 ID 合法性筛选不再在宿主硬编码 `strip_prefix('v')` + 纯数字，而是复用插件 manifest 既有 `id_patterns` 校验或交由插件侧 `fetch_batch`  hook 自行过滤无效 ID。

#### 2) 拆分 `matcher.rs`、`runtime.rs` 及外置 `http.rs` / `jobs.rs` / `writer.rs` 内联测试

- `core/src/plugin/matcher.rs`（1716 行）→
  ```text
  core/src/plugin/matcher/
  ├── mod.rs       # 对外入口：match_score / effective_score / search_best / provider_queries
  ├── clean.rs     # 标题清洗、ROM 区域/标签/序号剥离与内嵌 ID 提取
  ├── score.rs     # 前缀权重、尾词重叠、作者上下文加权评分算法
  └── tests.rs     # 原 L935-1716 内联测试（若超过 800 行则拆为 tests/ 子目录）
  ```
- `core/src/plugin/runtime.rs`（1276 行）→
  ```text
  core/src/plugin/runtime/
  ├── mod.rs       # PluginRuntime 与 hook 执行调度
  ├── worker.rs    # LocalWorker / run_local 线程管理
  ├── models.rs    # PluginContext / SearchCandidate / FetchRequest / ScrapePayload 等 DTO
  ├── sandbox.rs   # Lua 沙箱 API 注册、PluginScript 编译与内存缓存
  ├── html.rs      # strip_tags / decode_entities / redact 脱敏与文本工具
  └── tests.rs     # 原 L956-1276 内联测试外置
  ```
- `core/src/plugin/http.rs`（1362 行）、`core/src/plugin/jobs.rs`（1209 行）、`core/src/plugin/writer.rs`（1193 行）：生产代码均 < 750 行，转为目录模块并仅外置各自的 `mod tests` 至同级 `tests.rs`（分别 611 / 593 / 512 行，均 ≤ 800 行）。

---

### 3.4 前端超大组件拆分与共享编排收敛

- **`web/src/views/LibraryView.vue`（1022 行）**：
  - 抽离 `web/src/composables/useGameActions.ts`：统一收敛 `openGameEditor`、`onGameUpdated`、`openScanLibrary` 等编排逻辑，同步消除与 `HomeView.vue` 的重复实现；
  - 抽离筛选/视图切换工具栏子组件（如 `web/src/components/LibraryFilterBar.vue`），使 `LibraryView.vue` 降至 600 行以内。
- **`web/src/components/LibraryEditorDialog.vue`（847 行）**：
  - 按表单区块拆出 `LibraryScanSettingsSection.vue` 与 `LibraryScraperSettingsSection.vue`；
  - 将重复的 `isPathOnline` 辅助函数收敛至 `web/src/utils/`（供 `LibraryEditorDialog.vue` 与 `ConsoleLibraryCards.vue` 共用），使 `LibraryEditorDialog.vue` 降至 600 行以内。
- 若 `openImageDialog` / `openImageFromEditor` 适合一并收敛，可在 `useLibraryActions.ts` 中最小化复用（不扩大改动范围）。

---

## 4. 分阶段实施计划

### 阶段 1：测试目录化与夹具止血（零生产改动）
- **范围**：`core/src/plugin/mod.rs` 内联测试、`core/tests/http.rs`、`core/src/catalog/tests.rs`。
- **核心改动**：
  - 拆 `core/src/plugin/mod.rs` 测试至 `core/src/plugin/tests/`（按内置插件独立分文件）；
  - 拆 `core/tests/http.rs` 至 `core/tests/http/`（单入口目录模块，合并重复夹具与辅助函数）；
  - 拆 `core/src/catalog/tests.rs` 至 `core/src/catalog/tests/`。
- **独立验证标准**：
  - `cargo fmt --all -- --check` 通过；
  - `cargo clippy --all-targets -- -D warnings` 通过；
  - 全量单元测试与 `http` 集成测试通过（涉及本地回环测试在 Windows 下按规范在沙箱外执行），用例总数不少于拆分前基线。

### 阶段 2：后端核心存储与配置/认证模块化
- **范围**：`core/src/db.rs`、`core/src/auth.rs`、`core/src/config.rs`。
- **核心改动**：分别拆为 `core/src/db/`、`core/src/auth/`、`core/src/config/`，通过 `pub use` 保持原模块路径与导出符号完全不变，并将内联测试外置。
- **独立验证标准**：
  - `cargo fmt --all -- --check` 通过；
  - `cargo clippy --all-targets -- -D warnings` 通过；
  - 受影响模块单测与 `http` 集成测试全绿，外部调用方零编译改动。

### 阶段 3：插件引擎去硬编码与子模块减重
- **范围**：`core/src/plugin/manifest.rs`、`core/src/plugin/scrape.rs`、`plugins/{steam,dlsite,getchu,vndb}/plugin.toml`、`core/src/plugin/matcher.rs`、`core/src/plugin/runtime.rs`、`core/src/plugin/http.rs`、`core/src/plugin/jobs.rs`、`core/src/plugin/writer.rs`。
- **核心改动**：
  - 在 `PluginManifest` 增加可选能力字段并在对应内置插件 `plugin.toml` 声明，彻底移除 `scrape.rs` 中的硬编码插件 ID；
  - 拆分 `matcher.rs` 与 `runtime.rs`；
  - 外置 `http.rs`、`jobs.rs`、`writer.rs` 内联测试至各自 `tests.rs`。
- **独立验证标准**：
  - `cargo fmt --all -- --check` 与 `cargo clippy --all-targets -- -D warnings` 通过；
  - 全量 `plugin` 测试与 `http` 集成测试全绿；
  - 扫描 `core/src/plugin/` 生产代码确认零硬编码具体插件 ID。

### 阶段 4：前端超大组件拆分与共享编排收敛
- **范围**：`web/src/views/LibraryView.vue`、`web/src/components/LibraryEditorDialog.vue`、`web/src/composables/useGameActions.ts` 及对应最小引用调整（`HomeView.vue`、`ConsoleLibraryCards.vue`、`ConsoleLibraries.vue`）。
- **核心改动**：拆分超大 Vue SFC 并收敛重复的操作编排与 `isPathOnline` 工具函数。
- **独立验证标准**：
  - `web/` 类型检查与生产构建通过；
  - 按 `web-ui-verify` Skill 执行无头渲染截图验收，核对 `report.json` 硬指标并通过 `read_file` 逐张看图确认无回归。

---

## 5. 验收标准

1. **规模规范全达标**：复扫统计确认本方案覆盖的所有 P0/P1 文件拆分后均满足 [docs/coding-standards.md](../../coding-standards.md)（生产 ≤ 800 行、内联测试 ≤ 300 行、单一测试文件 ≤ 800 行）。
2. **核心引擎零硬编码**：`core/src/plugin/` 生产代码不含 `"steam"` / `"dlsite"` / `"getchu"` / `"vndb"` 等具体插件 ID 分支特判。
3. **后端检查全绿**：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与全量 `cargo test` 通过，测试用例数量不减少。
4. **前端检查与视觉验收全绿**：`web/` 类型检查、生产构建与 `web-ui-verify` 多模态验收报告全通过。
