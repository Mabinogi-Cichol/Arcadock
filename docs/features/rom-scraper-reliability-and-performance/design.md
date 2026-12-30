# 多平台 ROM 刮削可靠性、性能与中文匹配专项改造设计方案

## 目标

以本地调试环境中「Nintendo 3DS」中文汉化 ROM 库暴露的问题为基线样本，系统性解决多平台 ROM 刮削中的两类核心问题：

1. **可靠性与匹配命中率**：消除宿主 Lua 空表反序列化崩溃，将 3DS 基线任务成功率从 **8.0%（21/264）** 先恢复至 **~52%（137/264）**；随后通过标题清洗、多 Query 生成、打分模型通用化与 Bangumi 平台感知，进一步提升中文主机/掌机 ROM 命中率，同时确保既有 PC/GAL 库（97.6%）与英文 No-Intro ROM 匹配精度不退化。
2. **刮削吞吐与耗时**：消除失败瀑布穿透中的重复全量目录下载、跨平台误调、无条件 NAS SMB 读盘与静默超时黑洞，将 3DS 刮削平均耗时从 **4.38 秒/款（8 并发折合单款端到端 ~35 秒）** 大幅压缩至亚秒级。

---

## 背景与根因基线

基于本地调试数据库（`arcadock.db`）中已完结任务 `scrape-000000000000000f`（Nintendo 3DS 库，264 款，总耗时 `1155s`）的实测统计：

### 1. 成功率与匹配归因

| 归因分类 | 数量 | 占比 | 关键事实 |
| --- | ---: | ---: | --- |
| `failed`：`bangumi.fetch` 空表反序列化崩溃 | **116** | **43.9%** | 100% 为 `deserialize error: invalid type: map, expected a sequence`；全量审计发现 7 个内置插件存在同类空表隐患 |
| `unmatched`：`low_confidence` | 68 | 25.8% | 多数为 Bangumi Top 10 未召回正主（0.12~0.50）、民间旧译名差异或清洗残留（0.53~0.71） |
| `unmatched`：`short_query` | 51 | 19.3% | 仅 **7 条** 为 `0.90` 副标题正主误杀；约 **40 条** 正确拦截了续作/版本错配（如 `绘图方块e2` vs `S2`、`洞窟物语2D` vs `3D`、`重装机兵4` vs `R`） |
| `succeeded` | **21** | **8.0%** | 加上本库历史成功 6 款共 27/270，**100% 来自 `bangumi`** |
| `unmatched`：`ambiguous_match` | 5 | 1.9% | 含 `史莱姆的野望 (1.00)`、`马里奥与路易RPG4 (0.90)` 等 |
| `unmatched`：全源无结果 | 3 | 1.1% | 如 `# 字库工具3.1 ...` |

### 2. 耗时 6 重根因

1. **失败瀑布穿透**：`bangumi` 92% 未成功（含 43.9% `fetch` 崩溃），导致几乎每款游戏串行穿透 `libretro` → `hasheous` → `nintendo-switch`。
2. **全量静态目录无缓存反复下载与解析**：宿主虽已有 `arcadock.cache`，但 `CACHE_MAX_VALUE_BYTES = 16 KiB` 装不下 `libretro`（378 KB HTML）与 `nintendo-switch`（HK 522 KB + CN 265 KB JSON）。
3. **`allow_error = true` 静默吞掉超时与重试**：`nintendo-switch` 与 `hasheous` 未设短 `timeout_secs`，默认单次 15s × 最多 3 次尝试（受 `HOOK_TIMEOUT = 45s` 封顶），失败后静默转为 `status = 0` 空表且不写 `warnings`。
4. **前后端均缺失 `supported_platforms` 硬过滤**：前端自定义插件列表无过滤无提示平铺展示，后端运行期也不校验 `supported_platforms`，导致 3DS 库白跑 Switch 源。
5. **2 个单线程 Lua Worker CPU 阻塞 + Origin 限流**：`CONCURRENCY = 8` 挤在 `LOCAL_WORKERS = 2` 上同步解码大 JSON / 扫描大 HTML，叠加非 VNDB 域名 `4 req/s` / `4 in-flight` 限流。
6. **无条件前置 NAS SMB 读盘**：`scrape.rs` 在进入第一个 provider（`bangumi`）前即对 `.zip` 执行 `symlink_metadata` 并对 `<= 64 MiB` 文件全量读取算 CRC32，即使仅 `hasheous` 消费 `ctx.rom_file`。

---

## Jellyfin 对照与交互边界

参照 [docs/positioning.md](../../positioning.md) 第 7 节「Jellyfin 功能对照参考」：

- **对照对象**：Jellyfin `Dashboard > Libraries > Metadata / Image Fetchers`。
- **对齐点**：库级刮削源配置按库的内容类型与目标平台范围展示兼容的提供者，不把不兼容平台的提供者无提示平铺到可选列表中。
- **刻意差异与理由**：对于历史配置中用户已误选的不兼容插件（如当前 3DS 库已选 `nintendo-switch`），不在打开编辑弹窗时静默移除，而是保留在已选列表中并展示明确警示标签（“不支持当前平台，刮削时将自动跳过”），由用户主动决定是否移除；同时后端运行期做兜底跳过，确保旧库无需手动重保存即可立即止血。

---

## 技术方案

### 4.1 宿主反序列化契约兼容 Lua 空表 `{}` → 空 `Vec`

- **`core/src/plugin/runtime/models.rs`**：
  - 新增通用 serde 反序列化 helper（如 `deserialize_lua_vec`）：接受正常 `sequence`、`null`/`nil` 以及**空 `map {}`** 并转换为 `Vec::new()`；若遇**非空 `map`** 则继续报错，维持契约严格性。
  - 覆盖字段：`SearchCandidate`（`platforms` / `aliases` / `developers` / `publishers`）、`ScrapeMetadata`（`tags`）、`AssetUrls::Multiple` 以及被 `ScrapeMetadata` flatten 的 `GameMetadataFields`（位于 `core/src/catalog/` 的 `Vec<String>` 字段，如 `developers` / `publishers` / `genres` 等）。
- **内置插件双保险清理**：
  - 同步排查并清理 `plugins/{bangumi,nintendo-switch,gog,dlsite,getchu,steam,vndb}/main.lua` 中可能将空 Lua 表 `{}` 返回给数组字段的路径（空时返回 `nil` 或由宿主统一兼容）。

### 4.2 平台过滤、静态目录缓存、惰性 ROM 哈希与超时可观测性

- **平台过滤（前后端双层防呆）**：
  - `core/src/plugin/manifest.rs`：新增 `PluginManifest::supports_platform(&self, platform: Option<&str>) -> bool`（`supported_platforms` 为空视为通用；非空时按小写精确匹配）。
  - `core/src/plugin/scrape.rs`：自动刮削主循环与聚合搜索按 `game.platform` 自动跳过不兼容插件（已显式绑定 `external_id` 或用户手动指定单源识别的例外路径保留）。
  - `web/src/components/LibraryEditorDialog.vue` 与 `web/src/components/LibraryScraperSettingsSection.vue`：未选中列表按目标平台过滤不兼容插件；对历史配置中已选中的不兼容插件展示“不支持当前平台，刮削时将自动跳过”警示标签。
- **静态目录跨游戏缓存**：
  - `core/src/plugin/runtime/sandbox.rs`：扩展 `PluginScript.cache`（`arcadock.cache`）预算机制，将 `CACHE_MAX_VALUE_BYTES` 从 `16 KiB` 提升至足以容纳静态目录（如单条上限 `2 MiB`、单插件总字节上限 `4 MiB` + FIFO/LRU 淘汰），并评估防止同 URL 并发惊群。
  - `plugins/libretro/main.lua`（`Named_Boxarts/` 378 KB HTML）与 `plugins/nintendo-switch/main.lua`（`CN.zh.json` 265 KB / `switch_software.json` 522 KB）接入 `arcadock.cache.get/set`（TTL 约 30 分钟）。
- **惰性 ROM 哈希与压缩包跳过**：
  - `core/src/plugin/manifest.rs`：新增 `needs_rom_hash: bool`（默认 `false`，仅在 `plugins/hasheous/plugin.toml` 中置为 `true`）。
  - `core/src/plugin/scrape.rs`：将 `rom_file.get_or_init(...)` 延后至即将执行 `needs_rom_hash == true` 的插件前惰性触发；并在 `hash_rom_file` 中跳过 `.zip` / `.7z` / `.rar` / `.tar` 等压缩包外壳 CRC32 计算。
- **`allow_error` 超时收敛与诊断日志**：
  - `plugins/nintendo-switch/main.lua` 与 `plugins/hasheous/main.lua`：对 `allow_error = true` 请求显式设置短 `timeout_secs`（如 6–8 秒）。
  - `core/src/plugin/runtime/sandbox.rs`：在 `allow_error` 捕获网络/超时错误返回 `status = 0` 时，记录 `tracing::debug!`（包含插件 ID、URL、错误原因与耗时）。

### 4.3 中文主机/掌机 ROM 标题清洗与多 Query 生成

- **`core/src/plugin/matcher/clean.rs` & `core/src/plugin/matcher/mod.rs`**：
  1. **尾部非噪声括号别名提取**：当主标题后紧跟的括号并非区码/版本/格式噪声时，将其内部文本提取为备选 query（如 `前进！蘑菇队长(奇诺比奥队长)` → 主 query + `奇诺比奥队长`；`幻想秘境2(Fairune2)` → 主 query + `Fairune2`）。
  2. **中间括号别名剥离**：清洗标题内部的括号别名残留（如 `密特罗德(银河战士) 萨姆斯归来` → `密特罗德 萨姆斯归来`）。
  3. **裸中文汉化/补丁/版本后缀清洗**：扩展 `without_format_suffix`，覆盖 `汉化版` / `官中` / `简中版` / `繁中版` / `中文版` / `联机修复版` / `联网版` / `+...汉化补丁` 等通用中文发布后缀。
  4. **中英混排标题拆分备选 query**：针对明显的中英混排标题（如 `波若拉 Polara`），保留完整标题主 query 并追加纯中文/纯英文备选 query，以改善 Bangumi 与英文源 `libretro` 召回。

### 4.4 打分公式通用化与 Bangumi 平台感知

- **`core/src/plugin/matcher/score.rs` & `core/src/plugin/matcher/mod.rs`**：
  1. **补齐续作/版本号冲突保护（前置条件）**：识别标题尾部或独立 token 的续作编号与版本维度标记（阿拉伯数字、罗马数字、`2D`/`3D` 等），当主体相同而序号冲突时施加显著降权，防止 `马里奥与路易RPG4` vs `马里奥与路易RPG3!!!`、`洞窟物语2D` vs `洞窟物语3D`、`绘图方块e2` vs `绘图方块 S2` 等误过线。
  2. **解耦 `short_query` 与 `subtitle_score` 冲突**：`match_rejection` 改用 `prefix_weight`（CJK 字权 2、ASCII 权 1）评估短标题长度，消除 `0.92` 误杀 `0.90` 副标题正主的问题；同步收紧 `shared_core_prefix_score` 中 `tail_c.is_empty()` 在低覆盖率衍生作上的高分吸附。
- **Bangumi 平台感知**：
  - 在阶段 4 施工前先通过实网样本抽检 Bangumi v0 `POST /v0/search/subjects` 对 `platform` / `meta_tags` 过滤与返回字段的实际支持情况。
  - 在 `plugins/bangumi/main.lua` 中映射候选 `platforms` 字段（使宿主 `-0.32` 跨平台惩罚生效），并按 API 实际能力决定是否启用平台过滤及无结果回退。

---

## 边界与 Non-Goals

- 不实现压缩包（`.zip` / `.7z` / `.rar`）内部 ROM 的解压与包内 CRC32 计算。
- 不硬编码任何具体游戏名称或民间旧译名映射词典（如 `口袋妖怪 → 精灵宝可梦`）。
- 不改动 SQLite Schema、游戏库源目录只读约束与单二进制无外部依赖架构。

---

## 分阶段实施计划

### 阶段 1：宿主 Lua 空表反序列化契约修复与内置插件空数组清理
- **范围**：`core/src/plugin/runtime/models.rs`、`core/src/catalog/`（`GameMetadataFields` 涉及的 `Vec<String>` 字段）、7 个内置插件 `main.lua` 及对应单测。
- **核心改动**：实现并挂载 `deserialize_lua_vec`（兼容空 map `{}` → 空 `Vec`，非空 map 仍报错）；清理内置插件返回空表的数组字段。
- **独立验证标准**：新增覆盖全部空数组字段的单测（含 `bangumi.fetch` 缺开发商/发行商/标签及非空 map 拒绝用例），并通过 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与受影响单测。

### 阶段 2：刮削性能止血与前后端 `supported_platforms` 防呆
- **范围**：`core/src/plugin/manifest.rs`、`core/src/plugin/scrape.rs`、`core/src/plugin/runtime/sandbox.rs`、`plugins/{libretro,nintendo-switch,hasheous}/`、`web/src/components/{LibraryEditorDialog,LibraryScraperSettingsSection}.vue`。
- **核心改动**：前后端接入 `supports_platform`；扩展 `arcadock.cache` 字节预算并在 `libretro` / `nintendo-switch` 接入静态目录缓存；新增 `needs_rom_hash` 实现惰性哈希并跳过压缩包；为 `allow_error` 请求设置短超时并补 `tracing::debug!` 日志。
- **独立验证标准**：后端单测覆盖平台跳过、缓存读写与容量淘汰、惰性哈希与压缩包跳过；`web/` 类型检查与生产构建通过；按 `web-ui-verify` Skill 截图核验库编辑弹窗在 PC / 3DS / Switch 平台下的自定义插件列表过滤与不兼容提示。

### 阶段 3：中文主机/掌机 ROM 标题清洗与多 Query 生成增强
- **范围**：`core/src/plugin/matcher/clean.rs`、`core/src/plugin/matcher/mod.rs` 及匹配清洗单测。
- **核心改动**：尾部括号别名提取、中间括号剥离、裸中文汉化/补丁后缀清洗、中英混排标题拆分备选 query。
- **独立验证标准**：补齐 3DS 中文汉化命名模式单测，且既有 GAL / 英文 No-Intro 清洗单测全绿，`cargo fmt/clippy` 通过。

### 阶段 4：打分模型续作编号冲突保护、短标题解耦与 Bangumi 平台感知
- **范围**：`core/src/plugin/matcher/score.rs`、`core/src/plugin/matcher/mod.rs`、`plugins/bangumi/main.lua` 及对应单测。
- **核心改动**：续作/版本编号冲突保护、`short_query` 与 `subtitle_score` 解耦、收紧 `tail_c.is_empty()` 吸附；先实网抽检 Bangumi v0 搜索接口，再补候选 `platforms` 字段与按需过滤回退。
- **独立验证标准**：续作冲突、短标题解耦与 GAL 回归单测全绿；完成 Bangumi API 实网抽检记录；本地 debug 环境重跑 3DS 全库并抽检 GAL 库无回归，将对比结果写入 `progress.md`。

---

## 验收标准

1. **定向校验门禁**：`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿；`web/` 类型检查与生产构建通过。
2. **Web UI 验收**：通过 `web-ui-verify` 核验库编辑弹窗在 PC / 3DS / Switch 平台下的自定义插件过滤、已选不兼容插件警示标签与布局完整性。
3. **端到端闭环自验**：在本地 debug 环境对 `Nintendo 3DS` 库重跑刮削任务（并抽检 `GAL` 库无回归），确认：
   - `bangumi.fetch` Lua 空表反序列化崩溃归零；
   - 成功率显著高于基线 8.0%（阶段 1 后即达 ~52%，阶段 3–4 后进一步提升）；
   - 单款平均耗时较基线 4.38s/款大幅下降；
   - 在 `RUST_LOG=arcadock=debug` 下可观测平台跳过、目录缓存命中与 `allow_error` 超时诊断日志；
   - 实际验证命令与对比数据记录在 [progress.md](progress.md)。
