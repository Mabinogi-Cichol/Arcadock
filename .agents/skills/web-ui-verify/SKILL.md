---
name: web-ui-verify
description: 修改 Arcadock Web 前端（web/）视图、组件、样式、路由或交互逻辑后的多模态自动化验收流程。使用 Playwright 无头渲染本机 Edge/Chrome 截图并结合 /api/v1/** Mock 场景夹具或 Live 全栈模式，在交付前自动完成 report.json 硬指标校验与 read_file 逐张看图自检。
---

# Web UI 多模态自动化验收

> 配套脚手架：`web/verify/run.mjs`、`web/verify/mocks.mjs`（设计文档见 `docs/features/web-ui-verify/design.md`）。

## 触发条件

- 凡修改 `web/` 下的视图、组件、样式、路由或交互逻辑，**交付前必须执行**。
- 用户显式要求进行 Web UI 视觉验收、响应式检查或回归截图时执行。

## 标准化 5 步闭环

1. **前置底线**：先确认静态检查与构建通过：
   ```powershell
   pnpm --dir web typecheck && pnpm --dir web build
   ```
2. **选择模式与场景**：
   - `mock` 模式（默认）：无需启动 `core/` 后端，通过 `page.route('**/api/v1/**')` 注入夹具，适合日常 UI、布局、空态、溢出态与权限态回归。
   - `live` 模式：对接运行中的真实 `core` 后端（如 `--base-url http://127.0.0.1:8080`），或通过 `--api-target <url>` 让临时 Vite 代理真实 API。
   - 按改动范围选择 `--preset`、`--routes`、`--themes`、`--viewports` 或自定义 `--scenario`。
3. **单条命令执行（Windows 沙箱规则）**：
   - 因验收涉及 `127.0.0.1` 本地回环连接与本机浏览器进程，**必须使用单条命令直接以 `BypassSandbox: true` 执行**。
   - 临时 Vite 服务由 `web/verify/run.mjs` 内部启停并在 `finally` 块中兜底清理，**严禁**先挂后台 Vite 再另起命令连接。
   ```powershell
   pnpm --dir web verify:ui -- --mode mock --preset default --routes "/,/all,/libraries/lib-1,/games/game-1,/console" --themes "dark,light" --viewports "desktop,mobile"
   ```
   > PowerShell 注意：逗号分隔的参数值（`--routes`、`--themes`、`--viewports`）必须加双引号，避免被解析为数组后展开为空格。
4. **双层强制核验**：
   - **硬指标**：读取 `web/.verify-output/<run-id>/report.json`，核实：
     - `summary.pageErrors === 0`
     - `summary.consoleErrors === 0`
     - `summary.failedRequests === 0`（无非预期 `>=400` 响应）
     - `summary.horizontalOverflows === 0`（无意外横向滚动条）
   - **多模态看图**：使用 `read_file` 逐张打开产出的 `.png` 截图，按下方「固定视觉检查清单」审查。
5. **自愈重跑**：发现硬指标失败或视觉缺陷时，直接修复代码并重跑对应验收命令，直到硬指标与视觉检查全部通过后再向用户汇报。

## CLI 参数与 5 套预设

| 参数 | 默认值 | 说明 |
| --- | --- | --- |
| `--mode <mock\|live>` | `mock` | `mock` 注入夹具；`live` 对接真实后端 |
| `--routes <list>` | 核心路由集合 | 逗号分隔的路由，如 `/,/all,/libraries/lib-1,/games/game-1,/console` |
| `--preset <name>` | `default` | Mock 场景预设（见下表） |
| `--themes <list>` | `dark,light` | 导航前通过 `addInitScript` 写入 `localStorage` 的主题键 |
| `--viewports <list>` | `desktop,mobile` | `desktop`（`1440×900`）、`mobile`（`390×844`） |
| `--scenario <path>` | 无 | 自定义交互剧本 `.mjs` 路径，用于验收弹窗、抽屉、表单等动态状态 |
| `--base-url <url>` | 无 | `live` 模式直连目标地址，跳过临时 Vite 启动 |
| `--api-target <url>` | 无 | `live` 模式配合临时 Vite 代理时覆盖 `VITE_API_TARGET` |
| `--out-dir <path>` | `web/.verify-output/<timestamp>` | 指定报告与截图输出目录 |
| `--soft` | `false` | 遇到错误仍返回退出码 `0`（默认返回非零） |

**浏览器通道环境变量**：默认优先 `channel: 'msedge'`，失败回退 `channel: 'chrome'`；可通过 `VERIFY_BROWSER_CHANNEL` 或 `VERIFY_EXECUTABLE_PATH` 覆盖。

**5 套 Mock 预设**：
- `default`：管理员身份 + 多游戏库、示例游戏、刮削插件与任务记录；
- `empty`：空游戏库/空游戏/空任务列表，验证空态排版；
- `overflow`：超长标题、密集标签、大数值与长路径，验证截断与防溢出；
- `uninitialized`：`initialized: false`，验证 `/setup` 初始化引导；
- `guest`：普通用户身份（`role: 'user'`），验证 `/console` 权限拦截。

## 自定义交互剧本（`--scenario`）模板

剧本文件为 ESM `.mjs`，导出 `run` 函数：

```js
export async function run({ page, capture, baseUrl, preset, theme, viewport }) {
  await page.goto(new URL('/console', baseUrl).toString(), { waitUntil: 'networkidle' })
  await page.getByRole('button', { name: '新建' }).click()
  await page.waitForSelector('[role="dialog"], .modal')
  await capture('modal-open')
}
```

运行示例：

```powershell
pnpm --dir web verify:ui -- --mode mock --preset default --themes dark --viewports desktop --scenario ./path/to/scenario.mjs
```

## 固定视觉检查清单

每次使用 `read_file` 查看截图时，逐项核对：

1. **布局对齐**：导航栏、侧边栏、卡片网格、表格与操作按钮是否对齐一致，无错位或塌陷。
2. **文字截断与重叠**：标题、路径、标签、徽章是否合理换行或省略，无溢出容器、遮挡或重叠。
3. **明暗主题对比度**：`dark` 与 `light` 主题下正文、次级文字、边框、按钮与状态标签是否清晰可读。
4. **弹窗 / 抽屉层级与遮罩**：遮罩是否覆盖视口、弹窗是否居中/不越界、焦点与关闭入口是否明显。
5. **移动端响应折行**：`390×844` 视口下无意外横向滚动条，操作按钮与导航可触达且不互相挤压。
6. **空态与边界态**：`empty`、`overflow`、`uninitialized`、`guest` 场景下文案清晰、图标居中、提示完整。

## 注意事项

- 产物目录 `web/.verify-output/` 已加入 `.gitignore`，禁止提交截图与报告。
- 若发现 `web/src/` 产品代码缺陷且不在当前授权修改范围内，先汇报定位结果，再决定修复范围。
