# Arcadock MVP v1 立项文档

> 本文档为 Arcadock 初版 MVP（Phase 1）的单一事实依据，冻结范围边界、目录约定、协议 Schema、Web 功能清单与验收标准。

---

## 1. MVP 目标与范围边界

### 1.1 目标

交付一个**单二进制、零数据库依赖**的 NAS 端服务：启动时扫描本地游戏仓库构建内存索引，对外提供只读检索、断点续传下载、鉴权增量重建索引 API，以及内嵌在可执行文件中的 Web 界面，满足局域网内检索、下载与手动配置 Steam 非 Steam 游戏的完整闭环。

### 1.2 In-Scope（本版必做）

- **配置加载**：支持 CLI 参数与环境变量（`ARCADOCK_REPO_DIR`、`ARCADOCK_LISTEN`、`ARCADOCK_ADMIN_TOKEN`）。
- **仓库扫描与内存索引**：启动扫描 + `rescan` 锁外扫描、原子替换 `Arc<RwLock<Catalog>>`；单目录容错并收集 `scan_errors`。
- **资产自动发现**：自动扫描每个游戏目录 `assets/` 下的 5 个约定槽位，无需在 `meta.json` 重复登记。
- **核心 HTTP API**：6 个 v1 接口（`health`、`games` 列表与 `ETag`/`304`、`games/{id}` 详情、`package` 断点续传、`assets/{slot}`、`admin/rescan` Bearer 鉴权）。
- **内嵌 Web UI**：首页封面墙（搜索 + 标签筛选）、游戏详情页（下载 + 手动配置辅助卡片）、运维状态区（触发 `rescan` + 异常目录展示）。
- **单二进制打包**：`rust-embed` 内嵌 `web/dist/`，Release 构建产出单个可直接运行的可执行文件。

### 1.3 Out-of-Scope（明确延后）

- 本地桌面/Steam Deck 客户端程序（延后至 Phase 2）。
- 自动写入 Steam `shortcuts.vdf`、`grid/` 与 Proton `config.vdf`（延后至 Phase 2；本版仅在 `meta.json` 保留兼容字段并在 Web 端提供复制辅助）。
- Web 端上传压缩包、在线编辑 `meta.json` 或管理磁盘文件。
- 数据库、多用户登录体系、HTTPS 证书签发（外网访问交由用户反向代理处理）。
- 游戏版本升级保护与卸载清理（延后至 Phase 3）。
- 其他平台（主机/掌机等）游戏 ROM 托管规范、平台分类与模拟器元数据适配（本版 MVP 聚焦 PC 免安装游戏，延后至 Phase 3 扩展）。

---

## 2. 系统架构与模块拆分

### 2.1 单 Crate 模块规划

严格保持单 Crate 扁平结构，不提前拆分 workspace：

```text
src/
├── main.rs     # 程序入口：初始化 tracing、解析配置、启动扫描、组装 Router、优雅退出
├── config.rs   # clap CLI + 环境变量解析与基础校验
├── catalog.rs  # 仓库扫描器、meta.json 反序列化、资产槽位发现、ETag 计算、Catalog 状态与原子替换
├── routes.rs   # /api/v1/* HTTP 路由处理、Bearer Token 鉴权、ETag/304、ServeFile 文件响应
└── web.rs      # rust-embed 静态资源挂载、MIME 推断与 SPA fallback
```

### 2.2 核心数据流

1. **启动初始化**：`config.rs` 读取配置 → `catalog.rs` 同步扫描 `ARCADOCK_REPO_DIR/games/` 生成初始 `Catalog` → 包装为 `Arc<RwLock<Catalog>>` 注入 `axum` 状态。
2. **只读请求**：
   - `GET /api/v1/games` 与 `GET /api/v1/games/{id}` 直接读取内存索引快照，不触碰磁盘。
   - `GET /api/v1/games/{id}/package` 与 `GET /api/v1/games/{id}/assets/{slot}` 先从内存索引按 `id`（及 `slot`）查找预先验证过的绝对 `PathBuf`，再交由 `tower-http` 的 `ServeFile` 流式响应（原生支持 `Accept-Ranges` / `206 Partial Content`），**严禁由 URL 参数拼接磁盘路径**。
3. **索引重建（`rescan`）**：
   - `POST /api/v1/admin/rescan` 校验 Bearer Token 后，在 `tokio::task::spawn_blocking` 中于**锁外**重新扫描磁盘构造全新的 `Catalog`。
   - 扫描完成后短暂获取写锁，原子替换内存中的 `Catalog` 并返回最新统计与错误列表，确保扫描期间不阻塞正常读请求与下载。
4. **单目录容错**：
   - 扫描单个 `games/{id}/` 时，若缺少 `meta.json`、JSON 解析失败、字段校验不通过或缺少归档包，记录一条结构化 `ScanError` 并跳过该游戏，不中断其他游戏的加载。

---

## 3. 核心协议规范（冻结版）

### 3.1 NAS 仓库目录规范

默认根目录示例为 `/srv/games-repo`（由 `ARCADOCK_REPO_DIR` 指定）：

```text
/srv/games-repo/
└── games/
    └── {id}/
        ├── meta.json               # 必填：游戏元数据（v1 Schema）
        ├── package/
        │   └── game.tar.zst        # 必填：单压缩包归档（文件名可由 meta.json 指定，默认 game.tar.zst）
        └── assets/                 # 可选：服务端自动扫描以下 5 个固定槽位
            ├── cover_p.png         # 竖版封面（Steam 600x900，首页封面墙主图）
            ├── cover_wide.png      # 横版封面（Steam 920x430）
            ├── hero.png            # 详情页顶部背景图（Steam 1920x620）
            ├── logo.png            # 透明标题 Logo
            └── icon.png            # 方形图标
```

**约定约束**：

- `{id}` 为目录名，仅允许小写字母、数字、连字符与下划线（正则 `^[a-z0-9][a-z0-9_-]*$`）；不符合规范的目录记入 `scan_errors`。
- 资产槽位固定为 `cover_p`、`cover_wide`、`hero`、`logo`、`icon` 五类（优先匹配 `.png`，后续如需扩展 `.jpg`/`.webp` 须通过版本更新明确）；资产路径由服务端扫描自动生成，**不冗余写入 `meta.json`**。

### 3.2 `meta.json` v1 Schema 定义

`meta.json` 面向 Phase 1 展示与 Phase 2 客户端自动化侧载统一设计：

| 字段路径 | 类型 | 必填 | 说明与约束 |
| --- | --- | --- | --- |
| `schema_version` | `integer` | 是 | 固定为 `1`；非 `1` 时记入 `scan_errors` 并跳过 |
| `id` | `string` | 是 | 必须与所在目录名 `{id}` 完全一致 |
| `title` | `string` | 是 | 游戏主标题，非空字符串 |
| `sort_title` | `string` | 否 | 排序用标题（缺省时按 `title` 排序） |
| `version` | `string` | 是 | 版本号或发行标识（如 `"1.0.4"`、`"2025-02-10"`） |
| `summary` | `string` | 否 | 简短介绍，用于详情页展示 |
| `package.filename` | `string` | 否 | `package/` 下的归档文件名，默认 `"game.tar.zst"`；禁止包含路径分隔符或 `..` |
| `package.size_bytes` | `integer` | 否 | 归档大小（字节）；缺省或与磁盘不一致时以服务端扫描到的实际文件大小为准 |
| `package.sha256` | `string` | 是 | 归档包 64 位小写十六进制 SHA-256 校验值 |
| `launch.exe` | `string` | 是 | 解压后相对游戏根目录的可执行文件路径（如 `"bin/Game.exe"`） |
| `launch.args` | `string` | 否 | 附加命令行启动参数，默认 `""` |
| `launch.working_dir` | `string` | 否 | 相对游戏根目录的工作目录，默认 `""`（即游戏根目录） |
| `steam.tags` | `string[]` | 否 | 分类/筛选标签列表（如 `["RPG", "Deck Verified"]`），默认 `[]` |
| `steam.proton.tool` | `string` | 否 | 推荐 Proton 兼容层标识（如 `"proton_experimental"`、`"GE-Proton9-25"`），供远期客户端写 `config.vdf` |
| `steam.proton.env` | `object<string, string>` | 否 | Proton 环境变量键值表（如 `{"LANG": "ja_JP.UTF-8"}`），Web 端据此拼装 `LaunchOptions` |
| `steam.proton.launch_options` | `string` | 否 | 额外自定义 `LaunchOptions` 片段（如 `"gamemoderun %command%"`），缺省时由 `env` + `%command%` + `launch.args` 自动拼装 |

**完整示例**：

```json
{
  "schema_version": 1,
  "id": "hades-portable",
  "title": "Hades",
  "sort_title": "Hades",
  "version": "1.38290",
  "summary": "Roguelike 动作地牢探索游戏（免安装归档版）。",
  "package": {
    "filename": "game.tar.zst",
    "size_bytes": 11811160064,
    "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
  },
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
  }
}
```

### 3.3 HTTP API 契约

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
| `GET /api/v1/health` | 无 | `200 OK`：返回服务状态、已索引游戏数、上次扫描时间戳（RFC 3339）与 `scan_errors` 列表 |
| `GET /api/v1/games` | 无 | 支持 `?q=`（对 `id` / `title` / `steam.tags` 大小写不敏感子串过滤）；返回强/弱 `ETag`，客户端带 `If-None-Match` 命中时返回 `304 Not Modified`；列表项包含摘要字段及已存在的 `assets` URL 映射 |
| `GET /api/v1/games/{id}` | 无 | `200 OK` 返回完整 `meta.json` 内容（含实际 `package.size_bytes`）+ 自动扫描生成的 `assets` URL 映射 + `package_url`；不存在返回 `404` |
| `GET /api/v1/games/{id}/package` | 无 | 通过内存索引 `PathBuf` + `ServeFile` 返回归档文件；支持 `HEAD`、`Accept-Ranges: bytes`、`Range` 请求返回 `206 Partial Content`、非法范围返回 `416`；附带 `Content-Disposition: attachment; filename="<filename>"`；不存在返回 `404` |
| `GET /api/v1/games/{id}/assets/{slot}` | 无 | `{slot}` 仅限 `cover_p \| cover_wide \| hero \| logo \| icon`；通过内存索引 `PathBuf` + `ServeFile` 返回图片并带合理 `Cache-Control`；非法槽位或图片不存在返回 `404` |
| `POST /api/v1/admin/rescan` | Bearer Token | 校验 `Authorization: Bearer <token>`（未配置 Token 返回 `503` 或拒绝启动；Token 缺失/不匹配返回 `401`）；锁外扫描并原子替换索引，成功返回 `200 OK`（含最新 `game_count`、`scanned_at`、`duration_ms`、`scan_errors`） |

**`GET /api/v1/health` 响应示例**：

```json
{
  "status": "ok",
  "game_count": 42,
  "scanned_at": "2026-12-13T11:20:00Z",
  "etag": "\"catalog-1765624800-42\"",
  "scan_errors": [
    {
      "game_id": "broken-game",
      "path": "games/broken-game/meta.json",
      "reason": "missing field `package.sha256` at line 12 column 3"
    }
  ]
}
```

**`GET /api/v1/games/{id}` 响应示例**：

```json
{
  "schema_version": 1,
  "id": "hades-portable",
  "title": "Hades",
  "sort_title": "Hades",
  "version": "1.38290",
  "summary": "Roguelike 动作地牢探索游戏（免安装归档版）。",
  "package": {
    "filename": "game.tar.zst",
    "size_bytes": 11811160064,
    "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    "url": "/api/v1/games/hades-portable/package"
  },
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
  "assets": {
    "cover_p": "/api/v1/games/hades-portable/assets/cover_p",
    "hero": "/api/v1/games/hades-portable/assets/hero",
    "logo": "/api/v1/games/hades-portable/assets/logo"
  }
}
```

### 3.4 环境变量与 CLI 配置项

CLI 参数优先级高于环境变量（由 `clap` `env` 特性统一处理）：

| 环境变量 | CLI 参数 | 必填 | 默认值 | 说明 |
| --- | --- | --- | --- | --- |
| `ARCADOCK_REPO_DIR` | `--repo-dir` | 是 | 无 | NAS 游戏仓库根目录（其下包含 `games/`） |
| `ARCADOCK_LISTEN` | `--listen` | 否 | `0.0.0.0:8080` | HTTP 服务监听地址（`host:port`） |
| `ARCADOCK_ADMIN_TOKEN` | `--admin-token` | 否 | 空（禁用 `rescan`） | `POST /api/v1/admin/rescan` 的 Bearer Token；未配置时 `rescan` 接口返回 `503` 并提示未启用管理令牌 |

---

## 4. Web 前端 MVP 功能清单

前端保持轻量、桌面与 Steam Deck 浏览器（1280×800 及常见窄屏）均可流畅操作，编译产物输出至 `web/dist/` 供 `rust-embed` 内嵌。

### 4.1 首页封面墙

- **竖版封面网格**：以 `cover_p`（缺失时显示干净的占位卡片与标题）展示全部已索引游戏，卡片显示标题、版本号与归档体积。
- **按名称搜索**：顶部搜索框，输入后实时过滤（支持本地过滤或调用 `GET /api/v1/games?q=`）。
- **按 `steam.tags` 筛选**：汇总当前索引中的所有标签为可点选筛选 Chip，支持单选/多选与清空。

### 4.2 游戏详情页

- **顶部视觉与基础信息**：优先展示 `hero` 背景图与 `logo`（缺失时平滑降级为纯色背景 + 文本标题），展示版本、压缩包大小、标签与简介。
- **一键下载压缩包**：直链 `/api/v1/games/{id}/package`，调用浏览器原生下载（天然支持断点续传）。
- **手动配置辅助卡片**（面向尚未推出 Phase 2 客户端时的 Steam 手动入库）：
  - 一键复制 `package.sha256`；
  - 一键复制 `launch.exe`（及 `working_dir`）；
  - 一键复制自动拼装好的 Proton `LaunchOptions`（拼装规则：`<KEY=VAL ...> %command% <launch.args>`；若 `steam.proton.launch_options` 非空则直接展示其值，同时展示推荐 `steam.proton.tool`）；
  - 5 类封面图（`cover_p`、`cover_wide`、`hero`、`logo`、`icon`）可用状态一览与逐张一键下载链接。

### 4.3 运维状态区

- 展示最近一次扫描时间、已索引游戏数与当前异常目录数量（来自 `GET /api/v1/health`）。
- **触发 `rescan` 按钮**：点击后允许用户输入/暂存（仅内存或可选 `sessionStorage`，不明文落服务端）Admin Token 并调用 `POST /api/v1/admin/rescan`，展示扫描耗时与刷新后的列表。
- **`scan_errors` 异常目录展示**：当存在解析失败或缺失必要文件的目录时，明确列出目录 `game_id`、路径与错误原因，便于用户直接回 NAS 修正。

---

## 5. 验收标准（DoD）与分阶段拆解

后续每个里程碑均须遵循 `AGENTS.md` 中的工作流：先在 `docs/features/<feature-name>/` 建立 `design.md` 与 `progress.md`，设计确认后再施工。

### 5.1 里程碑拆解

| 里程碑 | 范围 | 验收手段 |
| --- | --- | --- |
| **M1：配置与目录扫描索引** | 实现 `config.rs` 与 `catalog.rs`（CLI/Env 解析、目录扫描、`meta.json` 校验、资产槽位发现、单目录容错、`ETag` 计算） | `cargo test` 覆盖正常目录、缺失字段、损坏 JSON、非法 `id`、路径穿越 `package.filename` 与资产槽位自动发现 |
| **M2：只读 API 与断点续传** | 实现 `routes.rs` 中 `health`、`games`（含 `?q=` 与 `ETag`/`304`）、`games/{id}`、`package`（Range）、`assets/{slot}` | 集成测试验证 `304 Not Modified`、`Range: bytes=0-1023` 返回 `206 Partial Content`、`Content-Range` 正确、非法槽位与越权路径返回 `404` |
| **M3：鉴权 `rescan` 与优雅启动** | 实现 `POST /api/v1/admin/rescan`（Bearer 鉴权、锁外扫描、原子替换）与 `main.rs` 完整启动/退出流程 | 集成测试验证无 Token / 错 Token 返回 `401`、未配置 Token 返回 `503`、新增/损坏游戏目录后触发 `rescan` 索引与 `ETag` 同步更新 |
| **M4：内嵌 Web UI** | 在 `web/` 实现封面墙、搜索与标签筛选、详情页、手动配置辅助卡片、运维状态区，并完成 `web.rs` `rust-embed` 内嵌与 SPA fallback | 前端构建通过；浏览器实测封面墙检索、详情页一键复制与封面下载、`rescan` 刷新与 `scan_errors` 展示 |
| **M5：单二进制发布验收** | 生产构建 `web/dist/` + `cargo build --release`，脱离源码目录独立启动二进制指向测试仓库 | 独立二进制冷启动成功，所有 API 与 Web 页面正常加载，`cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` 全绿 |

### 5.2 初版 MVP 完成定义（DoD）

1. 所有 6 个 HTTP API 契约与错误码符合第 3.3 节约定，且经过自动化测试覆盖。
2. 任意单个游戏 `meta.json` 损坏或缺失归档包时，服务仍可正常启动、展示其余游戏并在 `/api/v1/health` 与 Web 端准确报告错误。
3. 大文件归档下载稳定支持 HTTP Range 断点续传，且下载/资产接口零路径拼接风险。
4. `cargo build --release` 产出的单个可执行文件无需任何外部静态目录即可独立提供 API 与完整 Web UI。
5. `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全部通过。
