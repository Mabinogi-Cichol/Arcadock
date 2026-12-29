# 第一梯队多语言刮削源（ScreenScraper / GOG / Bangumi / IGDB）与插件 API 引导施工记录

> 状态：施工中（阶段 0 已完成）
> 关联设计：[design.md](design.md)
> 分支：`feature/scraper-tier1-multilang`

## 阶段检查表

- [x] 阶段 0：四大源实时接口与 CDN 探测、认证/多语言字段核实与脱敏夹具留存
- [ ] 阶段 1：宿主与插件页通用能力补强（Manifest 引导字段、`arcadock.cache` 内存 TTL 缓存、ScreenScraper 限流、ROM 文件指纹提示、Web 插件详情页引导渲染）
- [ ] 阶段 2：Bangumi 内置刮削插件实现与离线单测
- [ ] 阶段 3：GOG 内置刮削插件实现与离线单测
- [ ] 阶段 4：IGDB 内置刮削插件实现与离线单测
- [ ] 阶段 5：ScreenScraper 内置刮削插件实现与离线单测 + `core/src/plugin/mod.rs` 内置插件断言更新
- [ ] 阶段 6：全量验证门禁（`cargo fmt/clippy/test`、Web 构建、`web-ui-verify` 截图验收与真实联网 `inspect scrape` 冒烟）

## 进展日志

### 2026-12-29
- 根据用户确认，将立项范围修正为「第一梯队」4 个多语言刮削源：`ScreenScraper`、`GOG`、`Bangumi`、`IGDB`，并同步重命名分支为 `feature/scraper-tier1-multilang`。
- 完成旧目录清理、新 [design.md](design.md) 与本进度文档落盘及 [docs/features/README.md](../README.md) 索引更新。
- 当前处于方案评审阶段，**未修改任何业务代码**；等待用户确认设计方案后再进入阶段 0 施工。
- 用户确认启动全部阶段分批施工（每阶段完成后提交 Git）。
- **阶段 0 实测结论（已通过）**：
  - **Bangumi**（`api.bgm.tv`、`lain.bgm.tv`）：`POST /v0/search/subjects?limit=3`（携带 `User-Agent` 与 `filter.type=[4]`）正常返回 `data[].{id, name, name_cn, date, images}`；`GET /v0/subjects/{id}` 正常返回 `summary`、`meta_tags`、`tags`、`images.{small,grid,large,medium,common}` 与 `infobox`（含 `中文名`、`别名`、`平台`、`游戏类型`、`开发`、`发行`、`发行日期` 等）。
  - **GOG**（`catalog.gog.com`、`api.gog.com`、`images.gog-statics.com`、`*.gog-statics.com`）：`GET /v1/catalog?query=Witcher&productType=in:game,pack&locale=zh-Hans&countryCode=CN&limit=2` 正常返回简体中文 `title`、`releaseDate`（`YYYY.MM.DD`）、`developers`、`publishers`、`coverVertical`、`coverHorizontal`、`screenshots`；`GET /products/{id}?expand=description,screenshots&locale=zh-Hans` 返回 `description.{lead,full}`（HTML）、`images.{background,logo,logo2x,icon,sidebarIcon}`（协议相对 `//images-[1-4].gog-statics.com/...`）与 `screenshots[].formatted_images[].image_url`。
  - **IGDB**（`id.twitch.tv`、`api.igdb.com`、`images.igdb.com`）：`POST /oauth2/token` 返回 HTTP `400`（缺凭据，端点可达）；`POST /v4/games` 返回 HTTP `401`（未鉴权，端点可达）。
  - **ScreenScraper**（`api.screenscraper.fr`、`neoclone.screenscraper.fr`、`media.screenscraper.fr`）：`GET /api2/jeuInfos.php?output=json&romtype=rom&romnom=test.nes` 返回 HTTP `400`（`Champ systemeid obligatoire si aucun CRC`，端点可达）。
