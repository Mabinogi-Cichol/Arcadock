# 轻量化私有本地账户与游戏库权限系统设计方案

> 关联分支：`feature/local-auth-and-permissions` · 状态：待确认 · 对应规范：[docs/positioning.md](../../positioning.md)、[docs/mvp-v1.md](../../mvp-v1.md)、[web-console-and-polish/design.md](../web-console-and-polish/design.md)

---

## 1. 背景、目标与范围边界

### 1.1 背景

当前 Arcadock 仅通过单一静态环境变量/配置项 `ARCADOCK_ADMIN_TOKEN` 保护管理接口：

1. **上手门槛高**：管理员每次部署都要手工生成、复制粘贴令牌，浏览器刷新或换设备后需重复解锁，`AdminAuthBanner` 交互割裂。
2. **缺少身份与权限隔离**：所有游戏库列表、详情、封面与流式 ZIP64 下载均完全匿名开放，无法满足家庭/小圈子自托管场景下「不同成员只看到各自授权的游戏库、只有管理员能进入控制台或修改元数据」的私有分发需求。
3. **缺少标准会话体验**：缺少类似 Jellyfin 的首次启动初始化向导（Setup Wizard）、持久化登录态、安全改密与退出登录流程。

### 1.2 In-Scope（本期必做）

- **首次启动初始化向导（`/setup`）**：当 `<data_dir>/auth/users.json` 不存在或尚无任何用户时，Web 端自动进入初始化页面引导创建首个超级管理员账号（用户名 + 密码）。
- **本地账号登录、退出与持久化会话**：使用 `HttpOnly` Cookie（`arcadock_session`）与服务端哈希会话表，支持「保持登录」（无期限持久化会话）与多设备并发会话，提供修改个人密码、查看/吊销本人活跃会话（可选展示，API 先行预留）。
- **角色与游戏库级权限控制**：
  - **超级管理员（`admin`）**：拥有控制台全部权限（系统概览、游戏库管理、用户管理、重新扫描、游戏元数据与封面修正）以及全部游戏库访问权。
  - **普通用户（`user`）**：无法进入控制台或调用管理接口，仅能浏览、搜索和下载管理员分配给他的指定游戏库（未授权的游戏库及旗下游戏在 API 层与前端均不可见、不可下载）。
- **控制台「用户管理」侧栏 Tab**：复用现有 `/console` 双模式左侧边栏 Tab（带专属图标），新增 **「用户管理」** Tab，支持新建/编辑/禁用/删除用户、重置密码、为用户勾选可访问的游戏库列表（支持「全部游戏库」或按库勾选）。
- **安全加固**：Argon2id 密码哈希、CSRF 同源保护中间件、轻量内存登录频控、敏感信息零日志/零泄露、`ETag` 按可见库集合隔离。
- **`ARCADOCK_ADMIN_TOKEN` 平滑过渡**：Web 端彻底移除旧令牌解锁流；服务端过渡期保留旧令牌用于无头脚本兼容并输出弃用告警，未配置令牌时不再返回 `503 ADMIN_DISABLED`。

### 1.3 Out-of-Scope（明确不做）

- **严禁引入数据库**：不引入 SQLite、PostgreSQL、Redis 或任何 ORM，严格遵守 Filesystem as SSOT。
- **不做公开 SaaS 功能**：不支持公开自助注册、邮箱验证、找回密码、OAuth/OIDC/社交登录、租户计费或下载配额。
- **不做细粒度复杂权限模型**：本期不做单游戏级 ACL、自定义 RBAC 角色或用户组，保持 `admin` / `user` 双角色 + 游戏库级授权的最小心智模型（YAGNI）。
- **不引入前端重型状态库**：保持轻量 Vue 3 `reactive` 模块，不引入 Pinia。

---

## 2. 核心架构决策

### 2.1 未登录访问策略：默认强制登录（Strict Private by Default）

对比两种候选方案：

| 维度 | 方案 A：默认强制登录（推荐并采用） | 方案 B：可选访客只读模式 |
| --- | --- | --- |
| 私有自托管安全性 | **开箱即私密**，未授权用户无法嗅探游戏库名、游戏列表、封面或下载直链 | 易因忘记关闭开关导致整站匿名暴露 |
| 与游戏库权限一致性 | 权限模型单一清晰：除初始化与登录外，所有数据接口统一要求 `Principal` | 需额外维护匿名访客默认可见库配置、混合鉴权分支与两套缓存策略 |
| 容器/反代健康检查 | 保留脱敏版 `GET /api/v1/health`（仅返回 `status` 与 `initialized`），不影响探活 | 同左 |
| 实现复杂度与体验 | 实现最简洁，与 Jellyfin 私有体验一致，支持无期限持久化 Cookie（保持登录）避免频繁输入 | 增加配置项、UI 开关与越权边界测试用例 |

**最终决策**：采用 **方案 A（默认强制登录）**。

- **未初始化状态（0 用户）**：仅放行 `GET /api/v1/health`、`GET /api/v1/auth/status`、`POST /api/v1/auth/setup`；其他业务与管理接口统一返回 `503 SETUP_REQUIRED`（或未登录 `401`，前端统一先检查 `auth/status` 并跳转 `/setup`）。
- **已初始化状态（≥ 1 用户）**：除 `GET /api/v1/health`（脱敏精简版）、`GET /api/v1/auth/status`、`POST /api/v1/auth/login`、`POST /api/v1/auth/logout` 外，**全部接口均需认证**。未登录调用返回 `401 UNAUTHORIZED`，前端路由守卫跳转至 `/login?redirect=<encoded_path>`。

### 2.2 `ARCADOCK_ADMIN_TOKEN` 废弃与平滑过渡方案

1. **Web 前端彻底退场**：移除 `AdminAuthBanner.vue`、令牌输入框、`sessionStorage` 暂存及 `catalog.ts` 中的 `adminToken` / `adminVerified` 状态，控制台与游戏管理抽屉直接基于登录态工作。
2. **服务端过渡期兼容（v0.x）**：
   - 继续在 `core/src/config.rs` 解析 `arcadock.toml` 中的 `admin_token`、CLI `--admin-token` 与环境变量 `ARCADOCK_ADMIN_TOKEN`（避免老用户配置文件因 `#[serde(deny_unknown_fields)]` 启动报错）。
   - 若检测到配置了非空 `admin_token`，启动日志输出一次 `WARN`：`admin_token is deprecated; migrate to local admin accounts (bearer token remains temporarily active for headless automation)`。
   - **认证优先级**：优先校验 `arcadock_session` Cookie；若无 Cookie 且携带 `Authorization: Bearer <admin_token>`（常数时间摘要比对），则构造 `Principal::LegacyAdminToken` 放行无头脚本/CI 调用（如定时 `POST /api/v1/admin/rescan`）。
   - **移除 `503 ADMIN_DISABLED`**：未配置 `admin_token` 是今后的默认推荐状态，只要已通过初始化向导创建了超管账号，管理功能即开箱可用。
3. **应急找回路径（零数据损失）**：若唯一超级管理员遗忘密码，管理员只需在宿主机停服后删除 `<data_dir>/auth/` 目录并重启服务，即可重新进入 `/setup` 创建新超管账号，**不会影响 `arcadock.toml`、`data/meta/` 元数据/封面或任何只读游戏库源目录**。
4. **后续移除计划**：待后续版本补齐面向脚本/客户端的「个人 API Key（按用户签发、可随时吊销）」后，正式移除 `ARCADOCK_ADMIN_TOKEN` 配置字段与 `LegacyAdminToken` 分支。

---

## 3. `<data_dir>/auth/` 存储结构、密码安全与原子写策略

### 3.1 目录布局与文件拆分

```text
<data_dir>/
├── meta/                  # 既有：游戏元数据与封面资产（完全不变）
└── auth/                  # 新增：私有账户与会话目录（Unix 权限 0o700）
    ├── users.json         # 低频真理文件：账号、Argon2id 密码哈希、角色与库权限（Unix 0o600）
    └── sessions.json      # 高频运行时文件：SHA-256 会话令牌摘要与活跃记录（Unix 0o600）
```

**拆分两文件的原因**：
- **降低写放大与故障面**：登录、退出、活跃时间更新只重写 `sessions.json`，不触碰包含账号权限真理的 `users.json`。
- **便于运维应急**：单独删除 `sessions.json` 仅会强制所有设备重新登录，不会丢失任何用户账号或授权配置。

### 3.2 `users.json` 数据结构与约束

```json
{
  "schema_version": 1,
  "users": [
    {
      "id": "u_8f3c2a1b4d5e6f709a0b1c2d3e4f5a6b",
      "username": "admin",
      "display_name": "管理员",
      "role": "admin",
      "disabled": false,
      "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$<salt_b64>$<hash_b64>",
      "library_access": {
        "mode": "all",
        "library_ids": []
      },
      "created_at": "2026-12-19T11:20:00Z",
      "updated_at": "2026-12-19T11:20:00Z"
    },
    {
      "id": "u_1234567890abcdef1234567890abcdef",
      "username": "deck",
      "display_name": "Steam Deck",
      "role": "user",
      "disabled": false,
      "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$<salt_b64>$<hash_b64>",
      "library_access": {
        "mode": "selected",
        "library_ids": ["pc-main", "indie"]
      },
      "created_at": "2026-12-19T11:25:00Z",
      "updated_at": "2026-12-19T11:25:00Z"
    }
  ]
}
```

**字段与不变式约束**：
- `schema_version`：固定为 `1`；非 `1` 时启动报错退出。
- `id`：`"u_"` + 16 字节 `OsRng` 随机 hex（共 34 字符），创建后不可变，不与用户名绑定。
- `username`：去除首尾空白后长度 2–32，匹配 `^[a-zA-Z0-9][a-zA-Z0-9._-]{1,31}$`，按 ASCII 大小写不敏感唯一（冲突返回 `409 USERNAME_EXISTS`）。
- `display_name`：展示名称，去空白后长度 1–64，缺省时回退为 `username`。
- `role`：仅限 `"admin"` 或 `"user"`。`role === "admin"` 时始终拥有全部游戏库访问权（接口与鉴权逻辑忽略其 `library_access` 限制）。
- `disabled`：为 `true` 时禁止登录，且该用户已有会话在禁用瞬间全部吊销。
- `password_hash`：仅使用 **Argon2id** PHC 标准字符串（参数：`m=19456 KiB`、`t=2`、`p=1` + 16 字节 `OsRng` 随机盐），密码哈希与校验一律在 `tokio::task::spawn_blocking` 中执行避免阻塞异步运行时。**密码明文与 `password_hash` 严禁写入任何日志、错误消息或 HTTP 响应 DTO。**
- 密码规则：长度 8–128 字符（允许任意 Unicode 与符号，不强加反人类的复杂度正则）。
- `library_access`：
  - `mode: "all"`：可访问所有现有及未来新增的游戏库；
  - `mode: "selected"`：仅可访问 `library_ids` 中列出的库 ID（写入时去重并排序；若某库日后被删除，残留 ID 仅在鉴权时匹配不到而自动无害，前端编辑时标记「已移除」提示管理员清理）。
- **防自锁不变式**：
  1. 系统中始终至少保留 **1 个未禁用的 `admin`**；禁止删除、禁用或降权最后一个启用的超管（返回 `400 LAST_ADMIN_FORBIDDEN`）。
  2. 管理员在用户管理接口中禁止删除或禁用自己（返回 `400 SELF_OPERATION_FORBIDDEN`），防止误操作锁死当前会话。
- 时间戳：复用项目现有标准库 RFC 3339 格式化逻辑（不引入 `chrono`）。

### 3.3 `sessions.json` 数据结构与 Cookie 安全

```json
{
  "schema_version": 1,
  "sessions": [
    {
      "id": "s_a1b2c3d4e5f67890",
      "token_hash": "<64-char lowercase sha256 hex of raw token>",
      "user_id": "u_8f3c2a1b4d5e6f709a0b1c2d3e4f5a6b",
      "remember_me": true,
      "user_agent": "Mozilla/5.0 ... Chrome/131.0",
      "created_at": "2026-12-19T11:20:05Z",
      "last_used_at": "2026-12-19T12:25:00Z"
    }
  ]
}
```

**会话与 Cookie 策略**：
- **令牌生成与存储**：登录/初始化成功后用 `OsRng` 生成 32 字节随机令牌，编码为 64 字符 lowercase hex 写入 Cookie `arcadock_session`；内存与 `sessions.json` **仅保存 `hex(sha256(raw_token))`**，即使文件意外泄露也无法反推出可用 Cookie。
- **会话 ID（`id`）**：`"s_"` + 8 字节随机 hex，用于个人/管理界面安全展示与按 ID 吊销会话，绝不向前端回传 `token_hash`。
- **Cookie 属性**：
  - `HttpOnly`（防止 XSS 读取令牌）
  - `Path=/`
  - `SameSite=Lax`（兼容跨站正常 GET 跳转并拦截绝大多数跨站写请求）
  - `Secure`：按请求是否走 HTTPS 或反代头 `X-Forwarded-Proto: https` 自动附加（兼顾局域网 HTTP 直连与公网反代 HTTPS）
  - `Max-Age=34560000`（勾选「保持登录」时服务端会话**不设过期期限**，Cookie 附带 `Max-Age=34560000`——即 400 天，现代浏览器最大 Cookie 生命周期上限，并在活跃刷新时同步续发 `Set-Cookie` 保证长期使用永不掉线；未勾选时不设置 `Max-Age`，作为关闭浏览器后失效的会话 Cookie）
- **活跃时间节流与 Cookie 续发**：请求验证通过后，仅当 `now - last_used_at > 1 hour` 时才更新 `last_used_at` 并写盘（`remember_me` 同步续发 `Set-Cookie`），避免正常浏览和并发图片加载触发频繁写盘。
- **并发会话上限**：单用户最多保留 **16 个**活跃会话，新登录超限时按 `last_used_at` 淘汰最旧会话。
- **即时吊销策略**：
  - 禁用用户 / 删除用户 / 管理员重置密码 / 角色变更（可选提示）：立即吊销该用户**全部**会话；
  - 本人修改密码：吊销该用户**除当前会话外**的其他全部会话；
  - 退出登录：仅删除当前会话并清除 Cookie。

### 3.4 并发读写、防损坏原子写与启动容错

新增单一模块 `core/src/auth.rs`（保持 `core/` 单 Crate 简洁结构），持有：
- `state: Arc<RwLock<AuthData>>`：内存镜像，所有读请求与鉴权校验零磁盘 I/O。
- `write_lock: Arc<tokio::sync::Mutex<()>>`：串行化全部写入操作（含 `/setup` 防并发双初始化、用户增删改、会话落盘）。

**原子写实现（`atomic_write_private`）**：
1. 确保 `<data_dir>/auth/` 存在（Unix 设置目录权限 `0o700`）。
2. 在同目录创建唯一临时文件（`create_new(true)`，Unix 设置文件权限 `0o600`）。
3. `write_all(bytes)` → `sync_all()` → 关闭文件句柄。
4. 调用 `fs::rename(&temp, &target)` 原子替换目标文件。
5. 任一步骤失败立即清理临时文件并返回错误，**保持磁盘旧文件与内存旧状态不变**（先落盘成功，再更新内存 `RwLock`）。

**启动容错策略（Fail-Closed vs Fail-Safe）**：
- `users.json` **不存在**：进入未初始化模式（`initialized = false`），等待首次访问 `/setup`。
- `users.json` **已存在但损坏 / 无法解析 / `schema_version != 1`**：**Fail-Closed 拒绝启动并打印明确错误退出**（绝不静默回退到未初始化状态，防止故障时被他人抢先注册接管实例）。
- `sessions.json` **不存在或已损坏**：**Fail-Safe**，记录 `WARN` 日志并初始化为空会话表（用户重新登录即可）。

### 3.5 登录防爆破限流

在 `AuthStore` 内维护轻量纯内存失败计数器（无需外部组件）：
- 按归一化 `username`（小写）记录滑动窗口内的失败时间戳列表；
- **5 分钟内连续失败 10 次** → 锁定该账号登录尝试 **60 秒**，返回 `429 TOO_MANY_REQUESTS`（`RATE_LIMITED`）；
- 登录成功后立即清空对应计数；
- 使用固定容量上限（最多追踪 1024 个条目，超限清理最早过期记录），防止恶意构造随机用户名导致内存膨胀。

### 3.6 新增 Rust 依赖（极简）

仅在 `core/Cargo.toml` 新增 2 个成熟安全 crate，复用现有 `sha2`、`serde`、`serde_json`、`tokio`：

```toml
argon2 = "0.5"
rand_core = { version = "0.6", features = ["getrandom"] }
```

---

## 4. 后端鉴权中间件重构与权限边界（`core/src/api.rs`）

### 4.1 `Principal` 与 `AuthContext` 模型

```rust
#[derive(Clone, Debug)]
pub struct AuthUser {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: UserRole,
    pub library_access: LibraryAccess,
    pub session_id: String,
}

#[derive(Clone, Debug)]
pub enum Principal {
    User(AuthUser),
    LegacyAdminToken,
}

impl Principal {
    pub fn is_admin(&self) -> bool {
        matches!(self, Self::LegacyAdminToken)
            || matches!(self, Self::User(u) if u.role == UserRole::Admin)
    }

    pub fn can_access_library(&self, library_id: &str) -> bool {
        match self {
            Self::LegacyAdminToken => true,
            Self::User(u) => u.role == UserRole::Admin || u.library_access.allows(library_id),
        }
    }

    /// 用于生成 ETag 隔离指纹，避免不同用户或权限变更后误命中 304
    pub fn visibility_fingerprint(&self, all_library_ids: &[String]) -> String { ... }
}
```

### 4.2 三层路由权限矩阵

| 层级 | 中间件 | 包含接口 |
| --- | --- | --- |
| **公开层** | `csrf_protect`（仅写方法） | `GET /api/v1/health`（脱敏精简）、`GET /api/v1/auth/status`、`POST /api/v1/auth/setup`、`POST /api/v1/auth/login`、`POST /api/v1/auth/logout` |
| **已登录用户层** | `csrf_protect` + `require_auth` | `GET /api/v1/auth/me`、`PUT /api/v1/auth/password`、`GET /api/v1/auth/sessions`、`DELETE /api/v1/auth/sessions/{id}`、`GET /api/v1/libraries`、`GET /api/v1/games`、`GET /api/v1/games/{id}`、`GET /api/v1/games/{id}/download`、`GET /api/v1/games/{id}/assets/{slot}` |
| **超级管理员层** | `csrf_protect` + `require_admin` | `GET /api/v1/admin/overview`、`POST /api/v1/admin/rescan`、`GET/POST /api/v1/admin/libraries`、`PUT/DELETE /api/v1/admin/libraries/{id}`、`GET /api/v1/admin/fs/dirs`、`GET /api/v1/admin/games/{id}/executables`、`PUT /api/v1/admin/games/{id}/meta`、`PUT/DELETE /api/v1/admin/games/{id}/assets/{slot}`、`GET/POST /api/v1/admin/users`、`PUT/DELETE /api/v1/admin/users/{id}`、`POST /api/v1/admin/users/{id}/reset-password` |

> **说明**：`GET /api/v1/admin/overview` 整合了原公开 `GET /api/v1/health` 中的敏感运维字段（`library_count`、`game_count`、`scanned_at`、`etag`、`scan_errors`）与原 `GET /api/v1/admin/session` 字段（`config_mode`、`config_writable`、`data_dir`、`legacy_token_configured`）。原 `GET /api/v1/admin/session` 可保留为别名或在前端切换后同步下线。

### 4.3 CSRF 同源保护中间件

仅对使用 Cookie 鉴权（或未携带 `Authorization: Bearer`）的写请求（`POST`、`PUT`、`PATCH`、`DELETE`）生效：

1. 若存在 `Origin` 请求头：校验其 host/port（去除 scheme）与请求头 `Host` 或可信反代 `X-Forwarded-Host` 一致；不一致立即返回 `403 CSRF_REJECTED`。
2. 否则若存在 `Sec-Fetch-Site` 请求头且值为 `"cross-site"`：立即返回 `403 CSRF_REJECTED`。
3. 配合 Cookie `SameSite=Lax`，可拦截绝大多数跨站表单与脚本伪造请求，且不增加前端双 Token 复杂度。

### 4.4 按库过滤、防越权与缓存隔离细节

| 接口 | 防越权与信息隐藏策略 |
| --- | --- |
| `GET /api/v1/libraries` | 仅返回 `principal.can_access_library(&lib.id)` 为真的库；对普通用户隐藏 `error_count`（固定不返回或置 `0`，避免泄漏运维异常）。 |
| `GET /api/v1/games` | 未传 `?library=` 时仅遍历授权库下的游戏；传了 `?library=<id>` 且该库不存在**或用户无权访问**时，统一返回 `404 NOT_FOUND`（`library not found`），**防止探测未授权库 ID**。<br>**缓存隔离**：`ETag = hash(catalog.etag + "\0" + principal.visibility_fingerprint)`，响应头强制 `Cache-Control: private, no-cache` 与 `Vary: Cookie`，确保切换账号或管理员修改权限后不会误命中 `304 Not Modified`。 |
| `GET /api/v1/games/{id}` | 从内存索引查出游戏后立即校验 `principal.can_access_library(&game.library_id)`；无权访问统一返回 `404 NOT_FOUND`（`game not found`），不区分「不存在」与「无权限」。 |
| `GET /api/v1/games/{id}/download` | 在构造流式 ZIP64 响应前严格校验 `principal.can_access_library(&game.library_id)`；无权访问返回 `404 NOT_FOUND`，彻底杜绝直链越权下载。 |
| `GET /api/v1/games/{id}/assets/{slot}` | 校验 `principal.can_access_library(&game.library_id)`，无权访问返回 `404 NOT_FOUND`；响应头改用 `Cache-Control: private, max-age=300` 与 `Vary: Cookie`，避免共享代理缓存串图。 |

### 4.5 完整 HTTP API 契约表

#### A. 认证与个人接口

| 方法与路径 | 权限 | 请求体 / 参数 | 成功响应与关键行为 |
| --- | --- | --- | --- |
| `GET /api/v1/health` | 公开 | 无 | `200 OK`：`{ "status": "ok", "initialized": bool }`（仅用于探活，不泄露库数、路径与异常） |
| `GET /api/v1/auth/status` | 公开 | 无 | `200 OK`：`{ "initialized": bool, "authenticated": bool, "user": UserDto \| null }`（前端启动单次拉取完成初始化/登录态判定） |
| `POST /api/v1/auth/setup` | 公开（仅未初始化） | `{ "username": string, "display_name"?: string, "password": string }` | 加 `write_lock` 二次检查 `initialized == false`（否则返回 `409 ALREADY_INITIALIZED`）；创建首个 `admin`（`library_access.mode = "all"`），同时签发会话 Cookie 并返回 `201 Created` `{ "user": UserDto }` |
| `POST /api/v1/auth/login` | 公开 | `{ "username": string, "password": string, "remember_me"?: bool }` | 检查频控 → Argon2id 校验（即使用户不存在也执行一次 dummy 校验缓解用户名枚举计时侧信道）；禁用用户返回 `403 USER_DISABLED`；成功签发 Cookie 并返回 `200 OK` `{ "user": UserDto }` |
| `POST /api/v1/auth/logout` | 公开 | 无 | 吊销当前 Cookie 对应会话并清除 Cookie（`Max-Age=0`），幂等返回 `200 OK` `{ "ok": true }` |
| `GET /api/v1/auth/me` | 登录 | 无 | `200 OK`：`{ "user": UserDto }`（含有效角色与 `library_access`） |
| `PUT /api/v1/auth/password` | 登录（Cookie 用户） | `{ "current_password": string, "new_password": string }` | 校验旧密码 → 更新 Argon2id 哈希 → 吊销本人除当前外全部会话；返回 `200 OK` `{ "ok": true }`（`LegacyAdminToken` 调用返回 `400`） |
| `GET /api/v1/auth/sessions` | 登录（Cookie 用户） | 无 | `200 OK`：`{ "sessions": [{ "id", "user_agent", "remember_me", "created_at", "last_used_at", "current": bool }] }` |
| `DELETE /api/v1/auth/sessions/{id}` | 登录（Cookie 用户） | 路径 `id` | 仅允许删除属于本人的会话；成功返回 `200 OK` `{ "ok": true }`，不存在或非本人返回 `404 NOT_FOUND` |

#### B. 管理员用户与概览接口（均在 `require_admin` 下）

| 方法与路径 | 请求体 / 参数 | 成功响应与关键行为 |
| --- | --- | --- |
| `GET /api/v1/admin/overview` | 无 | `200 OK`：返回完整系统状态与运维信息：`{ "library_count", "game_count", "scanned_at", "etag", "scan_errors", "config_mode", "config_writable", "data_dir", "legacy_token_configured" }` |
| `GET /api/v1/admin/users` | 无 | `200 OK`：`{ "users": [AdminUserDto] }`（含 `active_session_count`，绝不含 `password_hash`） |
| `POST /api/v1/admin/users` | `{ "username", "display_name"?, "password", "role": "admin" \| "user", "disabled"?: bool, "library_access": { "mode": "all" \| "selected", "library_ids": string[] } }` | 校验字段合法性与用户名唯一性，返回 `201 Created` `{ "user": AdminUserDto }` |
| `PUT /api/v1/admin/users/{id}` | `{ "display_name"?, "role", "disabled", "library_access" }` | 校验防自锁不变式（禁止禁/降权最后一个启用超管、禁止禁用自己）；禁用或降权时立即吊销该用户全部会话；返回 `200 OK` `{ "user": AdminUserDto }` |
| `POST /api/v1/admin/users/{id}/reset-password` | `{ "new_password": string }` | 更新 Argon2id 哈希并立即吊销目标用户全部会话（若目标是自己，保留当前会话）；返回 `200 OK` `{ "ok": true }` |
| `DELETE /api/v1/admin/users/{id}` | 路径 `id` | 校验防自锁不变式（禁止删除自己与最后一个启用超管）；同步吊销该用户全部会话；返回 `200 OK` `{ "ok": true }` |

> **`UserDto` / `AdminUserDto` 字段**：`id`、`username`、`display_name`、`role`、`disabled`、`library_access`、`created_at`、`updated_at`（`AdminUserDto` 额外含 `active_session_count`）。

#### C. 错误码扩展表

| HTTP 状态码 | `error.code` | 触发场景 |
| --- | --- | --- |
| `400 Bad Request` | `INVALID_USERNAME` | 用户名长度或字符不符合规则 |
| `400 Bad Request` | `INVALID_PASSWORD` | 密码长度不在 8–128 范围，或旧密码错误 |
| `400 Bad Request` | `LAST_ADMIN_FORBIDDEN` | 尝试删除、禁用或降权最后一个未禁用的超级管理员 |
| `400 Bad Request` | `SELF_OPERATION_FORBIDDEN` | 管理员尝试在用户管理中删除或禁用自己 |
| `401 Unauthorized` | `UNAUTHORIZED` | 未登录或会话已失效/过期 |
| `401 Unauthorized` | `INVALID_CREDENTIALS` | 登录用户名或密码错误 |
| `403 Forbidden` | `USER_DISABLED` | 账号已被管理员禁用 |
| `403 Forbidden` | `FORBIDDEN` | 已登录但非超级管理员尝试访问管理接口 |
| `403 Forbidden` | `CSRF_REJECTED` | Cookie 写请求未通过 `Origin` / `Sec-Fetch-Site` 同源校验 |
| `404 Not Found` | `USER_NOT_FOUND` | 目标用户不存在 |
| `409 Conflict` | `ALREADY_INITIALIZED` | 已存在用户时再次调用 `POST /api/v1/auth/setup` |
| `409 Conflict` | `USERNAME_EXISTS` | 用户名已存在（忽略 ASCII 大小写） |
| `429 Too Many Requests` | `RATE_LIMITED` | 短时间内连续登录失败触发限流 |
| `500 Internal Server Error` | `AUTH_STORE_FAILED` | 写入 `users.json` 或 `sessions.json` 失败（内存状态回滚/保持不变） |
| `503 Service Unavailable` | `SETUP_REQUIRED` | 尚未创建首个超级管理员时访问业务/管理接口 |

---

## 5. 前端架构、路由守卫与页面线框（`web/`）

### 5.1 轻量状态与 API 调整

- 新增 `web/src/state/auth.ts`（轻量 `reactive`，不引入 Pinia）：
  - 状态：`checked: boolean`、`initialized: boolean`、`user: AuthUser | null`、`bootError: string`
  - 派生：`isAuthenticated`、`isAdmin`
  - 方法：`checkAuthStatus()`、`setup(...)`、`login(...)`、`logout()`、`changePassword(...)`
- 调整 `web/src/state/catalog.ts`：
  - **移除** `adminToken`、`remember`、`adminVerified`、`adminEnabled` 与 `sessionStorage` 逻辑；
  - `refreshCatalog()` 在已登录后拉取 `/api/v1/libraries`（若 `isAdmin` 则同时拉取 `/api/v1/admin/overview`）；
  - 退出登录时调用 `clearCatalog()` 清空库列表、健康数据与异常缓存，避免切换账号闪现上一个用户的数据。
- 调整 `web/src/api.ts`：
  - 所有 `fetch` 默认携带 `credentials: 'same-origin'`；
  - 移除 `Authorization: Bearer` 传参；
  - 当任意业务接口意外返回 `401`（会话过期/被管理员禁用或重置密码）时，自动清空本地 `auth.user` 并平滑跳转至 `/login?redirect=<current>`（同时弹出「登录已失效，请重新登录」Toast）；
  - 删除 `web/src/components/AdminAuthBanner.vue`。

### 5.2 路由表与 `router.beforeEach` 守卫规则

| 路由 | 视图 | 访问规则 |
| --- | --- | --- |
| `/setup` | `SetupView.vue` | 仅未初始化时允许访问；已初始化访问则重定向至 `/` 或 `/login` |
| `/login` | `LoginView.vue` | 仅已初始化且未登录时允许访问；已登录访问则重定向至安全的 `redirect` 或 `/` |
| `/` | `LibraryView.vue` | 需登录 |
| `/games/:id` | `GameDetailView.vue` | 需登录（普通用户隐藏「预配置与素材管理」按钮及 `?manage=1` 自动打开抽屉） |
| `/console` | `ConsoleView.vue` | 需登录 **且** `isAdmin === true`（支持 `?tab=overview\|libraries\|users`）；普通用户访问重定向至 `/` 并提示「无权限访问控制台」 |
| `/ops` | 重定向 `/console` | 兼容旧书签 |
| `/:pathMatch(.*)*` | `NotFoundView.vue` | 需初始化且登录（未登录按全局守卫先跳转 `/login`） |

**`router.beforeEach` 守卫顺序**：
1. 若 `!auth.checked`，先等待一次 `auth.checkAuthStatus()`；若网络/服务不可达，放行当前视图并在顶层展示错误与重试按钮。
2. 若 `!auth.initialized`：非 `/setup` 一律重定向 `/setup`。
3. 若 `auth.initialized && to.path === '/setup'`：已登录跳 `/`，未登录跳 `/login`。
4. 若 `!auth.isAuthenticated`：非 `/login` 一律重定向 `/login?redirect=${encodeURIComponent(to.fullPath)}`。
5. 若 `auth.isAuthenticated && to.path === '/login'`：跳转到经过站内安全校验的 `redirect`（必须以单斜杠 `/` 开头且不以 `//` 开头，防止开放重定向漏洞），否则 `/` 。
6. 若 `to.path === '/console' && !auth.isAdmin`：弹出 Toast 并重定向 `/`。

### 5.3 页面线框与交互设计

#### A. 首次启动初始化页（`SetupView.vue`）

独立于侧边栏的 Fluent 2 居中卡片（Mica 背景 + Acrylic 面板），简洁聚焦：

```text
+-------------------------------------------------------------------+
|                                                                   |
|                      [ brand ] Arcadock                           |
|                     初始化管理员账户 (1/1)                         |
|         +-----------------------------------------------+         |
|         |  欢迎使用 Arcadock                             |         |
|         |  请创建首个超级管理员账户以保护你的私有游戏库。 |         |
|         |                                               |         |
|         |  用户名                                        |         |
|         |  [ admin                                    ] |         |
|         |  显示名称（可选）                              |         |
|         |  [ 管理员                                   ] |         |
|         |  密码（至少 8 位）                             |         |
|         |  [ ••••••••••••                             ] |         |
|         |  确认密码                                      |         |
|         |  [ ••••••••••••                             ] |         |
|         |                                               |         |
|         |           [ 创建管理员并进入游戏库 ]            |         |
|         +-----------------------------------------------+         |
|          提示：无需配置 ARCADOCK_ADMIN_TOKEN 即可管理              |
+-------------------------------------------------------------------+
```

#### B. 登录页（`LoginView.vue`）

```text
+-------------------------------------------------------------------+
|                                                                   |
|                      [ brand ] Arcadock                           |
|                         私有游戏库登录                             |
|         +-----------------------------------------------+         |
|         |  用户名                                        |         |
|         |  [                                          ] |         |
|         |  密码                                          |         |
|         |  [                                          ] |         |
|         |  [✓] 保持登录                                  |         |
|         |                                               |         |
|         |  (错误信息位：用户名或密码错误 / 账号已禁用)     |         |
|         |                   [ 登录 ]                    |         |
|         +-----------------------------------------------+         |
|                                                                   |
+-------------------------------------------------------------------+
```

#### C. 控制台双模式侧栏与「用户管理」Tab（`ConsoleView.vue`）

复用现有 240px 双模式侧边栏与 Fluent 左侧 3px 竖向指示条，新增第 3 个垂直 Tab **「用户管理」**（图标：`users`）：

```text
+-----------------------+-----------------------------------------------------------+
| [侧边栏 240px·控制台]  | [顶栏右上角工具区]                          [◐] [管 ▾]  |
|                       |-----------------------------------------------------------|
|  Arcadock             |  用户管理                                  [ + 新建用户 ]  |
|  ← 返回游戏库          |-----------------------------------------------------------|
|                       |  共 2 个账户 · 1 位管理员 · 1 位普通用户                    |
|  控制台               |                                                           |
|    [仪表] 系统概览 [1]|  +-------------------------------------------------------+ |
|    [目录] 游戏库管理  |  | 管理员 (@admin) · [超级管理员] · 正常   [ 编辑 ] [改密] | |
|  ▎ [用户] 用户管理    |  | 游戏库权限：全部游戏库 · 活跃会话：2                      | |
|                       |  +-------------------------------------------------------+ |
|                       |  +-------------------------------------------------------+ |
|                       |  | Steam Deck (@deck) · [普通用户] · 正常                 | |
|                       |  | 游戏库权限：PC 游戏、独立游戏 · 活跃会话：1               | |
|                       |  |                     [ 编辑 ] [ 重置密码 ] [ 禁用 ] [删除]| |
|                       |  +-------------------------------------------------------+ |
|                       |                                                           |
|                       |  编辑/新建用户弹窗（UserEditorDialog.vue · Acrylic 浮层）： |
|                       |   - 用户名（新建可填，编辑只读） / 显示名称 / 初始密码       |
|  (左侧栏纯导航区，     |   - 角色：○ 普通用户  ○ 超级管理员                         |
|   底部不再放控件)      |   - 游戏库权限（普通用户）：○ 全部游戏库  ○ 指定游戏库：     |
|                       |       [✓] PC 游戏 (pc-main)   [✓] 独立游戏 (indie)        |
+-----------------------+-----------------------------------------------------------+
```

- **重置密码弹窗（`ResetPasswordDialog.vue`）**：输入新密码并二次确认，提示「重置后该用户所有设备将被强制下线」。
- **禁用/删除操作**：禁止对自己和最后一个启用超管显示可用按钮（置灰并附 `title` 说明）；删除采用二次确认弹窗。

#### D. 右上角主题切换与用户头像下拉菜单（`AppShell.vue`）

彻底精简左侧边栏底部（不再放置「控制台」、用户信息与主题切换按钮），使左侧栏纯粹聚焦于游戏库导航或控制台 3 个垂直 Tab；在主内容区右上角新增统一的轻量工具区（游戏库模式与控制台模式均展示）：

```text
                                                      [ ◐ ]  [ 管 ▾ ]
                                                  +----------------------+
                                                  | 管理员                |
                                                  | @admin · [超级管理员] |
                                                  |----------------------|
                                                  | ⚙ 控制台         [1] |
                                                  | 🔑 修改密码           |
                                                  |----------------------|
                                                  | ⎋ 退出登录            |
                                                  +----------------------+
```

- **主题切换按钮**：位于用户头像左侧，采用简洁的 `sun` / `moon` 图标按钮（保留 `localStorage` 持久化与 `aria-label` 提示）；`/setup` 与 `/login` 独立页右上角同样保留该主题切换按钮。
- **用户头像按钮与下拉菜单**（Fluent 2 Acrylic 浮层）：
  - 头像展示当前用户 `display_name` 首字母（无外链图依赖，纯 CSS 圆形/圆角徽标）；
  - 下拉菜单包含：
    1. 用户信息头部（`display_name`、`@username` 与角色徽章）；
    2. **「控制台」**（`settings` 齿轮图标 + 异常数徽标，**仅 `auth.isAdmin` 且当前不在 `/console` 时显示**）；
    3. **「修改密码」**（打开 `ChangePasswordDialog.vue`）；
    4. **「退出登录」**（调用登出接口、清空本地 `catalog` 缓存并跳转 `/login`）。
  - 交互细节：点击外部区域或按 `Escape` 自动关闭菜单，支持键盘聚焦与 `aria-expanded` 状态标注；在 `GameDetailView.vue` 的 Hero 沉浸头图下右上角工具区附带半透明底托保证对比度。

---

## 6. 分阶段施工拆解与安全/权限测试验收清单

### 6.1 分阶段施工拆解

| 阶段 | 范围与文件 | 关键产出 |
| --- | --- | --- |
| **阶段 1：后端账户与会话存储** | `core/Cargo.toml`、`core/src/auth.rs`（新增）、`core/src/main.rs`、`core/src/config.rs` | 引入 `argon2` 与 `rand_core`；实现 `<data_dir>/auth/` 双文件原子写、Unix `0o700`/`0o600`、Argon2id 哈希/校验、会话管理、限流、`ARCADOCK_ADMIN_TOKEN` 弃用告警与单元测试 |
| **阶段 2：后端鉴权中间件与全量 API** | `core/src/api.rs` | 实现 `Principal`、`csrf_protect`、`require_auth`、`require_admin`、脱敏 `health`、`auth/*` 全套接口、`admin/overview` 与 `admin/users*` 5 个管理接口、按库过滤与 ETag 隔离、旧令牌兼容；补齐集成测试 |
| **阶段 3：前端认证流与控制台用户管理** | `web/src/api.ts`、`web/src/state/{auth,catalog}.ts`、`web/src/router.ts`、`web/src/App.vue`、`web/src/components/{AppShell,FluentIcon,ChangePasswordDialog,UserEditorDialog,ResetPasswordDialog}.vue`、`web/src/views/{SetupView,LoginView,ConsoleView,GameDetailView}.vue` | 移除旧 `AdminAuthBanner` 与 `adminToken`；落地 `/setup`、`/login`、路由守卫、右上角主题切换与用户头像下拉菜单（进入控制台/改密/退出）、精简侧边栏底部、控制台「用户管理」Tab 及对应图标 |
| **阶段 4：验证门禁、单二进制打包与验收** | 前后端联合构建与端到端实测 | `core/` `fmt`/`clippy`/`test` 全绿；`web/` `typecheck`/`build` 全绿；`cargo build --release` 内嵌验收 |

### 6.2 安全与权限自动化测试验收清单

**后端单元测试与集成测试（`core/`）**：
- [ ] **初始化与防竞态**：0 用户时 `auth/status` 返回 `initialized: false`；未初始化时访问 `/api/v1/games` 被拦截；并发调用两次 `POST /api/v1/auth/setup` 仅 1 次返回 `201`，另 1 次返回 `409 ALREADY_INITIALIZED`。
- [ ] **密码与敏感信息保护**：`users.json` 中仅存在 `$argon2id$` PHC 哈希，不含明文密码；所有 `auth/*`、`admin/users*` 响应与错误消息均不含 `password_hash` 或 `token_hash`；`sessions.json` 仅存 SHA-256 摘要，不存原始 Cookie 令牌。
- [ ] **损坏与容错**：`users.json` 损坏或 `schema_version != 1` 时服务拒绝启动（fail-closed）；`sessions.json` 损坏时记录告警并正常启动（fail-safe）。
- [ ] **Cookie 属性与 CSRF**：登录响应携带 `HttpOnly`、`SameSite=Lax`；带 `X-Forwarded-Proto: https` 时附带 `Secure`；跨站 `Origin` 或 `Sec-Fetch-Site: cross-site` 的 Cookie 写请求返回 `403 CSRF_REJECTED`。
- [ ] **登录频控**：连续 10 次密码错误触发 `429 RATE_LIMITED`，正确登录后计数器清零。
- [ ] **普通用户防越权**：
  - `GET /api/v1/libraries` 仅返回已授权库；
  - `GET /api/v1/games` 不包含未授权库游戏；指定未授权 `?library=` 返回 `404`；
  - 直接请求未授权游戏的 `GET /api/v1/games/{id}`、`/download`、`/assets/{slot}` 均返回 `404`；
  - 访问任意 `/api/v1/admin/*` 接口返回 `403 FORBIDDEN`。
- [ ] **ETag 与缓存隔离**：两账号对 `GET /api/v1/games` 的 `ETag` 不同且响应含 `Cache-Control: private, no-cache` 与 `Vary: Cookie`；管理员修改某用户库权限后，旧 `ETag` 不再命中 `304`。
- [ ] **防自锁与会话即时吊销**：禁止删除/禁用/降权最后一个启用超管；禁止管理员删除/禁用自己；禁用用户、删除用户、管理员重置密码后，目标用户原有 Cookie 立即返回 `401`；本人改密保留当前会话并吊销其他会话。
- [ ] **`ARCADOCK_ADMIN_TOKEN` 过渡兼容**：未配置 `admin_token` 时超管 Cookie 可正常调用所有管理接口（不再返回 `503`）；已配置时无 Cookie 携带有效 Bearer Token 可调用 `POST /api/v1/admin/rescan`，无效 Token 返回 `401`。

**前端门禁与实测验收（`web/`）**：
- [ ] `pnpm run typecheck` 与 `pnpm run build` 零错误通过。
- [ ] 浏览器完整走通：首次访问自动跳转 `/setup` → 创建超管 → 进入控制台新增游戏库与普通用户（仅勾选部分库）→ 退出登录 → 普通用户登录验证只见授权库且不可见/不可进 `/console` → 尝试直链访问未授权游戏详情与 `/console` 均被拦截 → 管理员重置密码后普通用户旧标签页触发 `401` 自动回登录页。
