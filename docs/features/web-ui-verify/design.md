# Web UI 多模态自动化验收脚手架与 Skill

> 本文档定义 Arcadock Web 前端（`web/`）的 Playwright 无头自动化验收脚手架（方案 1 + 方案 3）及配套项目级 Skill（`web-ui-verify`）的架构、接口契约与验收标准。

---

## 1. 目标、范围与 Jellyfin 对照说明

### 1.1 目标

1. **消除人工与权限阻塞**：解决 Web 管理界面验收依赖人工、且内置浏览器子代理在本地回环与授权弹窗下频繁受限的问题。
2. **多模态自验闭环**：通过 **Playwright 无头渲染截图（方案 1）+ `/api/v1/**` Mock 多场景夹具（方案 3）+ Agent 原生多模态 `read_file` 看图自检**，在交付前自动完成视觉、布局与运行时错误核验。
3. **沉淀为项目级 Skill**：将验收命令、场景预设、交互剧本写法、Windows 沙箱执行规范与多模态检查清单固化至 `.agents/skills/web-ui-verify/SKILL.md`，确保后续所有前端改动均可稳定复用。

### 1.2 非目标（Out-of-Scope）

- 不修改 `core/` 核心业务逻辑与对外 HTTP API。
- 不修改 `web/src/` 产品界面布局与交互逻辑。
- 不引入大型 E2E 测试框架（如完整 `@playwright/test` 测试套件）或强制下载独立 Chromium 内核二进制。
- 不将临时截图、运行报告或凭据提交进 Git 仓库。

### 1.3 Jellyfin 对照说明

本功能属于开发工程化与多模态验收基础设施，不涉及前台/控制台产品信息架构或 Jellyfin 对照交互，无产品侧偏离项。

---

## 2. 整体架构与双运行模式

```text
单条命令启动 (pnpm verify:ui)
  ├─ [mock 模式] 自动拉起临时 Vite + page.route('**/api/v1/**') 拦截注入多场景夹具
  └─ [live 模式] 对接运行中的 core 后端 (8080) 或内嵌 dist，走真实全栈链路
        ↓
  复用本机 Edge/Chrome 无头模式执行：路由巡检 或 --scenario 自定义交互剧本
        ↓
  产出验收包 web/.verify-output/<run-id>/
    ├── *.png         (桌面 1440×900 + 移动 390×844 × 深/浅主题全页截图)
    └── report.json   (pageerror、console.error、失败请求、横向溢出检测)
        ↓
  Agent 读取 report.json 硬指标 + read_file 逐张多模态看图自检 → 发现问题自修重跑
```

### Windows 沙箱执行约束

- 因验收过程同时涉及 `127.0.0.1` 本地回环连接与本机浏览器进程，运行 `pnpm verify:ui` 时须使用单条命令直接以 `BypassSandbox: true` 执行。
- 在 `mock` 模式（及未指定 `--base-url` 的 `live` 模式）下，临时 Vite 服务由 `web/verify/run.mjs` 内部启停并在 `finally` 块中兜底清理，**禁止**先挂后台 Vite 再另起命令连接，避免残留进程与端口占用。

---

## 3. 脚手架详细设计（`web/verify/`）

### 3.1 依赖与浏览器通道

- 在 `web/package.json` 仅新增：
  - `devDependencies`: `"playwright-core"`
  - `scripts`: `"verify:ui": "node verify/run.mjs"`
- 浏览器启动策略：
  - 默认优先尝试复用本机 Microsoft Edge（`channel: 'msedge'`）；
  - 若启动失败则自动回退本机 Google Chrome（`channel: 'chrome'`）；
  - 支持环境变量覆盖：`VERIFY_BROWSER_CHANNEL`（指定 channel）与 `VERIFY_EXECUTABLE_PATH`（指定浏览器可执行文件绝对路径）。

### 3.2 CLI 参数（`web/verify/run.mjs`）

| 参数 | 默认值 | 说明 |
| --- | --- | --- |
| `--mode <mock\|live>` | `mock` | `mock` 模式自动注入夹具；`live` 模式对接真实后端 |
| `--routes <list>` | 核心路由集合 | 逗号分隔的路由列表，如 `/,/all,/libraries/lib-1,/games/game-1,/console` |
| `--preset <name>` | `default` | Mock 场景预设：`default` / `empty` / `overflow` / `uninitialized` / `guest`（仅 `mock` 模式生效） |
| `--themes <list>` | `dark,light` | 逗号分隔的主题列表；通过 `page.addInitScript` 在导航前写入 `localStorage.setItem('arcadock.theme', theme)` |
| `--viewports <list>` | `desktop,mobile` | 视口列表：`desktop`（`1440×900`）、`mobile`（`390×844`） |
| `--scenario <path>` | 无 | 可选自定义交互剧本 `.mjs` 路径，导出 `async function run({ page, capture, baseUrl, preset, theme, viewport })`，用于验收弹窗、抽屉、表单提交等动态交互 |
| `--base-url <url>` | 无 | `live` 模式直接访问目标地址（如 `http://127.0.0.1:8080`），跳过临时 Vite 启动 |
| `--api-target <url>` | 无 | `live` 模式配合临时 Vite 代理时覆盖 `VITE_API_TARGET` |
| `--out-dir <path>` | `web/.verify-output/<timestamp>` | 指定截图与报告输出目录 |
| `--soft` | `false` | 遇到错误仍返回退出码 `0`；默认遇到 `pageerror`、`console.error` 或非预期 `>=400` 响应时返回非零退出码 |

### 3.3 Mock 夹具设计（`web/verify/mocks.mjs`）

- 严格对齐 [web/src/api.ts](../../../web/src/api.ts) 的 `/api/v1/*` 接口契约，覆盖以下路由：
  - **认证与账户**：`/auth/status`、`/auth/me`、`/auth/login`、`/auth/setup`、`/auth/logout`、`/auth/password`
  - **前台浏览**：`/libraries`、`/games`、`/games/:id`
  - **控制台与管理**：`/admin/overview`、`/admin/libraries`、`/admin/libraries/scan-preview`、`/admin/users`、`/admin/plugins`、`/admin/scrape/jobs`、`/admin/scrape/jobs/:id`、`/admin/fs/dirs`、`/admin/games/:id/executables`
  - **写操作兜底**：常见 `POST` / `PUT` / `DELETE` 管理操作返回结构合法的成功响应体，支持在 `--scenario` 剧本中验证弹窗保存与反馈提示。
- **静态资源兜底**：Mock 模式下封面、横幅、图标等图片资产请求统一返回内置轻量 SVG Data/Buffer 占位图，避免外链失败或 404 干扰 Console/Network 错误检查。
- **5 套场景预设**：
  1. `default`：管理员身份 + 多游戏库与示例游戏 + 刮削插件与任务记录；
  2. `empty`：空游戏库与空游戏/空任务列表，用于验证空态排版；
  3. `overflow`：超长游戏标题、密集标签、大体积数值与长路径，用于验证截断与溢出保护；
  4. `uninitialized`：`initialized: false`，用于验证 `/setup` 初始化引导流程；
  5. `guest`：普通用户身份（`role: 'user'`），用于验证 `/console` 权限拦截行为。

### 3.4 验收包产出与硬指标校验

- 所有产物输出至 `web/.verify-output/<run-id>/`（在 `.gitignore` 中忽略）。
- 截图命名规范：`<序号>-<slug>-<viewport>-<theme>.png`（默认 `fullPage: true` 全页截图；剧本模式支持通过 `capture(name)` 自定义状态后缀）。
- `report.json` 结构：
  - 顶层元数据：`runId`、`mode`、`preset`、`browserChannel`、`baseUrl`、`startedAt`、`durationMs`；
  - `summary`：`totalShots`、`pageErrors`、`consoleErrors`、`failedRequests`、`horizontalOverflows`；
  - `entries[]`：逐条记录 `name`、`url`、`viewport`、`theme`、`screenshot`、`scrollWidth`、`clientWidth`、`hasHorizontalOverflow`、`consoleErrors`、`pageErrors`、`failedRequests`。

---

## 4. 项目级 Skill 固化设计（`.agents/skills/web-ui-verify/SKILL.md`）

1. **触发条件**：
   - 凡修改 `web/` 下的视图、组件、样式、路由或交互逻辑，交付前必须执行；
   - 用户显式要求进行 Web UI 视觉验收或回归截图时执行。
2. **标准化 5 步闭环**：
   1. **前置底线**：先在 `web/` 通过 `pnpm typecheck` 与 `pnpm build`；
   2. **选择模式与范围**：根据改动选择 `mock`（`default` / `empty` / `overflow` / `uninitialized` / `guest`）或 `live` 模式，以及对应 `--routes` 或 `--scenario` 交互剧本；
   3. **单条命令执行**：Windows 下使用 `BypassSandbox: true` 执行 `pnpm verify:ui ...`，由脚本统一托管 Vite 与浏览器生命周期；
   4. **双层强制核验**：
      - 读取 `report.json` 校验硬指标（`pageErrors === 0`、`consoleErrors === 0`、无非预期 `>=400` 响应、无意外横向滚动条）；
      - 使用 `read_file` 逐张查看产出 PNG，按固定视觉检查清单审查：布局对齐、文字截断/重叠、明暗主题对比度、弹窗/抽屉层级与遮罩、移动端响应折行、空态与边界态表现；
   5. **自愈重跑**：发现问题则直接修复代码并重跑验收，直至硬指标与视觉检查均通过后再向用户汇报。
3. **规则联动（可选）**：可在 `AGENTS.md` 的「验证纪律」中补充一行说明，指向 `.agents/skills/web-ui-verify/SKILL.md`。

---

## 5. 拟改动文件清单与验收标准

### 5.1 拟改动文件

- `web/package.json` & `web/pnpm-lock.yaml`（新增 `playwright-core` 依赖与 `verify:ui` 脚本）
- `web/verify/run.mjs`（统一 CLI 验收入口、服务托管、浏览器调度、截图与报告生成）
- `web/verify/mocks.mjs`（对齐 `web/src/api.ts` 的 5 套 Mock 场景夹具与 SVG 占位资源）
- `.gitignore`（追加 `web/.verify-output/`）
- `.agents/skills/web-ui-verify/SKILL.md`（固化多模态自验流程与检查清单）
- `AGENTS.md`（可选：在「验证纪律」中追加一行 Skill 引用）

### 5.2 验收标准

1. `web/` 静态校验通过：`pnpm typecheck` 与 `pnpm build` 均退出码为 `0`；
2. `mock` 模式在 `default` / `empty` / `overflow` 等预设下跑通核心路由（`/`、`/all`、`/libraries/lib-1`、`/games/game-1`、`/console`、`/setup`、`/login`），`report.json` 中 `pageErrors = 0`、`consoleErrors = 0`、无非预期 `>=400` 请求；
3. 至少验证一个 `--scenario` 交互剧本（例如打开弹窗或抽屉后截图并核验状态）；
4. Agent 实际使用 `read_file` 多模态读取产出截图并给出视觉核验结论，且脚本退出后无残留 Vite 或浏览器进程。

---

## 6. 待确认事项

1. **浏览器通道策略**：默认优先复用本机 Edge（`msedge`）并自动回退 Chrome（`chrome`），是否同意？
2. **`AGENTS.md` 联动**：是否需要在 `AGENTS.md` 的「验证纪律」中补充一行引用，指向 `web-ui-verify` Skill？
3. **分支归属**：当前工作区位于 `feature/scraper-context-matching` 且 `debug-local.bat` 存在本地未提交改动，施工时是另起 `feature/web-ui-verify` 分支，还是保留在当前分支推进？
