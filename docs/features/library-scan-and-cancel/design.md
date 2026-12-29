# 游戏库管理加载优化、扫描提速与分阶段进度、任务即时取消修复

> 状态：待实现（方案待确认）
> 分支：`fix/library-scan-and-cancel`

## 1. 背景与问题根因分析

基于当前仓库源码与“治标 vs 治本”二次深度审查，三个问题的底层根因如下：

### 1.1 进入游戏库管理界面时，前几秒显示空库

- **根因（库列表接口与挂载盘 I/O 硬耦合）**：游戏库配置（名称、路径字符串、扫描/刮削配置）与统计数据全部存储在本地 SQLite 与内存 `Catalog` 中，理论上 `< 1ms` 即可返回。但 `core/src/api/admin_libraries.rs` 中 `library_rows()` 把实时同步磁盘探活（`fs::metadata()` + `fs::read_dir()`）硬塞进了 `GET /api/v1/admin/libraries` 的同步响应链路。只要任意一个挂载盘在休眠、SMB/NFS 延迟较高或正在被扫描占满 I/O，整个接口就会被阻塞数秒。
- **叠加表现**：`web/src/components/console/ConsoleLibraries.vue` 初始 `libraries = ref([])`，首次请求返回前既未复用内存中已有的 `catalog.libraries`，也无加载骨架屏，直接渲染成仅剩“添加游戏库”按钮的空库界面。

### 1.2 扫描游戏库在无进度的“扫描游戏目录”阶段卡很久且速度极慢

- **发现阶段零进度回调**：`core/src/catalog/scanner.rs` 的 `scan_single_library_with_progress()` 直到整个 `discover_games()` 结束后才首次调用 `on_progress()`，发现阶段前端 `scan_progress` 始终为 `null`，界面只能停留在无数字的“正在发现游戏目录…”。
- **增量扫描无差别全量重测**：即便用户触发的是增量扫描（`Incremental`）或补齐元数据（`FillMissing`），现有实现仍对**所有已有游戏**重新执行完整的 `measure_directory()`，把未变化的几十万个小文件逐一 `stat` 一遍，是扫描极慢的核心元凶之一。
- **全链路单线程串行 I/O**：`core/src/catalog/discovery.rs` 的 `discover_games()` 与 `scanner.rs` 的 `measure_directory()` 均为完全单线程串行调用 `fs::read_dir` / `metadata`，在高延迟网络存储（SMB/NFS）或深层目录树下 RTT 逐次累加。

### 1.3 扫描阶段和刮削阶段点击取消无反应，长时间停留在“取消中…”

- **扫描阶段无取消机制**：后端扫描链路没有独立取消令牌（`AtomicBool`）与取消 API；前端在扫描阶段也缺少取消入口，且扫描完成后会自动拉起刮削任务。
- **刮削阶段未中断在途任务且收尾阻塞**：
  - `core/src/plugin/jobs/mod.rs` 的 `cancel_job()` 仅通过 `watch::Sender<bool>` 停止派发新游戏；
  - 已派发并在运行中的最多 8 个 `scrape_item` worker 内部并未监听 `cancelled` 信号（在 `run_local` 排队等待与 `scrape.rs` provider 循环中同样未检查取消）；
  - `persist_results()` 收到取消信号后仍阻塞等待已派发 worker 返回并落库，导致 `run_job()` 长时间无法进入 `ScrapeJobStatus::Cancelled` 终态，前端一直停在“取消中…”且进度继续上涨。
- **前端弹窗锁死**：`LibraryJobDialog.vue` 的 `close()` 在 `tasks.cancellingJobs` 非空时直接禁止关闭弹窗，取消一旦稍慢就会把用户锁死在弹窗里。

## 2. 目标与边界

### 目标

1. **彻底解耦库列表与磁盘探活**：`GET /api/v1/admin/libraries` 恒定毫秒级返回，绝不受任何挂载盘 I/O 拖慢；路径在线/离线状态独立异步探测并带短 TTL 缓存。
2. **扫描治本提速与全阶段可观测**：增量/补齐扫描跳过未变化目录的重复全量测量，叠加受控并发显著降低扫描耗时；发现阶段与测量阶段全程实时上报分阶段进度。
3. **两阶段全链路即时取消**：扫描与刮削均提供明确取消入口，取消检查深入目录/文件循环与在途 HTTP 请求，点击后秒级（理想毫秒级）中断并安全收敛，且不锁死前端弹窗。

### 边界（非目标）

- 不改变现有游戏识别分类规则、包装目录判定语义与最终排序确定性。
- 不引入外部数据库或重型前端状态库。
- 严格遵守游戏库源目录只读约束。
- 取消扫描时**不脏写** SQLite、**不替换**内存 `Catalog`、**不触发**自动刮削。

## 3. Jellyfin 功能对照

对照 `docs/positioning.md`「Jellyfin 功能对照参考」中 `Server > Libraries` 与任务停止（Stop Task）体验：

- **对齐点**：
  - 管理页加载期间不闪现空库，即时展示已有库列表与状态；
  - 扫描与刮削全过程展示实时进度信息，消除无反馈黑盒等待；
  - 任意运行中阶段均提供随时可用的停止/取消动作，并尽快收敛到终态。
- **刻意差异点**：
  - 在 `LibraryJobDialog` 与 `TaskFloatWidget` 内联展示“扫描 + 刮削”两阶段进度与取消按钮，无需用户跳转到独立的 Scheduled Tasks 页面即可完成监控与中断操作。

## 4. 详细技术方案

### 子方案 A：彻底解耦库列表与路径磁盘探活（治本替代“主接口并发探活”）

> 二次审查结论：若仅把 `library_rows()` 内的探活改成并发，只要有哪怕 1 个盘慢（如休眠唤醒 5 秒），主接口仍会被这 1 个盘卡死 5 秒。因此改为彻底解耦。

- **后端主接口零外部盘 I/O（`core/src/api/admin_libraries.rs`）**：
  - `GET /api/v1/admin/libraries`、`GET /api/v1/admin/libraries/{id}` 及库增删改响应**只读本地 SQLite + 内存 `Catalog`**，恒定毫秒级返回；
  - 每个路径附带内存短 TTL 缓存中的健康状态（向后兼容保留 `exists`、`is_dir`、`readable`，新增 `checked: bool` 与 `status: "online" | "offline" | "unknown"`；未探测过时 `checked: false`、`status: "unknown"`），绝不在主接口同步触发外部盘 `fs::metadata` / `fs::read_dir`。
- **独立异步健康探测接口（`GET /api/v1/admin/libraries/health`）**：
  - 新增管理员接口 `GET /api/v1/admin/libraries/health`，对所有库路径使用受控并发（`std::thread::scope`，并发上限 8）执行 `fs::metadata` + `fs::read_dir`；
  - 更新服务端内存短 TTL 缓存（如 15 秒；库增删改时立即失效缓存）并返回各库路径健康状态。
- **前端（`web/src/components/console/ConsoleLibraries.vue`、`ConsoleLibraryCards.vue`、`web/src/api/libraries.ts`）**：
  - 首次进入管理页时，快速拉取零磁盘 I/O 的 `api.adminLibraries()`（若内存 `catalog.libraries` 已有数据则先行复用秒出卡片，避免闪烁；若全空且加载中则展示加载态而非空库）；
  - 库列表渲染后异步调用 `api.adminLibrariesHealth()` 局部回填路径健康状态，探测完成前健康徽章显示“检测中…”，彻底不阻塞列表展示与任何管理操作。

### 子方案 B：增量跳过未变目录 + 受控并发 + 全阶段实时进度（治本替代“纯加多线程”）

> 二次审查结论：仅加多线程只能按并发度线性缩放耗时，仍会在每次增量扫描时重复 `stat` 几十万个未变化小文件。因此加入增量复用跳过机制。

- **扩展 `ScanProgress`（`core/src/catalog/model.rs`）**：
  - 向后兼容新增字段：
    - `phase: ScanPhase`（`discovering` / `scanning`）
    - `scanned_dirs: usize`
    - `discovered_games: usize`
    - `cancelling: bool`
  - 保留原有 `processed`、`total`、`current_item` 字段。
- **发现阶段实时进度与并发探测（`core/src/catalog/discovery.rs`）**：
  - 在 `discover_games()` 中增加节流进度回调（如每 120ms 或按批次上报 `scanned_dirs`、`discovered_games` 与 `current_item`）；
  - 对目录探测采用受控并发（保持与原单线程完全一致的分类规则、包装目录探测与确定性输出顺序）。
- **增量扫描免重复测量（`core/src/catalog/scanner.rs`、`core/src/api/admin_scan.rs`、`core/src/api/mod.rs`）**：
  - 将 `LibraryScanMode`（`Incremental` / `FillMissing` / `ReplaceAll`）透传给 `scan_library`；
  - 在 `GameRecord` 中缓存顶层目录修改时间 `root_mtime: Option<SystemTime>`（运行时内存缓存，无需破坏性 schema 迁移；后续若需跨重启持久化再另评估最小可选列）；
  - 在 `Incremental` / `FillMissing` 模式下，对已存在的目录型游戏（`SourceKind::Directory`）比对既有记录与当前顶层目录的 `mtime`（且 `root_path`、`source_kind` 未变）：未变化时直接复用既有 `(size_bytes, file_count, components)`，仅重新读取轻量的 `<data_dir>/meta/<id>/meta.json`（单文件 ROM/Archive 仅 1 次 `stat`，照常即时测量）；
  - 新发现游戏、顶层目录 `mtime` 发生变化、或用户选择 `ReplaceAll`（全部刷新）时，执行完整 `measure_directory()`。
- **测量阶段受控并发与诊断日志（`core/src/catalog/scanner.rs`）**：
  - 对需要完整测量的游戏采用受控并发（如 4 线程）并原子累加进度；
  - 完成后统一排序保证确定性，并输出发现耗时、测量耗时、复用命中数与完整测量数的 `tracing::info!` 日志。
- **前端适配（`web/src/api/libraries.ts`、`web/src/state/tasks.ts`、`LibraryJobDialog.vue`、`TaskFloatWidget.vue`、`ConsoleLibraryCards.vue`）**：
  - 发现阶段显示“正在发现游戏目录 · 已扫描 X 个目录，发现 Y 款游戏”；测量阶段显示 `processed / total (percent%)`；取消中显示“取消中…”。

### 子方案 C：扫描与刮削全链路即时取消（补齐所有隐蔽死角）

- **扫描阶段取消**：
  - 每次扫描创建独立的 `Arc<AtomicBool>` 取消令牌（避免旧取消标志误杀后续新扫描）；`LibraryScanState` 维护当前取消令牌与 `cancelling: bool`；
  - 新增管理员接口 `POST /api/v1/admin/libraries/{id}/scan/cancel`（幂等返回当前状态）；
  - 取消检查深入：
    - `discover_games()`：每个目录及 `read_dir` 每 256 项检查一次 `AtomicBool`；
    - `measure_directory()`：每个目录及每 256 个文件检查一次 `AtomicBool`；
    - `scan_single_library_with_progress()`：每个游戏处理前检查一次 `AtomicBool`；
    - 确保哪怕卡在 10 万文件的单游戏目录也能毫秒级中止；
  - 取消后**不写 DB、不替换内存 `Catalog`**，且 `scan_and_scrape()` 在启动自动刮削前二次检查取消标志，彻底消除“取消扫描后仍拉起刮削”的竞态；
  - 前端在 `LibraryJobDialog.vue` 与 `TaskFloatWidget.vue` 的扫描阶段新增「取消扫描」/「取消」按钮并接入 `tasks.ts`。
- **刮削阶段取消**：
  - `core/src/plugin/jobs/mod.rs` 的 `scrape_item()` 在 `LocalSet` 内部对 `auto_scrape_with_batch(...)` 使用 `tokio::select!` 监听 `cancelled.wait_for(|c| *c)`；
  - 同时在 `run_local` 排队等待与 `core/src/plugin/scrape.rs` 的 provider 循环中检查取消信号，确保在途 `reqwest` HTTP 请求与排队任务毫秒级释放且不泄漏后台任务（`merge_and_write_meta` 已具备原子写盘与事务保护）；
  - `persist_results()` 收到取消信号后立即跳出循环，不再阻塞等待剩余在途 worker，使 `run_job()` 迅速持久化 `ScrapeJobStatus::Cancelled` 并移入历史；
  - **修复前端反直觉锁死**：移除 `LibraryJobDialog.vue` 中 `close()` 在 `tasks.cancellingJobs` 非空时禁止关闭弹窗的逻辑；取消请求（扫描或刮削）成功后立即主动触发 `refreshTaskState()`。

## 5. 分阶段实施计划

- **阶段 1：后端解耦探活、增量扫描复用、并发提速、分阶段进度与全链路取消**
  - 范围：`core/src/catalog/{model,discovery,scanner}.rs`、`core/src/api/{mod,admin_libraries,admin_scan}.rs`、`core/src/plugin/{jobs/mod,scrape}.rs` 及对应单元测试。
  - 核心改动：主接口零外部盘 I/O + 独立 `/admin/libraries/health` 短 TTL 缓存与并发探活；`ScanProgress` 分阶段扩展与节流回调；增量扫描 `mtime` 复用跳过重复测量；发现/测量受控并发与耗时/命中日志；扫描独立取消令牌、细粒度取消检查（每 256 项）与防自动刮削竞态；刮削 `select!` 即时中断与 `persist_results` 快速收尾。
  - 独立验证标准：通过 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与受影响单测（覆盖 `admin_libraries` 零外部探活、`/health` 缓存失效、扫描分阶段进度、增量复用命中与 `ReplaceAll` 重测、扫描取消不脏写且不拉起刮削、刮削在途取消迅速收敛）。
- **阶段 2：Web 前端管理页解耦加载、分阶段进度展示与取消交互**
  - 范围：`web/src/api/libraries.ts`、`web/src/state/tasks.ts`、`web/src/components/console/{ConsoleLibraries,ConsoleLibraryCards}.vue`、`web/src/components/{LibraryJobDialog,TaskFloatWidget}.vue`。
  - 核心改动：管理页内存复用 + 加载态 + 异步回填 `/health`（探测前显示“检测中…”）；分阶段扫描进度文案与取消状态；扫描取消入口；取消后立即刷新状态；移除取消中禁止关闭 `LibraryJobDialog` 的锁死逻辑。
  - 独立验证标准：通过前端类型检查与生产构建，并按 `web-ui-verify` Skill 完成相关视图截图与 `report.json` 验收。
- **阶段 3：端到端闭环自验与文档收口**
  - 范围：验证真实/贴近真实的库管理加载、扫描提速与分阶段进度、两阶段取消与弹窗关闭行为。
  - 独立验证标准：将实际命令与验证结果记入 `progress.md`，确认无无关改动与遗留问题。

## 6. 验收标准

1. 进入游戏库管理页时，`GET /api/v1/admin/libraries` 恒定毫秒级返回（不执行外部盘 I/O）；若已有游戏库首帧即呈现卡片，若无库且仍在加载则显示加载态；路径健康状态由 `/api/v1/admin/libraries/health` 异步回填，探测前显示“检测中…”。
2. 增删改游戏库后健康缓存立即失效，后续探测反映最新路径状态。
3. 扫描目录发现阶段即可看到实时递增的 `scanned_dirs` 与 `discovered_games`，不再长时间停留在无数字提示的“正在发现游戏目录…”。
4. 增量/补齐扫描对顶层目录 `mtime` 未变的已有目录型游戏直接复用既有统计，跳过重复全量 `measure_directory()`；`ReplaceAll` 模式强制完整重测。
5. 发现与测量阶段受控并发后耗时较串行基线明显缩短，且扫描结果与排序保持确定性一致。
6. 扫描阶段点击取消后（含卡在大量文件的单游戏目录场景），任务毫秒级/秒级中止，不写入 DB、不污染内存 `Catalog`、不触发自动刮削，独立取消令牌不误杀后续新扫描。
7. 刮削阶段点击取消后，在途与排队 worker 及 HTTP 请求立即中断，任务迅速持久化为 `cancelled` 并退出“取消中…”状态，不再继续上涨已处理计数。
8. 取消请求进行中，`LibraryJobDialog` 允许正常关闭，不会把用户锁死在弹窗内。
9. 定向门禁（`cargo fmt` / `cargo clippy` / Rust 测试 / Web 类型检查与构建 / `web-ui-verify`）全部通过。
