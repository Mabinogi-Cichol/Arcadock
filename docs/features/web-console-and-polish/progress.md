# Web 管理员控制台、游戏库管理与全站体验打磨施工记录

> 当前状态：**已实现（待验收）** · 设计文档：[design.md](design.md) · 分支：`feature/web-console-and-polish`

---

## 2026-12-19

- **系统性排查完成**：对比 [docs/positioning.md](../../positioning.md)、[docs/mvp-v1.md](../../mvp-v1.md)、[M3–M5 设计](../m3-m5-mvp-completion/design.md)、[Fluent Design 2 重设计](../web-fluent-redesign/design.md) 与当前 `core/` + `web/` 源码，梳理出：
  - 缺少统一管理员控制台与共享鉴权状态；
  - 缺少游戏库增删改及目录源配置持久化 API 与交互；
  - `FluentIcon.vue` 中 `settings` 与 `sun` 图标撞车；
  - 共 16 项 Web 端细节、交互与样式缺陷。
- **设计定稿（待用户确认）**：创建并切出 `feature/web-console-and-polish` 分支，编写完整设计方案 [design.md](design.md)，更新 [docs/features/README.md](../README.md) 索引。
- **设计修订（待确认）**：按用户要求将控制台前端导航由顶栏 Tab 调整为左侧边栏 Tab 模式（进入 `/console` 时侧边栏切换为控制台导航，提供「返回游戏库」及 3 个垂直 Tab，窄屏自动收敛为横向胶囊条），已同步更新 [design.md](design.md)。
- **设计修订（待确认）**：补充控制台全部侧栏 Tab 专属图标规范（`dashboard`、`folder`、`activity`，以及 `back`、`lock`/`unlock`）至 [design.md](design.md)。
- **设计修订（待确认）**：取消「扫描与异常」独立侧栏 Tab，将重扫与异常诊断整合入「系统概览」，控制台侧栏精简为「系统概览（`dashboard`）」与「游戏库管理（`folder`）」2 个一级 Tab，已同步更新 [design.md](design.md)。
- **设计修订（待确认）**：移除控制台侧栏底部冗余的「已解锁（退出锁定）」项，统一收口为控制台右上角「退出管理」按钮，并理顺鉴权文案（`验证令牌` / `退出管理`），已同步更新 [design.md](design.md)。
- **阶段 1 完成（Codex `gpt-6.2-sol`，`thread_id: 01a28d9c-61c8-72b1-b8be-b9eeb436f660`）**：
  - `core/src/config.rs`：派生 `Serialize`、拆分 `read_raw_config_file`、新增 `config_mode` / `is_writable` / `read_raw_libraries` / `save_libraries`（原子写回，仅更新 `libraries` 并保留 `listen` / `data_dir` / `admin_token` 原值）。
  - `core/src/api.rs`：`GET /api/v1/health` 兼容新增 `admin_enabled`；新增 6 个鉴权接口（`admin/session`、`admin/libraries`、`POST/PUT/DELETE admin/libraries`、`admin/fs/dirs`）及对应错误码。
  - 验证：`core/` 下 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（62 项）全部通过（本机 Windows 无符号链接创建权限，错误 1314，目录浏览测试中符号链接断言未实测）。
- **阶段 2–3 完成（Codex `gpt-6.1-terra`，`thread_id: 01a28dd3-39e1-7b13-a520-6d796a1e86c3`）**：
  - 路由与双模式侧栏：新增 `/console`（`ConsoleView.vue`）、`/ops` 重定向及 `NotFoundView.vue` 404 兜底，删除旧 `OpsView.vue`；`AppShell.vue` 控制台模式提供「返回游戏库」（`back`）及「系统概览」（`dashboard` + 异常徽标）与「游戏库管理」（`folder`）两个垂直 Tab，底部仅保留主题切换（`localStorage` 持久化）；`< 1024px` 窄屏自动收敛为横向胶囊条。
  - 统一鉴权与管理弹窗：新增 `AdminAuthBanner.vue`、`LibraryEditorDialog.vue`、`DirPickerDialog.vue`（均遵循 Fluent 2 Smoke 遮罩 + Acrylic 浮层）；扩展 `api.ts`、`state/catalog.ts` 对接 6 个新管理 API 与 `admin_enabled`。
  - 16 项细节与图标修复：重绘 `FluentIcon.vue` 标准齿轮 `settings` 图标彻底区分 `sun`，并补齐所需图标；完成管理抽屉复制按钮/真实 `data_dir`/取消逐字请求/上传禁用/删除二次确认、详情页 `?manage=1`/来源库返回/无简介隐藏/`icon` 降级、封面墙无效库空态/筛选计数、全局启动错误提示、输入框聚焦防抖动、返回按钮对比度底托以及 `.vue` 模板展开。
  - 验证：`pnpm run typecheck` 通过（Codex）；`pnpm --dir web run build` 通过（本地补跑，1.36s 产出 `web/dist/`）；`git diff --check` 通过。
- **阶段 4 构建验证通过**：
  - `cargo build --manifest-path core/Cargo.toml --release`（内嵌最新 `web/dist/`）：通过（44.95s，零警告）。
  - 待办：浏览器端人工实测交互验收与视觉检查。

---

## 待实施阶段

- [x] 阶段 1：后端配置持久化（`core/src/config.rs`）与控制台 API（`core/src/api.rs`）及自动化测试
- [x] 阶段 2：前端统一鉴权、`ConsoleView` 两大子视图、`LibraryEditorDialog`、`DirPickerDialog` 与路由升级
- [x] 阶段 3：全站 16 项 Web 细节与图标修复，展开单行压缩的 `.vue` 模板
- [x] 阶段 4：前后端验证门禁与单二进制打包（浏览器端人工验收待执行）
