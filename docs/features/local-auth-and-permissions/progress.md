# 轻量化私有本地账户与游戏库权限系统施工记录

> 当前状态：**已实现（待验收）** · 设计文档：[design.md](design.md) · 分支：`feature/local-auth-and-permissions`

---

## 2026-12-19

- **现状调研完成**：审阅 [docs/positioning.md](../../positioning.md)、[docs/mvp-v1.md](../../mvp-v1.md)、[web-console-and-polish/design.md](../web-console-and-polish/design.md) 以及 `core/src/{config.rs,api.rs,main.rs}` 与 `web/src/{router.ts,api.ts,state/catalog.ts,components/AppShell.vue,views/ConsoleView.vue}` 现状。
- **设计起草（待用户确认）**：创建并切出 `feature/local-auth-and-permissions` 分支，编写完整设计方案 [design.md](design.md)，并更新 [docs/features/README.md](../README.md) 索引；本轮未修改任何 `core/` 或 `web/` 业务源码，等待用户审阅确认后再进入施工阶段。
- **设计修订（待确认）**：按用户要求取消「保持登录」的 30 天期限限制，改为服务端无期限持久化会话，Cookie 附带现代浏览器上限 `Max-Age=34560000`（400 天）并在活跃刷新时同步续发 `Set-Cookie`（`sessions.json` 与 `GET /api/v1/auth/sessions` 移除 `expires_at`），已同步更新 [design.md](design.md)。
- **设计修订（待确认）**：按用户要求调整前端布局，左侧边栏底部回归纯导航区，在主内容区右上角新增用户头像下拉菜单（含用户信息、「控制台」入口、「修改密码」、「退出登录」）并将主题切换按钮移至头像左侧；`/setup` 与 `/login` 独立页右上角同样保留主题切换，已同步更新 [design.md](design.md)。
- **阶段 1 完成（`81b463a8-ac8c-495e-a840-c54b9bd31639`）**：
  - `core/Cargo.toml`：仅新增 `argon2 = "0.5"` 与 `rand_core = { version = "0.6", features = ["getrandom"] }`。
  - `core/src/auth.rs`：实现 `AuthStore`（`<data_dir>/auth/{users,sessions}.json` 双文件原子写、Unix `0o700`/`0o600`、Argon2id `m=19456, t=2, p=1` + `spawn_blocking` + dummy 校验、无期限会话与 3600s 活跃节流、单用户 16 会话淘汰、fail-closed `users.json` / fail-safe `sessions.json`、防自锁不变式、纯内存登录限流、脱敏 `Debug`）。
  - `core/src/main.rs` 与 `core/src/api.rs`：接入 `AuthStore::load`（失败退出）、`admin_token` 弃用告警与 `AppState.auth`。
  - 验证：`cargo fmt --manifest-path core/Cargo.toml --all -- --check`、`cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings`、`cargo test --manifest-path core/Cargo.toml`（71 passed, 0 failed，含新增 9 个 `auth::tests` 单测）全部通过。
- **阶段 2 完成（`638512cf-5777-43ff-95de-941706b1a60a`）**：
  - `core/src/api.rs`：实现 `Principal`（脱敏 `Debug`）、`csrf_protect` 同源校验、`require_auth`（Cookie 优先 + 无 Cookie 旧 `Bearer` 兼容 + 活跃续发 `Set-Cookie`）、`require_admin`（移除 `503 ADMIN_DISABLED`）。
  - 脱敏 `GET /api/v1/health`；新增 `auth/{status,setup,login,logout,me,password,sessions}`、`admin/overview` 与 `admin/users*` 5 个管理接口；完成按库过滤、未授权/不存在 `?library=` 与详情/下载/资产统一 `404`、`ETag` 跨账号隔离与 `Cache-Control: private` + `Vary: Cookie`。
  - 验证：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（**79 passed, 0 failed**，含新增 7 个安全与权限集成测试）全部通过。
- **阶段 3 完成（`cf7c0da2-47b7-4820-9942-d04f648f11e2`）**：
  - 新增 `web/src/utils/theme.ts`、`web/src/state/auth.ts`、`SetupView.vue`、`LoginView.vue`、`ChangePasswordDialog.vue`、`UserEditorDialog.vue`、`ResetPasswordDialog.vue`；删除 `AdminAuthBanner.vue`。
  - 更新 `api.ts`（`credentials: 'same-origin'`、移除全部 `Bearer` 传参、注册 401 统一跳转回调）、`state/catalog.ts`（接入 `overview` 与 `clearCatalog()`）、`router.ts`（`/setup`、`/login` 与 6 步守卫含开放重定向防御）、`App.vue`、`AppShell.vue`（彻底清空侧边栏底部，控制台侧栏新增「用户管理」Tab，右上角新增主题切换 + 首字母头像 Acrylic 下拉菜单含控制台/改密/退出）、`ConsoleView.vue`（三子视图与用户管理全操作）、`GameDetailView.vue`、`GameManageDrawer.vue`、`LibraryEditorDialog.vue`、`DirPickerDialog.vue`、`FluentIcon.vue` 与 `fluent.css`。
  - 验证：`pnpm --dir web run typecheck` 通过；`pnpm --dir web run build` 通过（1.35s 产出 `web/dist/`）。
- **阶段 4 门禁与单二进制打包完成**：
  - `git diff --check` 通过；
  - `cargo build --manifest-path core/Cargo.toml --release`（内嵌最新 `web/dist/`）通过（18.00s，零警告）；
  - 待办：浏览器端人工全流程交互验收（`/setup` → 创建超管 → 建库建普通用户 → 越权拦截 → 重置密码强制下线）。

---

## 待实施阶段

- [x] 阶段 1：后端账户与会话存储（`core/Cargo.toml`、`core/src/auth.rs`、`core/src/main.rs`、`core/src/config.rs`）及单元测试
- [x] 阶段 2：后端鉴权中间件与全量 API（`core/src/api.rs`）及安全/权限集成测试
- [x] 阶段 3：前端认证流（`/setup`、`/login`、路由守卫、右上角头像下拉菜单与主题切换、改密/退出）与控制台「用户管理」Tab
- [x] 阶段 4：前后端验证门禁、单二进制打包（浏览器端人工验收待执行）
