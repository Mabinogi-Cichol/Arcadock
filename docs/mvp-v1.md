# Arcadock MVP v1 立项文档

> 本文档为 Arcadock 初版 MVP（Phase 1）的单一事实依据，冻结范围边界、多游戏库配置模型、目录约定、协议 Schema、Web 功能清单与验收标准。各里程碑推进状态见 [mvp-v1-progress.md](mvp-v1-progress.md)。

---

## 1. MVP 目标与范围边界

### 1.1 目标

交付一个**单二进制、零数据库依赖**的 NAS 端服务：参考 Jellyfin 将「游戏库」与「物理目录源」解耦，以**只读零侵入**方式扫描多个游戏库下的免安装 PC 游戏文件夹，从服务端独立的 `data/meta/` 目录加载元数据与封面并构建内存索引，对外提供按库检索、实时流式打包下载、鉴权 `rescan` API 以及内嵌 Web 界面。

### 1.2 In-Scope（本版必做）

- **配置加载**：支持 `arcadock.toml`（定义多个 `[[libraries]]`，每库绑定多个 `paths` 目录源）与 CLI/环境变量（`ARCADOCK_CONFIG`、`ARCADOCK_DATA_DIR`、`ARCADOCK_LISTEN`、`ARCADOCK_ADMIN_TOKEN`，并保留 `ARCADOCK_REPO_DIR` 单目录快捷模式）。
- **多游戏库 × 多目录源扫描与内存索引**：启动扫描 + `rescan` 锁外重载配置并扫描，原子替换 `Arc<RwLock<Catalog>>`；每个游戏文件夹自动生成确定性内部 `id`（类似 Jellyfin `ItemId`），支持自由目录名与同名多实例共存；目录源缺失或单条元数据损坏不阻断全局扫描，错误收集进 `scan_errors`。
- **独立 `data/meta/` 存储与无元数据降级**：服务端不向游戏源目录写入任何文件，统一从 `<data_dir>/meta/<item_id>/` 读取可选的 `meta.json` 与 `assets/` 下 5 类封面槽位；尚无 `meta.json` 的游戏文件夹默认以目录名作为标题正常收录展示。
- **核心 HTTP API**：7 个 v1 接口（`libraries`、`health`、`games` 按库/关键词过滤与 `ETag`/`304`、`games/{id}` 详情、`games/{id}/download` 实时流式无压缩 ZIP64 打包下载、`games/{id}/assets/{slot}`、`admin/rescan` Bearer 鉴权）。
- **内嵌 Web UI**：首页游戏库切换 + 封面墙（搜索 + 标签筛选）、游戏详情页（实时流式下载 + 手动 Steam 配置辅助卡片）、运维状态区（按库统计 + 触发 `rescan` + 异常目录展示）。
- **单二进制打包**：`rust-embed` 内嵌 `web/dist/`，Release 构建产出单个可直接运行的可执行文件。

### 1.3 Out-of-Scope（明确延后）

- 插件化多源刮削体系（参考 Jellyfin 思路、基于 Lua 脚本插件拉取元数据与封面并写入 `data/meta/`，延后至 Phase 2）。
- 本地桌面/Steam Deck 客户端程序（延后至 Phase 4）。
- 自动写入 Steam `shortcuts.vdf`、`grid/` 与 Proton `config.vdf`（延后至 Phase 4；本版仅在 `meta.json` 保留兼容字段并在 Web 端提供复制辅助）。
- 预先打包的压缩包归档源支持（如 `.tar.zst` / `.zip` 作为游戏源形态，架构预留 `source_kind` 扩展，延后至 Phase 3）。
- Web 端上传游戏本体或修改游戏源目录文件（仅允许通过管理接口对独立的 `<data_dir>/meta/<item_id>/` 进行元数据与封面人工修正）。
- 类似 Jellyfin 的私有轻量化用户与游戏库权限控制（仅超管可访问控制台、按用户分配不同游戏库访问权限，延后至 Phase 3；本版 MVP 仅以单一 `ARCADOCK_ADMIN_TOKEN` 保护管理接口）。
- 数据库、HTTPS 证书签发（外网访问交由用户反向代理处理）。
- 游戏版本升级保护、卸载清理，以及其他平台（主机/掌机等）游戏 ROM 托管规范与模拟器元数据适配（延后至 Phase 3）。

---

## 2. 系统架构与模块拆分

### 2.1 职责分离的目录与模块规划（`core/` + `web/`）

遵循 [positioning.md](positioning.md) 第 5 节的职责分离架构：由 `core/` 单一 Rust Crate 承载全部服务端核心逻辑与状态维护，按职责划分为清晰模块（简单模块直接单文件，职责增长时展开为目录模块，不提前拆分 Cargo workspace）；`web/` 作为纯前端展示与交互层，Release 构建时由 `core/` 通过 `rust-embed` 内嵌 `../web/dist`：

```text
core/
├── Cargo.toml
├── build.rs            # 兜底 ../web/dist 目录并在前端产物变更时触发重新内嵌
└── src/
    ├── main.rs         # 程序入口：初始化 tracing、解析配置、启动扫描、组装 Router、优雅退出
    ├── config          # clap CLI + 环境变量 + arcadock.toml 解析与配置校验（含快捷单目录模式）
    ├── catalog         # 多库多目录扫描器、item_id 生成、data/meta 读取、资产槽位发现、ETag 计算与原子替换
    ├── distribution    # 实时流式无压缩 ZIP64 打包下载、ServeFile 资产分发与路径/符号链接安全校验
    ├── api             # /api/v1/* HTTP 路由处理、Bearer Token 鉴权、ETag/304 与统一错误响应
    └── embed           # rust-embed 内嵌 ../web/dist 静态资源、MIME 推断与 SPA fallback
```

### 2.2 核心数据流

1. **启动初始化**：`core/src/config` 读取 `arcadock.toml`（或 `ARCADOCK_REPO_DIR` 快捷配置）→ `core/src/catalog` 扫描每个游戏库下的所有 `paths` 直接子目录，计算 `item_id` 并关联读取 `<data_dir>/meta/<item_id>/` → 生成 `Catalog` 包装为 `Arc<RwLock<Catalog>>` 注入 `axum` 状态。
2. **只读请求**：
   - `GET /api/v1/libraries`、`GET /api/v1/games` 与 `GET /api/v1/games/{id}` 由 `core/src/api` 直接读取内存索引快照，不触碰游戏源磁盘。
   - `GET /api/v1/games/{id}/download` 经 `core/src/api` 从内存索引按 `id` 取出预先验证过的游戏根目录 `PathBuf`，交由 `core/src/distribution` 在目录根内递归遍历常规文件（拒绝符号链接逃逸），以**无压缩 Store 模式（支持 ZIP64）实时流式打包**输出给客户端，零磁盘临时文件，**严禁由 URL 参数拼接磁盘路径**。
   - `GET /api/v1/games/{id}/assets/{slot}` 从内存索引取出已验证的资产文件 `PathBuf`，交由 `core/src/distribution` 封装的 `tower-http` `ServeFile` 输出。
3. **索引重建（`rescan`）**：
   - `POST /api/v1/admin/rescan` 经 `core/src/api` 校验 Bearer Token 后，在 `tokio::task::spawn_blocking` 中于**锁外**重新加载配置文件中的游戏库定义并扫描磁盘，构造全新 `Catalog`。
   - 扫描完成后短暂获取写锁，原子替换内存中的 `Catalog` 并返回最新统计与错误列表，不阻塞正常读请求与下载。
4. **容错与零污染**：
   - 游戏库源目录全程**只读**，服务端不向游戏文件夹内写入任何文件。
   - 某个目录源离线/不存在，或某个游戏对应的 `data/meta/<item_id>/meta.json` 损坏时，记录结构化 `ScanError`（带 `library_id` 与路径），不中断其他目录与游戏加载；若 `meta.json` 损坏，仍可降级按文件夹名展示或跳过损坏字段并在错误列表中提示。

---

## 3. 核心协议规范（冻结版）

### 3.1 配置文件（`arcadock.toml`）与 CLI/环境变量

**`arcadock.toml` 示例**：

```toml
listen = "0.0.0.0:8080"
data_dir = "./data"
# admin_token 可在文件中配置，也可由 ARCADOCK_ADMIN_TOKEN 环境变量覆盖

[[libraries]]
id = "pc-main"
name = "PC 游戏"
paths = [
  "/mnt/disk1/pc-games",
  "/mnt/disk2/pc-games",
]

[[libraries]]
id = "indie"
name = "独立游戏"
paths = [
  "/mnt/ssd/indie-games",
]
```

**游戏库配置约束**：
- `libraries[].id` 仅允许小写字母、数字、连字符与下划线（`^[a-z0-9][a-z0-9_-]*$`），且在配置文件内唯一。
- `libraries[].name` 非空字符串，用于前端展示。
- `libraries[].paths` 至少包含 1 个目录路径；允许多个不同盘符/挂载点目录归属同一游戏库。

**CLI 与环境变量**（CLI 参数 > 环境变量 > `arcadock.toml` > 默认值）：

| 环境变量 | CLI 参数 | 必填 | 默认值 | 说明 |
| --- | --- | --- | --- | --- |
| `ARCADOCK_CONFIG` | `--config` | 否* | 无 | `arcadock.toml` 路径（与 `ARCADOCK_REPO_DIR` 二选一） |
| `ARCADOCK_REPO_DIR` | `--repo-dir` | 否* | 无 | 快捷单目录模式：未传 `--config` 时自动合成默认单库（`id = "default"`, `name = "游戏库"`） |
| `ARCADOCK_DATA_DIR` | `--data-dir` | 否 | `./data` | 服务端专用数据目录，其下 `meta/` 存放各游戏元数据与封面 |
| `ARCADOCK_LISTEN` | `--listen` | 否 | `0.0.0.0:8080` | HTTP 服务监听地址（`host:port`） |
| `ARCADOCK_ADMIN_TOKEN` | `--admin-token` | 否 | 空（禁用 `rescan`） | `POST /api/v1/admin/rescan` 的 Bearer Token；未配置时返回 `503` |

### 3.2 目录约定与内部定位 ID（`item_id`）

**1. 游戏库源目录（只读、零侵入）**：

每个 `paths` 下的直接子目录即为一个独立游戏实例，**文件夹名完全自由**（支持中文、空格、括号与版本号），允许同名游戏在同库多目录或不同库中共存：

```text
/mnt/disk1/pc-games/
├── Hades/
│   ├── x64/Hades.exe
│   └── ...
└── 黑神话：悟空 (v1.0.9)/
    └── ...
```

**2. 内部定位 ID（类似 Jellyfin `ItemId`）**：

- 服务端扫描到每个游戏目录实例时，按以下公式计算确定性短哈希：
  `item_id = hex(sha256(library_id + "\0" + canonical_or_normalized_dir_path))[0..16]`
- `item_id` 仅用于 API 寻址、前端详情页路由及关联 `data/meta/<item_id>/`。因为 `(library_id, 物理路径)` 天然唯一，不存在 ID 冲突。

**3. 服务端独立元数据目录（`<data_dir>/meta/`）**：

```text
<data_dir>/
└── meta/
    └── <item_id>/
        ├── meta.json               # 可选：游戏元数据（v1 Schema）；缺失时自动以文件夹名作为 title 展示
        └── assets/                 # 可选：服务端自动扫描以下 5 个固定槽位
            ├── cover_p.png         # 竖版封面（Steam 600x900，首页封面墙主图）
            ├── cover_wide.png      # 横版封面（Steam 920x430）
            ├── hero.png            # 详情页顶部背景图（Steam 1920x620）
            ├── logo.png            # 透明标题 Logo
            └── icon.png            # 方形图标
```

> 资产槽位固定为 `cover_p`、`cover_wide`、`hero`、`logo`、`icon`（优先匹配 `.png`），由服务端扫描 `<data_dir>/meta/<item_id>/assets/` 自动发现，**不冗余写入 `meta.json`**。

### 3.3 `meta.json` v1 Schema 定义

`meta.json` 为**完全可选的渐进增强文件**（移除用户主键 `id`），面向 Phase 1 展示、Phase 2 Lua 刮削落盘与 Phase 4 客户端侧载统一设计：

| 字段路径 | 类型 | 必填 | 说明与约束 |
| --- | --- | --- | --- |
| `schema_version` | `integer` | 是（文件存在时） | 固定为 `1`；非 `1` 时记入 `scan_errors` |
| `title` | `string` | 否 | 游戏展示标题；缺省时回退为游戏文件夹原名 |
| `sort_title` | `string` | 否 | 排序用标题（缺省时按 `title` 排序） |
| `version` | `string` | 否 | 版本号或发行标识（如 `"1.38290"`、`"2025-02-10"`） |
| `summary` | `string` | 否 | 简短介绍，用于详情页展示 |
| `launch.exe` | `string` | 否 | 相对游戏根目录的可执行文件路径（如 `"x64/Hades.exe"`） |
| `launch.args` | `string` | 否 | 附加命令行启动参数，默认 `""` |
| `launch.working_dir` | `string` | 否 | 相对游戏根目录的工作目录，默认 `""`（即游戏根目录） |
| `steam.tags` | `string[]` | 否 | 分类/筛选标签列表（如 `["Roguelike", "Deck Verified"]`），默认 `[]` |
| `steam.proton.tool` | `string` | 否 | 推荐 Proton 兼容层标识（如 `"proton_experimental"`、`"GE-Proton9-25"`），供远期客户端写 `config.vdf` |
| `steam.proton.env` | `object<string, string>` | 否 | Proton 环境变量键值表（如 `{"LANG": "ja_JP.UTF-8"}`），Web 端据此拼装 `LaunchOptions` |
| `steam.proton.launch_options` | `string` | 否 | 额外自定义 `LaunchOptions` 片段（如 `"gamemoderun %command%"`），缺省时由 `env` + `%command%` + `launch.args` 自动拼装 |
| `external_ids` | `object<string, string>` | 否 | 预留给 Phase 2 刮削插件写入外部来源标识（如 `{"steam": "1145360", "vndb": "v17"}`），不做主键约束 |

**完整示例**：

```json
{
  "schema_version": 1,
  "title": "Hades",
  "sort_title": "Hades",
  "version": "1.38290",
  "summary": "Roguelike 动作地牢探索游戏（免安装版）。",
  "launch": {
    "exe": "x64/Hades.exe",
    "args": "/UseSwapEffectDiscard=true",
    "working_dir": "x64"
  },
  "steam": {
    "tags": ["Roguelike", "Action", "Deck Verified"],
    "proton": {
      "tool": "proton_experimental",
      "env": {
        "PROTON_ENABLE_NVAPI": "0"
      },
      "launch_options": ""
    }
  },
  "external_ids": {
    "steam": "1145360"
  }
}
```

### 3.4 HTTP API 契约

所有 JSON 接口默认返回 `Content-Type: application/json; charset=utf-8`。统一错误体格式：

```json
{
  "error": {
    "code": "NOT_FOUND",
    "message": "game not found"
  }
}
```

| 方法与路径 | 鉴权 | 关键行为与状态码 |
| --- | --- | --- |
| `GET /api/v1/libraries` | 无 | `200 OK`：返回所有已配置游戏库列表（`id`、`name`、`game_count`、`path_count`、`error_count`） |
| `GET /api/v1/health` | 无 | `200 OK`：返回服务状态、总游戏数、游戏库数、上次扫描时间戳（RFC 3339）、`etag` 与 `scan_errors` 列表 |
| `GET /api/v1/games` | 无 | 支持 `?library=<lib_id>` 按库过滤与 `?q=`（对 `title` / 文件夹名 / `steam.tags` 大小写不敏感子串过滤）；返回 `ETag`，命中 `If-None-Match` 返回 `304 Not Modified`；列表项包含 `id`、`library_id`、`folder_name`、`title`、`version`、`size_bytes`、`file_count`、`has_metadata`、`tags` 及已存在的 `assets` URL |
| `GET /api/v1/games/{id}` | 无 | `200 OK` 返回完整游戏详情（含内部 `id`、`library_id`、`folder_name`、`source_kind: "directory"`、统计的 `size_bytes`/`file_count`、`has_metadata`、`meta.json` 合并字段、`download_url` 与 `assets` URL 映射）；不存在返回 `404` |
| `GET /api/v1/games/{id}/download` | 无 | 通过内存索引 `PathBuf` 实时流式打包为无压缩 ZIP64（Store 模式），返回 `Content-Type: application/zip` 与 `Content-Disposition: attachment; filename="<folder_name>.zip"`；严格校验路径在游戏目录根内并跳过/拒绝逃逸符号链接；不存在返回 `404` |
| `GET /api/v1/games/{id}/assets/{slot}` | 无 | `{slot}` 仅限 `cover_p \| cover_wide \| hero \| logo \| icon`；通过内存索引 `PathBuf` + `ServeFile` 返回图片并带 `Cache-Control`；非法槽位或图片不存在返回 `404` |
| `POST /api/v1/admin/rescan` | Bearer Token | 校验 `Authorization: Bearer <token>`（未配置 Token 返回 `503`；缺失/不匹配返回 `401`）；锁外重载配置并扫描所有库目录，原子替换索引，成功返回 `200 OK`（含最新 `library_count`、`game_count`、`scanned_at`、`duration_ms`、`scan_errors`） |

**`GET /api/v1/libraries` 响应示例**：

```json
{
  "libraries": [
    {
      "id": "pc-main",
      "name": "PC 游戏",
      "game_count": 35,
      "path_count": 2,
      "error_count": 1
    },
    {
      "id": "indie",
      "name": "独立游戏",
      "game_count": 7,
      "path_count": 1,
      "error_count": 0
    }
  ]
}
```

**`GET /api/v1/health` 响应示例**：

```json
{
  "status": "ok",
  "library_count": 2,
  "game_count": 42,
  "scanned_at": "2026-12-15T00:15:00Z",
  "etag": "\"catalog-1765728900-42\"",
  "scan_errors": [
    {
      "library_id": "pc-main",
      "item_id": "a3f9c102e4b8d701",
      "path": "data/meta/a3f9c102e4b8d701/meta.json",
      "reason": "invalid JSON at line 4 column 12"
    }
  ]
}
```

**`GET /api/v1/games/{id}` 响应示例**：

```json
{
  "id": "a3f9c102e4b8d701",
  "library_id": "pc-main",
  "folder_name": "Hades",
  "source_kind": "directory",
  "has_metadata": true,
  "title": "Hades",
  "sort_title": "Hades",
  "version": "1.38290",
  "summary": "Roguelike 动作地牢探索游戏（免安装版）。",
  "size_bytes": 11811160064,
  "file_count": 1842,
  "download_url": "/api/v1/games/a3f9c102e4b8d701/download",
  "launch": {
    "exe": "x64/Hades.exe",
    "args": "/UseSwapEffectDiscard=true",
    "working_dir": "x64"
  },
  "steam": {
    "tags": ["Roguelike", "Action", "Deck Verified"],
    "proton": {
      "tool": "proton_experimental",
      "env": {
        "PROTON_ENABLE_NVAPI": "0"
      },
      "launch_options": ""
    }
  },
  "external_ids": {
    "steam": "1145360"
  },
  "assets": {
    "cover_p": "/api/v1/games/a3f9c102e4b8d701/assets/cover_p",
    "hero": "/api/v1/games/a3f9c102e4b8d701/assets/hero",
    "logo": "/api/v1/games/a3f9c102e4b8d701/assets/logo"
  }
}
```

---

## 4. Web 前端 MVP 功能清单

- **技术选型**：**Vue 3**（搭配 Vite + TypeScript，纯客户端 SPA，编译产物输出至 `web/dist/` 供 `rust-embed` 内嵌；保持轻量，不引入 SSR 或重型状态管理）。
- **视觉风格**：**Fluent Design**（现代亚克力/云母层次感、克制圆角卡片、清晰排版与焦点态，兼顾 PC 桌面端与 Steam Deck 1280×800 及常见窄屏浏览器）。

### 4.1 首页游戏库与封面墙

- **游戏库切换**：顶部或左侧提供「全部游戏」及各自定义游戏库切换入口（展示对应游戏数）。
- **竖版封面网格**：以 `cover_p`（缺失或尚未补齐元数据时显示干净的占位卡片与标题/文件夹名）展示当前库内游戏，卡片显示标题、所属库（全部视图下）、版本号与总体积。
- **按名称搜索**：顶部搜索框，输入后实时过滤。
- **按 `steam.tags` 筛选**：汇总当前视图中的所有标签为可点选筛选 Chip，支持筛选与清空。

### 4.2 游戏详情页

- **顶部视觉与基础信息**：优先展示 `hero` 背景图与 `logo`（缺失时平滑降级为纯色背景 + 文本标题），展示所属游戏库、文件夹名、版本、总大小与文件数、标签与简介。
- **一键流式下载**：直链 `/api/v1/games/{id}/download`，触发服务端实时流式无压缩 ZIP64 打包下载。
- **手动配置辅助卡片**（面向尚未推出 Phase 4 客户端时的 Steam 手动入库）：
  - 展示该游戏对应的 `item_id`（便于手动往 `data/meta/<item_id>/` 补齐元数据或封面）；
  - 一键复制 `launch.exe`（及 `working_dir`）；
  - 一键复制自动拼装好的 Proton `LaunchOptions`（拼装规则：`<KEY=VAL ...> %command% <launch.args>`；若 `steam.proton.launch_options` 非空则直接展示其值，同时展示推荐 `steam.proton.tool`）；
  - 5 类封面图（`cover_p`、`cover_wide`、`hero`、`logo`、`icon`）可用状态一览与逐张一键下载链接。

### 4.3 运维状态区

- 展示最近一次扫描时间、各游戏库统计与当前异常数量（来自 `GET /api/v1/health` 与 `GET /api/v1/libraries`）。
- **触发 `rescan` 按钮**：点击后允许用户输入/暂存（仅内存或可选 `sessionStorage`）Admin Token 并调用 `POST /api/v1/admin/rescan`，展示扫描耗时与刷新后的列表。
- **`scan_errors` 异常展示**：按游戏库或带 `library_id` 标签列出目录源离线、`meta.json` 解析失败等错误路径与原因。

---

## 5. 验收标准（DoD）与分阶段拆解

后续每个里程碑均须遵循 `AGENTS.md` 中的工作流：先在 `docs/features/<feature-name>/` 建立 `design.md` 与 `progress.md`，设计确认后再施工。

### 5.1 里程碑拆解

| 里程碑 | 范围 | 验收手段 |
| --- | --- | --- |
| **M1：多库配置与目录扫描索引** | 实现 `core/src/config`（`arcadock.toml` + CLI/Env + 单目录快捷模式）与 `core/src/catalog`（多库多目录扫描、`item_id` 生成、`data/meta/<item_id>/` 合并、无元数据降级、资产发现、单目录容错、`ETag` 计算） | `core/` 下 `cargo test` 覆盖多库多目录合并、同名多实例共存、离线目录容错、缺失/损坏 `meta.json` 降级与 `item_id` 稳定性 |
| **M2：只读 API 与实时流式下载** | 实现 `core/src/api` 与 `core/src/distribution` 中 `libraries`、`health`、`games`（含 `?library=`、`?q=`、`ETag`/`304`）、`games/{id}`、`download`（实时流式无压缩 ZIP64）、`assets/{slot}` | 集成测试验证按库过滤、`304 Not Modified`、下载流可被标准 ZIP 解压且内容与原目录一致、符号链接逃逸拦截、非法槽位返回 `404` |
| **M3：鉴权 `rescan`、管理修正与优雅启动** | 实现 `core/src/api` 的 `POST /api/v1/admin/rescan`（Bearer 鉴权、锁外重载配置与扫描、原子替换）与独立 `data/meta/` 人工修正接口，以及 `core/src/main.rs` 完整启动/退出流程 | 集成测试验证无 Token / 错 Token 返回 `401`、未配置 Token 返回 `503`、修改 `arcadock.toml` 或新增游戏目录后触发 `rescan` 索引与 `ETag` 同步更新 |
| **M4：内嵌 Web UI** | 在 `web/` 实现游戏库切换、封面墙、搜索与标签筛选、沉浸式详情页与侧滑管理面板、运维状态区，并完成 `core/src/embed` `rust-embed` 内嵌 `../web/dist` 与 SPA fallback | 前端构建通过；浏览器实测按库切换、搜索筛选、流式下载触发、管理面板修正与预览、`rescan` 刷新与 `scan_errors` 展示 |
| **M5：单二进制发布验收** | 生产构建 `web/dist/` + `core/` 下 `cargo build --release`，脱离源码目录独立启动二进制指向测试配置文件与 `data_dir` | 独立二进制冷启动成功，所有 API 与 Web 页面正常加载，`core/` 下 `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` 全绿 |

### 5.2 初版 MVP 完成定义（DoD）

1. 所有 7 个 HTTP API 契约与错误码符合第 3.4 节约定，且经过自动化测试覆盖。
2. 游戏源目录全程只读零污染，元数据与封面统一读写自独立的 `<data_dir>/meta/<item_id>/`。
3. 单个目录源离线或单条 `meta.json` 损坏时，服务仍可正常启动、展示其余游戏并在 `/api/v1/health` 与 Web 端准确报告错误。
4. 游戏目录实时流式打包下载产出合法的 ZIP64 流（无临时文件、零路径穿越风险），解压后与原目录文件一致。
5. `core/` 下 `cargo build --release` 产出的单个可执行文件无需任何外部静态目录即可独立提供 API 与完整 Web UI。
6. `core/` 下 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全部通过。
