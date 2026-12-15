# M3–M5：MVP 剩余阶段统一功能设计文档

> 对应立项规范：[docs/mvp-v1.md](../../mvp-v1.md) · 覆盖里程碑：M3（鉴权 `rescan` 与优雅启动）、M4（内嵌 Web UI）、M5（单二进制发布验收） · 规划分支：`feature/m3-m5-mvp-completion`

---

## 1. 目标与范围边界

### 1.1 目标

在已完成 M1（多库配置与扫描索引）与 M2（只读 API 与实时流式 ZIP64 下载）的基础上，一次性打通 Arcadock MVP v1 的剩余全部能力，交付可独立运行的单二进制 NAS 游戏库服务：

1. **前置工程迁移（职责分离目录对齐）**：按 [docs/positioning.md](../../positioning.md) 第 5 节将现有根目录 Rust 工程迁入 `core/`，并按职责拆分为 `core/src/{config,catalog,distribution,api,embed}`。
2. **M3 后端闭环**：在 `core/src/api.rs` 补齐 `POST /api/v1/admin/rescan` 与 4 个 `/api/v1/admin/games/{id}/*` 人工修正接口，并在 `core/src/main.rs` 完成完整启动、请求日志与优雅退出闭环。
3. **M4 内嵌 Web UI**：在 `web/` 构建轻量 Vue 3 + TypeScript + Fluent Design 单页应用（游戏库切换、封面墙、搜索与标签筛选、沉浸式详情页与侧滑管理面板、运维状态区），并通过 `core/src/embed.rs`（`rust-embed` 指向 `../web/dist`）内嵌至 `core`。
4. **M5 单二进制发布验收**：完成前端生产构建与 `core/` 下 `cargo build --release`，脱离源码目录独立启动单二进制完成端到端全量验收，并补齐面向终端用户的根目录 `README.md` 使用说明。

### 1.2 In-Scope（本次必做）

- **前置迁移：目录结构对齐 `core/` + `web/`**
  - 将根目录 `Cargo.toml`、`Cargo.lock`、`src/` 迁入 `core/`，按职责拆分 `distribution`（流式 ZIP64 打包与资产分发）与 `api`（HTTP 路由、鉴权、ETag 与错误模型），同步调整 `.gitignore` 与相对路径，确保既有 32 个单测/集成测试零回归。
- **M3：管理接口与服务运行闭环**
  - `POST /api/v1/admin/rescan`：Bearer Token 鉴权（未配置返回 `503`、缺失/错误返回 `401`）、并发 rescan 串行化、锁外重载 `arcadock.toml` 并全量扫描、原子替换 `Catalog`。
  - **游戏元数据与素材人工修正接口（全部 Bearer 鉴权，仅读写 `<data_dir>/meta/<item_id>/`）**：
    - `GET /api/v1/admin/games/{id}/executables`：只读自解析游戏目录内的可执行文件相对路径候选；
    - `PUT /api/v1/admin/games/{id}/meta`：校验并原子写入 `meta.json`，热更新单条内存索引与 `ETag`；
    - `PUT /api/v1/admin/games/{id}/assets/{slot}` & `DELETE /api/v1/admin/games/{id}/assets/{slot}`：上传/替换或删除 5 类艺术图并热更新索引。
  - `core/src/main.rs`：`tracing` 初始化、CLI/环境变量/配置文件加载、启动扫描、API 与 Web 路由组装（含 `/api/*` 未命中 JSON `404` 隔离）、`TraceLayer` 请求日志、`Ctrl+C`/`SIGTERM` 优雅退出。
- **M4：静态资源内嵌与 Web 前端**
  - `core/build.rs`（极简 3 行，指向 `../web/dist`）与 `core/src/embed.rs`：`rust-embed` 内嵌 `../web/dist`、MIME 推断、分级缓存头（哈希资源长缓存、`index.html` 不缓存）、SPA fallback 与缺失文件 `404` 处理。
  - `web/` 前端工程（Vue 3 + Vite + TypeScript + vue-router + Fluent Design）：
    - 首页：游戏库切换导航、竖版封面墙（含无封面占位降级）、实时关键词搜索、`steam.tags` 标签筛选；
    - 游戏详情页：艺术图（`hero`/`cover_p`/`logo`/`icon`）自然融入主视图、一键流式 ZIP64 下载、预留 Phase 3「一键安装至 Steam」入口，以及类 Jellyfin 侧滑管理面板（自解析 `.exe` 候选 + 元数据与 Steam 预配置人工修正 + 实时预览 + 5 类封面槽位上传/替换/下载/删除）；
    - 运维状态区：最近扫描时间、按库统计表、触发 `rescan`（Admin Token 输入与可选 `sessionStorage` 暂存）、`scan_errors` 异常列表。
- **M5：单二进制构建与全量验收**
  - 前端类型检查与生产构建 + Rust `fmt`/`clippy`/`test` + `cargo build --release`。
  - 脱离源码目录独立运行单二进制，完成全部 7 个 API、浏览器 UI 交互、流式下载解压、源目录只读零污染与优雅退出的端到端验收。
  - 更新面向终端用户的 `README.md`（仅含简介、部署配置与使用方式，不写入开发文档）。

### 1.3 Out-of-Scope（明确不做）

- 插件化多源刮削（Phase 2）、本地侧载客户端与自动写 Steam VDF（Phase 3）、多用户/权限控制与压缩包归档源（Phase 4）。
- Web 端上传游戏本体或向游戏库源目录写入/修改任何文件（仅允许通过鉴权管理接口修正独立 `<data_dir>/meta/<item_id>/` 下的元数据与封面）。
- 引入数据库、SSR 框架、Pinia/Vuex 等重型前端状态库或第三方重型 UI 组件库。

### 1.4 依赖边界

- **Rust 端（`core/Cargo.toml`）**：
  - 无需新增任何第三方运行期或测试期 crate（`axum`、`clap`、`rust-embed`、`mime_guess`、`tokio`、`tower-http`、`tracing`、`tracing-subscriber` 等均已就位）。
  - 仅在 `tokio` 的 `features` 中已包含 `macros`、`rt-multi-thread`、`signal`，满足异步入口与优雅退出；`tokio::sync::Mutex` 已由 `tokio` 提供。
- **Web 端（`web/package.json`）**：
  - 运行依赖仅包含 `vue`、`vue-router`；
  - 开发依赖仅包含 `vite`、`@vitejs/plugin-vue`、`typescript`、`vue-tsc`；
  - 样式采用纯原生 CSS 变量实现 Fluent Design，不引入 Tailwind / UI 组件库以控制包体积与维护成本。

### 1.5 既有 Rust 工程迁入 `core/` 迁移方案

当前 `main` 分支已有 M1–M2 的 Rust 源码（根目录 `Cargo.toml`、`Cargo.lock`、`src/`）。施工阶段 1 将先完成无业务变更的结构迁移并验证全量测试通过，具体映射如下：

| 原路径 | 目标路径 | 迁移与拆分说明 |
| --- | --- | --- |
| `Cargo.toml`、`Cargo.lock` | `core/Cargo.toml`、`core/Cargo.lock` | 原样迁入；`rust-toolchain.toml` 保留在仓库根目录，供根目录与 `core/` 共用 |
| `src/main.rs` | `core/src/main.rs` | 声明 `mod api; mod catalog; mod config; mod distribution; mod embed;` |
| `src/config.rs` | `core/src/config.rs` | 原样迁入，保持现有配置逻辑与单测不变 |
| `src/catalog.rs` | `core/src/catalog.rs` | 原样迁入，后续阶段补充单条元数据/资产热更新函数 |
| `src/routes.rs` | `core/src/distribution.rs` + `core/src/api.rs` | 按职责拆离：`distribution.rs` 承载实时流式无压缩 ZIP64 打包器、符号链接防逃逸遍历、`Content-Disposition` 编码、资产 `ServeFile` 分发与可执行文件候选只读扫描；`api.rs` 承载 `AppState`、`/api/v1/*` 路由、鉴权、`ETag`/`304` 与统一错误模型 |
| （新增） | `core/build.rs`、`core/src/embed.rs` | 内嵌路径统一使用相对 `core/` 的 `../web/dist` |
| `.gitignore` | `.gitignore` | 将 `/target/` 调整为 `target/`，覆盖 `core/target/` 构建目录 |

- **测试夹具路径核查**：现有 M1–M2 全部测试均基于 `tempfile::tempdir()` 动态构建隔离夹具，不依赖仓库相对路径；迁移后在 `core/` 执行 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 即可验证 32/32 零回归。

---

## 2. M3 设计：鉴权 `rescan`、管理修正与服务启动闭环

### 2.1 `AppState` 扩展与锁纪律（`core/src/api.rs`）

在 M2 的 `AppState` 基础上扩展配置句柄与 `rescan` 串行互斥锁：

```rust
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub catalog: Arc<RwLock<Catalog>>,
    pub rescan_lock: Arc<tokio::sync::Mutex<()>>,
}
```

- **双锁职责分离**：
  - `rescan_lock`（异步 `Mutex`）：仅在 `POST /api/v1/admin/rescan` 期间持有，用于串行化并发管理请求，防止同时触发两次磁盘扫描造成 I/O 抖动或旧快照覆盖新快照；**所有只读接口与流式下载均不获取此锁**。
  - `catalog`（`std::sync::RwLock`）：只读接口仅做微秒级内存读取；`rescan` 在锁外完成配置重载与全量扫描后，仅在最后一步短暂获取写锁执行 `*guard = new_catalog` 原子替换，**严禁跨 `.await` 持锁**。
- 提供便捷构造器 `AppState::new(config: Arc<AppConfig>, catalog: Catalog) -> Self`，保持调用方与测试代码简洁。

### 2.2 `POST /api/v1/admin/rescan` 契约与鉴权

1. **鉴权逻辑**：
   - 检查 `state.config.admin_token`：
     - 为 `None`（未配置或全空白）→ 返回 `503 Service Unavailable`，JSON 错误码 `ADMIN_DISABLED`（`"admin rescan is disabled"`）。
   - 读取请求头 `Authorization`：
     - 缺失、非合法 UTF-8、非 `Bearer <token>` 格式（scheme 支持大小写不敏感匹配 `bearer` + 至少一个空格，且 `<token>` 去除首尾空白后非空）→ 返回 `401 Unauthorized`，错误码 `UNAUTHORIZED`，附加响应头 `WWW-Authenticate: Bearer realm="arcadock"`。
     - 与配置的 `admin_token` 做**恒定时间字节比对**（避免提前短路带来的时序泄漏），不匹配同样返回 `401 Unauthorized` 与 `WWW-Authenticate` 头。
2. **锁外重载与原子替换**：
   - 获取 `let _guard = state.rescan_lock.lock().await;`。
   - 克隆 `config = Arc::clone(&state.config)`，在 `tokio::task::spawn_blocking` 中执行：
     1. `let libraries = config.reload_libraries()?;`
        - 若配置文件被删除、无读权限或 TOML 语法/库校验失败：**保留当前内存中的旧 `Catalog` 不被破坏**，记录 `tracing::warn!`，返回 `500 Internal Server Error`，错误码 `CONFIG_RELOAD_FAILED` 并附带可读错误描述（不泄露敏感 token）。
     2. `let new_catalog = catalog::scan(&libraries, &config.data_dir);`
   - 回到异步上下文后，短暂获取写锁替换内存索引，同时提取响应摘要字段并立即释放写锁。
3. **成功响应（`200 OK`）**：

```json
{
  "library_count": 2,
  "game_count": 42,
  "scanned_at": "2026-12-16T01:00:00Z",
  "duration_ms": 18,
  "etag": "\"catalog-42-9f8e7d6c5b4a3210\"",
  "scan_errors": []
}
```

### 2.3 游戏元数据与艺术图人工修正接口（`/api/v1/admin/games/{id}/*`）

为支撑管理侧滑面板的「自解析 + 人工修正 + 实时预览」能力，在 `core/src/api.rs` 新增 4 个管理接口（全部复用与 `rescan` 相同的 Bearer Token 恒定时间鉴权与 `503`/`401` 语义，并受 `rescan_lock` 串行保护，避免与全量 `rescan` 并发写冲突）：

| 方法与路径 | 关键行为与约束 |
| --- | --- |
| `GET /api/v1/admin/games/{id}/executables` | 基于内存索引 `root_path` 只读遍历常规文件（跳过符号链接防逃逸），按目录深度优先 + 字典序返回最多 100 条可执行文件相对路径候选（扩展名 `.exe` / `.bat` / `.cmd` / `.sh`，大小写不敏感），并附带自动推导的 `working_dir`（父目录），供前端 `launch.exe` 下拉选择与人工修正。游戏不存在返回 `404`。 |
| `PUT /api/v1/admin/games/{id}/meta` | 接收 JSON 元数据载荷（`title`、`sort_title`、`version`、`summary`、`launch`、`steam`、`external_ids`），强制写入 `schema_version: 1`；校验 `launch.exe` 与 `launch.working_dir` 禁止绝对路径或 `..` 路径段（非法返回 `400 INVALID_META`）；先写入 `<data_dir>/meta/<item_id>/meta.json.tmp` 再 `fs::rename` 原子替换 `meta.json`；最后调用 `catalog::reload_game_meta` 热更新内存中该游戏条目、清理该 `item_id` 旧 `scan_errors` 并重算 `etag`，返回 `200 OK` 与最新游戏详情 JSON。 |
| `PUT /api/v1/admin/games/{id}/assets/{slot}` | 校验 `{slot}` 属于 5 类固定槽位（非法返回 `404`）；直接读取原始图片二进制请求体（限制大小 `<= 10 MiB`，超限返回 `413 PAYLOAD_TOO_LARGE`）；通过文件头魔数校验仅接受 PNG / JPEG / WebP（非法格式返回 `400 INVALID_IMAGE`）；原子写入 `<data_dir>/meta/<item_id>/assets/<slot>.<ext>` 并移除同槽位其他扩展名旧文件；热更新内存 `game.assets` 与 `etag`，返回 `200 OK` 与最新 `assets` URL 映射。 |
| `DELETE /api/v1/admin/games/{id}/assets/{slot}` | 校验 `{slot}` 与游戏存在性；删除 `<data_dir>/meta/<item_id>/assets/` 下对应槽位文件（已不存在时幂等成功）；热更新内存 `game.assets` 与 `etag`，返回 `200 OK` 与最新 `assets` URL 映射。 |

> **核心安全底线**：所有写入目录均由服务端根据内存索引中已验证的 `game.id` 拼接 `config.data_dir.join("meta").join(&game.id)`，绝不信任 URL 路径；游戏源目录 `root_path` 全程保持 100% 只读零污染。

### 2.4 错误码扩展（`ApiError`）

在 M2 已有 `404` / `400` / `500` 的基础上，补齐管理接口所需错误分支：

| HTTP 状态码 | `error.code` | 额外响应头 | 触发场景 |
| --- | --- | --- | --- |
| `400 Bad Request` | `INVALID_META` / `INVALID_IMAGE` | 无 | `launch.exe`/`working_dir` 含非法路径穿越，或上传图片非合法 PNG/JPEG/WebP |
| `401 Unauthorized` | `UNAUTHORIZED` | `WWW-Authenticate: Bearer realm="arcadock"` | 缺失或无效的 Bearer Token |
| `413 Payload Too Large` | `PAYLOAD_TOO_LARGE` | 无 | 上传封面单张超过 `10 MiB` 上限 |
| `503 Service Unavailable` | `ADMIN_DISABLED` | 无 | 服务端未配置 `admin_token` |
| `500 Internal Server Error` | `CONFIG_RELOAD_FAILED` | 无 | `rescan` 时重载 `arcadock.toml` 失败（旧索引保持不变） |

### 2.5 `core/src/main.rs` 启动、路由组装与优雅退出

1. **日志初始化**：
   - 使用 `tracing_subscriber::fmt` + `EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("arcadock=info,tower_http=info"))`。
2. **配置加载与初始扫描**：
   - `CliArgs::parse()` → `config::load_from_cli(cli)`；失败时打印清晰错误到 `stderr` 并以 `ExitCode::FAILURE` 退出。
   - 同步执行 `catalog::scan(&config.libraries, &config.data_dir)` 完成冷启动扫描，输出结构化启动日志：
     - `listen` 地址、`data_dir`、配置模式（文件/单目录）、`library_count`、`game_count`、`duration_ms`、`scan_errors.len()`、`admin_rescan_enabled: config.admin_token.is_some()`。
     - **安全要求**：任何日志输出均严禁打印 `admin_token` 明文。
3. **总路由组装（抽取 `build_app(state: AppState) -> Router` 便于集成测试）**：
   - 挂载 `api::api_router(state)`；
   - 对 `/api` 及 `/api/{*rest}` 兜底返回统一 JSON `404 NOT_FOUND`，确保未知 API 路径**绝不回退到前端 `index.html`**；
   - 其余路径回退交由 `embed::web_router()` 处理；
   - 顶层挂载 `tower_http::trace::TraceLayer::new_for_http()` 记录 HTTP 请求摘要。
4. **TCP 监听与优雅退出**：
   - `tokio::net::TcpListener::bind(config.listen).await` 绑定监听端口；
   - `axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await`；
   - `shutdown_signal()`：监听 `tokio::signal::ctrl_c()`，在 `#[cfg(unix)]` 下同时 `tokio::select!` 监听 `SIGTERM`，收到信号后记录 `tracing::info!("shutting down...")` 并优雅排空在途请求。

---

## 3. M4 设计：静态资源内嵌（`core/src/embed.rs`）与 Web 前端（`web/`）

### 3.1 `core/build.rs` 与 `core/src/embed.rs` 静态资源内嵌

1. **构建期目录兜底（`core/build.rs`）**：
   - `.gitignore` 忽略 `web/dist/`，避免把编译产物提交进 Git。
   - 新增极简 `core/build.rs`（不引入任何构建依赖，相对 `core/` 指向 `../web/dist`）：
     ```rust
     fn main() {
         let _ = std::fs::create_dir_all("../web/dist");
         println!("cargo:rerun-if-changed=../web/dist");
     }
     ```
   - 效果：全新克隆仓库后直接在 `core/` 执行 `cargo test` 不会因缺少 `../web/dist` 而编译失败；生产构建 `web/dist/` 更新后再次 `cargo build --release` 自动触发重新内嵌。

2. **静态资源服务与 SPA Fallback（`core/src/embed.rs`）**：
   - 定义 `#[derive(RustEmbed)] #[folder = "../web/dist"] struct WebAssets;`。
   - 提供 `pub fn web_router() -> Router`（作为非 `/api/*` 路径的回退路由），仅处理 `GET` 与 `HEAD` 请求：
     - 规范化请求路径（去掉前导 `/`；根路径 `/` 映射为 `index.html`；拒绝包含 `..` 的路径段）。
     - **命中内嵌文件**：
       - 使用 `mime_guess::from_path(path).first_or_octet_stream()` 设置 `Content-Type`（HTML/JS/CSS/JSON 文本类型由 `mime_guess` 提供标准 MIME，`index.html` 显式带 `text/html; charset=utf-8`）；
       - 缓存策略：
         - `assets/*`（Vite 带内容哈希的产物）→ `Cache-Control: public, max-age=31536000, immutable`；
         - `index.html` 及其他无哈希文件 → `Cache-Control: no-cache`。
     - **未命中内嵌文件**：
       - 若路径末段包含 `.`（即明显请求静态文件如 `.js` / `.css` / `.png` / `.ico`）→ 返回 `404 Not Found`；
       - 否则视为前端 SPA 路由（如 `/games/<id>`、`/ops`）→ 返回内嵌的 `index.html`（`200 OK`、`Cache-Control: no-cache`）；
       - 若 `index.html` 也不存在（仅纯后端开发尚未构建前端）→ 返回 `503 Service Unavailable`，正文提示用户先执行前端构建。

### 3.2 Web 前端工程结构与技术约束（`web/`）

- **技术栈**：Vue 3（Composition API + `<script setup lang="ts">`）+ Vite + TypeScript + `vue-router`（History 模式，与后端 SPA fallback 配合）。
- **包管理器与脚本**（`web/package.json`）：
  - `pnpm dev`：启动 Vite 开发服务器，将 `/api` 代理至 `VITE_API_TARGET`（默认 `http://127.0.0.1:8080`）；
  - `pnpm run typecheck`：执行 `vue-tsc --noEmit`；
  - `pnpm run build`：执行 `vite build`，产物输出至 `web/dist/`（`emptyOutDir: true`）。
- **扁平目录结构**：

```text
web/
├── index.html
├── package.json
├── pnpm-lock.yaml
├── tsconfig.json
├── vite.config.ts
└── src/
    ├── main.ts                 # 应用入口
    ├── App.vue                 # 根组件（AppShell + RouterView + ToastHost）
    ├── router.ts               # 路由定义：/、/games/:id、/ops
    ├── api.ts                  # 7 个 /api/v1/* 接口的强类型封装与统一错误处理
    ├── state/
    │   └── catalog.ts          # 轻量响应式 composable（缓存 libraries/health 并在 rescan 后刷新）
    ├── utils/
    │   ├── format.ts           # 文件体积（B/KB/MB/GB）、时间、数量格式化
    │   └── steam.ts            # Proton LaunchOptions 拼装、剪贴板复制（含非 HTTPS 降级）
    ├── styles/
    │   └── fluent.css          # Fluent Design 2 视觉 Token、深/浅色主题与基础组件样式
    ├── components/
    │   ├── AppShell.vue        # Fluent 导航栏（游戏库列表 + 运维入口 + 主题切换）
    │   ├── GameCard.vue        # 竖版 2:3 封面卡片与无封面占位图
    │   ├── GameManageDrawer.vue # 类 Jellyfin「元数据与素材管理」侧滑面板
    │   └── ToastHost.vue       # 轻量操作反馈 Toast
    └── views/
        ├── LibraryView.vue     # 首页：按库切换 + 搜索框 + steam.tags Chip 筛选 + 封面墙
        ├── GameDetailView.vue  # 详情页：艺术图自然融入主视图 + 下载/安装入口 + 侧滑管理面板
        └── OpsView.vue         # 运维页：库统计 + Admin Token 触发 rescan + scan_errors 展示
```

### 3.3 Fluent Design 视觉与响应式规范

- **主题与层次**：
  - 默认深色 Mica（云母）基底（`#1c1d21` 主背景、`#25272d` 卡片表面、`rgba(37, 39, 45, 0.78)` + `backdrop-filter: blur(18px)` 亚克力导航/浮层、`rgba(255, 255, 255, 0.08)` 1px 描边），并支持一键切换浅色主题（遵循 `prefers-color-scheme` 初始偏好）。
  - 强调色采用克制的 Fluent 蓝（`#4cc2ff` 深色 / `#0067c0` 浅色），错误/警告状态采用标准语义色。
  - 圆角统一 `8px`（卡片/按钮）与 `12px`（主容器），支持清晰的键盘 `:focus-visible` 焦点环（兼顾键鼠与 Steam Deck 手柄/桌面导航）。
- **视口适配**：
  - **桌面宽屏（≥ 1024px，含 Steam Deck 1280×800）**：左侧固定 `240px` 导航栏 + 右侧自适应封面网格（`repeat(auto-fill, minmax(176px, 1fr))`）。
  - **窄屏/移动端（< 1024px）**：左侧栏收起为顶部紧凑导航与水平滚动库切换条，保障单手/小屏完整可用。

### 3.4 Web UX 线框示意图

#### 图 1：首页 — 游戏库与封面墙（桌面端 / Steam Deck 1280×800）

```text
+-----------------------------------------------------------------------------------+
| [侧边导航 240px · 亚克力] | [主内容区 · 自适应滚动]                                  |
|                           |                                                       |
|  Arcadock                 |  PC 游戏 (35)          [ 🔍 搜索标题 / 文件夹 / 标签 × ] |
|  自托管游戏库              |-------------------------------------------------------|
|                           |  标签: [全部] [Roguelike] [Action] [Deck Verified] ... |
|  游戏库                    |-------------------------------------------------------|
|  > 全部游戏          42   |  +------------+  +------------+  +------------+       |
|  * PC 游戏           35 ! |  |            |  |            |  |   [占位]   |       |
|    独立游戏           7   |  |  cover_p   |  |  cover_p   |  |     黑     |       |
|                           |  |   (2:3)    |  |   (2:3)    |  |  未补元数据 |       |
|                           |  +------------+  +------------+  +------------+       |
|                           |  | Hades      |  | Celeste    |  | 黑神话：悟 |       |
|                           |  | v1.38290   |  | v1.4.0.0   |  | 空 (v1.0.9)|       |
|                           |  | 11.0 GB    |  | 1.2 GB     |  | 128.4 GB   |       |
|                           |  +------------+  +------------+  +------------+       |
|                           |                                                       |
|---------------------------|  (「全部游戏」视图下，每张卡片额外展示所属库徽标)       |
|  ⚙ 运维状态         [1]   |                                                       |
|  ◐ 深色 / 浅色切换         |                                                       |
+-----------------------------------------------------------------------------------+
```

> **窄屏适配（< 1024px）**：左侧导航收起为顶部栏（Logo + 运维入口 + 主题切换），下方为可横向滚动的库切换胶囊条 `[全部 42] [PC 游戏 35 !] [独立游戏 7]`，封面网格自动收敛为 2 列。

#### 图 2：游戏详情页（`/games/:id`）— 沉浸式主视图与管理面板

```text
+-----------------------------------------------------------------------------------+
|  [ ← 返回游戏库 ]                                                                  |
|===================================================================================|
|  [ Hero 氛围背景图 (assets.hero) + 底部柔和羽化过渡至云母底色；缺失时渐变降级 ]       |
|                                                                                   |
|   +------------+   [ Logo 透明图 (assets.logo) 或大号标题：Hades ]                  |
|   |            |   [icon] PC 游戏 · v1.38290 · 11.0 GB · 1,842 个文件              |
|   |  cover_p   |   标签: [Roguelike] [Action] [Deck Verified]                     |
|   |   (2:3)    |                                                                  |
|   |  自然悬浮   |   [ ⬇ 下载游戏 (ZIP) ]  [ 🎮 一键安装至 Steam ]        [ ⋯ 管理 ] |
|   +------------+    └─ 实时流式打包       └─ Phase 3 客户端自动安装+入库   └─ 抽屉  |
|===================================================================================|
|  关于此游戏                                                                        |
|  Roguelike 动作地牢探索游戏（免安装版）。                                           |
|  （未填写简介时自然隐藏，保持画面干净；源目录名：Hades）                              |
+-----------------------------------------------------------------------------------+
```

> **设计原则**：
> 1. **艺术图自然融入**：`hero` 作为宽幅氛围背景、`cover_p` 作为左侧视觉锚点悬浮卡、`logo` 替代主标题、`icon` 作为库/标题微标；详情页主视图不堆砌表单或 5 格素材墙。
> 2. **面向核心层的一键安装预留**：`[ 🎮 一键安装至 Steam ]` 与 `[ ⬇ 下载游戏 (ZIP) ]` 同级呈现，代表后续 Phase 3 由核心层/本地客户端直接完成「下载 → 解压安装 → 自动写入 Steam 快捷方式与启动项 → 自动配置艺术图封面」的无缝主链路；MVP 阶段点击后仅给出轻量提示（不弹繁琐手动配置窗），同时提供直达 `[ ⋯ 管理 ]` 面板的快捷入口。

**独立管理侧滑面板（类 Jellyfin，点击 `[ ⋯ 管理 ]` 打开 `GameManageDrawer.vue`）**

```text
+------------------------------------------------------+
|  预配置与素材管理 — Hades                       [ × ]|
|------------------------------------------------------|
|  Admin Token: [ •••••••• ] (复用会话态，保存/上传需鉴权)|
|------------------------------------------------------|
|  1. 基础信息 (自动解析回退文件夹名，可人工修正)        |
|  item_id: a3f9c102e4b8d701                     [复制] |
|  标题 (title):       [ Hades                       ] |
|  版本 (version):     [ 1.38290                     ] |
|  标签 (steam.tags):  [ Roguelike, Action, Deck ... ] |
|  简介 (summary):     [ Roguelike 动作地牢探索游戏... ] |
|------------------------------------------------------|
|  2. 启动项与 Steam 预配置 (自解析候选 + 人工修正)      |
|  自动发现可执行文件:  [ ▾ x64/Hades.exe (推荐)     ]  |
|  launch.exe:         [ x64/Hades.exe        ] [复制] |
|  working_dir:        [ x64                  ] [复制] |
|  launch.args:        [ /UseSwapEffectDiscard=true  ] |
|  Proton 工具:        [ proton_experimental  ] [复制] |
|  Proton 环境变量:    [ PROTON_ENABLE_NVAPI ]=[ 0 ] [×]|
|                      [ + 添加环境变量 ]               |
|  自定义 LaunchOpts:  [ (留空则按上方参数自动拼装)   ] |
|  实时预览 LaunchOptions:                       [复制] |
|  +--------------------------------------------------+ |
|  | PROTON_ENABLE_NVAPI=0 %command%                  | |
|  | /UseSwapEffectDiscard=true                       | |
|  +--------------------------------------------------+ |
|                             [ 重置修改 ] [ 保存配置 ] |
|------------------------------------------------------|
|  3. 5 类艺术图槽位管理与预览 (Steam Grid 规范)        |
|  [cover_p 600×900]     [缩略图] [上传替换] [下载] [删]|
|  [cover_wide 920×430]  未提供   [上传]                |
|  [hero 1920×620]       [缩略图] [上传替换] [下载] [删]|
|  [logo]                [缩略图] [上传替换] [下载] [删]|
|  [icon]                未提供   [上传]                |
+------------------------------------------------------+
```

#### 图 3：运维状态页（`/ops`）

```text
+-----------------------------------------------------------------------------------+
|  运维状态与索引管理                                                                |
|-----------------------------------------------------------------------------------|
|  +---------------+  +---------------+  +---------------+  +--------------------+  |
|  | 服务状态: 正常 |  | 游戏库数: 2   |  | 总游戏数: 42  |  | 扫描异常: 1        |  |
|  +---------------+  +---------------+  +---------------+  +--------------------+  |
|  最近扫描: 2026-12-16 01:00:00 (2026-12-16T01:00:00Z)                             |
|-----------------------------------------------------------------------------------|
|  [左栏 · 游戏库统计表]                 |  [右栏 · 重新扫描游戏库 (rescan)]          |
|  库名称     ID       源目录 游戏 异常  |  Admin Token                              |
|  ------------------------------------ |  [ •••••••••••••••• ]                     |
|  PC 游戏    pc-main    2     35   1   |  [✓] 仅在本次浏览器会话暂存 (sessionStorage)|
|  独立游戏   indie      1      7   0   |                                           |
|  (点击库行可直达对应游戏库视图)         |  [ ↻ 立即重新扫描 ]                        |
|                                       |  > 扫描完成：耗时 18 ms，共 42 款游戏      |
|-----------------------------------------------------------------------------------|
|  扫描异常列表 (scan_errors · 共 1 条)                                              |
|  +-----------------------------------------------------------------------------+  |
|  | [pc-main]  item: a3f9c102e4b8d701                                           |  |
|  | 路径: data/meta/a3f9c102e4b8d701/meta.json                                  |  |
|  | 原因: invalid JSON at line 4 column 12                                      |  |
|  +-----------------------------------------------------------------------------+  |
+-----------------------------------------------------------------------------------+
```

### 3.5 Web UX 交互流程图

#### 图 4：站点页面导航结构

```mermaid
flowchart LR
    Home["首页 · 游戏库与封面墙 /"]
    Detail["游戏详情页 /games/:id"]
    Drawer["侧滑面板 · 预配置与素材管理"]
    Ops["运维状态页 /ops"]

    Home <-->|"点击游戏卡片 / 返回"| Detail
    Detail <-->|"点击 ⋯ 管理 / 关闭"| Drawer
    Home <-->|"侧边栏运维入口 / 点击库行"| Ops
```

#### 图 5：玩家核心路径（找游戏 → 获取）

```mermaid
flowchart TD
    subgraph S1["1. 首页：浏览与检索"]
        direction TB
        Lib["选择游戏库（默认全部游戏）"] --> Filter["按关键词搜索 / 点选标签 Chip"]
        Filter --> HasMatch{"是否有匹配结果"}
        HasMatch -- "有" --> Grid["展示 2:3 竖版封面墙"]
        HasMatch -- "无" --> Empty["空态提示 + 一键清空筛选"]
        Empty -.-> Filter
    end

    subgraph S2["2. 详情页：沉浸展示与获取"]
        direction TB
        Hero["艺术图自然融入（Hero / 封面 / Logo / 图标）+ 简介"]
        Hero --> Act1["点击「下载游戏 (ZIP)」"] --> Zip["触发浏览器流式打包下载"]
        Hero --> Act2["点击「一键安装至 Steam」"] --> Hint["轻提示：Phase 3 客户端支持（可直达管理面板）"]
    end

    Grid -->|"点击封面卡片"| Hero
```

#### 图 6：管理员维护路径（单游戏预配置修正 & 全局重扫）

```mermaid
flowchart TD
    subgraph M1["A. 单游戏预配置与素材管理（详情页 ⋯ 侧滑面板）"]
        direction TB
        Open["打开管理面板（无 Token 也可只读预览与复制）"] --> Auth["输入 / 复用 Admin Token 解锁编辑"]
        Auth --> EditMeta["拉取自解析 .exe 候选 + 人工修正元信息与 Proton 参数"]
        Auth --> EditAsset["上传 / 替换 / 删除 5 类艺术图"]
        EditMeta --> Save["点击保存（写入 data/meta）"]
        EditAsset --> HotReload
        Save --> HotReload["即时热更新详情页视觉与全局索引 + Toast 提示"]
    end

    subgraph M2["B. 全局索引重建（/ops 运维状态页）"]
        direction TB
        ViewOps["查看健康概览、各库统计与 scan_errors"] --> Trigger["输入 Admin Token 点击「重新扫描」"]
        Trigger --> Res{"扫描结果"}
        Res -- "成功 200" --> Done["刷新全局统计与异常列表，展示耗时"]
        Res -- "失败 401 / 503 / 500" --> Err["按状态码提示原因（旧索引保持不变）"]
    end
```

### 3.6 核心页面功能与交互细节

#### A. 首页：游戏库与封面墙（`/`，支持查询参数 `?library=<id>`）

- **游戏库切换**：
  - 左侧导航展示「全部游戏（总数）」及每个已配置游戏库（名称 + `game_count`；当 `error_count > 0` 时展示轻量橙色提示点）。
  - 切换游戏库时同步更新 URL 查询参数 `?library=<id>`，请求 `GET /api/v1/games`（按库或全量），浏览器前进/后退状态一致。
- **搜索与标签筛选**：
  - 顶部搜索框支持实时过滤（匹配 `title`、`folder_name`、`tags`，大小写不敏感；前端基于当前库列表即时过滤以获得零延迟体验，并支持清空按钮）。
  - 标签筛选区：自动聚合当前视图游戏列表中的全部 `tags`（按出现频次降序 + 字典序去重）渲染为 Fluent Filter Chip；支持点击切换筛选、支持「全部 / 清除筛选」重置。
- **竖版封面网格（`GameCard.vue`）**：
  - 2:3 竖版比例优先展示 `assets.cover_p`（`loading="lazy"`，图片加载失败自动回退占位卡片）。
  - 占位卡片展示柔和渐变背景、标题首字符徽记与清晰标题/文件夹名，并标识「未补齐元数据」（当 `!has_metadata`）。
  - 卡片信息区展示：标题（超长两行截断）、版本号（若有）、总体积（如 `11.0 GB`），在「全部游戏」视图下显示所属库名称徽标。

#### B. 游戏详情页（`/games/:id`）

- **沉浸式主视图（艺术图自然融入）**：
  - **视觉构图**：`assets.hero` 作为宽幅氛围背景并叠加底部羽化渐变（缺失时平滑降级为低饱和渐变底）；`assets.cover_p` 以 2:3 竖版圆角悬浮卡片形式作为左侧视觉锚点（缺失时显示干净占位卡片）；`assets.logo` 自然替代右侧主标题文本（图片加载失败自动降级为大号标题）；`assets.icon` 若存在则作为库/元信息行的精致微标自然融入。
  - **精简信息呈现**：顶部提供「返回游戏库」按钮；标题下方仅展示所属游戏库、版本号、总大小与文件数、标签，主内容区聚焦展示 `summary` 简介与原始文件夹名，**不在主视图堆砌配置表单或 5 格素材墙**。
- **核心操作栏**：
  1. **主操作 — `下载游戏 (ZIP)`**：使用 `<a :href="game.download_url" download>` 一键触发服务端实时流式无压缩 ZIP64 打包下载。
  2. **同级预留主操作 — `一键安装至 Steam`**：与下载按钮同级占位，承接 Phase 3 本地客户端/核心层能力（自动完成下载、解压安装、写入 Steam 快捷方式与启动参数并配置封面）；MVP 阶段点击后仅弹出轻提示（说明需配套后续本地客户端，可快捷跳转打开右侧「管理」面板查看当前手动参数），**不弹出繁琐的手动配置向导窗**。
  3. **次级管理入口 — `⋯ 管理`（`GameManageDrawer.vue`，类 Jellyfin 预配置与素材管理面板）**：点击从右侧滑出独立管理面板，在“自解析”基础上提供完整的人工修正与实时预览能力（复用会话态 Admin Token）：
     - **基础元信息修正**：展示 `item_id`（可复制）与 `<data_dir>/meta/<item_id>/` 目录路径；支持直接编辑 `title`（留空自动回退文件夹名）、`sort_title`、`version`、`steam.tags` 与 `summary`。
     - **启动项与 Steam 预配置（自解析候选 + 人工修正 + 实时预览）**：
       - 已提供 Admin Token 时自动调用 `GET /api/v1/admin/games/{id}/executables` 拉取游戏目录内的可执行文件候选列表，支持一键下拉选定 `launch.exe` 并自动填充对应 `launch.working_dir`；
       - 支持人工修正 `launch.exe`、`launch.working_dir`、`launch.args`、`steam.proton.tool`、`steam.proton.env` 键值表与自定义 `steam.proton.launch_options`；
       - 实时渲染并可一键复制自动拼装后的 `LaunchOptions`（规则同 `docs/mvp-v1.md` 第 4.2 节：自定义 `launch_options` 非空优先，否则按序拼装 `env` + `%command%` + `launch.args`）；
       - 点击「保存配置」调用 `PUT /api/v1/admin/games/{id}/meta` 原子写入 `data/meta/<item_id>/meta.json` 并即时刷新详情页与全局索引。
     - **5 类艺术图槽位管理（预览 + 上传/替换 + 下载 + 删除）**：
       - 集中列出 `cover_p`（600×900）、`cover_wide`（920×430）、`hero`（1920×620）、`logo`、`icon` 的规范尺寸、当前预览缩略图；
       - 支持本地选图直接调用 `PUT /api/v1/admin/games/{id}/assets/{slot}` 上传/替换（上传后立即刷新主视图 Hero/Cover/Logo/Icon 呈现，带缓存破坏时间戳），并支持单张下载与 `DELETE` 移除。
- **剪贴板兼容**：优先使用 `navigator.clipboard.writeText`，在局域网非 HTTPS 环境下（如 `http://192.168.x.x:8080`）自动降级为临时 `<textarea>` + `document.execCommand('copy')`，确保 NAS 局域网 HTTP 访问时一键复制始终可用。

#### C. 运维状态区（`/ops`）

- **健康概览**：展示服务状态（正常/含异常）、总游戏库数、总游戏数、上次扫描时间（同时提供本地化格式与 RFC 3339 原文）、当前异常总数。
- **游戏库统计表**：按配置顺序展示各游戏库的 `name`、`id`、`path_count`、`game_count`、`error_count`，支持点击直接跳转到对应库视图。
- **触发 `rescan` 卡片**：
  - 密码输入框输入 Admin Token，提供「本次浏览器会话暂存（`sessionStorage`）」复选框（默认勾选或可选，绝不写入 `localStorage`）；
  - 点击「重新扫描游戏库」调用 `POST /api/v1/admin/rescan`，请求期间按钮置灰防重复点击；
  - 成功后刷新全局 `libraries` 与 `health` 状态，并展示扫描结果（耗时 `duration_ms`、游戏数、异常数）；
  - 失败时按错误码给出明确中文反馈：`503` 提示服务端未配置 `ARCADOCK_ADMIN_TOKEN`，`401` 提示 Token 错误，`500` 展示具体配置重载错误信息。
- **`scan_errors` 异常列表**：
  - 每条异常展示 `library_id` 徽标、可选 `item_id`、出错 `path` 与 `reason`；
  - 当列表为空时展示干净的“所有游戏库与元数据均扫描正常”状态提示。

---

## 4. M5 设计：单二进制构建、端到端验收与用户文档

### 4.1 构建流水线

1. **前端检查与生产构建**：
   ```bash
   cd web
   pnpm install --frozen-lockfile   # 首次生成 lockfile 后固化
   pnpm run typecheck
   pnpm run build
   ```
   确认 `web/dist/index.html` 与 `web/dist/assets/*` 已生成。
2. **Rust 质量门禁与 Release 单二进制构建（`core/`）**：
   ```bash
   cd core
   cargo fmt --all -- --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   cargo build --release
   ```
   确认产出 `core/target/release/arcadock.exe`（Windows）单文件可执行程序。

### 4.2 脱离源码目录的独立二进制冷启动验收

在临时目录构造完全独立的运行环境（不依赖仓库内任何源码或 `web/dist/`）：

- **验收夹具**：
  - 复制 `core/target/release/arcadock.exe` 至临时目录；
  - 编写 `arcadock.toml`：配置 2 个游戏库（`pc-main` 绑定 2 个目录源，其中 1 个为刻意不存在的离线目录；`indie` 绑定 1 个目录源）；
  - 放置至少 3 个测试游戏目录：
    1. 有完整 `meta.json` + 封面素材的嵌套目录游戏；
    2. 无 `meta.json` 的中文名游戏目录（验证降级展示与 UTF-8 流式下载名）；
    3. 对应损坏 `meta.json` 的游戏目录（验证容错降级与 `scan_errors` 上报）；
  - 设置 `ARCADOCK_ADMIN_TOKEN` 启动服务。
- **验收步骤**：
  1. 浏览器访问首页、切换库、搜索、标签筛选、进入详情页刷新（验证 SPA fallback）、打开 `⋯ 管理` 面板复制 `LaunchOptions`、点击流式下载并解压核对文件内容逐字节一致；
  2. 访问 `/ops` 运维页核对库统计与 `scan_errors`；先用错误 Token 验证 `401`，再向磁盘新增一个游戏目录并用正确 Token 触发 `rescan`，确认新游戏立即可见且 `ETag` 更新；
  3. 核对游戏源目录在全流程结束后未产生任何新增或修改文件（只读零污染）；
  4. 发送 `Ctrl+C` 确认服务优雅退出。

### 4.3 面向终端用户的 `README.md` 更新

严格遵循 `AGENTS.md` 规范，根目录 `README.md` 仅面向终端用户，包含：
- 项目简介与核心特性；
- 快速开始（单目录快捷启动 & `arcadock.toml` 多库配置启动）；
- 配置项与 CLI/环境变量说明表；
- `<data_dir>/meta/<item_id>/` 元数据与 5 类封面槽位目录说明。

---

## 5. 统一施工阶段拆分

为确保施工过程清晰可控、每阶段完成后即时更新 `progress.md`，将目录迁移与 M3–M5 分为 7 个顺序阶段执行：

| 阶段 | 所属里程碑 | 施工内容 | 涉及文件 | 阶段完成标志 |
| --- | --- | --- | --- | --- |
| **阶段 1：工程迁移至 `core/` 职责分离目录** | 前置迁移 | 将 `Cargo.toml`、`Cargo.lock`、`src/` 迁入 `core/`，将 `routes.rs` 拆分为 `core/src/distribution.rs` 与 `core/src/api.rs`，更新 `.gitignore`（`target/`） | `core/*`、`.gitignore` | `cd core && cargo fmt --all -- --check && cargo clippy --all-targets -- -D warnings && cargo test` 32/32 零回归，更新 `progress.md` |
| **阶段 2：管理鉴权、`rescan` 与元数据修正接口** | M3 | 扩展 `AppState`（`config` + `rescan_lock`），在 `core/src/catalog.rs` 补充单条热更新能力，在 `core/src/distribution.rs` 补充 `.exe` 候选扫描，在 `core/src/api.rs` 实现 `POST /api/v1/admin/rescan` 与 4 个 `/api/v1/admin/games/{id}/*` 人工修正接口及 A1–A6、M1–M6 集成测试 | `core/src/catalog.rs`、`core/src/distribution.rs`、`core/src/api.rs` | `core/` 下 `cargo test` 全绿，更新 `progress.md` |
| **阶段 3：静态内嵌与服务启动闭环** | M3 + M4 | 新增 `core/build.rs`（指向 `../web/dist`）；实现 `core/src/embed.rs`（`rust-embed`、缓存头、SPA fallback、缺失静态文件 `404`）；完善 `core/src/main.rs`（`tracing`、配置加载、启动扫描、`build_app` `/api/*` 404 隔离、优雅退出）及 W1–W5 集成测试 | `core/build.rs`、`core/src/embed.rs`、`core/src/main.rs` | `core/` 下 `fmt` / `clippy` / `test` 全绿，更新 `progress.md` |
| **阶段 4：Web 前端工程与 Fluent 基础框架** | M4 | 初始化 `web/`（Vue 3 + Vite + TypeScript + vue-router），实现 `fluent.css` 主题系统、`api.ts`、`format.ts`、`steam.ts`、`AppShell.vue`、`ToastHost.vue` 与路由骨架 | `web/*` | `pnpm run typecheck` 与 `pnpm run build` 通过，更新 `progress.md` |
| **阶段 5：Web 前端核心页面实现** | M4 | 实现 `GameCard.vue`、`LibraryView.vue`、`GameDetailView.vue`（艺术图自然融入 + `GameManageDrawer.vue` 自解析与人工修正侧滑面板）与 `OpsView.vue`（含 Token 鉴权 `rescan` 与 `scan_errors`） | `web/src/*` | `pnpm run typecheck` 与 `pnpm run build` 通过，前端逻辑自检无误，更新 `progress.md` |
| **阶段 6：单二进制发布构建与端到端验收** | M5 | 执行 `web/` 生产构建 + `core/` 下 `cargo build --release`；运行 `fmt` / `clippy` / `test`；脱离源码目录独立启动二进制并完成 7 个 API、管理修正接口、浏览器 UI、流式下载、源目录只读与优雅退出实测验收 | `core/target/release/arcadock(.exe)` | 单二进制实测与全量检查通过，更新 `progress.md` |
| **阶段 7：用户文档与进度收尾** | M5 | 更新面向终端用户的根目录 `README.md`；补全 `progress.md`、`docs/features/README.md` 与 `docs/mvp-v1-progress.md` 的验收记录与 DoD 勾选 | `README.md`、`progress.md`、`docs/features/README.md`、`docs/mvp-v1-progress.md` | 所有文档与验收证据完整归位 |

---

## 6. 测试计划与验收标准（DoD）

### 6.1 新增后端自动化集成测试用例矩阵

#### A. 管理鉴权与 `rescan`（A1–A6，基于 `Router::oneshot`）

| 编号 | 场景 | 预期结果 |
| --- | --- | --- |
| A1 | 未配置 `admin_token` 时调用 `POST /api/v1/admin/rescan` | 返回 `503 Service Unavailable`，`error.code == "ADMIN_DISABLED"` |
| A2 | 缺失 `Authorization` 头、非 Bearer scheme 或错误 Token | 返回 `401 Unauthorized`，`error.code == "UNAUTHORIZED"`，携带 `WWW-Authenticate` 头 |
| A3 | 正确 Token 触发 `rescan`（新增游戏目录与修改 `arcadock.toml` 库定义） | 返回 `200 OK`（含最新 `library_count`、`game_count`、`scanned_at`、`duration_ms`、`etag`、`scan_errors`）；随后 `GET /api/v1/games` 反映新索引且 `ETag` 已变化 |
| A4 | 配置文件在运行时被改坏后触发 `rescan` | 返回 `500 Internal Server Error`，`error.code == "CONFIG_RELOAD_FAILED"`；原有内存索引保持完整可用 |
| A5 | 单目录快捷模式（`SingleRepo`）下触发 `rescan` | 正常重新扫描该目录并原子更新索引 |
| A6 | 未知 `/api/v1/not-exists` 路径请求 | 返回 JSON `404 NOT_FOUND`，不回退到 SPA HTML |

#### B. 静态资源内嵌与 SPA Fallback（W1–W5）

| 编号 | 场景 | 预期结果 |
| --- | --- | --- |
| W1 | 访问 `/` 与前端路由 `/games/abc123`、`/ops`（当 `web/dist/index.html` 存在） | 返回 `200 OK`，`Content-Type` 为 `text/html; charset=utf-8`，`Cache-Control: no-cache` |
| W2 | 访问已存在的 `assets/*.js` / `assets/*.css` | 返回 `200 OK`，正确 MIME 与 `Cache-Control: public, max-age=31536000, immutable` |
| W3 | 访问不存在的带扩展名静态资源（如 `/assets/not-found.js`、`/missing.png`） | 返回 `404 Not Found`，不误返回 HTML |
| W4 | 路径遍历尝试（如 `/../Cargo.toml`） | 被拒绝并返回 `404` / `400`，绝不泄露宿主机文件 |
| W5 | `index.html` 缺失时的降级处理（单测直接验证逻辑） | 返回 `503 Service Unavailable` 与清晰提示 |

#### C. 游戏元数据与艺术图人工修正接口（M1–M6）

| 编号 | 场景 | 预期结果 |
| --- | --- | --- |
| M1 | `GET /api/v1/admin/games/{id}/executables` 鉴权与候选扫描 | 无/错 Token 返回 `401`，未配置返回 `503`；合法 Token 返回排序后的可执行文件相对路径与推导 `working_dir`，跳过符号链接 |
| M2 | `PUT /api/v1/admin/games/{id}/meta` 正常保存与热更新 | 原子写入 `<data_dir>/meta/<item_id>/meta.json`（含 `schema_version: 1`），`GET /api/v1/games/{id}` 立即返回修正后字段且 `ETag` 更新，游戏源目录零写入 |
| M3 | `PUT /api/v1/admin/games/{id}/meta` 路径穿越拦截 | `launch.exe` 或 `working_dir` 含 `../` 或绝对路径时返回 `400 INVALID_META`，不写磁盘 |
| M4 | 损坏的 `meta.json` 经人工修正后保存 | 覆盖修正后 `scan_errors` 中该 `item_id` 对应错误自动清除 |
| M5 | `PUT /api/v1/admin/games/{id}/assets/{slot}` 上传与替换 | 校验 PNG/JPEG/WebP 魔数与 `<= 10 MiB` 限制；合法图片落盘并热更新 `assets` URL，非法格式返回 `400 INVALID_IMAGE`，超限返回 `413` |
| M6 | `DELETE /api/v1/admin/games/{id}/assets/{slot}` 删除封面 | 删除 `<data_dir>/meta/<item_id>/assets/` 下对应槽位文件并热更新 `assets` 与 `ETag`，重复删除幂等返回 `200 OK` |

### 6.2 前端验证清单

- `pnpm run typecheck`（`vue-tsc --noEmit`）零错误；
- `pnpm run build` 成功产出 `web/dist/`；
- `steam.ts` 中 `LaunchOptions` 拼装逻辑覆盖：自定义 `launch_options` 优先、多环境变量排序与含空格转义、`%command%` + `launch.args` 拼接、全空降级；
- 浏览器实测桌面端（≥ 1280×800）与窄屏视口下的库切换、搜索、标签筛选、详情页刷新、一键复制（含 HTTP 环境）、流式下载、`rescan` 与 `scan_errors` 展示。

### 6.3 MVP v1 最终完成定义（DoD）

1. 所有 7 个 HTTP API 契约与错误码符合 [docs/mvp-v1.md](../../mvp-v1.md) 第 3.4 节约定，且经过自动化测试覆盖。
2. 游戏源目录全程只读零污染，元数据与封面统一读写自独立的 `<data_dir>/meta/<item_id>/`。
3. 单个目录源离线或单条 `meta.json` 损坏时，服务仍可正常启动、展示其余游戏并在 `/api/v1/health` 与 Web 端准确报告错误。
4. 游戏目录实时流式打包下载产出合法的 ZIP64 流（无临时文件、零路径穿越风险），解压后与原目录文件一致。
5. `core/` 下 `cargo build --release` 产出的单个可执行文件脱离源码目录独立启动，无需任何外部静态目录即可完整提供 API 与 Web UI。
6. `core/` 下 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 与 `web/` 下 `typecheck`/`build` 全部通过。
