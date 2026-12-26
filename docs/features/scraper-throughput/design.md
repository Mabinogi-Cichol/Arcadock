# 刮削全链路吞吐量优化（scraper-throughput）设计方案

> 本文档定义 `scraper-throughput` 的瓶颈根因、第一性原理性能模型、Jellyfin 对照、零破坏不变量红线、分阶段优化架构（P0 / P1 / P2）与拆单回归验证路线。施工记录见 [progress.md](progress.md)，长期架构基线见 [docs/positioning.md](../../positioning.md)。
>
> **审计基线**：`main` 分支 `5f20b49`（经 Codex `gpt-6.2-sol` 只读审计，会话 `01a2ae2f-5af8-7bf0-8a6c-87da36749619`）。本方案包含 **P0 + P1 + P2** 全量设计，落盘后待用户确认再分阶段施工。

---

## 1. 背景与端到端瓶颈根因

### 1.1 宿主全链路瓶颈清单

当前刮削链路中，最有杠杆的瓶颈是两个全局 worker 将多源查询、图片下载与持久化串成了整条占位链路；其次是连接池生命周期过短、重复出站请求以及同库提交阶段的文件和 SQLite 写入放大。

| 环节 | 当前实现与代码证据 | 性能影响 |
| --- | --- | --- |
| **扫描入口与库锁** | [admin_scan.rs](../../../core/src/api/admin_scan.rs#L48)、[api/mod.rs](../../../core/src/api/mod.rs#L196)、[scanner.rs](../../../core/src/catalog/scanner.rs#L122)、[admin_plugins.rs](../../../core/src/api/admin_plugins.rs#L355) | 单库 `rescan_library` 返回 `202`，后台 `spawn_scans` 按库逐个等待扫描。`scan_and_scrape` 先完成目录扫描、SQLite 镜像和 Catalog 发布，再启动刮削；`Incremental` 仅指挑出 `!has_metadata` 条目，前置扫描仍遍历库、测量目录并读取本地元数据，且持有同库写锁，会阻塞已有刮削提交。显式批量刮削直接从 Catalog 取该库全部条目，绕过目录遍历，计量时必须与扫描分开。 |
| **批量任务调度** | [jobs.rs](../../../core/src/plugin/jobs.rs#L17)、[jobs.rs](../../../core/src/plugin/jobs.rs#L188)、[jobs.rs](../../../core/src/plugin/jobs.rs#L337)、[jobs.rs](../../../core/src/plugin/jobs.rs#L414)、[plugin/mod.rs](../../../core/src/plugin/mod.rs#L207) | `CONCURRENCY = 2` 同时限制单作业 `JoinSet` 和全局信号量；permit 包裹整个 `scrape_item`，等待限流重试、图片下载、库锁和 DB 期间均占位。`run_local` 用 `spawn_blocking` + `Handle::block_on` 运行非 `Send` Lua future，网络等待期间持续占用 blocking 线程。每回收一个结果先等待 `record_job_item` 落库再补位。建单在 Catalog 读锁和任务 `Mutex` 内写 DB，进度落库也在任务 `Mutex` 内，轮询与取消会与之竞争。 |
| **单游戏自动匹配** | [scrape.rs](../../../core/src/plugin/scrape.rs#L247)、[matcher.rs](../../../core/src/plugin/matcher.rs#L239)、[matcher.rs](../../../core/src/plugin/matcher.rs#L297)、[matcher.rs](../../../core/src/plugin/matcher.rs#L631) | `auto_scrape_game` 从获取条目锁起串行执行每个 provider 的查询、`fetch`、资产下载与写入。原绑定直接 `fetch`，唯一目录嵌入 ID 对应来源提到最前；首个应用成功后无原绑定来源跳过，有原绑定来源继续 `FillMissing`。`search_best` 逐个等待标题变体，遇竞争歧义拒绝并结束该来源。CPU 侧存在重复 Unicode 归一化与每个标题/别名的 `O(mn)` 编辑距离及上下文匹配，需在热路径下计量。 |
| **手动搜索与诊断** | [scrape.rs](../../../core/src/plugin/scrape.rs#L106)、[inspect.rs](../../../core/src/plugin/inspect.rs#L3) | `search_game_all` 已并发启动来源搜索并按来源顺序收集、稳定按分排序，但慢来源仍会拖延整份结果。`inspect_scrape` 串行遍历游戏和来源，使用清单默认设置与空绑定，不代表生产任务的配置、停止条件或图片/提交耗时。 |
| **Lua VM 与连接池** | [registry.rs](../../../core/src/plugin/registry.rs#L121)、[plugin/mod.rs](../../../core/src/plugin/mod.rs#L97)、[runtime.rs](../../../core/src/plugin/runtime.rs#L126)、[runtime.rs](../../../core/src/plugin/runtime.rs#L272)、[http.rs](../../../core/src/plugin/http.rs#L51) | 脚本字节码已有 `OnceLock` 缓存，但每次 `search`/`fetch`/`test` 都新建 Lua VM、注入沙箱 API、执行模块顶层并转换上下文/结果。每次来源 invocation 都会新建 `reqwest::Client`：同次 invocation 内可复用连接，但跨游戏无复用，额外冷握手（DNS/TCP/TLS/代理）须实测统计。 |
| **HTTP、限流与重试** | [http.rs](../../../core/src/plugin/http.rs#L51)、[http.rs](../../../core/src/plugin/http.rs#L91)、[http.rs](../../../core/src/plugin/http.rs#L176)、[http.rs](../../../core/src/plugin/http.rs#L299)、[runtime.rs](../../../core/src/plugin/runtime.rs#L17)、[runtime.rs](../../../core/src/plugin/runtime.rs#L536)、[settings.rs](../../../core/src/plugin/settings.rs#L21) | 缺少按 origin 或服务维度的共享限流桶与跨任务冷却。`429`/`5xx`/超时最多 3 次尝试，默认退避 `200/400ms`，`Retry-After` 被截断到 `2s`。普通连接失败走另一错误分支。默认单跳超时 `15s`（最多 5 次重定向），Lua hook 总预算 `45s`，writer 下载图片在 hook 外。客户端关闭自动代理和自动跳转，显式按配置启用代理，直连走 `PublicResolver`。慢请求易长期占 worker，也易在上游冷却窗口内过早重试。 |
| **图片下载流程** | [runtime.rs](../../../core/src/plugin/runtime.rs#L58)、[writer.rs](../../../core/src/plugin/writer.rs#L156)、[writer.rs](../../../core/src/plugin/writer.rs#L273)、[model.rs](../../../core/src/catalog/model.rs#L111)、[http.rs](../../../core/src/plugin/http.rs#L148) | 自动 `FetchRequest` 总是请求全槽位与截图，writer 才检查 `FillMissing` 已有资产，即使封面齐全也可能先查图片来源。writer 逐槽、逐候选下载（保留首个有效结果）；截图先去重并截断前 16 个来源，再逐张下载并顺序编号。跨槽重复 URL 未复用。图片读入内存并验签（单张上限 10 MiB），无界提升并发会放大内存与临时文件占用。 |
| **文件、SQLite 与 Catalog** | [writer.rs](../../../core/src/plugin/writer.rs#L142)、[writer.rs](../../../core/src/plugin/writer.rs#L319)、[writer.rs](../../../core/src/plugin/writer.rs#L419)、[paths.rs](../../../core/src/catalog/paths.rs#L8)、[meta_io.rs](../../../core/src/catalog/meta_io.rs#L36)、[db.rs](../../../core/src/db.rs#L290)、[db.rs](../../../core/src/db.rs#L564)、[db.rs](../../../core/src/db.rs#L805)、[index.rs](../../../core/src/catalog/index.rs#L40)、[index.rs](../../../core/src/catalog/index.rs#L135) | 下载在库写锁外，发布在锁内。writer 两次持 Catalog 读锁检查源路径重叠（路径归一化含 `canonicalize`）。锁内读原 JSON、写文件后调用 `read_game_meta` 重读 JSON、探测资产扩展名、枚举截图；即便无变化仍调用 `update_game_metadata` 更新游戏、替换条目扫描错误并重算库错误计数。`Db` 共用 `Mutex<Connection>`，每条成功元数据与每条任务进度各开一笔事务。Catalog 已增量更新指纹和 ETag，仅在排序键变动时移动有序 `Vec`，封面变化时重算库预览，错误变化时整理全局错误列表。全量排序与索引重建仅在扫描替换路径。 |

### 1.2 四个内置插件的请求放大点

默认库来源顺序为 `steam → vndb`（[config.rs](../../../core/src/config.rs#L265)），具体请求数取决于命中位置、语言、图片设置和原绑定。

| 来源 | 代码证据 | 冷路径与可确定消除的重复 |
| --- | --- | --- |
| **Steam** | [steam/main.lua](../../../plugins/steam/main.lua#L41)、[steam/main.lua](../../../plugins/steam/main.lua#L102)、[steam/main.lua](../../../plugins/steam/main.lua#L140)、[steam/plugin.toml](../../../plugins/steam/plugin.toml#L10) | 标题查询先调 `storesearch` 再调 `appdetails`；显式 AppID 的 `search` 本身已查详情，后续 `fetch` 会再查一次（缺主语言字段还会补查回退语言）。启用 SteamGridDB 且配置 key 时，先映射 ID 再串行查询最多 5 个槽位，共最多 6 个附加 API 请求。 |
| **VNDB** | [vndb/main.lua](../../../plugins/vndb/main.lua#L12)、[vndb/main.lua](../../../plugins/vndb/main.lua#L70)、[vndb/main.lua](../../../plugins/vndb/main.lua#L124)、[vndb/plugin.toml](../../../plugins/vndb/plugin.toml#L10) | 标题搜索和详情各一次 Kana `POST /vn`（字段集不同）；原绑定可直走详情但当前未合并批取。横图列表同时供给 `hero` 与 `cover_wide`，可能重复下载同一候选 URL。 |
| **DLsite** | [dlsite/main.lua](../../../plugins/dlsite/main.lua#L4)、[dlsite/main.lua](../../../plugins/dlsite/main.lua#L43)、[dlsite/main.lua](../../../plugins/dlsite/main.lua#L76)、[dlsite/main.lua](../../../plugins/dlsite/main.lua#L128)、[dlsite/plugin.toml](../../../plugins/dlsite/plugin.toml#L13) | `all` 配置下每个标题变体串行查 `maniax`/`home`/`pro`/`soft` 四个分区后再合并交给 matcher。显式 ID 的 `search` 和 `fetch` 都调 `localized_product`，同一产品语言请求可能重复；非日语详情还可能补取日语原名。本组唯一实际产出独立 `screenshots` 槽的来源。 |
| **Getchu** | [getchu/main.lua](../../../plugins/getchu/main.lua#L11)、[getchu/main.lua](../../../plugins/getchu/main.lua#L206)、[getchu/main.lua](../../../plugins/getchu/main.lua#L277)、[getchu/plugin.toml](../../../plugins/getchu/plugin.toml#L10) | 标题查询一次 EUC-JP 搜索页后再查详情；显式 ID 的 `search` 与 `fetch` 都调用 `detail(id)`，重复获取并解析同一详情页。`hero` 与 `cover_wide` 使用同一批样图（请求带详情页 `Referer`）。 |

---

## 2. 第一性原理性能模型与验收指标

### 2.1 “提速 100 倍”的物理边界评估

对 **100 个游戏、混合多源、包含一个产出截图来源**的健康夹具建模（假设平均 `3.5` 个元数据请求、`9` 张图片 / `6 MB`、`2` 次额外冷连接，2 worker 满载、无重试、无站点限流等待，计时从刮削作业启动到终态持久化，扫描另计；以下为可替换估算值，待运行态基线实测校验）：

| 成本项 | 单游戏占槽耗时 | 两槽批量折算 |
| --- | ---: | ---: |
| 元数据 RTT + 上游处理（`3.5 × 180ms`） | `630ms` | `31.5s` |
| 图片首字节等待（`9 × 100ms`） | `900ms` | `45.0s` |
| 图片传输（`6 MB ÷ 8 MB/s` 单流） | `750ms` | `37.5s` |
| 冷连接增量（`2 × 120ms`） | `240ms` | `12.0s` |
| Lua 初始化、解析与匹配 CPU | `25ms` | `1.25s` |
| 文件探测、暂存、原子写入与回读 | `40ms` | `2.00s` |
| SQLite、Catalog 锁等待/更新、调度与进度 | `35ms` | `1.75s` |
| **合计** | **`2.62s`** | **约 `131s`** |

从第一性原理得出三类结论：

1. **冷启动、首次联网、完整图片产出的通用批次没有 100 倍物理依据**：
   - 仅把模型中冷连接和全部本地开销归零，仍约需 `114s`（约 `1.15×`）。
   - 目标 `1.31s`（`100×`）仅处理 `600 MB` 图片即要求约 `458 MB/s` 有效持续吞吐；即使聚合链路达 `80 MB/s`，纯传输至少也要 `7.5s`。
   - 对持续允许 `r` req/s、突发额度 `b` 的外部站点，`n` 次不可省请求的发出下界为 $\max(0, n - b) / r$，再叠加必要串行 RTT。
   - **务实冷批次目标**：消除冷连接 + 图片 4 路有界并发（TTFB 等待段约 `3×`）+ 先限流再提并发（有效条目并发 `2→8`，调度上限约 `4×`）+ 消除重复请求，各收益共享网络/磁盘/锁资源不可机械连乘，综合预期获得**数倍至 ~10× 真实提速**且不触发上游风控。
2. **可达成百倍的专项指标**：
   - **VNDB 已绑定 ID 详情请求数**：Kana 官方文档规定每 5 分钟 200 次请求、每分钟 1 秒服务端执行预算，并支持多 ID 批取（[VNDB Kana API 文档](https://api.vndb.org/kana#usage-terms)）。在响应体量、分页和额度允许下，100 个已知 ID 可由 `100` 次详情请求降至 `1` 次（**100×**）。
   - **重复运行热路径**：仅在结果确定可复用、且本地文件 / SQLite / Catalog 已一致时有逼近秒级空间（不可跳过 `ReplaceAll` 刷新或 `FillMissing` 补缺）。
3. **其余站点限流未知**：Steam Store、SteamGridDB、DLsite、Getchu 在仓库中无硬性配额常量。先压重复请求与无用槽位，再以保守默认值起步并依据 `429`/`Retry-After`/`403`/挑战页与延迟分位数观测校准预算。

### 2.2 三组基线夹具与观测指标

后续实施前须固化以下三组本地可复现基线（真实传输路径验证，**不能**仅依赖跳过客户端链路的 `http.rs::send_once` mock 分支，见 [http.rs](../../../core/src/plugin/http.rs#L114)）：

1. **冷批次夹具**：100 个游戏，含完整图片与截图来源，无本地元数据与资产。
2. **原绑定夹具**：100 个已绑定外部 ID 的游戏（含 VNDB 批量能力覆盖场景）。
3. **热路径夹具**：同一库在等价设置与新鲜度条件下的二次运行。

每组统一采集：
- **耗时拆解**：整批完成时间（扫描与刮削分开）、单条 P50/P95/P99、Lua 初始化/解析、同库写锁等待、SQLite 连接锁/事务、Catalog 写锁、任务进度持久化、取消尾延迟。
- **网络指标**：按来源/阶段统计请求数、重定向数、重试数、新建连接数、站点限流等待/共享冷却耗时、TTFB 与下载字节数。
- **资源与等价性**：峰值内存、暂存临时空间；以及与基线完全一致的成功/失败/未匹配计数、选中 ID、字段值与图片资产清单。

---

## 3. Jellyfin 对照与设计边界（Non-Goals）

| 维度 | Jellyfin 对应范式 | Arcadock 对齐点与差异理由 |
| --- | --- | --- |
| **元数据架构** | 本地元数据存储、来源外部 ID 绑定、Metadata/Image Provider 分工（[Jellyfin Metadata 文档](https://jellyfin.org/docs/general/server/metadata/)） | **对齐**：保持 Filesystem as SSOT、`<data_dir>/meta/` 独立存储与多源优先级编排。 |
| **插件与存储** | .NET 插件宿主与媒体库数据库 | **差异保留**：Arcadock 坚持单二进制零依赖、Lua v1 插件沙箱与嵌入式 SQLite WAL 镜像。本优化完全在服务端内部完成，不改变前台浏览、扫描/刮削管理交互与 API 语义。 |

### Non-Goals（明确不做）

- 不引入 PostgreSQL、Redis 或任何外部数据库/缓存中间件。
- 不写入或污染只读游戏库源目录。
- 不破坏 Lua 插件契约 `api_version = 1` 及既有 HTTP API 对外字段语义。
- 不通过绕过站点速率限制、伪造挑战响应或并发轰炸上游站点换取速度。
- 不为了跑分牺牲自动匹配确定性、原子写盘、错误隔离或手编保护。
- 不在本特性中顺带重构目录扫描器逻辑（仅独立计量扫描持锁耗时，避免与刮削吞吐混为一谈）。

---

## 4. 零破坏不变量（红线清单）

| 不变量 | 当前代码维持点 | 改造验收红线 |
| --- | --- | --- |
| **文件系统 SSOT 与路径边界** | [positioning.md](../../positioning.md#L26)、[writer.rs](../../../core/src/plugin/writer.rs#L114)、[paths.rs](../../../core/src/catalog/paths.rs#L54)、[meta_io.rs](../../../core/src/catalog/meta_io.rs#L121) | 游戏源目录只读；元数据和资产统一写 `<data_dir>/meta/<item_id>`；保留规范化重叠检查、目录本地性、符号链接与 Windows junction 防护；同名多库实例绝不合并写入。 |
| **文件发布与合并语义** | [writer.rs](../../../core/src/plugin/writer.rs#L30)、[writer.rs](../../../core/src/plugin/writer.rs#L193)、[writer.rs](../../../core/src/plugin/writer.rs#L354)、[meta_io.rs](../../../core/src/catalog/meta_io.rs#L321)、[storage.rs](../../../core/src/catalog/storage.rs#L8) | 维持 `meta.json` 和单图同目录暂存后 `persist`、截图目录替换与恢复逻辑；保留未知 JSON 字段、本地启动配置、标签兼容、空字段规则、`ReplaceAll` 外部 ID 清理、资产候选顺序与截图编号；下载失败保留已有可用资产与告警。 |
| **SQLite WAL 与 Catalog 可见性** | [db.rs](../../../core/src/db.rs#L290)、[writer.rs](../../../core/src/plugin/writer.rs#L319)、[index.rs](../../../core/src/catalog/index.rs#L40)、[admin_games.rs](../../../core/src/api/admin_games.rs#L241)、[admin_libraries.rs](../../../core/src/api/admin_libraries.rs#L283) | 保持 WAL、外键与 `文件 → DB 提交 → Catalog` 发布顺序；库写锁继续协调扫描、刮削、手编与库删除；提交时重读条目、路径与已有文件，绝不以旧快照覆盖手编或发布已删除条目；排序、`games_by_id`、预览封面、错误计数、ETag 与全量重建等价。 |
| **统一匹配确定性** | [scrape.rs](../../../core/src/plugin/scrape.rs#L247)、[matcher.rs](../../../core/src/plugin/matcher.rs#L657)、[匹配设计](../scraper-unified-matching/design.md#L128) | 保留目录唯一显式 ID、原绑定优先、配置来源顺序、标题变体顺序、短词与续作边界、上下文加分、歧义拒绝、并列排序及首个成功后仅允许原绑定来源补缺。固定响应下候选、获选 ID、字段与警告完全一致。 |
| **Lua v1 安全与出站隔离** | [manifest.rs](../../../core/src/plugin/manifest.rs#L71)、[runtime.rs](../../../core/src/plugin/runtime.rs#L234)、[runtime.rs](../../../core/src/plugin/runtime.rs#L322)、[http.rs](../../../core/src/plugin/http.rs#L167)、[http.rs](../../../core/src/plugin/http.rs#L259) | 保留 `search`/`fetch`/`test`、语言与 `ctx`、`allow_error`、秘密脱敏、32 MiB VM 限额与 hook 截止时间；每次请求及每跳重定向校验允许域名、直连公网地址（防 SSRF）与跨源头清除规则。共享传输后 `last_status` 仍须严格按调用隔离；站点预算覆盖任务、手动搜索、插件测试与图片请求，重试计费，`429` 冷却跨任务生效。 |
| **任务状态、取消与错误隔离** | [jobs.rs](../../../core/src/plugin/jobs.rs#L125)、[jobs.rs](../../../core/src/plugin/jobs.rs#L212)、[jobs.rs](../../../core/src/plugin/jobs.rs#L306)、[jobs.rs](../../../core/src/plugin/jobs.rs#L435)、[db.rs](../../../core/src/db.rs#L805) | 同库只允许一个活动批次；取消停止派发待处理条目，已入执条目按现有语义收尾并留存已提交结果；`processed` 与持久化条目严格一致；启动中断作业转失败；单条 `Failed`/`Unmatched` 不打断其他游戏；存储失败与普通条目失败分开；并发下允许按完成顺序记录，但每条目只计一次。 |

---

## 5. 分阶段优化架构方案（P0 / P1 / P2）

按“收益 / 风险比”递进编排；所有阶段收益须在同一本地基线夹具下复测验收。

### 5.1 P0：基线观测、连接池复用、同次资产去重与错误表写入减量

| 子项 | 涉及模块 | 核心机制 | 预期收益与风险验证 |
| --- | --- | --- | --- |
| **P0-1 阶段计时基线** | `plugin/jobs.rs`、`plugin/scrape.rs`、`plugin/http.rs`、`plugin/writer.rs` | 增加轻量化、无侵入的阶段耗时与计数观测（按来源/阶段统计请求数、重试、新连接、限流等待、TTFB、锁等待与提交耗时），严格区分扫描与刮削。 | 为 P1/P2 门禁提供真实量化依据；验证零业务行为变更。 |
| **P0-2 连接池复用** | `plugin/http.rs`、`plugin/runtime.rs`、`plugin/registry.rs`、`plugin/mod.rs` | 在 registry 网络配置生命周期内复用 `reqwest::Client`，按实际代理、超时与传输配置分桶隔离；保留每个插件独立的允许域名 wrapper；`last_status` 等诊断状态严格按调用隔离；设置更新时平滑切换至新客户端，旧快照中已开始调用走原配置至结束；核查缩略图路径 `plugin_http_client` 一并纳入复用。 | 消除跨游戏冷握手（模型上限约 `12s/100 条`）；验证代理热切换、连接复用、跨源跳转、SSRF 拦截、并行诊断隔离与秘密脱敏。 |
| **P0-3 同次资产请求去重** | `plugin/writer.rs` | 在单次 `apply` 内按 `(URL, 有效请求头)` 复用**已成功且通过验签**的图片结果（Getchu 的 `Referer` 必须参与键），保留候选失败后的原顺延行为。 | VNDB/Getchu 的 `hero` 与 `cover_wide` 命中同图时下载 `2→1`；验证同 URL 异头、缺图/坏图、回退优先级与并发手编。 |
| **P0-4 DB 错误表写入减量** | `catalog/meta_io.rs`、`db.rs` | 当条目扫描错误集合未发生变化时，跳过重复的删、插与库错误计数重算，保留既有更新时间语义与提交前文件重验。 | 缩短 DB 写锁持有时间并减少 SQL 往返；验证错误增/删/不变三种路径与全量扫描等价。 |

### 5.2 P1：共享限流、有界调度解耦与图片有界并发流水线

> **顺序约束**：必须**先落共享限流桶，再调高条目并发**。

| 子项 | 涉及模块 | 核心机制 | 预期收益与风险验证 |
| --- | --- | --- | --- |
| **P1-1 共享出站限流与冷却** | `plugin/http.rs`、`plugin/runtime.rs`、`plugin/settings.rs` | 按标准化 origin 建立共享速率桶、在途信号量与 `next_allowed_at` 跨任务冷却，必要时叠加服务级共享预算。已知配额按官方窗口（如 VNDB），未知站点从保守值起步。逐跳重定向与逐次重试均计费；`Retry-After` 更新共享冷却（不再截断到 `2s`）；若剩余 hook/请求预算放不下等待时间，按既有调用错误契约及时结束；**等待令牌或退避时释放在途连接名额**。 | 防止提并发后触发 `429`/封禁；验证手动与自动共享桶、突发 `429` 跨任务冷却、慢源与快源混跑、重定向计费。 |
| **P1-2 有界调度与 Lua/I/O 执行器解耦** | `plugin/jobs.rs`、`plugin/runtime.rs`、`plugin/mod.rs` | 作业调度采用跨库公平的有界队列，提升有效条目并发（如 `2→8`，受站点预算动态制约）。非 `Send` Lua future 由少量专用 `LocalSet` 线程承载（**继续保持每次调用新建 VM**），文件阻塞 I/O 交给受限 blocking 执行器，不再在网络等待期间白占 blocking 线程。任务进度持久化与调度补位解耦：先为待确认结果预留有界容量，DB 落库成功后才计入 `processed`。 | 有效并发 `2→8` 调度吞吐上限约 `4×`（视站点预算而定）；验证同库冲突、跨库公平、取消与队列满背压、SQLite 故障下的终态与可重启性。 |
| **P1-3 图片有界并发流水线** | `plugin/writer.rs`、`plugin/http.rs`、`plugin/scrape.rs` | 对独立封面槽位与截图实行有界并发下载（如 4 路），各槽位内部仍按原候选优先级取首个有效结果。截图先固定去重后的前 16 个来源，按原索引并发下载，最后按顺序暂存成功项并编号。明确单图字节与整批暂存空间上限；下载、写临时文件、库锁内发布三阶段分别限流。内置插件的 `FetchRequest.slots` 仅在能证明发布时仍可补缺的前提下按需缩减，第三方 v1 请求形状原样保留。 | 9 张图 4 路并发且链路未饱和时，TTFB 等待段约 `3×`（传输字节不变）；验证乱序完成、同图异头、超限响应、中间截图失败、暂存/替换故障及下载期间人工增删资产。 |

### 5.3 P2：来源请求合并、VNDB 批取与按实测触发的本地提交优化

| 子项 | 涉及模块 | 核心机制 | 预期收益与风险验证 |
| --- | --- | --- | --- |
| **P2-1 显式 ID 等价请求复用** | `plugins/{steam,dlsite,getchu}/main.lua`、`plugin/runtime.rs`、`plugin/scrape.rs` | 针对 Steam 显式 AppID、Getchu 详情页与 DLsite 产品语言请求，在**同条目、同来源、同网络上下文**内复用等价响应；缓存键必须区分请求方法、有效头、语言、正文和插件配置代次。DLsite 分区与 SteamGridDB 独立槽位仅在来源预算与等价验收通过后才重叠，仍按原顺序合并结果。长期缓存/负缓存须另行定义新鲜度与失效规则，避免跨配置复用或固化临时故障。 | 显式 ID 重复详情请求 `2→1`；以固定响应逐项比对候选、选中 ID、语言结果、警告与资产清单。 |
| **P2-2 VNDB 已绑定 ID 小批量 `fetch`** | `plugins/vndb/main.lua`、`plugin/runtime.rs`、`plugin/scrape.rs` | 对已有原绑定 VNDB ID 的批量条目合并为小批量 `POST /vn` 查询，按 ID 还原结果并保留单条校验与错误映射；在响应体量与配额窗口内自动拆批。标题搜索仍走原统一匹配流程，不改动评分语义。 | VNDB 已绑定 ID 详情请求数上限 **`100→1`**；验证大响应拆批、字段差异、缺 ID、部分失败与额度超限。 |
| **P2-3 任务进度微批提交** | `db.rs`、`plugin/jobs.rs` | 批量预编译 SQL，采用短时间窗口 + 小条数（如每批 8 条）微批提交任务结果，逐条结果与 `processed` 计数保持在同一事务内原子更新。 | 100 次进度事务可降至约 `13` 次；验证中断恢复、取消时已接收结果不丢失、故障回滚语义。 |
| **P2-4 实测门禁项（按需触发）** | `plugin/writer.rs`、`db.rs`、`catalog/index.rs`、`catalog/meta_io.rs`、`plugin/runtime.rs` | 以下三项仅在 P0+P1+P2-3 实测证明其仍为主导瓶颈时才启动：<br>1. **元数据镜像微批**：在同库写锁内合并已完成文件发布的 DB 写入，用 `savepoint` 隔离单条，commit 后一把 Catalog 写锁按序发布。**上线前置条件**：先补齐“文件领先 DB 镜像”的可重放修复机制（现有 `from_storage` 路径无法保证修复）。<br>2. **Catalog 数据结构调整**：仅在排序移动或错误扫描耗时显著时推进。<br>3. **Lua VM 复用**：仅在测得冷启动 CPU 显著时推进，须先证明每次 hook 均完全恢复独立环境（闭包上值、模块状态、回调、秘密、超时中断）。 | 严格以实测占比决定是否投入；元数据微批须通过文件发布后、事务中、提交后三类故障注入（验证重启、重扫、手编与删除竞争）。 |

---

## 6. 拆单实施路线与回归验证矩阵

建议拆分为 **4 个独立可验收里程碑**（每单完成后独立回归、记录实测数据至 [progress.md](progress.md)）：

| 里程碑 | 包含优化项 | 核心涉及文件 | 独立验收与回归重点 |
| --- | --- | --- | --- |
| **阶段 1：基线与传输** | P0-1、P0-2、P1-1 | `plugin/{http,runtime,registry,settings,mod}.rs` | 先产三组基线数据；验证连接池复用、代理热切换、域名白名单、SSRF 防护、跨源头清除、`last_status` 调用隔离、共享限流桶与跨任务 `429` 冷却。**必须先于阶段 2 提并发完成**。 |
| **阶段 2：调度与资产流水线** | P0-3、P1-2、P1-3 | `plugin/{jobs,writer,scrape,http}.rs` | 验证跨库公平调度、并发 `2→8` 下有界队列与取消语义、SQLite 故障隔离、同图去重（含 `Referer` 隔离）、截图顺序编号、字节/暂存上限及下载期间手编/删库竞争。 |
| **阶段 3：插件请求优化** | P2-1、P2-2 | `plugins/{steam,vndb,dlsite,getchu}/main.lua`、`plugin/{runtime,scrape}.rs` | 按来源拆验：固定响应逐字段比对候选、获选 ID、语言结果、警告与资产清单；确认显式 ID 重复请求 `2→1`、VNDB 已知 ID 批取 `100→1`（含拆批/缺 ID/部分失败）。 |
| **阶段 4：本地提交优化** | P0-4、P2-3、（门禁）P2-4 | `db.rs`、`catalog/{meta_io,index}.rs`、`plugin/{jobs,writer,runtime}.rs` | 优先交付错误表减量与进度微批；验证事务/锁等待耗时下降、重启恢复与错误计数等价；依据阶段 1–3 后复测数据决定是否开启 P2-4 门禁项。 |

### 统一回归门禁

- 每个阶段改动 `core/` 须通过：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与受影响单元/集成测试（涉及回环或 `socketpair` 用例按环境要求单独验证）。
- 在相同三组本地夹具下输出阶段前后耗时与请求数对比表，写入 [progress.md](progress.md)。
- 全量核验第 4 节全部零破坏不变量（SSOT、原子写盘、DB/Catalog 一致性、匹配确定性、Lua v1 安全、取消与错误隔离）。
