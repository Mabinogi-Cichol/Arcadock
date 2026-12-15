# M2：只读 API 与实时流式下载设计文档

> 对应立项规范：[docs/mvp-v1.md](../../mvp-v1.md) · 所属里程碑：M2 · 规划分支：`feature/m2-readonly-api-download`

---

## 1. 目标与范围边界

### 1.1 目标

在单 Crate 扁平结构下实现 `src/routes.rs`，基于 M1 产出的内存索引 `Catalog` 对外提供 6 个只读 `/api/v1/*` HTTP 接口，包含游戏库与健康状态查询、按库与关键词过滤、`ETag`/`304 Not Modified` 协商、基于 `ServeFile` 的安全资产分发，以及**零临时文件、防符号链接逃逸、支持 ZIP64 的实时流式无压缩打包下载**，同时为 M3 鉴权 `rescan` 与服务启动预留清晰的 `AppState` 与路由挂载接口。

### 1.2 In-Scope（M2 必做）

- **状态与路由组织（`src/routes.rs`）**：
  - 定义 `AppState`（持有 `Arc<std::sync::RwLock<Catalog>>`）及只读 `Catalog` 快照读取辅助方法；
  - 提供 `pub fn api_router(state: AppState) -> Router`，挂载 6 个只读 v1 路由；
  - 实现统一 JSON 错误体（`{"error":{"code","message"}}`）与 `ApiError` 响应转换。
- **6 个只读 HTTP API**：
  1. `GET /api/v1/libraries`：返回各已配置游戏库统计快照；
  2. `GET /api/v1/health`：返回服务状态、库数量、总游戏数、`scanned_at`、`etag` 与 `scan_errors`；
  3. `GET /api/v1/games`：支持 `?library=` 与 `?q=` 组合过滤，返回 `ETag` 与 `Cache-Control: no-cache`，命中 `If-None-Match` 返回 `304 Not Modified`；
  4. `GET /api/v1/games/{id}`：返回单游戏完整详情与 `download_url`、`assets` URL 映射，不存在返回 `404`；
  5. `GET /api/v1/games/{id}/download`：基于内存索引 `root_path` 实时流式无压缩 ZIP64（Store 模式）打包下载，零临时文件、有界内存背压、跳过符号链接并严格限制在目录根内；
  6. `GET /api/v1/games/{id}/assets/{slot}`：校验 5 类固定槽位，基于内存索引资产 `PathBuf` 通过 `tower-http` `ServeFile` 返回图片并附带 `Cache-Control`。
- **集成测试覆盖**：使用 `tower::ServiceExt::oneshot` 在 `src/routes.rs` 编写完备的端到端 HTTP 集成测试（不绑定本地端口，兼容 Windows 沙箱），覆盖全部接口、过滤、`304`、流式 ZIP/ZIP64 解压与逐文件内容一致性校验、符号链接逃逸拦截及错误码。

### 1.3 Out-of-Scope（明确不做）

- `POST /api/v1/admin/rescan` 与 Bearer Token 鉴权（属 M3）；
- `src/main.rs` 的 CLI 解析、tracing 初始化、TCP 监听与优雅退出闭环（属 M3；M2 仅在 `src/main.rs` 挂载 `mod routes;` 以维持单 Crate 结构并运行测试）；
- `src/web.rs` 静态资源内嵌与 SPA fallback（属 M4）；
- ZIP 压缩算法（Deflate/Zstd）与下载 `Range` 断点续传（MVP 冻结为无压缩 Store 流式打包，优先保障 NAS 局域网高吞吐与低 CPU 占用；资产接口由 `ServeFile` 原生支持 `Range`/`Last-Modified`）。

### 1.4 依赖边界（`Cargo.toml`）

严格遵循轻量与最小依赖原则：

- **运行期新增依赖**：
  - `bytes = "1"`：`axum` 已有间接依赖，显式声明用于流式传输块；
  - `crc32fast = "1"`：零传递依赖、带 SIMD 硬件加速的 CRC32 计算，保障流式 ZIP 打包线速吞吐；
  - `http-body = "1"`：`axum` 已有间接依赖，用于实现极简 `mpsc::Receiver` → `axum::body::Body` 流适配器，避免引入重型 `futures` / `tokio-util`；
  - `tower = { version = "0.5", features = ["util"] }`：用于调用 `ServeFile::oneshot`，同时复用于集成测试 `Router::oneshot`。
- **测试期新增依赖（`[dev-dependencies]`）**：
  - `zip = { version = "2", default-features = false }`：仅用于集成测试解压校验服务端流式输出的 ZIP / ZIP64 归档与逐文件内容一致性，不编入生产二进制。

---

## 2. 状态模型与路由组织

### 2.1 `AppState` 与锁纪律

```rust
#[derive(Clone)]
pub struct AppState {
    pub catalog: Arc<std::sync::RwLock<Catalog>>,
}
```

- **使用 `std::sync::RwLock`**：所有只读处理器仅在锁内执行微秒级内存查询、过滤、结构体组装或 `PathBuf` 克隆，**严禁跨 `.await` 持锁**；M3 的 `rescan` 亦在锁外完成磁盘扫描后短暂获取写锁做原子替换。
- 提供内部辅助方法 `AppState::read_catalog(&self)`，对 poisoned lock 做防御性恢复（`unwrap_or_else(PoisonError::into_inner)`），避免单次异常拖垮后续只读请求。
- **面向 M3 扩展**：M3 仅需按需在 `AppState` 补充 `config: Arc<AppConfig>` 并在 `api_router` 追加 `/api/v1/admin/rescan`，无需改动 M2 已有处理器签名或逻辑。

### 2.2 路由表（`axum 0.8` 路径参数语法）

```rust
pub fn api_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/libraries", get(list_libraries))
        .route("/api/v1/health", get(health))
        .route("/api/v1/games", get(list_games))
        .route("/api/v1/games/{id}", get(get_game))
        .route("/api/v1/games/{id}/download", get(download_game))
        .route("/api/v1/games/{id}/assets/{slot}", get(get_asset))
        .with_state(state)
}
```

> 注：`axum 0.8` 已全面采用 `{param}` 路径参数语法（替代旧版 `:param`）。

### 2.3 统一错误体与状态码

所有 JSON 错误响应均返回 `Content-Type: application/json; charset=utf-8` 与固定结构：

```json
{
  "error": {
    "code": "NOT_FOUND",
    "message": "game not found"
  }
}
```

M2 定义 `ApiError` 并实现 `IntoResponse`：

| HTTP 状态码 | `error.code` | 触发场景 |
| --- | --- | --- |
| `404 Not Found` | `NOT_FOUND` | 游戏 `id` 不存在；游戏目录在扫描后已被移除/不可访问；资产 `slot` 非法；该游戏未配置对应资产槽位或资产文件已缺失 |
| `500 Internal Server Error` | `INTERNAL_ERROR` | 非预期内部错误兜底 |

---

## 3. 只读 JSON 接口契约

### 3.1 `GET /api/v1/libraries`

- **响应**：`200 OK`
  ```json
  {
    "libraries": [
      {
        "id": "pc-main",
        "name": "PC 游戏",
        "game_count": 35,
        "path_count": 2,
        "error_count": 1
      }
    ]
  }
  ```
- 直接序列化 `Catalog.libraries`（`Vec<LibrarySnapshot>`），保持配置文件中的游戏库声明顺序。

### 3.2 `GET /api/v1/health`

- **响应**：`200 OK`
  ```json
  {
    "status": "ok",
    "library_count": 2,
    "game_count": 42,
    "scanned_at": "2026-12-15T00:15:00Z",
    "etag": "\"catalog-42-9f8e7d6c5b4a3210\"",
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

### 3.3 `GET /api/v1/games`

- **查询参数**（`#[derive(Deserialize)]`）：
  - `library: Option<String>`：去除首尾空白后非空时，仅保留 `game.library_id == library` 的记录；传入未知 `library_id` 时返回 `200 OK` 与空数组 `{"games": []}`。
  - `q: Option<String>`：去除首尾空白后非空时，转为小写，匹配满足以下任一条件的记录（大小写不敏感子串匹配）：
    1. `game.title.to_lowercase().contains(&q_lower)`
    2. `game.folder_name.to_lowercase().contains(&q_lower)`
    3. `game.steam.tags.iter().any(|tag| tag.to_lowercase().contains(&q_lower))`
  - 两者同时存在时取交集；返回顺序沿用 `Catalog.games` 的确定性排序。
- **`ETag` 与 `If-None-Match` 协商（RFC 9110）**：
  - 统一使用当前快照的 `catalog.etag`（强 ETag，如 `"\"catalog-42-...\""`），并附带 `Cache-Control: no-cache`。
  - 检查请求头 `If-None-Match`（支持多个 `If-None-Match` 头与逗号分隔多值）：
    - 值为 `*` 或任意条目（剥离可选 `W/` 弱前缀后）与 `catalog.etag` 相等 → 返回 `304 Not Modified`（空响应体，保留 `ETag` 与 `Cache-Control: no-cache` 响应头）。
- **响应体**（`200 OK`）：
  ```json
  {
    "games": [
      {
        "id": "a3f9c102e4b8d701",
        "library_id": "pc-main",
        "folder_name": "Hades",
        "title": "Hades",
        "version": "1.38290",
        "size_bytes": 11811160064,
        "file_count": 1842,
        "has_metadata": true,
        "tags": ["Roguelike", "Action", "Deck Verified"],
        "assets": {
          "cover_p": "/api/v1/games/a3f9c102e4b8d701/assets/cover_p",
          "hero": "/api/v1/games/a3f9c102e4b8d701/assets/hero",
          "logo": "/api/v1/games/a3f9c102e4b8d701/assets/logo"
        }
      }
    ]
  }
  ```
  - `assets` 使用 `BTreeMap<&'static str, String>`，仅包含已发现存在的槽位；真实磁盘 `root_path` 与资产 `PathBuf` **绝不序列化输出**。

### 3.4 `GET /api/v1/games/{id}`

- 通过 `Catalog::get_game(&id)` O(1) 查找；未命中返回 `404 NOT_FOUND`。
- **响应体**（`200 OK`）：
  - 字段完全对齐 [docs/mvp-v1.md](../../mvp-v1.md) 第 3.4 节示例：
    `id`、`library_id`、`folder_name`、`source_kind`、`has_metadata`、`title`、`sort_title`、`version`、`summary`、`size_bytes`、`file_count`、`download_url`（`/api/v1/games/{id}/download`）、`launch`、`steam`、`external_ids`、`assets`。

---

## 4. 实时流式无压缩 ZIP64 下载设计

### 4.1 端到端数据流与背压

```text
GET /api/v1/games/{id}/download
  │
  ├─ 1. 读锁查 Catalog::get_game(id) → 克隆 (folder_name, root_path)，立即释放读锁
  ├─ 2. 前置校验 symlink_metadata(&root_path) 确认为真实目录（不存在则返回 JSON 404）
  ├─ 3. 创建有界通道 tokio::sync::mpsc::channel::<Result<Bytes, io::Error>>(8)
  ├─ 4. tokio::task::spawn_blocking 执行流式 Store ZIP64 打包（64 KiB 块 + crc32fast）
  │      └─ blocking_send(Ok(chunk)) → 下游慢时自动阻塞背压；客户端断开时立即退出
  └─ 5. 返回 200 OK（Chunked Transfer，无 Content-Length）+ Body::new(ChannelBody(rx))
```

- **内存占用上界**：通道容量 8 × 单块 64 KiB ≈ 512 KiB 数据缓冲 + Central Directory 元数据（仅文件名与少量定长头，即便上万文件也仅数 MB），**绝不将文件内容全量读入内存，零磁盘临时文件**。
- **中途错误语义**：前置校验失败（游戏不存在或目录已离线）在发送响应头前返回规范 JSON `404`；开始流式输出后若中途发生磁盘读取错误，记录 `tracing::warn!` 并向流发送 `Err(io::Error)`，使 HTTP 分块流显式异常终止，客户端可立即感知下载未完成，不会静默产出缺文件的损坏归档。

### 4.2 ZIP 内部路径结构与安全防逃逸

1. **归档根路径约定**：
   - ZIP 内部条目直接以游戏目录根为基准（例如 `x64/Hades.exe`、`data/pack.bin`），**不额外包裹一层 `<folder_name>/` 前缀**。
   - **理由**：与 `meta.json` 中的 `launch.exe` / `launch.working_dir` 相对路径口径一致；浏览器下载 `<folder_name>.zip` 后用户“解压到同名文件夹”及未来 Phase 3 客户端直接解压至目标安装目录时，均不会产生重复嵌套目录。
   - 路径分隔符统一为 POSIX `/`（遵循 PKWARE APPNOTE 4.4.17.1）。
2. **目录遍历与符号链接防逃逸**：
   - 严格以内存索引中预先验证的 `root_path` 为起点，**绝不从 URL 拼接任何路径**；
   - 采用显式迭代栈遍历目录，每层目录按文件名（UTF-8 字典序）排序后再处理，保证输出条目顺序确定；
   - 对每个子项调用 `fs::symlink_metadata(&path)`：
     - **符号链接（文件或目录）**：直接跳过，不跟随、不打包，与 M1 `measure_directory` 统计口径严格一致；
     - **常规文件**：仅使用 `entry.file_name()` 拼接归档内相对路径（拒绝任何 `.` / `..` / 绝对路径组件），以只读方式流式读取并写入 ZIP；
     - **子目录**：压栈继续遍历；若为不含任何常规文件或子目录的**空子目录**，写入一条以 `/` 结尾的目录条目（0 字节），保持解压后目录树与源目录一致。
3. **响应头与 `Content-Disposition` 编码**：
   - `Content-Type: application/zip`
   - `Cache-Control: no-store`
   - `Content-Disposition: attachment; filename="<ascii_fallback>.zip"; filename*=UTF-8''<rfc5987_encoded>.zip`
     - `ascii_fallback`：保留 `[A-Za-z0-9._-]`，其余字符（含中文、空格、引号等）替换为 `_`，若归一化后为空或全为 `_` 则回退为 `<item_id>`；
     - `rfc5987_encoded`：按 RFC 5987 对完整 UTF-8 `<folder_name>.zip` 进行百分号编码，确保现代浏览器下载时保留中文与空格原名。

### 4.3 流式 Store ZIP64 格式实现细节

在 `src/routes.rs` 内封装独立的流式 ZIP 写入器（`StreamingZipWriter`），遵循 PKWARE APPNOTE 6.3.x：

- **编码模式**：
  - Compression Method = `0`（Store，无压缩）；
  - General Purpose Bit Flag = `0x0808`（bit 3 = Data Descriptor，允许单遍流式读取边算 CRC32；bit 11 = UTF-8 文件名编码）。
- **自适应 ZIP64 升级**（默认阈值为标准 `0xFFFF_FFFF` / `0xFFFF`，单测可注入小阈值覆盖 ZIP64 路径而无需构造 4 GiB 夹具）：
  - **常规文件**（预读 `file_len < zip64_size_limit`）：
    - Local File Header：`version_needed = 20`，不写 ZIP64 extra field；
    - 流式传输文件正文并同步更新 `crc32fast::Hasher`；
    - 写入 16 字节标准 Data Descriptor（`0x08074b50` + `crc32(u32)` + `size(u32)` + `size(u32)`）。
    - 若写入过程中文件在磁盘上增长导致实际字节数越过 `u32::MAX`，主动返回 IO 错误终止流，避免写出与 LFH 声明冲突的损坏描述符。
  - **超大文件**（`file_len >= zip64_size_limit`）：
    - Local File Header：`version_needed = 45`，附带 ZIP64 extra field（Header ID `0x0001`，数据长度 16，占位写入 `uncomp = 0u64`、`comp = 0u64`）以显式声明采用 8 字节 ZIP64 Data Descriptor；
    - 写入 24 字节 ZIP64 Data Descriptor（`0x08074b50` + `crc32(u32)` + `size(u64)` + `size(u64)`）。
  - **空目录条目**：`flags = 0x0800`（无 Data Descriptor），`crc = 0`，`size = 0`，文件名以 `/` 结尾，外部属性标记目录位。
  - **Central Directory 与 EOCD**：
    - 每条 Central Directory Header 填写真实 `crc32`、大小与 `local_header_offset`；若三者任一达到 ZIP64 阈值，则在对应标准字段填 `0xFFFF_FFFF` 并附加 ZIP64 extra field（`0x0001`），`version_needed = 45`；
    - 当总条目数 `>= zip64_entry_limit`、CD 大小 `>= zip64_size_limit` 或 CD 偏移 `>= zip64_size_limit` 时，写入 `ZIP64 End of Central Directory Record`（56 字节）与 `ZIP64 End of Central Directory Locator`（20 字节），并在标准 22 字节 EOCD 对应字段填 `0xFFFF` / `0xFFFF_FFFF`。

---

## 5. 资产分发接口设计（`GET /api/v1/games/{id}/assets/{slot}`）

1. **槽位校验**：调用 `AssetSlot::parse(&slot)`，仅接受 `cover_p | cover_wide | hero | logo | icon`；非法槽位返回 `404 NOT_FOUND`。
2. **索引查路径**：获取读锁查找 `catalog.get_game(&id)` 并取出 `game.assets.get(&slot).cloned()`，立即释放读锁；游戏或槽位不存在返回 `404 NOT_FOUND`。
3. **磁盘存在性预检**：调用 `fs::symlink_metadata(&asset_path)` 确认为常规文件（`is_file()`）；若扫描后文件被外部移除或被替换为符号链接，返回统一 JSON `404 NOT_FOUND`（避免 `ServeFile` 返回纯文本 404）。
4. **文件响应**：委托 `tower_http::services::ServeFile::new(asset_path).oneshot(request).await` 生成响应（自动提供 `Content-Type`、`Content-Length`、`Last-Modified`、`If-Modified-Since` 与 `Range` 支持），并注入响应头 `Cache-Control: public, max-age=300`。

---

## 6. 施工阶段拆分

为保证施工可追踪、每完成一个阶段即刻同步更新 `progress.md`，M2 分为 4 个顺序阶段执行：

| 阶段 | 施工内容 | 涉及文件 | 阶段完成标志 |
| --- | --- | --- | --- |
| **阶段 1：依赖与模块骨架** | 在 `Cargo.toml` 补充轻量运行期依赖（`bytes`、`crc32fast`、`http-body`、`tower`）与测试依赖（`zip`）；在 `src/main.rs` 挂载 `mod routes;`；搭建 `src/routes.rs` 基础骨架（`AppState`、`ApiError`、`api_router`） | `Cargo.toml`、`src/main.rs`、`src/routes.rs` | `cargo check` 通过，更新 `progress.md` |
| **阶段 2：只读 JSON 与资产接口实现** | 实现 `libraries`、`health`、`games`（含 `?library=`、`?q=`、`ETag`/`If-None-Match`/`304`）、`games/{id}` 与 `assets/{slot}`（`ServeFile` + `Cache-Control`），并编写 R1–R7 集成测试 | `src/routes.rs` | `cargo test routes::` 中 R1–R7 全部通过，更新 `progress.md` |
| **阶段 3：流式 Store ZIP64 下载实现** | 实现 `StreamingZipWriter`、`ChannelBody` 背压桥接、`Content-Disposition` UTF-8/ASCII 编码与符号链接跳过，接入 `GET /api/v1/games/{id}/download`，并编写 D1–D6 集成测试（含 `zip` crate 解压校验与 ZIP64 阈值测试） | `src/routes.rs` | `cargo test routes::` 全量通过，更新 `progress.md` |
| **阶段 4：全量静态检查与验收收尾** | 运行 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`；补齐 `progress.md` 验证记录并更新 `docs/features/README.md` 与 `docs/mvp-v1-progress.md` | `progress.md`、`docs/features/README.md`、`docs/mvp-v1-progress.md` | 全部检查与测试零警告全绿 |

---

## 7. 测试计划与验收标准

### 7.1 集成测试用例矩阵（`cargo test`，基于 `tower::ServiceExt::oneshot`）

#### A. 只读 JSON 与资产接口（R1–R7）

| 编号 | 场景 | 预期结果 |
| --- | --- | --- |
| R1 | `GET /api/v1/libraries` | `200 OK`，返回全部游戏库及其 `game_count`、`path_count`、`error_count` |
| R2 | `GET /api/v1/health` | `200 OK`，返回 `status="ok"`、库/游戏计数、`scanned_at`、`etag` 与 `scan_errors`（离线目录/坏 `meta.json`） |
| R3 | `GET /api/v1/games` 过滤（无参、`?library=`、`?q=` 匹配标题/文件夹名/标签大小写不敏感、组合过滤、未知库） | 过滤结果与确定性顺序准确；响应不含磁盘物理路径；未知库返回空数组 |
| R4 | `GET /api/v1/games` `ETag` 与 `If-None-Match`（精确匹配、弱 ETag `W/`、多值列表、`*`、不匹配） | 命中返回 `304 Not Modified`（空体 + 保留 `ETag`）；不匹配返回 `200 OK` |
| R5 | `GET /api/v1/games/{id}` 正常与不存在 | 存在返回完整详情（含 `source_kind`、`download_url`、`launch`、`steam`、`external_ids`、`assets`）；不存在返回 `404` 统一错误体 |
| R6 | `GET /api/v1/games/{id}/assets/{slot}` 正常获取 | `200 OK`，返回正确 `Content-Type`、`Cache-Control` 与图片原始字节 |
| R7 | `GET /api/v1/games/{id}/assets/{slot}` 异常集（非法槽位、槽位缺失、游戏不存在、扫描后文件被删） | 均返回 `404` 统一 JSON 错误体 |

#### B. 实时流式 ZIP64 下载（D1–D6）

| 编号 | 场景 | 预期结果 |
| --- | --- | --- |
| D1 | 嵌套目录、多文件、空子目录与 UTF-8 中文文件名打包下载 | `200 OK`，`Content-Type: application/zip`，`Content-Disposition` 含合法 ASCII `filename` 与 UTF-8 `filename*`；使用 `zip` crate 解压后文件树、空目录及每个文件字节与原目录完全一致，且压缩方式为 `Stored` |
| D2 | 根目录为空的游戏目录打包下载 | `200 OK`，产出合法空 ZIP 归档，可被 `zip` crate 正常打开且条目数为 0 |
| D3 | 不存在的游戏 `id` 与扫描后游戏目录已被移除 | 返回 `404` 统一 JSON 错误体 |
| D4 | 符号链接逃逸拦截（游戏目录内含指向库外敏感文件/目录的软链） | 打包成功且仅包含合法常规文件，库外符号链接目标内容**不出现在归档内**（Windows 无 symlink 权限环境优雅跳过软链创建断言并显式标注） |
| D5 | ZIP64 编码路径验证（注入低 ZIP64 阈值模拟单文件超限、条目数超限与偏移超限） | 产出标准 ZIP64 归档（含 ZIP64 extra field / Data Descriptor / ZIP64 EOCD & Locator），可被 `zip` crate 完整解压且内容逐字节一致 |
| D6 | `Content-Disposition` 特殊字符转义（含空格、双引号、中文、纯中文名） | 响应头始终合法无 panic，`filename` 为安全 ASCII 回退，`filename*` 精确还原 UTF-8 原名 |

### 7.2 M2 验收标准（DoD）

1. `src/routes.rs` 实现符合本设计文档、`docs/mvp-v1.md` 第 3.4 节与 `AGENTS.md` 硬约束（单 Crate 扁平结构、严禁基于 URL 拼接磁盘路径、零临时文件流式打包、源目录只读零污染）。
2. 上述 R1–R7、D1–D6 自动化集成测试全部通过。
3. `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿。
