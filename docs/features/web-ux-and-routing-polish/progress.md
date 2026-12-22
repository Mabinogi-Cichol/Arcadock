# Web 易用性、视觉打磨与可读路由改造 — 施工进度

> 当前状态：**待实现（方案已落盘，等待用户审阅确认）**
> 设计文档：[design.md](design.md)
> 特性分支：`feature/web-ux-and-routing-polish`

---

## 2026-12-23：全面排查与方案落盘

- **已完成**：
  - 完成 `web/src/`、`core/src/`、`plugins/` 的静态审查，定位用户指出的 6 项核心问题根因及 6 项衍生问题（E1～E6）。
  - 执行 `/web-ui-verify` 多模态实景截图体检（Playwright + 本机 Edge）：
    - `default` 预设 9 条路由 × 深浅双主题 × 桌面/移动共 36 张截图：`pageErrors: 0`、`consoleErrors: 0`、`failedRequests: 0`、`horizontalOverflows: 0`。
    - `overflow` 预设 3 条路由 × 深浅双主题 × 桌面/移动共 12 张截图：**检出 4 处严重横向溢出**（`/games/game-1` 桌面端 `scrollWidth: 6245px`、移动端 `4092px`）。
    - 看图额外定位搜索框 CSS 特异性双层内框、移动端详情按钮竖折、移动端控制台页头异常居中、插件空密钥清空按钮仍可点击等实景缺陷（V1～V3）。
  - 与用户对齐全部 3 项关键设计决策：
    1. URL 可读路由采用 **方案 A**（库 `/libraries/:slug`，游戏 `/games/:slug~:id`）；
    2. 双语言回退统一在 Steam/VNDB 生效，并新增**用户级个人设置界面（`/settings`）**，库级默认继承用户级设置；
    3. 合并为单一完整迭代方案并落盘。
  - 从 `main` 切出特性分支 `feature/web-ux-and-routing-polish`，清理临时目录 `web/web/`，落盘 `design.md`、`progress.md` 并更新 `docs/features/README.md` 索引。
- **待办里程碑**：
  - [ ] **P1**：后端数据模型与 API（SQLite v2 迁移、用户偏好与语言继承、插件双语言回退、库 Slug、异步 `rescan`）
  - [ ] **P2**：前端个人设置页（`/settings`）、双语言标准 `<select>` 与可读 Slug 路由重构
  - [ ] **P3**：异步扫描弹窗自动关闭、全局任务轮询、Banner 进度条、悬浮进度胶囊、控制台 Jellyfin 圆形角标进度与标签折叠筛选
  - [ ] **P4**：Fluent 控件统一（Toggle Switch / `<select>` / 弹窗规范）、视觉与响应式缺陷修复（搜索框、6245px 溢出、移动端布局等）及 `/web-ui-verify` 全量回归验收
