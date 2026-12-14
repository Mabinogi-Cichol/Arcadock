# M1：多库配置与目录扫描索引设计文档

> 对应立项规范：[docs/mvp-v1.md](../../mvp-v1.md) · 所属里程碑：M1 · 分支：`feature/m1-config-catalog`

---

## 1. 目标与范围边界

### 1.1 目标

实现 Arcadock 的核心配置加载模块（`src/config.rs`）与内存索引扫描引擎（`src/catalog.rs`），为后续 M2 只读 API、实时流式 ZIP64 下载及 M3 鉴权 `rescan` 提供稳定、零数据库、只读零侵入的数据底座。

### 1.2 In-Scope（M1 必做）

- **`src/config.rs`**：
  - 支持 `arcadock.toml`、CLI 参数与环境变量按 `CLI > Env > TOML > 默认值` 合并；
  - 支持快捷单目录模式（仅传 `--repo-dir` / `ARCADOCK_REPO_DIR`）并与配置文件模式互斥校验；
  - 校验 `libraries[].id` 合法性与唯一性、`name` 非空、`paths` 非空；
  - 提供面向 M3 `rescan` 的配置重载方法（锁外重载 `libraries`）。
- **`src/catalog.rs`**：
  - 定义 `Catalog`、`LibrarySnapshot`、`GameRecord`、`AssetSlot`、`SourceKind`、`ScanError` 等核心内存结构，完整覆盖 M2 全部只读 API 与流式下载所需字段（含已验证的 `PathBuf`）；
  - 实现跨平台稳定的确定性 `item_id` 计算；
  - 实现多游戏库 × 多目录源的只读扫描、隐藏/非目录项过滤、`size_bytes` 与 `file_count` 递归统计及符号链接防逃逸；
  - 实现 `<data_dir>/meta/<item_id>/` 读取（无元数据正常降级、损坏或版本不匹配降级并记录 `ScanError`、5 类固定资产槽位自动发现）；
  - 实现确定性排序与内容感知的 `ETag` 计算。
- **测试覆盖**：在 `config.rs` 与 `catalog.rs` 中编写完备的单元测试（`cargo test`）。

### 1.3 Out-of-Scope（明确不做）

- 不引入任何数据库、外部缓存或 ORM；
- 不实现 HTTP 路由、Bearer 鉴权、`ServeFile` 资产响应或流式 ZIP64 打包（属 M2/M3）；
- 不实现 `main.rs` 的 axum 服务启动与优雅退出闭环（属 M3；M1 仅在 `src/main.rs` 挂载 `mod config; mod catalog;` 以保持单 Crate 扁平结构并运行测试）；
- 不做目录文件监听（watcher）自动热重载，也不对游戏源目录执行任何写操作。

### 1.4 依赖边界（`Cargo.toml`）

- **运行期依赖**：复用现有 `Cargo.toml` 依赖（`clap`、`serde`、`serde_json`、`sha2`、`toml`、`tracing`），**不新增运行期重型依赖**。
  - `item_id` 16 位十六进制编码直接以标准库格式化完成，不引入 `hex`；
  - `libraries[].id` 校验直接以 ASCII 字节判断完成，不引入 `regex`；
  - `scanned_at`（UTC RFC 3339）基于 `std::time::SystemTime` 以纯函数换算生成，不引入日期时间重型库。
- **测试依赖（`[dev-dependencies]`）**：仅新增 `tempfile = "3"` 用于创建隔离的临时目录夹具。

---

## 2. `src/config.rs` 配置模型与优先级

### 2.1 输入来源与合并优先级

所有配置项严格遵循 **`CLI > Env > arcadock.toml > 默认值`** 优先级：

| 环境变量 | CLI 参数 | `arcadock.toml` 字段 | 默认值 | 说明 |
| --- | --- | --- | --- | --- |
| `ARCADOCK_CONFIG` | `--config` | — | 无 | 配置文件路径（与 `--repo-dir` 互斥） |
| `ARCADOCK_REPO_DIR` | `--repo-dir` | — | 无 | 快捷单目录模式（与 `--config` 互斥） |
| `ARCADOCK_DATA_DIR` | `--data-dir` | `data_dir` | `./data` | 服务端专用数据目录 |
| `ARCADOCK_LISTEN` | `--listen` | `listen` | `0.0.0.0:8080` | 监听地址（`SocketAddr`） |
| `ARCADOCK_ADMIN_TOKEN` | `--admin-token` | `admin_token` | `None` | 管理接口 Bearer Token；空串视同未配置 |

**实现策略**：
- `CliArgs` 使用 `clap::Parser`，所有字段均为 `Option<...>` 并绑定 `env = "ARCADOCK_*"`。`clap` 原生保证 `CLI > Env`，再通过 `.or(file_cfg.xxx).unwrap_or(default)` 即可精确实现 4 层优先级。
- 对 `ARCADOCK_CONFIG`、`ARCADOCK_REPO_DIR`、`ARCADOCK_DATA_DIR`、`ARCADOCK_ADMIN_TOKEN` 做空白归一化：若值在 `trim()` 后为空字符串，按 `None` 处理，避免空环境变量触发误校验或空 Token 绕过。

### 2.2 `arcadock.toml` 结构定义

```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    listen: Option<SocketAddr>,
    data_dir: Option<PathBuf>,
    admin_token: Option<String>,
    #[serde(default)]
    libraries: Vec<LibraryConfig>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LibraryConfig {
    pub id: String,
    pub name: String,
    pub paths: Vec<PathBuf>,
}
```

- 使用 `#[serde(deny_unknown_fields)]`：配置键名拼写错误时在启动/重载阶段立即显式报错，防止静默失效。

### 2.3 运行模式互斥与相对路径基准

1. **互斥与必选规则**：
   - 同时指定 `--config`（或 `ARCADOCK_CONFIG`）与 `--repo-dir`（或 `ARCADOCK_REPO_DIR`）→ 返回 `ConfigError::ConflictingSource`；
   - 两者均未指定 → 返回 `ConfigError::MissingSource`。
2. **快捷单目录模式**：
   - 未传 `--config`、仅传 `--repo-dir <dir>` 时，自动合成单库：
     ```rust
     LibraryConfig {
         id: "default".to_string(),
         name: "游戏库".to_string(),
         paths: vec![repo_dir],
     }
     ```
3. **相对路径解析基准**：
   - 通过 CLI / Env 传入的相对路径（`--config`、`--repo-dir`、`--data-dir`）按进程当前工作目录（CWD）解析；
   - `arcadock.toml` 内配置的相对路径（`data_dir` 与 `libraries[].paths`）统一按**配置文件所在目录**解析，避免从不同工作目录启动服务时路径漂移。

### 2.4 `libraries` 合法性与唯一性校验

校验函数 `validate_libraries(libraries: &mut [LibraryConfig]) -> Result<(), ConfigError>` 复用于启动加载与 `rescan` 重载：

1. `libraries` 非空（配置文件模式下至少声明 1 个 `[[libraries]]`）。
2. `id` 合法性：非空，且匹配 `^[a-z0-9][a-z0-9_-]*$`（首字节为 ASCII 小写字母或数字，后续字节为 ASCII 小写字母、数字、`-` 或 `_`）。
3. `id` 唯一性：同一配置文件内不得重复，重复时返回 `ConfigError::DuplicateLibraryId(id)`。
4. `name` 非空：`name.trim().is_empty()` 返回错误。
5. `paths` 非空且元素非空：至少包含 1 个有效路径；同一库内若出现相同路径文本，去重并输出 `tracing::warn!`。
6. **不强校验物理目录存在性**：某块硬盘离线或挂载点暂时不可达属于运行时可容错场景，交由 `catalog::scan` 记录 `ScanError`，不在配置阶段阻断服务启动。

### 2.5 面向 M3 `rescan` 的配置结构设计

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    File(PathBuf),
    SingleRepo(PathBuf),
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub source: ConfigSource,
    pub listen: SocketAddr,
    pub data_dir: PathBuf,
    pub admin_token: Option<String>,
    pub libraries: Vec<LibraryConfig>,
}
```

- 提供 `AppConfig::reload_libraries(&self) -> Result<Vec<LibraryConfig>, ConfigError>`：
  - `ConfigSource::File(path)`：重新读取、解析并校验 `arcadock.toml` 中的 `libraries`（保留配置文件相对路径解析逻辑）。若重载失败（如管理员改坏了 TOML），返回 `Err(ConfigError)`，M3 调用方保留原内存 `Catalog` 并不中断现有服务。
  - `ConfigSource::SingleRepo(path)`：直接返回合成的默认单库配置。
- `listen`、`data_dir`、`admin_token` 作为启动期绑定参数，不在 `rescan` 中热变更，避免监听端口与鉴权凭证漂移。

---

## 3. `src/catalog.rs` 内存索引与扫描引擎

### 3.1 核心数据结构

所有数据结构直接对齐 M2 只读 API、流式下载与 M3 `rescan` 响应，避免多余的 DTO 抽象层：

```rust
#[derive(Debug, Clone)]
pub struct Catalog {
    pub libraries: Vec<LibrarySnapshot>,
    pub games: Vec<GameRecord>,
    pub games_by_id: HashMap<String, usize>,
    pub scanned_at: String,
    pub duration_ms: u64,
    pub etag: String,
    pub scan_errors: Vec<ScanError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LibrarySnapshot {
    pub id: String,
    pub name: String,
    pub game_count: usize,
    pub path_count: usize,
    pub error_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Directory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AssetSlot {
    CoverP,
    CoverWide,
    Hero,
    Logo,
    Icon,
}
```

`GameRecord` 完整承载展示数据与已验证的内部磁盘路径：

```rust
#[derive(Debug, Clone)]
pub struct GameRecord {
    pub id: String,
    pub library_id: String,
    pub folder_name: String,
    pub root_path: PathBuf,                    // 已验证的游戏目录根路径（仅服务端内部使用）
    pub source_kind: SourceKind,
    pub has_metadata: bool,
    pub title: String,
    pub sort_title: String,
    pub version: Option<String>,
    pub summary: Option<String>,
    pub size_bytes: u64,
    pub file_count: u64,
    pub launch: LaunchConfig,
    pub steam: SteamConfig,
    pub external_ids: BTreeMap<String, String>,
    pub assets: BTreeMap<AssetSlot, PathBuf>,  // 已验证的资产文件绝对/有效路径（供 M2 ServeFile）
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchConfig {
    #[serde(default)]
    pub exe: Option<String>,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub working_dir: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteamConfig {
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub proton: ProtonConfig,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtonConfig {
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub launch_options: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanError {
    pub library_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    pub path: String,
    pub reason: String,
}
```

- **内部路径隔离**：`GameRecord` 不直接 `#[derive(Serialize)]` 对外暴露 `root_path` 与 `assets` 的真实磁盘 `PathBuf`；M2 路由层只对外序列化公开字段与 URL 映射，磁盘路径严格留在服务端内部供 `download` 和 `ServeFile` 使用。
- **`BTreeMap` 的使用**：`proton.env`、`external_ids`、`assets` 均使用 `BTreeMap`，确保 JSON 输出顺序与 `ETag` 摘要计算完全确定。
- **`Catalog` 辅助查询方法**（供 M2 复用）：
  - `Catalog::get_game(&self, id: &str) -> Option<&GameRecord>`（通过 `games_by_id` O(1) 查找）；
  - `AssetSlot::parse(slot: &str) -> Option<Self>` 与 `AssetSlot::as_str(&self) -> &'static str`。

### 3.2 `item_id` 计算与跨平台路径规范化

冻结公式：`item_id = hex(sha256(library_id + "\0" + normalized_path))[0..16]`（16 位小写十六进制）。

为确保 Windows 与 Linux 下对同一物理目录无论配置写法如何均产出稳定 `item_id`，`normalize_path(path: &Path) -> String` 按以下步骤执行：

1. **真实路径解析**：优先调用 `std::fs::canonicalize(path)` 消解 `.`、`..` 与上级路径别名；若因特殊挂载点失败，回退为基于当前路径的词法规范化。
2. **Windows 前缀标准化**：
   - 将 `\\?\UNC\server\share\...` 转为 `//server/share/...`；
   - 将 `\\?\C:\...` 剥离 `\\?\` 前缀得到 `C:\...`。
3. **分隔符与盘符统一**：
   - 将 `\` 统一替换为 `/`；
   - 若为 Windows 盘符路径（形如 `c:/...`），将首字母盘符统一转为大写（`C:/...`），目录名其余部分保持文件系统原始大小写；
   - 去除末尾多余的 `/`（保留根路径 `/` 或 `C:/`）。
4. **摘要计算**：按 `library_id.as_bytes()` + `b"\0"` + `normalized_path.as_bytes()` 计算 SHA-256，取前 8 字节编码为 16 位小写 hex。

**去重边界**：同一游戏库内若用户不小心配置了指向同一真实目录的两个路径（产出相同 `item_id`），扫描器按 `seen_ids: HashSet<String>` 去重，保留首次扫描到的记录并输出 `tracing::warn!`；不同游戏库即使指向同一物理目录，因 `library_id` 不同，产出不同的 `item_id`，各自独立存在。

### 3.3 多库 × 多目录源扫描规则与容错

核心入口：`pub fn scan(libraries: &[LibraryConfig], data_dir: &Path) -> Catalog`（纯同步阻塞函数，供启动阶段直接调用，也供 M3 在 `tokio::task::spawn_blocking` 中锁外调用）。

1. **目录源级容错**：
   - 对每个 `library.paths` 调用 `std::fs::read_dir(&source_path)`；
   - 若目录不存在、非目录或权限不足，记录 `ScanError { library_id, item_id: None, path, reason }`，递增该库 `error_count`，继续扫描下一个目录源。
2. **直接子目录过滤**：
   - 遍历 `read_dir` 结果；单条 `DirEntry` 异常记入 `scan_errors` 并继续；
   - 取得文件夹名 `folder_name`（`entry.file_name().to_string_lossy()`）：若以 `.` 开头（隐藏目录/文件），直接跳过；
   - 调用 `entry.symlink_metadata()` 检查类型：**仅收录真实目录（`file_type.is_dir()`）**，跳过常规文件与顶层符号链接，防止符号链接指向库外路径或形成循环。
3. **游戏目录体积与文件数统计（`measure_directory`）**：
   - 使用显式 `Vec<PathBuf>` 栈迭代遍历游戏目录，避免深层嵌套导致递归栈溢出；
   - 对每个子项调用 `entry.symlink_metadata()`（**不跟随符号链接**）：
     - 符号链接：直接跳过（不跟随、不计入 `file_count` / `size_bytes`），与 M2 流式 ZIP 打包跳过符号链接的安全口径严格一致；
     - 常规文件：`file_count += 1`，`size_bytes = size_bytes.saturating_add(meta.len())`；
     - 子目录：压栈继续遍历；
     - 单个不可读子目录或文件：记入 `ScanError { library_id, item_id: Some(item_id), path, reason }`，递增该库 `error_count`，继续统计其余文件而不丢弃该游戏。

### 3.4 `<data_dir>/meta/<item_id>/` 读取与降级策略

对每个扫描到的游戏目录，只读访问 `<data_dir>/meta/<item_id>/`（绝不向游戏源目录或 `data_dir` 写入任何文件）：

1. **`meta.json` 解析与降级**：
   - 定义反序列化结构 `RawMetaFile`：要求存在 `schema_version: u32`，其余字段均为可选且带 `#[serde(default)]`（未知扩展字段默认忽略，兼容 Phase 2 刮削插件可能写入的附加字段）。
   - **文件不存在（`ErrorKind::NotFound`）**：正常无元数据场景，**不产生 `ScanError`**；`has_metadata = false`，`title = folder_name`，`sort_title = title`，其余字段为空/默认。
   - **IO 读取失败 / JSON 语法或类型错误 / `schema_version != 1`**：
     - 记入 `ScanError { library_id, item_id: Some(item_id), path: meta_json_path, reason }`，递增该库 `error_count`；
     - **降级收录该游戏**：`has_metadata = false`，按 `folder_name` 作为 `title` 正常收录，并继续扫描其 `assets/` 目录。
   - **合法 `meta.json`（`schema_version == 1`）**：
     - `has_metadata = true`；
     - `title`：若 `raw.title` 存在且 `trim()` 非空则采用，否则回退 `folder_name`；
     - `sort_title`：若 `raw.sort_title` 存在且 `trim()` 非空则采用，否则回退 `title`；
     - `steam.tags`：对每个标签执行 `trim()` 并过滤空字符串。
2. **5 类资产槽位自动发现**：
   - 扫描目录：`<data_dir>/meta/<item_id>/assets/`；目录不存在时直接返回空 `BTreeMap`，不报错。
   - 固定槽位：`cover_p`、`cover_wide`、`hero`、`logo`、`icon`。
   - 对每个槽位按扩展名优先级依次检查常规文件：`.png` → `.webp` → `.jpg` → `.jpeg`；通过 `symlink_metadata()` 确认为常规文件（`is_file()`，拒绝符号链接），命中首个即存入 `assets`。

### 3.5 排序规则与 `ETag` 生成策略

1. **排序规则**：
   - `Catalog.games` 按以下复合键升序排列，保证跨运行、同名多实例顺序完全稳定：
     1. `sort_title.to_lowercase()`
     2. `sort_title`
     3. `library_id`
     4. `id`（`item_id`）
   - 排序完成后再构建 `games_by_id: HashMap<String, usize>`，保证下标与最终列表一致。
2. **`ETag` 生成策略**：
   - 采用内容感知的确定性强 ETag，格式为：`"\"catalog-<game_count>-<digest16>\""`（例如 `"\"catalog-42-9f8e7d6c5b4a3210\""`）。
   - `digest16` 为对以下有序内容做 SHA-256 后的前 8 字节小写 hex：
     - 所有 `LibrarySnapshot`（`id`、`name`、`game_count`、`path_count`、`error_count`）；
     - 排序后的所有 `GameRecord` 公开摘要字段（`id`、`library_id`、`folder_name`、`has_metadata`、`title`、`sort_title`、`version`、`summary`、`size_bytes`、`file_count`、`launch`、`steam`、`external_ids`、以及每个已发现资产的槽位名 + 文件长度 + 修改时间戳）；
     - `scan_errors`（`library_id`、`item_id`、`path`、`reason`）。
   - **优势**：同秒内修改元数据或封面后执行 `rescan` 必定产出新 `ETag`；无任何变更的重复 `rescan` 则保持 `ETag` 不变，最大化命中 `304 Not Modified`。

---

## 4. 施工阶段拆分

为保证施工可追踪、每完成一个阶段即刻同步更新 `progress.md`，M1 分为 4 个顺序阶段执行：

| 阶段 | 施工内容 | 涉及文件 | 阶段完成标志 |
| --- | --- | --- | --- |
| **阶段 1：测试依赖与模块骨架** | 在 `Cargo.toml` 补充 `[dev-dependencies] tempfile = "3"`；在 `src/main.rs` 挂载 `mod config;` 与 `mod catalog;` | `Cargo.toml`、`src/main.rs` | 模块结构就绪，保持单 Crate 扁平结构 |
| **阶段 2：配置模块实现与单测** | 实现 `src/config.rs`（`CliArgs`、`FileConfig`、`AppConfig`、4 层优先级合并、互斥与字段校验、相对路径解析、`reload_libraries()`）并编写 C1–C7 单元测试 | `src/config.rs` | `cargo test config::` 全部通过，更新 `progress.md` |
| **阶段 3：扫描索引引擎实现与单测** | 实现 `src/catalog.rs`（核心内存结构、跨平台 `item_id` 规范化、多库多目录只读扫描与容错、显式栈体积统计与软链跳过、`data/meta/` 降级与资产槽位发现、排序、内容感知 `ETag` 与 UTC 时间戳）并编写 S1–S12 单元测试 | `src/catalog.rs` | `cargo test catalog::` 全部通过，更新 `progress.md` |
| **阶段 4：全量静态检查与验收收尾** | 运行 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`；补齐 `progress.md` 验证记录与 `docs/mvp-v1-progress.md` 状态更新 | `progress.md`、`docs/mvp-v1-progress.md` | 全部检查与测试零警告全绿 |

---

## 5. 测试计划与验收标准

### 5.1 单元测试用例矩阵（`cargo test`）

#### A. `config.rs` 用例矩阵

| 编号 | 场景 | 预期结果 |
| --- | --- | --- |
| C1 | 解析完整 `arcadock.toml`（多库 × 多路径） | 成功加载，相对路径基于配置文件目录解析 |
| C2 | 合并优先级校验（CLI > Env > TOML > 默认值） | 覆盖顺序严格生效，未传项回退下层 |
| C3 | 快捷单目录模式（仅 `--repo-dir`） | 合成 `id="default"`, `name="游戏库"`, 单路径 |
| C4 | 互斥与缺失校验（同时传 `--config` 与 `--repo-dir`；两者皆缺） | 均返回明确 `ConfigError` |
| C5 | `libraries` 校验失败集（空库列表、`id` 含大写/空格/非法符号、`id` 重复、`name` 空白、`paths` 为空、未知字段） | 均返回对应 `ConfigError` |
| C6 | 空串 `admin_token` 归一化 | 视为 `None`（禁用 `rescan`） |
| C7 | `reload_libraries()` 重载 | 修改 TOML 后返回新库定义；改坏 TOML 返回 `Err` |

#### B. `catalog.rs` 用例矩阵

| 编号 | 场景 | 预期结果 |
| --- | --- | --- |
| S1 | 多游戏库 × 多目录源合并扫描 | 跨盘/跨目录游戏正确合并，`LibrarySnapshot` 计数准确 |
| S2 | 自由目录名（中文/空格/括号）与同名多实例共存 | 同库不同目录源及不同库同名游戏均独立收录，`item_id` 互异 |
| S3 | `item_id` 稳定性 | 同目录不同路径写法（斜杠、尾部 `/`、相对路径）产出相同 `item_id`；换 `library_id` 后变化 |
| S4 | 隐藏项与顶层非目录项过滤 | `.hidden` 目录与顶层普通文件均被跳过 |
| S5 | 离线/不存在目录源容错 | 记录 `ScanError`（`item_id: None`），递增库 `error_count`，其余目录源正常收录 |
| S6 | 无 `meta.json` 降级收录 | `has_metadata = false`，`title = folder_name`，`sort_title = folder_name`，无 `ScanError` |
| S7 | 合法 `meta.json`（v1）加载与回退 | 正确合并 `launch`/`steam`/`external_ids`；缺省 `title`/`sort_title` 按规则回退 |
| S8 | 损坏 `meta.json` 与 `schema_version != 1` | 记入 `ScanError`（带 `item_id`），游戏仍按目录名降级收录 |
| S9 | 5 类资产槽位自动发现与优先级 | `.png` 优先于 `.webp`/`.jpg`，忽略非约定文件名，仅收录常规文件 |
| S10 | `size_bytes` 与 `file_count` 递归统计 | 嵌套子目录内常规文件计数与字节总和准确 |
| S11 | 符号链接边界（目录内文件/目录软链与环路） | 跳过符号链接、不逃逸、不死循环、不计入 `size_bytes`/`file_count`（Windows 无 symlink 权限环境显式处理） |
| S12 | 排序规则与 `ETag` 稳定性/敏感性 | 按 `sort_title` 大小写不敏感升序；无变更重扫 `ETag` 不变，变更元数据/游戏/封面后 `ETag` 变化 |

### 5.2 M1 验收标准（DoD）

1. `src/config.rs` 与 `src/catalog.rs` 实现符合本设计文档及 `AGENTS.md` 硬约束（单 Crate 扁平结构、无数据库、源目录只读零污染）。
2. 上述 C1–C7、S1–S12 自动化测试全部通过。
3. `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿（若本机尚未安装 Rust 工具链，则在 `progress.md` 明确记录待验证环境项）。
