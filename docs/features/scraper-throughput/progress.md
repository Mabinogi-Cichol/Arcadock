# 刮削全链路吞吐量优化进度（scraper-throughput）

> 当前状态：**阶段 2 已完成，待推进阶段 3**
> 设计文档：[design.md](design.md)
> 工作分支：`feature/scraper-throughput`（基于 `main` `5f20b49`）

---

## 阶段检查表

- [x] **阶段 1：基线与传输（P0-1、P0-2、P1-1）**
  - [x] P0-1：固化三组本地夹具（冷批次 / 原绑定 / 热路径）并补齐阶段耗时与网络指标观测
  - [x] P0-2：按网络配置生命周期复用 `reqwest::Client`（保留域名白名单与 `last_status` 隔离，核查缩略图复用）
  - [x] P1-1：落地按 origin / 服务的共享速率桶、在途信号量与跨任务 `429` 冷却（逐跳逐次计费）
- [x] **阶段 2：调度与资产流水线（P0-3、P1-2、P1-3）**
  - [x] P0-3：单次 apply 内按 `(URL, 有效请求头)` 复用已校验图片
  - [x] P1-2：跨库公平有界队列 + 专用 `LocalSet` 承载 Lua future + 进度持久化与补位解耦，提升有效并发
  - [x] P1-3：图片独立槽位与截图有界并发流水线（原索引暂存顺序编号、字节与暂存上限）
- [ ] **阶段 3：插件请求优化（P2-1、P2-2）**
  - [ ] P2-1：Steam / DLsite / Getchu 显式 ID 同条目等价请求复用（按来源逐一回归）
  - [ ] P2-2：VNDB 已绑定 ID 小批量 `POST /vn` `fetch`（拆批、按 ID 还原、错误映射）
- [ ] **阶段 4：本地提交优化（P0-4、P2-3、门禁项 P2-4）**
  - [ ] P0-4：条目扫描错误集合未变时跳过 DB 重复删插与库错误计数重算
  - [ ] P2-3：任务进度短窗口/小条数微批提交（结果与计数同事务）
  - [ ] P2-4（实测门禁）：依据阶段 1–3 后实测数据评估是否推进元数据微批（前置文件领先修复）、Catalog 结构调整或 Lua VM 复用

---

## 变更日志

- **2026-12-26**：通过 `/codex-worker` 完成刮削全链路只读性能审计（Codex `gpt-6.2-sol`，`thread_id`: `01a2ae2f-5af8-7bf0-8a6c-87da36749619`）。根据用户确认将 **P0 + P1 + P2** 一起纳入设计，从 `main` 创建 `feature/scraper-throughput` 分支，落盘 `design.md`、`progress.md` 并更新 `docs/features/README.md` 索引。
- **2026-12-26**：完成**阶段 1：基线与传输（P0-1、P0-2、P1-1）**（Codex `gpt-6.2-sol`，`thread_id`: `01a2b147-a40b-7bf3-a4bb-1b5ee25f864b`）：
  - 新增 `core/src/plugin/outbound.rs`：按标准化 origin 维护滑动窗口速率桶（VNDB 200 次／5 分钟，其余默认 4 次／秒、最多 2 个在途请求）、在途信号量与跨任务 `429` `Retry-After` 冷却（超长等待不再截断，等待令牌/退避期间释放在途名额）。
  - 改造 `http.rs`、`registry.rs`、`mod.rs`：在网络配置生命周期内按代理/超时分桶复用 `reqwest::Client`，配置更新时平滑切换新客户端并让缩略图路径 `plugin_http_client` 透明接入共享连接池；逐跳重定向与逐次重试均计费。
  - 改造 `runtime.rs`：`last_status` 隔离至单次 Lua hook，传递剩余预算并记录 hook 耗时。
  - 改造 `jobs.rs`、`scrape.rs`、`writer.rs`、`inspect.rs`：补充作业、条目、来源、TTFB、锁等待与提交耗时观测，严格区分扫描与刮削。
  - **100 条目回环对照实测**（单次作业墙钟时间，扫描另计；1,000 个元数据与资产文件逐字节一致）：
    - 冷批次（1,150 请求）：`10.09 s -> 8.93 s`（新建 TCP `750 -> 750`）
    - 已绑定重刮（1,050 请求）：`7.10 s -> 5.94 s`（新建 TCP `750 -> 0`）
    - 热路径补缺（150 请求）：`1.40 s -> 1.35 s`（新建 TCP `150 -> 0`）
  - **验证通过**：`cargo fmt --all --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --quiet`（144 项单元测试、64 项集成测试全绿，无跳过）。
  - **阶段 2 提示**：当前非 VNDB origin 默认 `in_flight = Semaphore::new(2)`、`rate = 4 req/s`，阶段 2 提升条目并发与图片流水线时需结合回环夹具评估图片 CDN 与本地测试 origin 的在途上限表现。
- **2026-12-26**：完成**阶段 2：调度与资产流水线（P0-3、P1-2、P1-3）**（Codex `gpt-6.2-sol`，`thread_id`: `01a2b15a-ca16-7f30-a970-a83364179b3b`）：
  - 改造 `jobs.rs`：全局并发提升至 `8`，跨库按 FIFO 公平获取名额、同库活动批次严格互斥；派发前预留有界待确认结果容量（全局上限 `16`），SQLite 成功提交后才增加 `processed`；取消与存储故障均正确释放批次名额。
  - 改造 `runtime.rs`、`mod.rs`：2 个专用 `LocalSet` 线程承载非 `Send` Lua future（每次 hook 仍新建 VM）；文件与数据库阻塞操作经受限执行器运行。
  - 改造 `writer.rs`、`http.rs`：单次 `apply` 按 `(URL, 有效请求头)` 复用已验签图片并保留失败候选顺延；独立槽位与截图 4 路并发下载、按原索引顺序暂存编号；强制单图 10 MiB、单次 `apply` 暂存 160 MiB / 内存 210 MiB 上限；库写锁内重读条目/路径/文件，`ReplaceAll` 检测到下载期间手编即终止发布。
  - 微调 `outbound.rs`：非 VNDB 普通 origin 在途上限 `2 -> 4`，保留 4 req/s 窗口、VNDB 200 次／5 分钟窗口与跨任务 `429` 冷却。
  - **100 条目回环对照实测**（扫描另计 `179ms -> 177ms`；1,000 个产出文件逐字节一致）：
    - 冷批次刮削：`6.427 s -> 4.237 s`（HTTP 请求 `1,150 -> 850`）
    - 已绑定重刮：`5.399 s -> 3.820 s`（HTTP 请求 `1,050 -> 750`）
    - 热路径补缺：`1.136 s -> 0.935 s`（HTTP 请求 `150 -> 150`）
  - **验证通过**：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --quiet`（149 项单元测试、64 项集成测试全绿，无跳过）。
