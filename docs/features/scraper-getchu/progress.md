# Getchu.com 刮削源插件施工记录

- **状态**：待实现
- **关联分支**：`feature/scraper-getchu`
- **设计方案**：[design.md](design.md)

## 2026-12-25

### 已完成
- 完成 Getchu.com 实测协议调研：
  - 确认响应与搜索参数编码均为 `EUC-JP`（UTF-8 搜索几乎零命中）；
  - 确认年龄确认 Cookie（`getchu_adalt_flag=getchu.com`）与 `Referer` 约束；
  - 确认搜索页 `<ul class="display">` 列表结构与详情页 `id="soft-title"` / `id="soft_table"` / `tabletitle`+`tablebody` 结构；
  - 确认包装封面与样本 CG 无 `Referer` 返回 `403 Forbidden`，携带 `Referer` 返回 `200 OK` + `image/jpeg`。
- 完成分支整理：将 `feature/scraper-unified-matching` 快进合并回 `main`，并从 `main` 创建干净分支 `feature/scraper-getchu`。
- 落盘设计方案 [design.md](design.md) 并更新 [功能索引](../README.md)。

### 待办
- 等待用户确认 `design.md` 后，依次实施：
  1. 阶段 1：宿主通用能力扩展（`arcadock.encoding`、图片下载自定义请求头、同源缩略图安全代理）与单测；
  2. 阶段 2：`plugins/getchu/` 插件实现与离线夹具测试；
  3. 阶段 3：`cargo fmt` / `clippy` / `test` 验证门禁与真实站点端到端冒烟验证。
