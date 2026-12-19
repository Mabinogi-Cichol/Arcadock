# M3–M5：MVP 剩余阶段统一交付施工记录

> 对应设计文档：[design.md](design.md) · 对应立项规范：[docs/mvp-v1.md](../../mvp-v1.md) · 规划分支：`feature/m3-m5-mvp-completion`
>
> 当前状态：**已完成**（阶段 0–7 全部实施、独立单二进制端到端验收与收尾文档均已完成）

---

## 1. 阶段进度总览

| 阶段 | 内容 | 状态 | 更新日期 |
| --- | --- | --- | --- |
| 阶段 0：统一功能设计 | 编写 `design.md`、初始化 `progress.md` 并更新索引，等待确认 | 已完成 | 2026-12-16 |
| 阶段 1：工程迁移至 `core/` | 将根目录 `Cargo.toml`/`Cargo.lock`/`src/` 迁入 `core/`，拆分 `distribution` 与 `api`，验证 32/32 零回归 | 已完成 | 2026-12-16 |
| 阶段 2：管理鉴权、`rescan` 与元数据修正接口（M3） | 扩展 `AppState`，实现 `rescan` 与 4 个 `/api/v1/admin/games/{id}/*` 人工修正接口及 A1–A6、M1–M6 测试 | 已完成 | 2026-12-16 |
| 阶段 3：静态内嵌与服务闭环（M3 + M4） | 新增 `core/build.rs`，实现 `core/src/embed.rs`（`../web/dist`）与 `core/src/main.rs` 启动/优雅退出闭环及 W1–W5 测试 | 已完成 | 2026-12-16 |
| 阶段 4：Web 前端工程与 Fluent 基础框架（M4） | 初始化 `web/`（Vue 3 + Vite + TS + vue-router），搭建 Fluent 样式、API 封装与导航骨架 | 已完成 | 2026-12-16 |
| 阶段 5：Web 前端核心页面实现（M4） | 实现首页封面墙、沉浸式游戏详情页（含自解析与人工修正侧滑管理面板）与运维状态页 | 已完成 | 2026-12-16 |
| 阶段 6：单二进制发布构建与端到端验收（M5） | 生产构建 `web/dist/` + `core/` 下 `cargo build --release`，脱离源码目录冷启动与全量验收 | 已完成 | 2026-12-16 |
| 阶段 7：用户文档与进度收尾（M5） | 更新根目录 `README.md` 与项目进度追踪文档 | 已完成 | 2026-12-16 |

---

## 2. 施工日志

### 2026-12-16
- 完成 M3–M5 统一功能设计文档 [design.md](design.md) 起草与本施工记录初始化，状态置为 `待实现`（设计待确认）。
- 根据用户反馈，在 [design.md](design.md) 中补充 Web 前端 UX 线框示意图（桌面/Steam Deck 与窄屏的首页、详情页、运维页）与 UX 交互流程图（全局导航、首页检索筛选、详情页 Steam 辅助复制、运维页鉴权 `rescan` 闭环）。
- 根据用户反馈重构游戏详情页 UX：艺术图（`hero`/`cover_p`/`logo`/`icon`）自然融入沉浸式主视图；操作栏保留「下载游戏 (ZIP)」与同级预留的「一键安装至 Steam」（承接 Phase 3 核心层/客户端自动下载+安装+入库+配封面，移除冗余手动向导浮窗），并将类 Jellyfin 管理侧滑面板（`GameManageDrawer.vue`）升级为「自解析 + 人工修正 + 实时预览」入口（新增 4 个鉴权管理接口读写独立的 `<data_dir>/meta/<item_id>/` 并热更新内存索引，游戏源目录仍保持只读零污染）。
- 精简重构 [design.md](design.md) 第 3.5 节 UX 流程图：剥离底层实现噪音，收敛为 3 张按视角分层的清晰流程图（页面导航结构、玩家找游戏与获取路径、管理员预配置修正与全局重扫路径）。
- 按 [docs/positioning.md](../../positioning.md) 第 5 节同步对齐 `core/` + `web/` 职责分离目录结构，并在 [design.md](design.md) 中补充完整的既有 Rust 工程迁入 `core/` 迁移方案（阶段 1，施工总计 7 个阶段）。
- 切出 `feature/m3-m5-mvp-completion` 分支，通过 `codex-worker`（`gpt-6.2-sol`，`thread_id: 01a27af5-9b42-7c13-805f-fd9a0b4b9e6a`）完成阶段 1–3 全部后端施工：
  - 迁入 `core/` 并按职责拆分 `core/src/{config,catalog,distribution,api,embed}.rs` 与 `core/src/main.rs`、`core/build.rs`；
  - 实现恒定时间 Bearer 鉴权、`POST /api/v1/admin/rescan`（串行锁 + 锁外重载配置与扫盘 + 原子替换）以及 4 个 `/api/v1/admin/games/{id}/*` 人工修正接口；
  - 实现 `rust-embed` 静态资源内嵌（`../web/dist`）、SPA fallback 与 `/api/*` JSON `404` 隔离，以及 `Ctrl+C`/`SIGTERM` 优雅退出；
  - 拆分提交设计文档基线（`9bb4dd6`）与阶段 1–3 后端代码（`d94c8ec`）。

- 通过 `codex-worker`（`gpt-6.1-terra`，`thread_id: 01a27aff-67da-7f12-924d-db11b316ddd7`）完成阶段 4–5 `web/` Vue 3 + TypeScript + Fluent Design 2 前端工程与全部页面实现；在宿主机补齐 `web/pnpm-workspace.yaml`（`allowBuilds: esbuild`）并修复 `ToastHost.vue` 单行 SFC 格式后，全量通过 `pnpm install`、`pnpm run typecheck` 与 `pnpm run build`，已提交前端代码（`e1654df`）与进度记录（`b949d69`）。
- 完成阶段 6 单二进制发布构建与独立冷启动端到端验收：`core/target/release/arcadock.exe`（4.23 MB）复制到隔离临时目录脱离源码树运行，全部内嵌 SPA 路由、7 个基础 API、4 个管理修正接口、流式 ZIP64 解压逐字节校验、Token 防日志泄露及游戏源目录只读零污染均一次通过。
- 完成阶段 7：新增面向终端用户的根目录 `README.md`，更新 `docs/features/README.md` 与 `docs/mvp-v1-progress.md` 完成全部 MVP v1 DoD 勾选。

---

## 3. 验证记录

### 阶段 6（单二进制发布构建与独立冷启动验收，2026-12-16）
- `cd core && cargo fmt --all -- --check`：通过
- `cd core && cargo clippy --all-targets -- -D warnings`：零警告通过
- `cd core && cargo test`：**49 passed, 0 failed**
- `cd core && cargo build --release`：通过，产出 `core/target/release/arcadock.exe`（4,438,528 字节 / 4.23 MB，已内嵌 `web/dist/`）
- 脱离源码目录独立冷启动端到端验收（`e2e_standalone.py`）：`E2E_STANDALONE_BINARY_OK`
  - 验证 `/`, `/ops`, `/games/nonexistent` SPA 内嵌返回 `200 OK`、`/api/v1/does-not-exist` 返回 JSON `404`；
  - 验证多库多目录 + 离线目录容错、`ETag`/`304 Not Modified`、损坏 `meta.json` 上报与 `PUT /meta` 修正后自动清除；
  - 验证 `GET /executables`、`PUT/DELETE /assets/{slot}` 热更新、`POST /rescan` 鉴权（`401`/`200`）；
  - 验证 `GET /download` 产出合法 Store 模式 ZIP，解压后嵌套文件与空目录逐字节一致；
  - 验证日志无 `admin_token` 明文泄露、全流程前后游戏源目录 100% 零写入。

### 阶段 4–5（`web/` 前端工程与构建，2026-12-16）
- `cd web && pnpm install`：通过（52 packages）
- `cd web && pnpm run typecheck`（`vue-tsc --noEmit`）：零错误通过
- `cd web && pnpm run build`（`vite build`）：成功产出 `web/dist/index.html`、`web/dist/assets/index-*.css`（10.23 kB / gzip 3.03 kB）与 `web/dist/assets/index-*.js`（123.25 kB / gzip 47.44 kB）

### 阶段 1–3（`core/` 后端全闭环，2026-12-16）
- `cd core && cargo fmt --all -- --check`：通过
- `cd core && cargo clippy --all-targets -- -D warnings`：零警告通过
- `cd core && cargo test`：**49 passed, 0 failed**（既有 32 个测试零回归 + 新增 A1–A6、W1–W5、M1–M6 全部 17 个场景；注：本机 Windows 非管理员权限错误 `1314` 下，创建符号链接的断言分支按设计跳过）

---

## 4. 待办与遗留问题

- 无未完成待办；后续可按需要合并 `feature/m3-m5-mvp-completion` 回 `main` 并规划 Phase 2（Lua 刮削插件体系）。
