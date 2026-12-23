# 系统性代码质量重构（codebase-quality-audit）设计方案

> 本文档基于 2026-12-24 对全仓（`core/src/`、`plugins/`、`web/src/`）的三路只读审计结果制定，聚焦**高内聚低耦合、去 `steam`/`vndb` 特化硬编码、结构性代码瘦身与关键路径性能跃升**。施工记录见 [progress.md](progress.md)，长期架构基线见 [docs/positioning.md](../../positioning.md)。
>
> 当前分支：`refactor/codebase-quality-audit`（基于 `main` `559cb25`）

---

## 1. 背景与审计基线

### 1.1 代码规模基线（严格区分生产代码与测试代码）

| 模块 | 文件 | 总行数 | 生产行数 | 测试行数 | 核心病灶 |
| --- | --- | ---: | ---: | ---: | --- |
| 后端核心 | `core/src/api.rs` | 6,907 | **2,884** | 4,023 | 独占核心生产代码 42.7%，混杂 12 类职责，直接落盘 `meta.json`/封面 |
| 扫描索引 | `core/src/catalog.rs` | 2,681 | **1,627** | 1,054 | 混杂 8 类职责；写锁内 O(N) 全量序列化+SHA-256 重算 ETag |
| 插件宿主 | `core/src/plugin/mod.rs` | 2,441 | **~1,323** | ~922 | 混杂 6 类职责，中间夹杂 196 行裸 `#[cfg(test)]`；匹配算法与 `writer.rs` 撕裂 |
| 鉴权存储 | `core/src/auth.rs` / `db.rs` | 3,470 | **~2,345** | ~1,125 | `last_used_at` 刷新触发全量 clone + 全表 diff；`steam_json` 绑死标签列 |
| 分发配置 | `core/src/distribution.rs` / `config.rs` | 1,724 | **1,213** | 511 | `distribution -> api` 反向依赖；`config.rs` 硬编码路由保留字；语言白名单三处矛盾 |
| 前端样式 | `web/src/styles/fluent.css` | 2,931 | **2,931** | 0 | 全局堆砌几乎所有页面私有样式，与 `<style scoped>` 割裂，60+ 处硬编码色值 |
| 前端视图 | `web/src/views/ConsoleView.vue` | 1,288 | **1,288** | 0 | 5 个管理 Tab 混装，共享 `busy`/`error` 状态，触发重复请求 |

### 1.2 四大核心结构病灶

1. **上帝文件与跨层反向依赖**：`api.rs`、`catalog.rs`、`plugin/mod.rs`、`ConsoleView.vue`、`fluent.css` 职责过度集中；`distribution -> api`、`api -> plugin::LibraryWriteLocks`、`config -> HTTP 路由保留字` 存在反向依赖。
2. **通用能力被 `steam` / `vndb` 反向绑定**：宿主 `query_id()` 写死 `v123` / `appid:123`；通用标签物理挂载在 `steam.tags` / `steam_json`；新建库默认写死 `['steam', 'vndb']`；语言白名单前后端双份硬编码。
3. **跨模块/跨端重复实现**：`format_utc`、`hex_encode`、元数据原子落盘在后端双份存在；卡片菜单、封面更新回调、弹窗 ESC/遮罩、用户名/密码校验在前端 3～7 处重复拷贝。
4. **关键路径复杂度退化**：批量刮削写锁内 O(N) 重算 ETag（整体退化为 $O(N^2)$）；认证刷新全量 clone sessions 并 diff 落库；Lua VM 每次调用从源码重新解析编译；前端控制台重复请求与无退避轮询。

---

## 2. 第一性原理目标校准（精简、提速与零破坏边界）

在“**不弄坏任何东西、不删有效测试、不砍既有功能**”的硬约束下，基于第一性原理对目标做可度量、可证伪的量化校准：

### 2.1 关于“代码量减半”

- 直接删去全仓 50% 行数若仅靠砍功能或删覆盖，会违背零破坏底线；但审计显示测试代码与生产代码接近 1:1 甚至 1.4:1（如 `api.rs` 4,023 行测试 / 63 个用例，平均 ~64 行/用例），存在明显的**测试金字塔倒置、重复夹具与全量 `json!({...})` 脆弱断言**。
- **可落地的结构瘦身目标**：在不减少任何产品功能与核心回归保护力的前提下，实现**生产与测试双线瘦身（全仓总代码量净降 30%–40%）**：
  - **生产代码净精简 20%–30%**：消除重复实现、清理 `fluent.css` 冗余与覆盖规则、用标准库/crate 替代手写映射表、统一弹窗/校验/API 封装。
  - **测试代码净精简 35%–50%**：将 `api.rs` HTTP 集成测试迁出至 `core/tests/`，抽取共用轻量夹具，合并重复场景为表驱动测试，以精准字段断言替代全量 JSON 抄写比对，纯逻辑下沉为轻量单测。
  - **单文件复杂度压降 ≥70%**：后端拆分后的 `api/*.rs`、`catalog/*.rs`、`plugin/*.rs` 单文件生产代码均控制在 **450 行以内**；前端 `ConsoleView` 拆为 5 个子组件均控制在 **280 行以内**；`fluent.css` 瘦身为纯基础控件样式（**< 900 行**）。

### 2.2 关于“效率提升 100 倍”

严格区分**可通过架构重构实现 10x–100x+ 跃升的 CPU/锁/I/O 热点**与**受物理规律约束的外部边界**：

| 性能热点 | 重构前 | 重构后 | 预期提升倍数 |
| --- | --- | --- | --- |
| **热点 1：单游戏刮削/编辑后 ETag 刷新** | 持 `catalog.write()` 写锁对全库全游戏做 JSON 序列化 + SHA-256，复杂度 $O(N)$（批量刮削 $O(N^2)$） | 改为 O(1) 单调递增 `revision` / 增量哈希 ETag | **≥100x**（千级游戏库写锁从毫秒级降至纳秒级，批量刮削复杂度降至 $O(N)$） |
| **热点 2：会话 `last_used_at` 刷新** | `AuthStore` 全量 clone 所有 `sessions` 并由 `db.save_auth` 做全表 HashMap diff | 单条 SQLite `UPDATE sessions SET last_used_at = ? WHERE id = ?` + 内存原位更新 | **10x–100x**（消除随会话数增长的写放大） |
| **热点 3：Lua 插件脚本执行开销** | 每次 `search`/`fetch` 从文本源码重新解析编译 `main.lua` | 缓存预编译字节码，并引入宿主短期内存 KV 缓存（支持后续 OAuth2 Token 复用） | **5x–20x**（CPU 编译开销大幅下降） |
| **热点 4：前端控制台请求与后台轮询** | `revision` + 显式调用导致重复请求 `/admin/libraries`；无条件 1s 轮询 | 消除重复拉取；增加 `document.hidden` 暂停与退避策略 | **2x–10x**（关键操作请求减半，空闲期无效请求下降 **90%+**） |

> **客观物理边界（不承诺百倍提速）**：外部 Steam/VNDB API 网络 RTT 与限流、冷机械盘目录 `stat` I/O、Argon2id 刻意设计的抗暴力破解哈希耗时、局域网物理带宽决定的流式 ZIP 下载吞吐。

### 2.3 零破坏底线与架构约束

1. **协议与数据完全向后兼容**：保持 `/api/v1/*` 接口契约、SQLite Schema v2、`meta.json` v1 向后兼容（旧 `steam.tags` 自动兼容读取与平滑迁移，不丢历史数据）。
2. **保持单 Crate 架构**：严格遵循 [docs/positioning.md](../../positioning.md) §5.3，维持 `core/` 单一 Rust Crate 与清晰模块目录，**不提前拆多 Crate Cargo workspace，不引入多层 Service/Repository/Factory 样板抽象**。
3. **测试门禁**：现有 `core/` 全部测试与 `web/` 构建/类型检查/UI 验收在每个阶段结束后必须保持全绿。

---

## 3. Jellyfin 对照与设计原则

本次重构不改变面向用户的 Jellyfin 交互范式与 Fluent Design 2 视觉体系，而是让底层架构更贴合 Jellyfin 的解耦理念：

- **元数据/插件解耦**：对标 Jellyfin 的 Provider 抽象，插件通过清单声明自身 ID 模式与能力，核心宿主不再硬编码具体数据源（`steam`/`vndb`）。
- **配置单一权威**：对标 Jellyfin 服务端统一字典能力，语言清单与插件元信息由后端权威下发，消除前后端双端漂移。
- **独立模块与清晰边界**：对齐 `docs/positioning.md` §5.2 规划的 `core/src/{config,db,catalog,distribution,api,plugin,embed}` 结构。

---

## 4. 分阶段重构方案（5 个独立可验证阶段）

### 阶段 1：基础设施收敛、性能百倍热点优化与低风险解耦

- **共享基础设施 `core/src/util.rs`**：
  - 收敛 `format_utc`（消除 `auth.rs` / `catalog.rs` 重复实现）、`hex_encode`（消除 `api.rs` / `auth.rs` 重复实现）与 `LibraryWriteLocks`（消除 `api -> plugin` 反向依赖）。
- **反转 `distribution.rs -> api.rs` 依赖**：
  - `distribution.rs` 定义自有 `DistributionError`，由 `api` 层统一转换为 `ApiError`；补齐 `distribution.rs` 独立单元测试（路径越界、可执行文件发现、流式 ZIP64）。
- **性能热点 1（≥100x）**：
  - `Catalog::reload_game_meta` 消除写锁内全量 JSON 序列化 + SHA-256 `recompute_etag()`，改为 O(1) 单调递增 revision / 增量指纹 ETag（保留条件缓存 304 语义），附千级游戏基准/回归测试对比耗时。
- **性能热点 2（10x–100x）**：
  - `AuthStore` 认证刷新 `last_used_at` 改为单条 SQLite `UPDATE` 与内存原位更新，不再 clone 全量 `sessions`。
  - `LoginRateLimiter` 增加客户端 IP 维度隔离，防止已知用户名被单点锁定 DoS。
- **性能热点 3（5x–20x）**：
  - `PluginRuntime` 缓存预编译 Lua chunk 字节码，减少批量刮削重复解析源码的 CPU 开销。
- **已知缺陷顺手闭环**：
  - 修复 `plugins/vndb/main.lua` 未读取 `ctx.settings.title_lang` 的死配置问题。
  - 修复 `jobs.rs` 在 `finish_job` 失败时任务滞留 `jobs.active` 导致该库永久 `Conflict` 的隐患。

### 阶段 2：匹配引擎独立化、扫描器加固与去硬编码

- **独立 `core/src/plugin/matcher.rs`**：
  - 将分散在 `plugin/writer.rs`（`clean_search_query`、`build_search_queries`、`match_score`）与 `plugin/mod.rs`（`normalize_prefix_title`、`prefix_coverage_score`、`candidate_subtitle_prefix_score`、`creator_context_matches`、`effective_score`、`search_best`）的匹配算法合并至单一内聚模块。
  - 将散落在 `plugin/mod.rs` 生产代码中间的 ~196 行裸 `#[cfg(test)]` 测试迁移至测试模块。
  - 引入 `unicode-normalization`（NFKC）替代手写 63 字符 `HALFWIDTH_KANA` 与浊音合成表，统一支持罗马数字与重音拉丁字符。
  - 将匹配权重、阈值与长度门槛收敛为具名常量结构体（`MatchScoringConfig`）。
  - 修复 `starts_with_sequel_number` 误伤合法英文词（`Mix`/`Div`/`Liv`/`I` 等）的缺陷。
  - 增强 `clean_search_query` 对英文 Scene 点号 `.` 分隔命名的处理，并补充常见副标题分隔符（`:` / ` - `）回退词。
- **扫描器误判加固**：
  - 收紧 `catalog` 的 `classify_directory`（避免分类目录下存在 `.zip`/`.7z` 工具包或 `www` 子目录时吞掉整个分类层级）。
  - 收紧 `same_game_name` 规则（避免 `RPG` 等短分类名被前缀匹配误折叠）。

### 阶段 3：去 `steam`/`vndb` 特化与插件契约泛化

- **插件显式 ID 解耦**：
  - 移除 `plugin/mod.rs` 硬编码的 `query_id()`；改为 `plugin.toml` 声明可选 `id_patterns`（或在插件契约中提供显式 ID 模式匹配），后续接入 Bangumi / DLsite / IGDB 无需修改宿主核心代码。
- **通用元数据去 `steam` 绑定**：
  - 将通用 `tags` 提升至 `meta.json` 与 `games` 模型的顶层字段；读取与迁移阶段兼容旧 `steam.tags` / `steam_json`（平滑无损），`steam` 结构体仅保留平台专属 Proton 配置。
- **插件契约补齐**：
  - 扩展 `ScrapeMetadata` 支持 `developers`、`publishers`、`release_date`、`original_title` 等基础字段。
  - `http.rs` `image_extension` 补齐 `ico` / `gif` / `avif` 支持。
  - 统一 `config.rs` 与 `api.rs` 的语言校验逻辑（消除三处校验规则矛盾），移除 `config.rs` 中硬编码的 HTTP 路由保留字 `SCAN_PREVIEW_SLUG`，并通过只读元信息接口向前端下发语言列表与可用插件能力清单（消除前后端双端硬编码）。

### 阶段 4：后端上帝文件拆分（`api/` 与 `catalog/`）

- **拆分 `core/src/api.rs` → `core/src/api/`**：
  - `mod.rs`（路由装配与 `AppState`）、`error.rs`（`ApiError` 与映射）、`middleware.rs`（鉴权/CSRF）、`auth.rs`、`catalog.rs`、`admin_libraries.rs`、`admin_games.rs`、`admin_users.rs`、`admin_plugins.rs`、`admin_fs.rs`。
  - 将 `meta.json`、封面与艺术图原子落盘收敛为统一写通道（消除 `api.rs` 与 `plugin/writer.rs` 双份路径拼接与原子写逻辑）。
- **拆分 `core/src/catalog.rs` → `core/src/catalog/`**：
  - `mod.rs`、`model.rs`、`scanner.rs`、`meta_io.rs`、`index.rs`。
  - 移除领域层硬编码的 `/api/v1/libraries/...`、`/api/v1/games/...` 路由前缀，交由 API 展示层组装。
- **拆分 `core/src/plugin/mod.rs`**：
  - 仅保留注册表与编排入口（匹配器已在阶段 2 独立为 `matcher.rs`）。
- **测试架构瘦身与分层迁出**：
  - 将 `core/src/api.rs` 中约 4,023 行 HTTP 端到端集成测试迁出至标准 `core/tests/` 目录，使生产源码与集成测试物理分离。
  - 抽取共用测试夹具，将重复搭建环境与全量 `json!({...})` 比对的用例重构为表驱动测试 + 精准字段/状态码断言，并将纯参数校验、错误映射等用例下沉为模块内轻量单元测试。

### 阶段 5：Web 前端架构瘦身、样式解耦与轮询优化

- **拆分 `ConsoleView.vue`**：
  - 按 5 个职能拆分为独立子组件（`ConsoleOverview`、`ConsoleLibraries`、`ConsoleUsers`、`ConsolePlugins`、`ConsoleSettings`），各自独立维护 `busy` / `error` 状态，彻底消除跨 Tab 状态污染。
  - 消除监听 `catalog.revision` 与显式调用 `loadLibraries()` 导致的重复 `/admin/libraries` 请求。
- **拆分 `fluent.css`（2,931 → <900 行）**：
  - 仅保留基础 Fluent 控件与全局语义规则；将各页面/组件私有样式回迁至各自 `<style scoped>`，删除末尾补丁式重复声明。
  - 补齐遮罩（`--overlay-bg`）与浅/深双主题状态色 CSS Token，消除 60+ 处绕过 Token 的硬编码 hex/`rgba()`。
- **沉淀通用前端基础设施**：
  - 统一 `BaseModal` / `ConfirmDialog`（收敛原生 `<dialog>` 与 `.modal-overlay` 两套弹窗，统一 ESC 与遮罩关闭）。
  - 抽离 `useContextMenu()`（消除 3 处重复菜单关闭逻辑）、`useLibraryActions()`（消除重复扫描/封面更新回调）、`utils/validation.ts`（统一用户名/密码校验与 `ApiError` 错误码映射）。
  - 按领域拆分 `api/`（统一复用 `sendJson`）与 `state/{catalog,tasks,toast}.ts`；修复 `App.vue` 越界写 `catalog.bootError` 导致未登录页无法显示启动错误的问题。
  - 格式化展开被压成单行的 `utils/steam.ts` 与 `utils/format.ts`（将 `copyText` 移出 `steam.ts`）；接入后端下发的语言与默认插件列表，清除前端 `['steam', 'vndb']` 与占位符硬编码。
  - 后台轮询增加 `document.hidden` 暂停与退避机制。

---

## 5. 非目标与风险控制

- **不做多 Crate 拆分**：避免 Cargo 编译拓扑复杂化与不必要的接口抽象。
- **不降低测试覆盖率与回归保护力**：允许迁出集成测试、合并冗余用例与精简样板代码，但不得删减核心场景、权限矩阵与边界回归覆盖。
- **不引入外部数据库或重型前端框架**：坚持嵌入式 SQLite 与轻量 Vue 3 状态组织。
- **每阶段独立提交、独立验证**：每一阶段完成后立即执行对应验证门禁并更新 `progress.md`，确保可随时精确回退。

---

## 6. 分阶段验收标准（DoD）

| 阶段 | 验收命令与通过标准 |
| --- | --- |
| **阶段 1** | `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿；`distribution` 补齐单测；千级游戏模拟下 `reload_game_meta` 写锁耗时对比报告（预期 ≥100x 提升）；`AuthStore` 刷新无全表 diff |
| **阶段 2** | 匹配器正反例单测全绿（含 `Mix`/`Div`/`Liv`/`I` 非续作、Scene 点号命名、CJK 权重、NFKC 归一化）；扫描器 `zip`/`www`/短分类名反例测试通过 |
| **阶段 3** | 新增虚拟插件（声明自定义 `id_patterns`）可在不修改 `core/` 的前提下完成显式 ID 识别；旧 `steam.tags` 数据无损兼容读写；前后端无重复语言白名单 |
| **阶段 4** | `api/*.rs`、`catalog/*.rs`、`plugin/*.rs` 单文件生产代码均 < 450 行；`api.rs` 集成测试迁出至 `core/tests/` 且测试行数显著精简（目标 35%–50%）同时核心与权限覆盖不降；`cargo test` 全绿；端到端接口冒烟无回归 |
| **阶段 5** | `ConsoleView` 拆为 5 个子组件均 < 280 行；`fluent.css` < 900 行；`pnpm --dir web run typecheck && pnpm --dir web run build` 通过；按 `web-ui-verify` Skill 完成多模态截图与 `report.json` 验收；控制台操作无重复 `/admin/libraries` 请求 |
