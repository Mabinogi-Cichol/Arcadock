# 自适应游戏库目录扫描与官方结构规范施工记录

> 当前状态：**已实现（待验收）**

## 2026-12-20

### 已完成
- 完成现状调研与案例分析：
  - 审查 [core/src/catalog.rs](../../../core/src/catalog.rs) 与 [core/src/config.rs](../../../core/src/config.rs)，确认当前仅支持源路径固定 1 层扫描。
  - 只读实测参考 NAS 目录 `\\NAS453Dmini\BackUp\Backup\GAL\HGame\商业游戏`（第 1 层 27 个会社目录，含单作品会社 `裸足少女`；第 2 层 212 个游戏目录直接文件数全为 0，内部由 `本体`/`原始资源`/`附加内容`/`补丁` 组成）。
  - 调研业界工具与规范（Playnite、LaunchBox、RomM、Gameyfin、GameVault、ES-DE/RetroBat、No-Intro/Redump/TOSEC、GOG/DRM-free 离线备份实践）。
- 吸收侧边讨论的设计修正原则：
  - 内置 `auto` 判定规则去主观化，仅保留客观技术签名（引擎/运行态目录与直接载荷文件），不硬编码主观中英文业务词表。
  - 将多组件游戏包布局升级为显式可选的官方规范（`use_standard_package_layout` + 自定义 `component_subdirs`），并提供复数官方推荐目录结构方案（方案 A/B/C + 通用组件规范 + 命名避坑指南）。
- 与用户确认 3 项核心决策：
  1. 默认扫描模式直接使用 `auto`，不保留旧库默认 `flat` 兼容负担；
  2. 本期一次规划到位（后端引擎 + 配置持久化 + 扫描预览 API + Web 编辑器配置预览 + 前台 `category_path` 展示与筛选）；
  3. 额外只读支持源目录手动放置的 `.arcadock-ignore` 与 `.arcadock-game` 标记文件（服务端绝不写入）；
  4. 方案 D 游戏详情页展示各组件明细（名称、语义标签、文件数与体积），并支持通过 `GET /api/v1/games/{id}/download?component=<name>` 按组件单独流式下载；
  5. 新增 `docs/wiki/` 面向终端用户的 Wiki 编写、首版推送至 GitHub Wiki 页及 `.github/workflows/sync-wiki.yml` 自动同步 CI。
- 起草 [design.md](design.md) 并更新 [docs/features/README.md](../README.md) 索引；本轮未修改任何业务代码。

### 待办（设计确认后执行）
- [x] 阶段 1：`core/src/config.rs` 新增 `ScanMode`、`ScanConfig`、`validate_scan_config` 并补齐单测。
- [x] 阶段 2：`core/src/catalog.rs` 实现三层扫描引擎（`auto`/`flat`/`fixed_depth`）、只读标记文件支持、`category_path` 提取、`GameComponent` 单遍统计与 `preview_library_scan` 并补齐单测。
- [x] 阶段 3：`core/src/api.rs` 扩展游戏 `category_path`/`components` 与 `?category=` 筛选、`?component=` 按组件单独下载、库 CRUD 读写 `scan` 配置及新增 `POST /api/v1/admin/libraries/scan-preview` 并补齐集成测试。
- [x] 阶段 4：`web/` 实现 `LibraryEditorDialog.vue` 扫描规则配置与预览面板，以及 `LibraryView.vue` / `GameDetailView.vue`（含组件明细与单组件下载） / `GameCard.vue` 的分类展示与筛选。
- [x] 阶段 5：编写 `docs/wiki/` 用户 Wiki 文档、新增 `.github/workflows/sync-wiki.yml`（远端 `Arcadock.wiki.git` 尚未初始化，待网页端开启并创建首页后触发同步）。
- [x] 验证：`core/` 通过 `cargo fmt`、`cargo clippy`、`cargo test`；`web/` 通过 `typecheck` 与 `build`；核对 Wiki 文档与 CI 同步配置。

### 阶段记录
- **阶段 1（配置模型与校验，Codex `gpt-6.2-sol` / `01a28f9c-2601-7c33-ae57-0a6b8bb66316`）**：
  - 改动：`core/src/config.rs`（新增 `ScanMode`、`ScanConfig`、`validate_scan_config`、`ConfigError::InvalidScanConfig` 并补充 5 项单测）、`core/src/catalog.rs` 与 `core/src/api.rs` 仅补齐 `LibraryConfig` 字面量默认 `scan` 字段。
  - 验证：`cargo fmt --manifest-path core/Cargo.toml --all -- --check` 通过；`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 通过；`cargo test --manifest-path core/Cargo.toml -- config::tests` 通过（17 passed, 0 failed）。
- **阶段 2（自适应扫描引擎与预览，Codex `gpt-6.2-sol` / `01a28f9e-c491-7fd1-9886-0d99034d25c2`）**：
  - 改动：`core/src/catalog.rs`（新增 `GameComponent`、`ScanPreviewItem`、`ScanPreviewResult`、`preview_library_scan`，实现 `auto`/`flat`/`fixed_depth` 共用判定逻辑、5 级规则链、`.arcadock-ignore`/`.arcadock-game` 只读支持、`category_path` 提取、`GameComponent` 单遍统计与 `recompute_etag()` 联动，并新增 6 项拓扑与一致性单测）。
  - 验证：`cargo fmt --manifest-path core/Cargo.toml --all -- --check` 通过；`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 通过；`cargo test --manifest-path core/Cargo.toml -- catalog::tests` 通过（20 passed, 0 failed；`s11` 符号链接断言因 Windows 权限限制跳过）。注：既有 `api::tests` 中有 22 项测试夹具依赖旧的空目录收录行为，将在阶段 3 统一适配。
- **阶段 3（HTTP API、组件下载与预览端点，Codex `gpt-6.2-sol` / `01a28fa4-f1fd-7303-8187-6cbfda3c902c`）**：
  - 改动：`core/src/api.rs`（游戏列表/详情新增 `category_path`、详情新增 `components`、列表支持 `?category=` 前缀筛选与 ETag 维度、下载支持 `?component=<name>` 严格内存索引查找与防路径穿越、`admin/libraries` CRUD 读写 `scan` 配置并在变更时异步重扫、新增 `POST /api/v1/admin/libraries/scan-preview`、适配旧空目录夹具并补齐新功能集成测试）；`core/src/catalog.rs`（仅移除 `preview_library_scan` 上已失效的 `#[expect(dead_code)]` 属性）。
  - 验证：`cargo fmt --manifest-path core/Cargo.toml --all -- --check` 通过；`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings` 通过；`cargo test --manifest-path core/Cargo.toml` 全部通过（98 passed, 0 failed）。
- **阶段 4（Web 前端配置预览、分类筛选与组件明细下载，Codex `gpt-6.2-sol` / `01a28fad-84cc-76c2-8cb0-49ba46f85454`）**：
  - 改动：`web/src/api.ts`（新增扫描/组件/预览类型与方法）、`web/src/components/LibraryEditorDialog.vue`（默认折叠扫描规则摘要 + 自定义展开面板 + 内联干跑预览）、`web/src/views/LibraryView.vue`（按库内分类汇总的前缀筛选与 URL 同步）、`web/src/views/GameDetailView.vue`（可跳转分类面包屑 + 组件明细面板 + 单项下载入口）、`web/src/components/GameCard.vue`（列表视图紧凑展示分类路径）。
  - 验证：`npm --prefix web run typecheck` 通过（零错误）；`npm --prefix web run build` 通过（1.71s）；`git diff --check` 通过。
- **阶段 5（用户 Wiki 编写与 GitHub Wiki 同步 CI，Codex `gpt-6.2-sol` / `01a28fb1-3ba8-7183-b115-9d5a80308113`）**：
  - 改动：新建 `docs/wiki/Home.md`、`docs/wiki/_Sidebar.md`、`docs/wiki/Library-Structure-Guide.md`、`docs/wiki/Adaptive-Scanning-and-Rules.md` 与 `.github/workflows/sync-wiki.yml`。
  - 验证：Python `yaml.load` 校验通过，Wiki 内链、TOML 字段与实际 `config.rs`/`catalog.rs` 行为核对一致，`git diff --check` 与逐文件空白检查通过。
  - 首版推送状态：尝试克隆 `https://github.com/Mabinogi-Cichol/Arcadock.wiki.git` 返回 `Repository not found`（GitHub Wiki 尚未在网页端开启/初始化）；待用户在 GitHub 仓库开启 Wiki 并创建首个页面后，合并至 `main` 或手动触发 `sync-wiki` workflow 即可自动同步。
