# 压缩包归档源支持（archive-source-support）设计方案

> 状态：**待实现（已按交互审阅修订，等待确认）**
> 分支：`feature/archive-source-support`
> 关联进度：[progress.md](progress.md)

---

## 1. 目标与背景

当前 Arcadock 仅支持将免安装 PC 游戏文件夹识别为 `SourceKind::Directory`，下载时通过实时流式打包（ZIP64 Store 模式）对外分发。在实际 NAS 归档场景中，用户往往还存有大量 `.zip`、`.7z`、`.rar`、`.tar.*` 压缩包（包括单文件直铺、多卷分包，以及“每款游戏一个目录内放单个归档”的包裹式存放习惯）。

本功能旨在：
1. **开箱即用扫描托管归档包**：遵循“放进目录即检索”原则，默认开启归档扫描（`scan.include_archives = true`），无需用户先展开高级折叠菜单手动勾选；在不解压的情况下识别直铺归档、多卷分卷组及包裹式归档目录。
2. **原生 HTTP Range 断点续传直下**：单文件归档、包裹式单文件归档与多卷分卷均直接走文件直传，提供 `GET`/`HEAD`、`Accept-Ranges: bytes`、`206 Partial Content`、`If-Range` 等标准续传能力，杜绝二次套娃 ZIP 打包导致的进度丢失、断网作废与多倍本地临时空间浪费。
3. **奠定多平台 ROM 托管底座**：为后续 Phase 3 扩展主机/掌机单文件 ROM 托管复用统一的 `SourceKind` 抽象与单文件分发链路。

**硬性约束**（遵循 [docs/positioning.md](../../positioning.md)）：
- 游戏库源目录严格只读、零侵入；不向源目录写入任何文件，也不在服务端临时解压归档。
- 元数据（`meta.json`）与封面资产继续统一收口至 `<data_dir>/meta/<item_id>/`。
- 不引入外部数据库服务，SQLite 保持既有 `SCHEMA_VERSION = 2`。

---

## 2. Jellyfin 对照与 UX 设计说明

对照 [docs/positioning.md](../../positioning.md)「Jellyfin 功能对照参考」中 `Server > Libraries`、前台浏览与 Item 详情页范式：

- **对齐点**：
  - 如同 Jellyfin 无需先去高级设置勾选“允许扫描 `.mkv`”，归档扫描默认开启；在「编辑游戏库 → 扫描规则」折叠区保留库级开关作为降噪逃生舱，并在实时「扫描预览」中展示可读中文源类型标签。
  - 在游戏详情页展示容器/文件元信息，多卷归档以多部分（Multi-part）条目列表形式清晰呈现每一卷及对应大小。
- **刻意差异点**：
  - **单文件归档**（含直铺与包裹式单目录归档）：详情页主按钮为「下载归档 (`<FORMAT>`)」，原生支持总进度条与 HTTP `Range` 断点续传。
  - **多卷归档**：**不做二次套娃流式 ZIP 打包**（避免丢失总进度、断网作废与本地 3 倍解压空间）。主按钮为「下载全部分卷（共 N 卷）」（前端按序间隔触发各分卷原生直链下载），下方「包含内容」区块提供每卷独立的「下载此卷」直链。
  - **前台卡片与列表轻量区分**：海报/宽幅卡片不在封面上贴遮挡主视觉的角标，而是在卡片下方大小信息旁追加极克制的格式标识（如 `4.2 GB · 7Z`）；列表视图展示 `<FORMAT>` 胶囊，解决同名文件夹与备份包共存时无法分辨的问题。
  - **视觉风格**：遵循 Fluent Design 2。

---

## 3. 领域模型与存储设计

### 3.1 `core/src/catalog/model.rs`

1. `SourceKind` 新增 `Archive` 变体（序列化为 `"archive"`）：
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
   #[serde(rename_all = "snake_case")]
   pub enum SourceKind {
       Directory,
       Archive,
   }
   ```
2. **统一三种归档形态的 `GameRecord` / `StoredGame` 表示**（始终保持全局不变式 `id == compute_item_id(library_id, &game.root_path)`）：

   | 归档形态 | 示例 | `root_path` | `folder_name` | `components`（存储层） | `size_bytes` / `file_count` |
   | --- | --- | --- | --- | --- | --- |
   | 直铺单文件归档 | `Galgame/White Album 2.7z` | 该归档文件路径 | 去扩展名主干名（`White Album 2`） | 空 `[]` | 文件大小 / `1` |
   | 直铺多卷归档 | `Galgame/Steins Gate.part1.rar` + `part2.rar` | 自然排序首卷文件路径 | 去卷后缀主干名（`Steins Gate`） | 全部分卷（`kind = Some("volume")`，`name` 为分卷文件名，`root_path` 为各卷路径） | 各卷大小之和 / 卷数 |
   | 包裹式归档目录（单文件） | `白色相簿2/release.rar` | **外层目录路径**（确保与旧库 `item_id` 100% 一致，元数据与封面零丢失） | 外层目录名（`白色相簿2`，不退化为 `release`） | 1 条内部记录（`kind = Some("archive")`，保存真实归档文件路径、文件名与大小） | 该归档文件大小 / `1` |
   | 包裹式归档目录（多卷） | `Hades/part1.rar` + `part2.rar` | **外层目录路径** | 外层目录名（`Hades`） | 全部分卷（`kind = Some("volume")`） | 各卷大小之和 / 卷数 |

   > 包裹式单文件归档通过复用既有 `components_json` 存储 1 条 `kind = Some("archive")` 内部记录，**无需升级 SQLite Schema**；对外 API 序列化 `components` 时过滤掉该内部单文件槽（对外返回 `[]`），主下载与 `source_file_name` / `archive_format` 直接读取该内部记录。

3. `ScanPreviewItem` 新增 `pub source_kind: SourceKind`。

### 3.2 `core/src/db.rs`

`games` 表中 `source_kind TEXT NOT NULL DEFAULT 'directory'` 列已存在，**无需升级 SQLite Schema**（保持 `SCHEMA_VERSION = 2`）。仅在写入绑定与行解码处补充：
- `SourceKind::Archive => "archive"`
- `"archive" => SourceKind::Archive`

### 3.3 `core/src/config.rs`

`ScanConfig` 新增配置项，**默认值为 `true`**（自定义 serde default 函数返回 `true`，`ScanConfig::default()` 中为 `true`）：
```rust
#[serde(default = "default_include_archives")]
pub include_archives: bool,
```
保留为库级降噪逃生舱开关：若个别老库在分类目录下混放大量非游戏工具压缩包，管理员可手动关闭或配置 `exclude_patterns`。

---

## 4. 归档识别与分卷聚合规则

### 4.1 支持格式（不区分大小写）

- **单扩展名**：`.zip`、`.7z`、`.rar`、`.tar`、`.tgz`、`.txz`、`.tzst`、`.tbz2`
- **复合扩展名**：`.tar.gz`、`.tar.xz`、`.tar.zst`、`.tar.bz2`

### 4.2 分卷组识别

在同一目录下，将属于同一归档的分卷按规范组名聚合为单个游戏条目，避免扫描出重复卡片：

| 分卷命名模式 | 示例 | 规范组名 |
| --- | --- | --- |
| `*.part<N>.rar` | `Game.part1.rar`、`Game.part02.rar` | `Game` |
| `*.7z.<NNN>` | `Game.7z.001`、`Game.7z.002` | `Game` |
| `*.zip.<NNN>` | `Game.zip.001`、`Game.zip.002` | `Game` |
| `*.rar` + `*.r<NN>` | `Game.rar`、`Game.r00`、`Game.r01` | `Game` |
| `*.zip` + `*.z<NN>` | `Game.zip`、`Game.z01`、`Game.z02` | `Game` |

- 分卷组内按卷序自然排序（首卷 `.rar` / `.zip` 排在 `.r00` / `.z01` 之前；数值卷号按整数比较，避免 `part10` 排在 `part2` 前）。
- 直铺多卷取排序后的首文件作为 `root_path`；包裹式多卷保持外层目录为 `root_path`。若目录内仅存在孤立后续分卷（缺失首卷），仍按同组聚合并以自然排序首文件确定身份，保证 `item_id` 稳定可预测。

### 4.3 与三种 `ScanMode` 及既有规则的兼容矩阵

当 `scan.include_archives == true`（默认）时启用归档文件发现：

| 场景 | 判定结果 |
| --- | --- |
| 库根目录（深度 0）直属归档（组） | `SourceKind::Archive`（`matched_by`: `"archive_file"` / `"archive_volume"`） |
| `ScanMode::Flat` | 库根目录第一层的子目录（`Directory`）与归档组（`Archive`）均为游戏 |
| `ScanMode::FixedDepth` | 深度等于 `depth` 处的子目录（`Directory`）与归档组（`Archive`）均为游戏；深度 `< depth` 的目录仅作分类目录，不采集归档 |
| `ScanMode::Auto`：命中 `exclude_patterns` 或 `.arcadock-ignore` | `Ignore` |
| `ScanMode::Auto`：命中 `force_category_paths`，或同时含子目录与归档，或无子目录但含 **≥ 2 个独立归档组** | `Category`（递归子目录并采集直属归档组） |
| `ScanMode::Auto`：无子目录、无其他非归档 payload 文件（允许伴随 `.txt`/`.md`/`.url`/`.nfo`/`.ini`/图片/隐藏文件及 `.arcadock-game` 标记），且**恰好仅含 1 个归档组** | **包裹式归档 `SourceKind::Archive`**（`matched_by`: `"wrapped_archive"` / `"wrapped_archive_volume"`）；`root_path` 与 `folder_name` 保留外层目录，分发直指内部归档文件 |
| `ScanMode::Auto`：目录除归档外还混有其他非归档 payload（如 `.exe`、`.pdf`、`.pak` 等），或含引擎/组件子目录，或命中 `force_game_paths` 且不满足包裹式归档条件 | `Game(SourceKind::Directory)`（整目录打包不漏文件） |

- `exclude_patterns` 同时对归档文件名与相对路径生效（例如配置 `tools.zip` 可单独排除共享工具包）。
- 当 `scan.include_archives == false` 时，完全退回仅扫描目录的既有行为。
- **既有单测同步**：同步更新 `core/src/catalog/tests.rs` 中依赖 `ScanConfig::default()` 的旧夹具（如 `ZipTools`、`ZipGame`、`SevenZipGame`、`Rar` 等），覆盖默认开启归档扫描与包裹式归档的新预期，并补充 `include_archives = false` 回归用例与 `exclude_patterns` 排除用例。

---

## 5. 分发机制与安全边界

### 5.1 单文件归档 / 包裹式单文件 / 多卷单卷直下

在 `core/src/distribution.rs` 新增 `download_file(id, file_path, request)`：
- 新增 `canonical_game_file(&path)`：严格校验目标为普通文件（非目录、FIFO 或符号链接）且祖先路径无符号链接重定向，防止路径穿越与链接逃逸。
- 复用 `tower_http::services::ServeFile::new(canonical).oneshot(request)` 原样输出，原生支持：
  - `GET` 与 `HEAD`
  - `Accept-Ranges: bytes`
  - `Range`（返回 `206 Partial Content` 或 `416 Range Not Satisfiable`）
  - `Content-Length`、`Last-Modified`、`If-Range` 断点续传
- 按扩展名设置 `Content-Type`（`.zip` → `application/zip`、`.7z` → `application/x-7z-compressed`、`.rar` → `application/vnd.rar`、`.tar` → `application/x-tar`、`.tar.gz`/`.tgz` → `application/gzip` 等，兜底 `application/octet-stream`）。
- 设置 `Content-Disposition: attachment; filename="..."; filename*=UTF-8''...`，保留原始归档文件名与扩展名（不再强拼 `.zip`）。
- 设置 `Cache-Control: private, no-cache` 与 `Vary: Cookie`。

### 5.2 多卷整包请求拒绝与目录源下载

- **多卷归档未指定 `?component=` 请求 `/api/v1/games/{id}/download`**：明确返回 **`400 Bad Request`**（提示多卷归档需指定分卷组件下载），**不做二次流式 ZIP 打包**。
- **目录源下载**：保持既有 `StreamingZipWriter` 行为完全不变。
- **可执行文件扫描接口**：`GET /api/v1/admin/games/{id}/executables` 遇到 `SourceKind::Archive` 时直接返回 `200 OK` 与 `{"executables": []}`，不报 404/500。

---

## 6. API 契约变更（向后兼容）

| 接口 | 变更说明 |
| --- | --- |
| `GET /api/v1/games` | 每条游戏对象新增 `source_kind`（`"directory"` \| `"archive"`）及可选 `archive_format`（仅归档源返回，如 `"7z"` / `"zip"` / `"rar"` / `"tar.gz"`） |
| `GET /api/v1/games/{id}` | 返回 `source_kind`、可选 `archive_format`、可选 `source_file_name`（单文件归档文件名，多卷或目录源省略）；单文件包裹式归档的 `components` 对外过滤返回 `[]`，多卷归档返回 `kind = "volume"` 分卷数组 |
| `GET` / `HEAD /api/v1/games/{id}/download` | 单文件归档（含包裹式单文件）直传；多卷归档按 `?component=<volume_name>` 直传（缺省返回 `400 Bad Request`）；目录源保持流式 ZIP |
| `POST /api/v1/admin/libraries/scan-preview` | `items[]` 每项新增 `source_kind` |

---

## 7. Web 前端交互设计

1. **`web/src/components/GameCard.vue`**
   - **海报 / 宽幅卡片**：不在封面上叠加遮挡角标，在卡片底部大小信息后追加极克制的格式标识（如 `4.2 GB · 7Z`），仅归档源显示。
   - **列表视图**：在次要信息行展示 `<FORMAT>` 胶囊（如 `7Z` / `RAR` / `ZIP`），方便同名文件夹与备份包共存时一眼分辨。
2. **`web/src/components/LibraryEditorDialog.vue`**
   - 在「扫描规则」折叠区新增「扫描压缩包归档」开关（绑定 `scan.include_archives`，默认开启），附简短格式说明；当关闭时在规则摘要中提示「不含压缩包」。
   - 扫描预览结果列表将 `matched_by` 映射为可读中文标签（如「归档包」「分卷归档」「包裹归档」「游戏目录」），原始 `matched_by` 置于 `title` 属性供高级排查。
3. **`web/src/views/GameDetailView.vue`**
   - 元数据行按形态清晰展示：
     - 目录源：`源目录名：<folder_name>`
     - 单文件归档：`归档文件：<source_file_name>`
     - 多卷归档：`分卷归档：<N> 卷`
   - 主下载按钮按类型展示：
     - 目录源：`下载游戏 (ZIP)`
     - 单文件归档：`下载归档 (<FORMAT>)`（如 `下载归档 (7Z)`）
     - 多卷归档：`下载全部分卷（共 N 卷）`（前端按序间隔触发各分卷原生下载，带短暂防连点保护）
   - 「包含内容」区块 `componentLabels` 增加 `volume: '分卷'`，多卷每项提供「下载此卷」原生 `<a download>` 按钮。
4. **`web/src/components/GameManageDrawer.vue`**
   - 当 `game.source_kind === 'archive'` 时，**直接隐藏**「自动发现可执行文件」下拉框与「刷新候选」按钮，仅保留手动输入框（`launch.exe` / `working_dir`）与简明说明文案（归档源无法自动扫描压缩包内文件，可手动填写解压后相对路径）。

---

## 8. 分阶段实施计划与验收标准

| 阶段 | 主要内容 | 验证门禁 |
| --- | --- | --- |
| 阶段 1 | 数据模型、配置与 SQLite 持久化（`SourceKind::Archive`、`ScanConfig.include_archives` 默认 `true`、`db.rs` 编解码） | `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、相关单元测试 |
| 阶段 2 | 归档发现、分卷聚合、包裹式归档识别与扫描器（`catalog/{classification,discovery,scanner,tests}.rs`） | 覆盖直铺单文件、复合扩展名、5 类分卷、包裹式归档（单文件/多卷/混合目录）、3 种 `ScanMode`、`include_archives = false` 与 `exclude_patterns` 单测 |
| 阶段 3 | 归档 Range 断点续传分发、多卷 `400` 校验与 API 集成（`distribution.rs`、`api/{catalog,admin_games,mod}.rs`、`core/tests/http.rs`） | `GET`/`HEAD`/`Range` 206/416、中文 `Content-Disposition`、符号链接拒绝、包裹式单文件直传、多卷缺省 `400` 与单卷直传、`executables` 空列表集成测试 |
| 阶段 4 | Web 前端集成、Mock 夹具与端到端闭环验收（`web/`、`web/verify/`） | `pnpm --dir web run typecheck`、`pnpm --dir web run build`、`web-ui-verify` 多模态截图验收（含 `GameCard` 格式标识、扫描预览中文标签、详情页单文件/多卷视图、`GameManageDrawer` 隐藏自动发现控件）与本地实机 HTTP Range 206 抽验 |
