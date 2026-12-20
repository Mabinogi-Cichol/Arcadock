# 嵌入式 SQLite 混合架构重构设计

## 1. 背景与目标

当前 Arcadock 的状态分散在内存与多个 JSON 文件中：

- **游戏库索引**：无持久化，`main.rs` 每次重启（如 `debug-local.bat`）都先构建空索引，再后台全盘遍历 NAS 源目录。
- **游戏元数据**：分散在 `<data_dir>/meta/<item_id>/meta.json`（与 `assets/` 封面图片同目录）。
- **用户与会话**：`<data_dir>/auth/users.json` 与 `sessions.json`。
- **插件设置**：`<data_dir>/plugins/settings.json`。
- **扫描与刮削任务**：仅保存在内存 `ScrapeJobManager`（最多保留 20 条），重启即丢。

本重构引入单个嵌入式 SQLite 数据库文件 `<data_dir>/arcadock.db`，采用与 Jellyfin 一致的**三层混合存储架构**（SQLite 高速索引与运行态存储 + 人类可读的元数据文件/图片资产 + 只读游戏源目录），目标如下：

1. **启动秒开**：服务重启直接从 SQLite 加载游戏库、游戏索引、元数据镜像与扫描错误至内存 `Arc<RwLock<Catalog>>`，不再自动触发全盘重扫。
2. **元数据可恢复、可手改、可演进**：保留 `<data_dir>/meta/<item_id>/meta.json` 与 `assets/` 图片文件；即使 `arcadock.db` 被删除或重建，重新扫描一次即可无损恢复全部人工编辑与刮削结果，同时为未来支持“元数据放游戏同目录”预留演进空间。
3. **统一运行态持久化**：收口索引、账户会话、插件设置与任务历史到单一事务化数据库，消除多 JSON 文件并发覆盖与重启丢失问题。
4. **保持单二进制与只读底线**：静态内嵌编译 SQLite，无外部数据库服务依赖；游戏库源目录默认继续严格只读、零侵入。

## 2. 依赖选型与模块结构

### 2.1 依赖选型

在 `core/Cargo.toml` 引入：

```toml
rusqlite = { version = "0.32", features = ["bundled"] }
```

选型理由：

- `bundled` 在编译期静态链接 SQLite C 源码，Linux/Windows/Docker 均保持单二进制零外部依赖。
- 项目当前读写模型为“内存索引承载读请求 + 少量低频管理/扫描/刮削写操作”，使用同步 `rusqlite` 配合 `tokio::task::spawn_blocking` 足以胜任，无需引入 `sqlx`、ORM（Diesel/SeaORM）或异步连接池，编译体积与复杂度最低。

### 2.2 模块划分

遵循单 Crate 职责分离约束，仅新增一个轻量模块 `core/src/db.rs`（职责增长后再考虑拆分为 `db/` 子目录）：

- 负责打开 `<data_dir>/arcadock.db`、设置 PRAGMA、执行建表与 `user_version` 版本检查。
- 封装简洁的持久化操作方法，供 `catalog`、`auth`、`plugin::{settings, writer, jobs}`、`api` 调用。
- 不引入 Repository / Service / Factory 多层抽象。

## 3. 存储边界（Jellyfin 同款三层混合架构）

| 数据类别 | 存储位置 | 角色与说明 |
| --- | --- | --- |
| 游戏库定义与扫描状态 | SQLite (`libraries`) | 唯一主存储：含库名称、路径、扫描/刮削配置快照与统计 |
| 游戏索引与元数据镜像 | SQLite (`games`) | 高速索引与查询镜像：启动秒开不扫 NAS；保留完整 `launch`/`steam`/`external_ids` |
| 扫描错误明细 | SQLite (`scan_errors`) | 重启后仍可在控制台查看上次扫描异常 |
| 游戏元数据文件 | 文件系统 `<data_dir>/meta/<item_id>/meta.json` | 人类可读的持久化文件（未来可扩展为游戏同目录模式）；删库重建后扫描可无损恢复 |
| 游戏封面与图片资产 | 文件系统 `<data_dir>/meta/<item_id>/assets/` | 继续走 `tower-http` `ServeFile` |
| 游戏库自定义封面 | 文件系统 `<data_dir>/libraries/` | 继续走 `ServeFile` |
| 本地用户与会话 | SQLite (`users`, `sessions`) | 替代 `data/auth/*.json` |
| 插件全局网络设置与单插件配置 | SQLite (`plugin_network_settings`, `plugin_settings`) | 替代 `data/plugins/settings.json` |
| 扫描与刮削任务历史及明细 | SQLite (`jobs`, `job_items`) | 替代纯内存 `VecDeque`，支持重启后查阅 |
| 部署级配置 | `arcadock.toml` / CLI / 环境变量 | `listen`、`data_dir`、`admin_token`（弃用兼容）、初始 `[[libraries]]` |
| 游戏库源目录 | 用户 NAS 目录 | **默认严格只读、零侵入** |

### 3.1 Jellyfin 对照分析（对齐点与刻意差异点）

| 维度 | 对齐点（参照 Jellyfin） | 刻意差异点及理由 |
| --- | --- | --- |
| **三层混合存储** | 同 Jellyfin 一致：单文件嵌入式 SQLite 承接索引、元数据镜像、用户会话与任务；保留人类可读元数据文件（对应 `.nfo`）与独立图片资产，删库重扫可无损恢复。 | 默认不写入游戏源目录，元数据与封面统一收口 `<data_dir>/meta/`（遵守 `docs/positioning.md` 第 7 节只读底线）；采用 JSON（`meta.json`）替代 Kodi XML（`.nfo`）以贴合 PC 游戏启动与 Steam 结构；用 SQLite 统一替代分散的配置 XML，减少并发覆盖与运维复杂度。 |
| **启动加载 vs 按需扫描** | 服务重启直接从 SQLite 加载索引（秒开），仅新库、路径变更或手动 Scan 时遍历磁盘。 | 本期暂不引入定时计划扫描（Scheduled Tasks）与实时文件监听（Real-time monitoring / inotify），原因：NAS 网络挂载（SMB/NFS）下监听不可靠，且本期聚焦存储架构重构（后续可独立演进）。 |
| **`meta.json` ↔ SQLite 同步规则** | Web 编辑/刮削双写元数据文件与 SQLite，手动扫描读回磁盘文件刷新 SQLite。 | 强制“先原子写 `meta.json`，成功后再事务写 SQLite”，确保极端崩溃下文件不丢；本期暂不引入字段级 `LockData` 锁定，保留现有扫描与刮削覆盖语义。 |
| **前端展示去内部 ID 化（见第 8 节）** | 同 Jellyfin：内部 GUID 仅用于路由/API，Dashboard 活动记录、任务详情与 Edit Metadata 均展示可读标题与库名，物理路径收纳于详情区。 | 第 8 节三处修订均与该范式一致，管理抽屉路径折叠收纳于 `<details>` 供管理员按需排障。 |

## 4. `arcadock.toml` 与 SQLite 的职责边界

为避免“配置文件与数据库双写冲突”，明确以下边界：

1. **部署级参数归 `arcadock.toml`（及 CLI/Env）**：`listen`、`data_dir`、`admin_token` 不入库，每次启动按 CLI > Env > TOML > 默认值读取。
2. **游戏库定义（`libraries`）**：
   - `arcadock.toml` 中的 `[[libraries]]` **仅在数据库首次初始化时导入一次**（尚未记录 `libraries_seeded` 标记时作为种子写入 `libraries` 表，并标记为“待首次扫描”`last_scanned_at IS NULL`）。
   - 首次导入完成后，游戏库的增删改完全以 SQLite 为准，避免管理员在 Web 控制台删除的库在下次重启时“复活”。
   - 单库 `--repo-dir` CLI 模式保持显式覆盖语义：以 `id = "default"` 种子化，若 DB 中 `default` 的路径与 `--repo-dir` 不同，则更新路径并触发该库重扫。
   - Web 控制台的库增删改直接写入 SQLite `libraries` 表并同步内存 `Catalog`（`config.rs` 的 `save_libraries` 可在施工确认后简化或保留为可选导出，不再作为运行时主存储）。

## 5. 数据库 Schema（v1）

启用 `PRAGMA journal_mode = WAL;`、`PRAGMA synchronous = NORMAL;`、`PRAGMA foreign_keys = ON;`、`PRAGMA busy_timeout = 5000;`。版本管理直接使用 SQLite 内置 `PRAGMA user_version = 1;`。

```sql
CREATE TABLE IF NOT EXISTS libraries (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    paths_json          TEXT NOT NULL,       -- JSON: string[]（绝对路径）
    scan_config_json    TEXT NOT NULL,       -- JSON: ScanConfig
    scraper_config_json TEXT NOT NULL,       -- JSON: ScraperConfig
    game_count          INTEGER NOT NULL DEFAULT 0,
    error_count         INTEGER NOT NULL DEFAULT 0,
    total_size_bytes    INTEGER NOT NULL DEFAULT 0,
    last_scanned_at     TEXT,                -- RFC3339 UTC；NULL 表示从未扫描
    last_duration_ms    INTEGER NOT NULL DEFAULT 0,
    updated_at          TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS games (
    id                  TEXT PRIMARY KEY,    -- 现有 16 位 hex item_id
    library_id          TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    folder_name         TEXT NOT NULL,
    category_path_json  TEXT NOT NULL DEFAULT '[]', -- JSON: string[]
    components_json     TEXT NOT NULL DEFAULT '[]', -- JSON: GameComponent[]（含 root_path）
    root_path           TEXT NOT NULL,
    source_kind         TEXT NOT NULL DEFAULT 'directory',
    has_metadata        INTEGER NOT NULL DEFAULT 0, -- 0/1：是否已存在有效 meta.json / 已刮削
    title               TEXT NOT NULL,       -- 镜像自 meta.json（缺失时回退 folder_name）
    sort_title          TEXT NOT NULL,
    version             TEXT,
    summary             TEXT,
    size_bytes          INTEGER NOT NULL DEFAULT 0,
    file_count          INTEGER NOT NULL DEFAULT 0,
    launch_json         TEXT NOT NULL DEFAULT '{}', -- JSON: LaunchConfig
    steam_json          TEXT NOT NULL DEFAULT '{}', -- JSON: SteamConfig
    external_ids_json   TEXT NOT NULL DEFAULT '{}', -- JSON: Record<string, string>
    updated_at          TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_games_library_id ON games(library_id);
CREATE INDEX IF NOT EXISTS idx_games_sort_title ON games(sort_title);

CREATE TABLE IF NOT EXISTS scan_errors (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    library_id          TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    item_id             TEXT,
    path                TEXT NOT NULL,
    reason              TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_scan_errors_library_id ON scan_errors(library_id);

CREATE TABLE IF NOT EXISTS users (
    id                  TEXT PRIMARY KEY,
    username            TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name        TEXT NOT NULL,
    role                TEXT NOT NULL,       -- 'admin' | 'user'
    disabled            INTEGER NOT NULL DEFAULT 0,
    password_hash       TEXT NOT NULL,
    library_access_json TEXT NOT NULL,       -- JSON: LibraryAccess
    created_at          TEXT NOT NULL,
    updated_at          TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    id           TEXT PRIMARY KEY,
    token_hash   TEXT NOT NULL UNIQUE,
    user_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    remember_me  INTEGER NOT NULL DEFAULT 0,
    user_agent   TEXT NOT NULL DEFAULT '',
    created_at   TEXT NOT NULL,
    last_used_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions(user_id);

CREATE TABLE IF NOT EXISTS plugin_network_settings (
    id                   INTEGER PRIMARY KEY CHECK (id = 1),
    proxy_url            TEXT NOT NULL DEFAULT '',
    request_timeout_secs INTEGER NOT NULL DEFAULT 15,
    updated_at           TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS plugin_settings (
    plugin_id   TEXT PRIMARY KEY,
    enabled     INTEGER NOT NULL DEFAULT 1,
    values_json TEXT NOT NULL DEFAULT '{}',
    updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS jobs (
    id          TEXT PRIMARY KEY,            -- 如 scrape-... / scan-...
    job_type    TEXT NOT NULL,               -- 'scrape' | 'scan'
    library_id  TEXT NOT NULL,
    status      TEXT NOT NULL,               -- 'queued'|'running'|'completed'|'cancelled'|'failed'
    total       INTEGER NOT NULL DEFAULT 0,
    processed   INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL,
    finished_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_jobs_library_created ON jobs(library_id, created_at DESC);

CREATE TABLE IF NOT EXISTS job_items (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id        TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    item_id       TEXT NOT NULL,
    status        TEXT NOT NULL,             -- 'succeeded'|'skipped'|'unmatched'|'failed'
    warnings_json TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS idx_job_items_job_id ON job_items(job_id);
```

### 字段取舍说明

- **适度 JSON 列**：`paths_json`、`scan_config_json`、`scraper_config_json`、`launch_json`、`steam_json`、`external_ids_json`、`components_json`、`category_path_json`、`library_access_json`、`values_json`、`warnings_json` 目前都作为整体读写、无需 SQL 层子字段关联查询，直接存 JSON 可大幅减少表数量与样板代码，符合 YAGNI。
- **`components_json` 序列化约束**：`core/src/catalog.rs` 中对外 `GameComponent.root_path` 带有 `#[serde(skip)]`（防止 HTTP API 泄露服务端绝对路径）且未实现 `Deserialize`；`db.rs` 须定义独立的持久化结构（如 `StoredGameComponent`）显式序列化/反序列化 `root_path`，**禁止移除对外 `GameComponent` 的 `#[serde(skip)]`**。
- **首次初始化标记**：记录 `libraries_seeded` 等轻量状态时，可使用 `PRAGMA` 或极简的 `app_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)` 表，仅用于确保 `arcadock.toml` 中的 `[[libraries]]` 只在首次初始化时导入一次，避免删库复活。
- **元数据镜像定位**：`games` 表中的元数据列是 `<data_dir>/meta/<item_id>/meta.json` 的查询镜像；日常读与启动只查内存/SQLite，无需碰磁盘 `meta.json`。
- **资产路径与摘要**：资产文件保留在 `<data_dir>/meta/<item_id>/assets/` 和 `<data_dir>/libraries/`，启动从 DB 加载时仅对 `<data_dir>` 本地盘做轻量存在性检查以构建 `assets` 映射与 `asset_digest`（不再碰 NAS 源目录）。

## 6. 启动加载 vs 按需扫描与同步规则

### 6.1 启动流程（秒开）

1. 解析 CLI / Env / `arcadock.toml`。
2. 打开 `<data_dir>/arcadock.db` 并初始化 Schema；若数据库文件损坏导致打开或 Schema 初始化失败，**显式报错退出并提示管理员备份或删除 `arcadock.db` 后重启重扫恢复**，严禁静默删库重建导致本地用户与插件配置丢失。
3. 仅在数据库首次初始化（尚无 `libraries_seeded` 标记）时导入 `arcadock.toml` 中的初始 `[[libraries]]`（后续重启不再重复导入已删除的库）。
4. 从 SQLite 一次性加载 `libraries`、`games`、`scan_errors` 至内存 `Catalog` 并保证衍生字段与 `ETag` 一致：
   - 对 `<data_dir>` 本地盘做轻量检查，重建各库自定义封面 `cover_path`/`cover_digest` 与各游戏 `assets`/`asset_digest`；
   - 重建 `source_paths`（汇总所有库路径）、`scanned_at`（取各库最新 `last_scanned_at`）、`duration_ms` 与各库 `preview_covers`；
   - 对 `games` 执行 `sort_games` 并重建 `games_by_id`，对 `scan_errors` 执行 `sort_unstable`；
   - 最后统一调用 `recompute_etag()`，确保重启后 `ETag` 与扫描刚结束时一致。
5. 从 SQLite 加载 `AuthStore`、`PluginSettings` 与最近任务历史。
6. 若服务重启前存在状态为 `queued` / `running` 的任务，统一收敛标记为 `failed`（原因：服务重启中断）。
7. **HTTP 服务立即就绪（秒开）**。
8. 仅对 `last_scanned_at IS NULL`（新库/首次初始化）或 `--repo-dir` 路径变更的库触发后台扫描；已有扫描记录的库不再启动重扫。

### 6.2 `meta.json` ↔ SQLite 同步规则

1. **人工编辑元数据 / 刮削落盘**：
   - 先**原子写入** `<data_dir>/meta/<item_id>/meta.json`（及下载的图片资产至 `assets/`）。
   - 文件落盘成功后，再通过单次 SQLite 事务更新 `games` 表对应行的元数据镜像与 `has_metadata`，最后更新内存 `Catalog`。
   - 这样即使极端情况下写 DB 失败，磁盘上的 `meta.json` 仍完整保留，下次手动扫描即可自愈。
2. **手动扫描 / 建库 / 改路径**：
   - 在锁外遍历 NAS 源目录并读取 `<data_dir>/meta/<item_id>/meta.json` 与 `assets/`。
   - **以磁盘上的 `meta.json` 作为元数据恢复来源**，通过单次 SQLite 事务全量更新该库的 `games`、`scan_errors` 与 `libraries` 统计，提交成功后原子更新内存 `Catalog`。
   - 单个游戏 `meta.json` 损坏不得阻断全局扫描：记录到 `scan_errors` 并回退使用文件夹名/默认字段。
   - 磁盘已移除的游戏从该库 `games` 表中删除，但暂不自动删除本地 `meta/<item_id>/` 目录（避免 NAS 临时离线误删）。

> 得益于上述规则，删掉 `arcadock.db` 重新启动并扫描一次即可无损恢复所有游戏元数据与封面；手动编辑磁盘 `meta.json` 后扫描也可生效。

## 7. 并发读写与事务策略

- **读路径**：`Catalog`、`AuthStore` 与 `PluginSettings` 仍保留内存快照（`Arc<RwLock<...>>`），常规 API 读请求零 DB 锁竞争。
- **写路径**：`Db` 内部持有单个 `std::sync::Mutex<Connection>`（WAL 模式下无需复杂连接池）；所有异步上下文中的 DB 操作通过 `tokio::task::spawn_blocking` 执行，写操作在事务内完成后再更新内存状态。
- **锁顺序约束**：禁止在持有 `RwLock<Catalog>` / `RwLock<AuthData>` 写锁期间执行 SQLite I/O 或磁盘扫描。
- **同库并发写序互斥**：同一库发生慢速全盘扫描与单游戏元数据编辑/刮削落盘并发时，通过按库互斥/串行化机制保证写序，防止旧扫描结果覆盖刚提交的元数据编辑。
- **历史任务裁剪**：保留最近 100 条已完成/失败/取消任务（启动或写入结束时清理），避免无限膨胀。

## 8. 前端展示去内部 ID 化（`item_id` / `library_id` 边界）

`item_id`（16 位 hex）与 `library_id` 属于核心层与 API/路由内部标识符，**仅用于 URL 路由、API 请求参数、列表 `:key` 与磁盘目录定位**，不应直接作为面向用户的展示名称。排查当前 `web/src/` 后，本期一并修订以下 3 处：

| 位置 | 当前问题 | 修订方案 |
| --- | --- | --- |
| 控制台 → 游戏库卡片 → 刮削任务明细（`ConsoleView.vue`） | 直接渲染 `<RouterLink>{{ item.item_id }}</RouterLink>` | 数据库表不新增冗余列；后端序列化 `ScrapeJobItem` 响应时通过 `item_id` 从当前 `Catalog`/`games` 关联带出可读游戏标题（已移除的游戏回退显示“已移除的游戏”），`item_id` 仅用于跳转链接 |
| 控制台 → 系统概览 → 扫描异常列表（`ConsoleView.vue`） | 直接渲染 `{{ item.library_id }} · {{ item.item_id }}` | 数据库表不新增冗余列；后端返回 `ScanError` 响应时通过 `item_id` 关联带出可读游戏标题（查不到时从 `path` 提取目录名），前端显示对应游戏库名称（`library.name`）与可读标题，`item_id` 仅用于“前往修正”跳转 |
| 游戏管理抽屉顶部（`GameManageDrawer.vue`） | 顶部直接主展示 `item_id：{{ game.id }}` 与 `<data_dir>/meta/<item_id>/` | 移除顶部显眼的 `item_id` 主展示，替换为可读的文件夹名/相对分类信息；将元数据目录路径折叠收纳至抽屉底部的 `<details>高级 / 存储路径</details>`，仅在管理员主动展开排障时可见 |

## 9. 明确不做什么（Non-Goals）

- **不编写旧运行态 JSON 迁移代码**：项目处于早期开发阶段，不迁移 `data/auth/*.json` 与 `data/plugins/settings.json`，全新初始化 `arcadock.db` 即可。（注：`data/meta/*/meta.json` 本身继续保留，首次扫描会自动读入 DB，无需额外迁移逻辑。）
- **本期暂不切换元数据存放目录**：默认仍存放于 `<data_dir>/meta/<item_id>/`，保持游戏源目录只读零侵入；“与游戏同目录模式”作为后续独立功能按需扩展。
- **不引入外部数据库或 ORM**：不引入 PostgreSQL、Redis、Diesel、SeaORM 或 `sqlx`。
- **不破坏现有 API 兼容**：仅在 `ScanError` 与 `ScrapeJobItem` 的 API 响应中向后兼容地关联带出可读标题，数据库表不新增冗余列，不删除现有字段或改变路由结构。

## 10. 需同步修订的定位文档条款（草案）

待本设计获批进入施工阶段时，仅同步修订 `docs/positioning.md`。

> `AGENTS.md` 仅维护 AI 协作开发工作流、分支纪律与验证提交规范，长期架构与工程硬约束已统一迁至 `docs/positioning.md`，因此本次**无需修改 `AGENTS.md`**。

### `docs/positioning.md` 待修订清单

- **第 2 节目标用户**（第 21 行）：“不愿维护数据库和复杂后台” → “不愿维护独立数据库服务和复杂后台”。
- **第 3 节核心设计哲学**（第 28-31 行）：
  - 第 1 条“Filesystem as SSOT”保留核心理念，补充说明：元数据（`meta.json`）与封面资产保留在 `<data_dir>/meta/`（后续兼容同目录模式），删库重建扫描即可恢复。
  - 第 2 条“无数据库”调整为“无外部数据库服务（嵌入式单文件 SQLite 作高速索引与运行态存储）”。
- **第 5.1 节 `core` 模块职责与协作原则**（第 62、71 行）与 **第 5.2 节目录划分**（第 83-90 行）：补充 `db` 模块说明与 `<data_dir>/arcadock.db` 持久化文件。
- **第 5.3 节长期架构约束与工程开发准则**（第 102、104 行）：
  - 第 1 条（第 102 行）：“无数据库（Filesystem as SSOT）”修订为“无外部数据库服务（嵌入式 SQLite + 元数据文件混合架构）”——禁止引入 PostgreSQL、MySQL、ORM 或外部缓存中间件；使用单个嵌入式 SQLite 文件 `<data_dir>/arcadock.db`（WAL 模式、静态编译）持久化索引镜像、账户会话、插件设置与任务历史，同时保留 `<data_dir>/meta/<item_id>/meta.json` 与封面资产、保持游戏库源目录只读零侵入。
  - 第 2 条（第 104 行）：在单 Crate 模块清单 `core/src/{config,catalog,distribution,api,embed}` 中补充 `db`。
- **第 6 节阶段演进路线 Phase 2**（第 120 行）：去掉“保持无数据库”的表述，改为与三层混合架构一致的描述。

## 11. 分阶段施工计划

| 阶段 | 主要内容 | 验证重点 |
| --- | --- | --- |
| **阶段 1：引入 `rusqlite` 与 `core/src/db.rs`** | 添加依赖、实现 `Db::open`、WAL/PRAGMA、`user_version = 1` 建表与基础 CRUD；单元测试覆盖建表、重开与事务回滚 | `cargo test db::`、`clippy` |
| **阶段 2：Catalog 索引与元数据镜像入库** | 改造 `main.rs` 启动流程为“DB 秒开 + 仅新库后台扫描”；改造 `catalog.rs` 扫描时读取 `meta.json` 并事务同步入库（API 响应关联带出可读标题）；改造 `api.rs` 元数据编辑为“先写 `meta.json` 再更新 DB” | 重启不重扫单测、删库重建从 `meta.json` 恢复单测 |
| **阶段 3：Auth 与 Plugin Settings/Writer/Jobs 入库** | 改造 `auth.rs`、`plugin/settings.rs`、`plugin/jobs.rs`（入 SQLite + 启动中断收敛，API 响应关联带出可读标题）；改造 `plugin/writer.rs`（保留写 `meta.json` 与图片，并同步更新 SQLite 镜像） | `auth` / `plugin` 相关单测 |
| **阶段 4：前端展示去内部 ID 化** | 更新 `web/src/api.ts`、`ConsoleView.vue`（刮削任务明细与扫描异常列表改为展示可读标题与库名）、`GameManageDrawer.vue`（移除顶部 `item_id` 主展示、存储路径收入折叠区） | `web/` 类型检查与生产构建 |
| **阶段 5：定位文档同步与全量回归验收** | 同步修订 `docs/positioning.md`；执行 `fmt`、`clippy`、`cargo test` 与前端构建；验证 `debug-local.bat` 第二次启动秒开 | 全量回归 + 本地实机验证 |

## 12. 验收标准

1. `core/` 通过 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`；`web/` 通过类型检查与生产构建。
2. 全新启动自动生成 `<data_dir>/arcadock.db`（WAL 模式），无旧版 `auth` / `plugins` JSON 迁移代码。
3. 首次建库/扫描完成后重启服务，**不再自动遍历 NAS 源目录**，HTTP 启动后立即可查询游戏库、元数据与扫描错误。
4. 手动扫描/刮削/修改元数据会同时落盘 `meta.json` 并更新 SQLite；修改库配置、增删用户、修改插件参数后重启，所有状态完整保留。
5. **删除 `arcadock.db` 后重启并扫描，全部游戏元数据与封面资产可从 `meta.json` 与 `assets/` 无损恢复**。
6. 游戏源目录零写入、零侵入，封面资产仍由 `ServeFile` 正常提供。
7. Web 端控制台（刮削任务明细、扫描异常列表）与游戏管理抽屉不再直接裸露 `item_id` / `library_id` 作为展示名称，统一展示人类可读的游戏标题/文件夹名与游戏库名称。
