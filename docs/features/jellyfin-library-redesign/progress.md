# 游戏库管理与展示重设计（参考 Jellyfin）施工记录

> 当前状态：**已实现（待验收）**

## 2026-12-19

### 已完成
- 完成前后端现状调研（`AppShell.vue`、`LibraryView.vue`、`ConsoleView.vue`、`LibraryEditorDialog.vue`、`GameCard.vue`、`api.ts`、`tokens.css` 及 `core/src/{config,catalog,api,distribution}.rs`）。
- 与用户确认 4 项核心设计决策：
  1. 管理端与浏览端联动重设计（控制台 16:9 卡片墙 + 前台主页货架 + 单库浏览增强）；
  2. 前后端联动支持游戏库自定义封面上传与单库独立扫描，无封面时自动拼贴；
  3. 保持现有 Fluent Design 2 视觉体系与浅/深双主题；
  4. 本轮仅落盘设计文档与索引，确认后再处理分支并进入施工。
- 起草 [design.md](design.md) 并更新 [docs/features/README.md](../README.md) 索引。

### 待办（设计确认后执行）
- [x] 阶段 1：后端 `catalog.rs` 索引扩展与单库扫描、`api.rs` 新增 4 个接口及单元测试。
- [x] 阶段 2：前端 `api.ts` 扩展、`LibraryCover.vue` 与 `LibraryImageDialog.vue` 共享组件。
- [x] 阶段 3：控制台 `ConsoleView.vue` 卡片墙与 `LibraryEditorDialog.vue` 增强。
- [x] 阶段 4：前台 `HomeView.vue`、`LibraryView.vue`、`GameCard.vue` 三视图、`AppShell.vue`、`router.ts` 与 `GameDetailView.vue` 适配。
- [x] 验证：`cargo fmt`、`cargo clippy`、`cargo test`（`catalog::tests`、`api::tests`）、前端类型检查与构建均已通过。
- [ ] 待确认/收尾：当前改动位于 `feature/local-auth-and-permissions` 工作区（按要求未切分支或提交），待用户验收并决定分支拆分与提交。

## 2026-12-20

### 已完成
- 按用户反馈在 [design.md](design.md) 中补充独立章节「第 2 章 UX 变更总览与核心交互旅程」（含 8 项 Before → After 体验对照表、3 条核心用户旅程、微交互与无障碍规范），同步顺延后续章节编号并补充 UX 验收标准；待用户确认后进入施工。
- 在 [design.md](design.md) 第 2.4 节补充两张单向清晰的 Mermaid 信息架构/运维入口图及 4 张核心界面 ASCII 线框示意图（控制台卡片墙与「⋯」菜单、前台主页货架、单库头部条与三视图、修改封面图弹窗与自动拼贴规则）。
- **全量并行施工完成**：
  - 后端（`core/src/catalog.rs`、`core/src/api.rs`）：
    - 扩展 `LibrarySnapshot`（`total_size_bytes`、`cover_path`、`cover_digest`、`preview_covers` 及 `cover_url()`），`recompute_etag()` 混入 `cover_digest`。
    - 新增 `read_library_cover`、`compute_preview_covers`、`scan_single_library`、`Catalog::replace_library`、`Catalog::reload_library_cover`，`reload_game_meta` 联动刷新 `preview_covers`。
    - 扩展 `GET /api/v1/libraries` 与 `GET /api/v1/admin/libraries` 响应字段；新增 `GET /api/v1/libraries/{id}/cover`、`POST /api/v1/admin/libraries/{id}/rescan`、`PUT /api/v1/admin/libraries/{id}/cover`、`DELETE /api/v1/admin/libraries/{id}/cover`。
    - 补充 4 个单元/集成测试（覆盖总容量与自动拼贴选图优先级、单库扫描 `file`/`single_repo`、封面生命周期、越权 404 与非法图片 400）。
  - 前端（`web/src/`）：
    - 新增 `LibraryCover.vue`（16:9 三级降级与扫描遮罩）、`LibraryImageDialog.vue`（点击/拖拽上传与恢复自动拼贴）、`HomeView.vue`（「我的游戏库」+ 各库精选横向货架，单次 `api.games()` 零 N+1 请求）。
    - 重设计 `ConsoleView.vue`（16:9 卡片墙、健康状态胶囊、「⋯」上下文菜单、路径按需展开、末尾虚线添加卡）并增强 `LibraryEditorDialog.vue`（结构化区块与修改封面快捷入口）。
    - 升级 `LibraryView.vue`（柔化封面头部条、搜索/排序/三视图/元数据筛选工具栏并持久化偏好）与 `GameCard.vue`（支持 `poster`/`wide`/`list` 三视图）。
    - 适配 `router.ts`（含 `/?library=<id>` 自动重定向至 `/libraries/:id`）、`AppShell.vue`、`GameDetailView.vue`、`FluentIcon.vue`、`api.ts` 与 `fluent.css`。

### 验证命令与结果
- `cargo fmt --manifest-path core/Cargo.toml --all -- --check`：通过（exit 0）。
- `cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings`：通过（exit 0，零警告）。
- `cargo test --manifest-path core/Cargo.toml -- catalog::tests api::tests`：通过（57 passed; 0 failed; 0 ignored; 26 filtered out）。
- `npm --prefix web run typecheck && npm --prefix web run build`：通过（`vue-tsc --noEmit` 零错误，`vite build` 成功）。

### 验收修复与体验打磨
- 修复冷启动 `App.vue` 时序 Bug：由一次性 `onMounted` 改为 `watch(isAuthenticated, ..., { immediate: true })`，并为 `catalog.ts` `refreshCatalog()` 增加并发去重，在 `HomeView.vue` 补充首屏 3 张 16:9 骨架占位卡。
- 后端 `core/src/api.rs` 支持无 ID 创建游戏库：`CreateLibraryRequest` 将 `id` 改为可选，`generate_library_id()` 使用 `OsRng` 自动生成 `lib_{12位hex}` 内部稳定 ID（保留显式传 `id` 向后兼容），补充单测 `create_library_generates_internal_id_when_omitted_or_blank`。
- 前端优化 `LibraryEditorDialog.vue`、`LibraryImageDialog.vue`、`api.ts` 与 `fluent.css`：
  - 新建表单移除 `ID` 输入框，编辑副标题隐藏内部 ID。
  - 移除 `.modal-overlay` 点击空白处关闭，防止误触。
  - 放大弹窗面积（编辑弹窗 `min(760px, 92vw)`，封面弹窗 `min(640px, 92vw)`，内边距 `28px 32px`）。
  - 将 `fieldset/legend` 替换为干净的 Fluent 卡片区块标题；修复 `.path-row` 按钮折行挤压与高度不齐问题（「浏览目录」防折行等高带图标，「删除」改为 40×40 图标按钮）。
- 全链路异步后台扫描与 NAS/SMB 扫描提速：
  - `core/src/catalog.rs`：`measure_directory` 改用 `entry.file_type()` + `entry.metadata()`（跳过 symlink，在 Windows SMB 下消除每文件额外网络往返）；新增 `empty_from_config`、`ensure_library_stub`。
  - `core/src/main.rs`：服务启动不再阻塞等待扫描，改为瞬间绑定端口并在后台逐库 `spawn_blocking` 异步扫描并实时输出进度日志。
  - `core/src/api.rs`：`AppState` 维护 `scanning_libraries` 状态，`GET /api/v1/libraries` 与 `GET /api/v1/admin/libraries` 新增 `scanning` 字段；新建/改路径保存配置后立刻返回并在后台异步扫描，改名与删除零磁盘扫描毫秒级返回。
  - 前端 `api.ts`、`catalog.ts`、`ConsoleView.vue`、`HomeView.vue`、`LibraryView.vue`、`LibraryEditorDialog.vue` 联动展示 `scanning` 遮罩/状态，并在有库扫描中时每 2 秒静默轮询自动刷新，全部扫完自动停轮询。
