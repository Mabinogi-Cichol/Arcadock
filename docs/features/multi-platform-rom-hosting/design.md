# 多平台游戏 ROM 托管（multi-platform-rom-hosting）设计方案

> 状态：**待实现**
> 分支：`feature/multi-platform-rom-hosting`
> 关联进度：[progress.md](progress.md)
> 前置复用底座：[archive-source-support](../archive-source-support/design.md)、[scraper-plugins](../scraper-plugins/design.md)、[scraper-unified-matching](../scraper-unified-matching/design.md)

---

## 1. 背景、第一性原理与功能边界

### 1.1 背景与痛点

除免安装 PC 游戏外，自托管 NAS 与 Steam Deck（EmuDeck / RetroDeck）玩家普遍在 NAS 上归档有 Nintendo Switch、PS1/PS2/PS3/PSP、3DS/NDS/GBA、SNES/NES/Mega Drive 及街机 MAME 等多平台 ROM。结合现有代码库调研，当前仍存在以下结构性缺口：

1. **缺乏平台语义与分类能力**：`core/src/catalog/classification.rs` 虽列出部分主机扩展名（`.nsp`/`.xci`/`.chd`/`.rvz`/`.gba` 等），但仅用于判定 PC 游戏目录，库与游戏模型均无 `platform` 字段，也无法区分「PC 光盘镜像 `.iso`」与「PS2/Wii 镜像 `.iso`」。
2. **单文件与多文件/多碟 ROM 分发体验断层**：`archive-source-support` 已交付 `SourceKind::Archive` 与基于 `ServeFile` 的 HTTP `Range` 直传底座，但非压缩包扩展名的单文件 ROM 若直铺在目录中无法被采集，放入子目录则会被视作 `SourceKind::Directory` 做二次套娃流式 ZIP 打包（丢失总进度条与断点续传）；`.cue` + 多音轨 `.bin`、`.mds + .mdf`、`Disc 1 / Disc 2` 缺少聚合规则，易扫出十几个重复轨道条目。
3. **ROM 命名清洗与刮削匹配盲区**：`core/src/plugin/matcher.rs` 主要针对 PC 发行版与 Galgame 命名（`.v1.0-CODEX`、`[Build 123]`）优化，对 No-Intro / Redump / GoodTools / Switch 常见标签（`[0100...][v0]`、`(USA)`、`(En,Ja,Zh)`、`[!]`、前导序号、倒装冠词 `, The`）及单字短名 ROM（如 `零 (Japan)`）清洗不足，插件契约也缺少 `platform` 上下文。
4. **前台与管理端 PC 耦合**：浏览页无平台筛选栏，卡片/列表无法展示平台标识，详情页与管理抽屉对主机 ROM 仍暴露无意义的「一键安装至 Steam」、Windows `.exe` 自动探测与 Proton 兼容层参数。

### 1.2 核心目标

1. **统一库与平台模型**：同时支持「单平台专属 ROM 库」与「多平台混合 ROM 库（EmuDeck / Batocera 风格 `ROMs/<平台>/` 目录层级 + 独占扩展名自动推断）」，并 100% 平滑兼容存量 PC 游戏库。
2. **原生 ROM 识别与三层聚合**：支持主流主机/掌机/街机单文件 ROM、压缩态 ROM（`.zip`/`.7z`），并将 `.cue + .bin`（含多音轨）、`.gdi`、`.mds + .mdf`、`.ccd + .img + .sub`、`.m3u` / `Disc 1..N` 多碟镜像及 Switch 同目录多包（本体 + 更新 + DLC）聚合为单个游戏条目。
3. **复用单文件直传底座**：复用 `archive-source-support` 的 `canonical_game_file` + `tower_http::services::ServeFile` 链路，原生支持 `GET`/`HEAD` 与 HTTP `Range`（`206`/`416`/`If-Range`）断点续传并保留原始文件名与扩展名，严禁对单文件或大体积多碟 ROM 做无进度条的二次套娃流式 ZIP 打包。
4. **刮削命名清洗与平台上下文扩展**：在 `matcher.rs` 中补齐 No-Intro / Redump / Switch 命名清洗规则，并在保持 `api_version = 1` 向后兼容的前提下向 Lua 插件传递 `platform` 上下文，规划多平台 ROM 数据源插件选型与拆分边界。
5. **开箱即用的 Fluent Design 2 交互**：建库三态平台预设、混合库自适应平台筛选、卡片轻量平台与格式标识、ROM 详情页与管理抽屉自然隐藏 PC `.exe` / Steam / Proton 专属项。

### 1.3 克制边界与非目标（Non-Goals）

- **不做 Web 在线模拟器游玩（如 EmulatorJS / RetroArch WebAssembly）**：避免 BIOS 版权边界、大型主机在浏览器端的算力/内存瓶颈、浏览器存档丢失与单二进制体积膨胀。
- **不做重型本地模拟器启动器或 BIOS / 密钥管理**：服务端不内置解密密钥（如 Switch `prod.keys`），不解析加密镜像内部头，仅基于文件系统结构与文件名工作。
- **保持源目录严格只读零侵入**：不在 ROM 目录生成 `gamelist.xml`、`.nfo`、`media/` 等旁路文件，不重命名用户 ROM 文件；所有元数据与封面统一收口于 `<data_dir>/meta/<item_id>/`。
- **保持单二进制零外部依赖交付**：不引入外部数据库服务或重型外部 CLI 工具（如 `chdman`、`7z` 子进程）。

---

## 2. 游戏库与平台信息架构（对照 Jellyfin 范式）

### 2.1 第一性原理统一建模

真实自托管玩家通常存在两种并存的物理组织习惯，强迫二选一都会显著增加配置摩擦：

- **多平台混合总库（EmuDeck / Batocera / RetroPie 范式）**：单一 `ROMs/` 根目录下按系统缩写分子目录（如 `ROMs/gba/`、`ROMs/ps2/`、`ROMs/switch/`、`ROMs/arcade/`）。若强制拆成十几个独立库，会导致侧栏膨胀与重复绑定路径/刮削策略。
- **单平台专属库**：大体积主力平台独立挂载（如 `/mnt/disk3/Switch`、`/mnt/disk4/PS2`），目录内无平台子目录，且可能存放大量跨平台通用容器（如 `.iso`、`.chd`、`.zip`、`.7z`），必须由库级直接锁定平台归属。

因此，在 `LibraryConfig` 中引入正交且向后兼容的二元模型（`content_type` + 可选 `platform`）：

| 库形态 | `content_type` | `platform` | 扫描与平台推断规则 | 存量兼容 |
| --- | --- | --- | --- | --- |
| **PC 游戏库（默认）** | `"pc"` | `None` | 保持现有 PC 目录与归档行为 100% 不变；绝不把 PC 老游戏的 `.iso` 光盘镜像或数据 `.bin` 误判为主机 ROM；库内游戏默认平台 `"pc"` | 存量库零修改自动归入此类 |
| **多平台混合 ROM 库** | `"rom"` | `None` | 启用 ROM 扫描与三层聚合规则；按「`meta.json` 人工覆盖 → 目录层级平台别名 → 无歧义独占扩展名 → `None`（未指定平台）」四级优先级自动推断 | 新增形态 |
| **单平台专属 ROM 库** | `"rom"` | `Some("<id>")` | 启用 ROM 扫描与三层聚合规则；库内条目默认归属该平台（仍允许单游戏 `meta.json` 显式覆盖） | 新增形态 |

- **TOML 配置归一化**：为减少手写配置负担，若 TOML 仅写 `platform = "switch"` 而省略 `content_type`，加载校验时自动归一化为 `content_type = "rom"`；若写 `platform = "pc"`，自动归一化为 `content_type = "pc"`（`platform = None`）。

### 2.2 Jellyfin 功能对照（遵循 `docs/positioning.md` 第 7 节）

| 维度 | 与 Jellyfin 的对齐点 | 刻意差异点及理由 |
| --- | --- | --- |
| **库类型语义** | 对齐 `Server > Libraries` 新建媒体库时选择 `Movies` / `Shows` / `Mixed` 的范式，由库级 `content_type` 决定扫描解析规则与默认刮削器预设 | 不引入复杂的插件目录模板；默认提供「PC / 多平台混合 ROM / 单平台专属 ROM」三态零门槛选择 |
| **浏览与筛选** | 对齐 Jellyfin Library 浏览页 Filter 体验，在混合 ROM 库与「全部游戏」视图提供平台筛选器并同步 URL 查询参数 | 单平台专属库与纯 PC 库自动隐藏平台筛选栏，消除无意义的单一选项噪音 |
| **详情与分发** | 对齐 Jellyfin 多部分（Multi-part）条目列表风格展示多碟/多轨/多包组件 | 聚焦高速文件分发（HTTP `Range` 直传与多直链导出）而非浏览器流式播放 |
| **单条目修正** | 对齐 Jellyfin `Edit Metadata` / `Identify`，支持人工修正单款 ROM 的 `platform` 覆盖自动推断 | 元数据与封面统一收口 `<data_dir>/meta/<item_id>/`，保持 ROM 源目录绝对只读零污染 |
| **平台识别** | — | 针对 EmuDeck/Batocera 生态原生内置 30+ 主流游戏平台字典，挂载一次 `ROMs/` 根目录即可完成跨世代主机自动分类 |

---

## 3. 标准平台注册表（Canonical Platform Registry）

在 `core/src/catalog/platform.rs` 中建立编译期静态权威平台表，并通过 `GET /api/v1/meta` 的 `platforms` 字段统一下发给前端，杜绝前后端双份硬编码。

### 3.1 `PlatformSpec` 结构

```rust
pub struct PlatformSpec {
    pub id: &'static str,               // 小写规范 ID（如 "switch"、"ps2"）
    pub name: &'static str,             // 完整显示名（如 "Nintendo Switch"）
    pub short_name: &'static str,       // 卡片紧凑短名（如 "Switch"）
    pub family: &'static str,           // 分组：pc / nintendo / sony / sega / arcade / other
    pub dir_aliases: &'static [&'static str],       // 目录名归一化精确匹配别名
    pub unique_extensions: &'static [&'static str], // 无歧义独占扩展名（不含点号）
}
```

### 3.2 首批内置标准平台清单

| 分组 | `id` | 显示名 / 短名 | 典型 `dir_aliases`（归一化后） | `unique_extensions`（独占无歧义） | 推荐 IGDB Platform ID（供后续 `scraper-igdb`） |
| --- | --- | --- | --- | --- | --- |
| PC | `pc` | PC (Windows / Linux) / `PC` | `pc`, `windows`, `win`, `linux` | — | `6` (PC Windows) |
| PC | `dos` | MS-DOS / `DOS` | `dos`, `msdos` | — | `13` |
| 任天堂 | `switch` | Nintendo Switch / `Switch` | `switch`, `nsw`, `nintendoswitch` | `nsp`, `xci`, `nsz`, `xcz` | `130` |
| 任天堂 | `wiiu` | Nintendo Wii U / `Wii U` | `wiiu`, `nintendowiiu` | `wua`, `wud`, `wux` | `41` |
| 任天堂 | `wii` | Nintendo Wii / `Wii` | `wii`, `nintendowii` | `wbfs`, `wad` | `5` |
| 任天堂 | `gc` | GameCube / `GC` | `gc`, `ngc`, `gamecube`, `nintendogamecube` | `gcz`, `gcm` | `21` |
| 任天堂 | `3ds` | Nintendo 3DS / `3DS` | `3ds`, `n3ds`, `nintendo3ds`, `citra` | `3ds`, `cia`, `cci` | `37` |
| 任天堂 | `nds` | Nintendo DS / `NDS` | `nds`, `ds`, `nintendods`, `nintendodsi` | `nds`, `dsi` | `20` |
| 任天堂 | `gba` | Game Boy Advance / `GBA` | `gba`, `gameboyadvance`, `nintendogameboyadvance` | `gba` | `24` |
| 任天堂 | `gbc` | Game Boy Color / `GBC` | `gbc`, `gameboycolor`, `nintendogameboycolor` | `gbc` | `22` |
| 任天堂 | `gb` | Game Boy / `GB` | `gb`, `gameboy`, `nintendogameboy` | `gb` | `33` |
| 任天堂 | `n64` | Nintendo 64 / `N64` | `n64`, `nintendo64` | `z64`, `n64`, `v64` | `4` |
| 任天堂 | `snes` | Super Nintendo / `SNES` | `snes`, `sfc`, `superfamicom`, `supernintendo` | `sfc`, `smc` | `19` |
| 任天堂 | `nes` | NES / FC / `NES` | `nes`, `fc`, `famicom`, `fds`, `nintendoentertainmentsystem` | `nes`, `fds`, `unf` | `18` |
| 索尼 | `ps3` | PlayStation 3 / `PS3` | `ps3`, `playstation3`, `sonyplaystation3` | —（支持 `PS3_GAME` 目录） | `9` |
| 索尼 | `ps2` | PlayStation 2 / `PS2` | `ps2`, `playstation2`, `sonyplaystation2` | — | `8` |
| 索尼 | `psx` | PlayStation / `PS1` | `psx`, `ps1`, `playstation`, `psone`, `sonyplaystation` | — | `7` |
| 索尼 | `psp` | PlayStation Portable / `PSP` | `psp`, `playstationportable`, `sonyplaystationportable` | — | `38` |
| 索尼 | `psvita` | PlayStation Vita / `PSV` | `psvita`, `psv`, `vita`, `playstationvita` | `vpk` | `46` |
| 世嘉 | `dreamcast` | Sega Dreamcast / `DC` | `dreamcast`, `dc`, `segadreamcast` | `cdi`, `gdi` | `23` |
| 世嘉 | `saturn` | Sega Saturn / `Saturn` | `saturn`, `ss`, `segasaturn` | — | `32` |
| 世嘉 | `megadrive` | Mega Drive / Genesis / `MD` | `megadrive`, `md`, `genesis`, `smd`, `32x`, `segagenesis`, `segamegadrive` | `md`, `gen`, `smd`, `32x` | `29` |
| 世嘉 | `mastersystem` | Master System / `SMS` | `mastersystem`, `sms`, `segamastersystem` | `sms` | `64` |
| 世嘉 | `gamegear` | Game Gear / `GG` | `gamegear`, `gg`, `segagamegear` | `gg` | `35` |
| 街机 | `arcade` | Arcade (MAME / FBNeo) / `Arcade` | `arcade`, `mame`, `fbneo`, `fba`, `cps1`, `cps2`, `cps3` | — | `52` |
| 街机 | `neogeo` | Neo Geo / `Neo Geo` | `neogeo`, `neogeocd`, `aes`, `mvs`, `snkneogeo` | — | `80` |
| 其他 | `pcengine` | PC Engine / TG-16 / `PCE` | `pcengine`, `pce`, `tg16`, `turbografx16`, `pcenginecd` | `pce`, `sgx` | `86` |
| 其他 | `ngp` | Neo Geo Pocket / `NGP` | `ngp`, `ngpc`, `neogeopocket`, `neogeopocketcolor` | `ngp`, `ngc` | `120` |
| 其他 | `wonderswan` | WonderSwan / `WS` | `wonderswan`, `ws`, `wsc`, `wonderswancolor` | `ws`, `wsc` | `57` |
| 其他 | `atari2600` | Atari 2600 / `Atari 2600` | `atari2600`, `a2600` | `a26` | `59` |
| 其他 | `xbox` | Xbox / `Xbox` | `xbox`, `originalxbox` | — | `11` |
| 其他 | `xbox360` | Xbox 360 / `X360` | `xbox360`, `x360` | — | `12` |

> **跨平台通用容器防误猜红线**：`.iso`、`.chd`、`.rvz`、`.cso`、`.pbp`、`.bin`、`.cue`、`.gdi`、`.mds`、`.ccd`、`.m3u`、`.zip`、`.7z` 等格式可同时属于 PS1 / PS2 / PSP / Saturn / Dreamcast / GameCube / Wii / 街机等多平台，**严禁列入单平台 `unique_extensions` 强猜**，必须优先由库级 `platform` 或目录别名决定。

### 3.3 目录别名匹配规则

1. **检查顺序**：由深到浅遍历 `category_path`（子目录优先于父目录），若仍未命中，再检查库源目录 `source_path` 自身末尾目录名（使直接挂载 `/mnt/roms/gba` 的混合库也能识别为 `gba`）。
2. **归一化与精确匹配**：对目录名转小写并剥离所有非字母数字分隔符（例如 `Nintendo - Game Boy Advance` → `nintendogameboyadvance`，`Game_Boy_Advance` → `gameboyadvance`），再与 `dir_aliases` 做**完整精确匹配**。
3. **禁止无边界子串包含**：严禁使用 `contains("ds")`、`contains("gb")`、`contains("md")` 等模糊匹配，防止普通游戏目录名或发行商目录名被误判为平台。

---

## 4. `SourceKind` 演进、ROM 识别与多文件/多碟聚合

### 4.1 正交领域模型（复用 `archive-source-support`）

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Directory, // 文件夹形态（PC 免安装游戏，或 PS3_GAME / Wii U 解包目录），流式 ZIP64 打包下载
    Archive,   // PC 压缩包归档，或 ROM 库中的多卷分卷压缩包（需下载全部卷后合并解压）
    Rom,       // 单文件 ROM、ROM 库单文件压缩态 ROM（如 MAME .zip）、多轨/多碟/多包 ROM 组
}
```

物理载体 `SourceKind` 与逻辑平台 `platform: Option<String>` 完全正交：
- `PS3_GAME` 解包目录 → `SourceKind::Directory` + `platform = Some("ps3")`。
- Switch 分卷压缩包 `Game.part1.rar + part2.rar` → `SourceKind::Archive` + `platform = Some("switch")`。
- 街机 MAME `kof97.zip`（位于 `content_type = "rom"` 库）→ `SourceKind::Rom` + `platform = Some("arcade")`（模拟器可直接加载运行，按 ROM 语义直传）。
- 单文件 `.nsp` / `.chd` / `.gba` 与多轨 `.cue + .bin` / 多碟 `Disc 1..N` → `SourceKind::Rom`。

### 4.2 三层确定性 ROM 聚合管道（`core/src/catalog/rom.rs`）

仅在 `library.content_type == ContentType::Rom` 时启用，与 PC 库的扫描逻辑完全隔离：

1. **第 1 层：光盘描述文件吸纳附属轨道（消除多音轨 `.bin` 裂变）**
   - **`.cue` / `.gdi` 显式解析**：只读读取同目录 `.cue` 或 `.gdi` 文本（硬上限 `64 KiB`）。提取 `.cue` 中的 `FILE "..."` 行与 `.gdi` 中的轨道文件列；严格校验仅为纯文件名（拒绝任何包含 `/`、`\`、`..` 的跨目录引用）。将命中的同目录普通文件（`.bin`/`.raw`/`.img`/`.wav`/`.iso`）绑定为附属轨道（`kind = "track"`），从独立候选池移除。
   - **同主干配对绑定**：`.mds` 自动吸纳同主干 `.mdf`；`.ccd` 自动吸纳同主干 `.img` 与 `.sub`。若 `.cue` 无法解析或编码异常，兜底吸纳同主干 `.bin`/`.img` 及 `<stem> (Track N).bin`。
   - **孤立 `.bin` 护栏**：未被任何描述文件吸纳、且文件名匹配 `(Track \d+)` / `Track\s*\d+` 的残缺音轨不单独产出游戏条目；其余无描述文件的裸 `.bin` 仍保留为单文件 ROM（兼容 Mega Drive / Atari 2600 等裸 `.bin` 卡带）。

2. **第 2 层：多碟聚合（`.m3u` 清单与 `Disc N` 命名组）**
   - **`.m3u` 播放列表优先**：读取同目录 `.m3u`（上限 `64 KiB`），按行提取引用的单碟文件（`.cue`/`.gdi`/`.chd`/`.iso`/`.rvz`/`.pbp`，同样拒绝跨目录路径），将 `.m3u`（`kind = "playlist"`）及其引用的全部碟片与附属轨道聚合为单个游戏条目。
   - **碟号命名自动聚合**：对未被 `.m3u` 吸纳的单碟单元，识别 `(Disc 1)`、`[Disc 2 of 4]`、`(Disk 1)`、`(CD1)`、`(Side A)` 等碟号标记。以**碟号标记之前的规范化主干前缀**作为同目录聚合键：
     - 示例：`Resident Evil 2 (USA) (Disc 1) (Leon)` 与 `Resident Evil 2 (USA) (Disc 2) (Claire)` 聚合为 `Resident Evil 2 (USA)`（兼容 Redump 带碟片副标题的命名，同时避免误合 `(USA)` 与 `(Japan)` 不同区域版本）。
   - **碟片排序**：按碟号数值自然排序（避免 `Disc 10` 排在 `Disc 2` 前）。

3. **第 3 层：单游戏包裹目录与同游戏多包聚合**
   - 在 `ScanMode::Auto` 下检查无子目录的叶子目录（且未命中 `force_category_paths`）：
     - **单包裹 ROM**：目录内恰好仅含 **1 个** ROM 逻辑组（单文件、单套 `.cue + .bin` 或 1 套多碟组，允许伴随 `.txt`/`.md`/`.nfo`/`.ini`/图片等非 payload 文件）→ 判定为包裹式 `SourceKind::Rom`，保留外层目录为 `root_path` 与 `folder_name`。
     - **同游戏多包聚合（Switch / 3DS / PKG 本体 + 更新 + DLC）**：目录内含 ≥ 2 个包文件（`.nsp`/`.nsz`/`.xci`/`.xcz`/`.cia`/`.pkg`）且满足以下任一判据：
       1. 共享 Switch 16 位十六进制 TitleID 的前 12～13 位应用族前缀（如 `0100xxxxxxxxx`）；
       2. 所有文件清洗后的主干与外层目录满足 `same_game_name`；
       3. 除主包外其余文件显式携带 `Update` / `UPD` / `Patch` / `DLC` / `[v\d+]` 标记。
       命中后聚合为 **1 个包裹式多组件 ROM**，组件按 `base` → `update` → `dlc` → `rom_part` 标记 `kind` 并排序。
     - **分类目录**：目录内含 ≥ 2 个互不相关的独立 ROM 逻辑组（如 `ROMs/GBA/` 下平铺数百个 `.gba`）→ 判定为 `Category`，逐个产出直铺 ROM 条目。

### 4.3 `ScanMode` 兼容矩阵（ROM 库）

| 场景 | 判定结果 |
| --- | --- |
| 库根目录直属单文件/多轨/多碟 ROM 组 | `SourceKind::Rom`（`matched_by`: `"rom_file"` / `"rom_disc_set"` / `"rom_multidisc"`） |
| `ScanMode::Flat` | 仅采集根目录第一层子目录（`Directory` / 包裹 `Rom`）与直属 ROM 组（`Rom`） |
| `ScanMode::FixedDepth` | 深度等于 `depth` 处的子目录与 ROM 组作为游戏条目；深度 `< depth` 仅作分类目录 |
| `ScanMode::Auto` | 启用上述三层聚合管道；若存在多卷分卷归档（`.part1.rar`、`.7z.001` 等）且 `include_archives == true`，仍归为 `SourceKind::Archive` 并保留推断出的 `platform` |
| `scan.include_archives == false` | ROM 库仍扫描所有非压缩扩展名 ROM，仅跳过 `.zip`/`.7z`/`.rar`/`.tar.*` 等归档扩展名 |

### 4.4 `GameRecord` / `StoredGame` 表示规范

始终维持全局不变式：`id == compute_item_id(library_id, &game.root_path)`。

| ROM 形态 | 示例 | `root_path` | `folder_name` | `components`（存储层） | `size_bytes` / `file_count` |
| --- | --- | --- | --- | --- | --- |
| 直铺单文件 ROM | `GBA/Minish Cap.gba` 或 `Arcade/kof97.zip` | 该 ROM 文件路径 | 去扩展名主干名 | 空 `[]` | 文件大小 / `1` |
| 包裹式单文件 ROM | `Mario Wonder/wonder.nsp` | 外层目录路径 | 外层目录名（`Mario Wonder`） | 1 条内部记录（`kind = Some("rom")`，API 对外过滤为 `[]`，主下载与 `source_file_name` 读取该槽） | 该 ROM 文件大小 / `1` |
| 直铺多轨光盘 / 多碟组 | `PS1/FF7 (Disc 1).cue` + 音轨 `.bin` + `Disc 2.cue` | 自然排序首个主锚点文件（优先级：`.m3u` > 首碟 `.cue`/`.gdi`/`.mds`/`.ccd` > 首碟镜像） | 去碟号与后缀的聚合组名 | 全部文件组件（`kind`：`playlist` / `cue` / `disc` / `track`） | 全部组件大小之和 / 总文件数 |
| 包裹式多轨 / 多碟 / 多包组 | `Zelda TOTK/`（Base + Update + DLC `.nsp`） | 外层目录路径 | 外层目录名 | 全部文件组件（`kind`：`base` / `update` / `dlc` / `rom_part` 或 `playlist` / `cue` / `disc` / `track`） | 全部组件大小之和 / 总文件数 |

---

## 5. No-Intro / Redump / Switch 命名清洗与匹配增强

基于 `core/src/plugin/matcher.rs` 现有实现，增量补齐 4 项通用确定性规则（不针对具体样本写特判枚举）：

1. **前导 ROM 列表序号处理**
   - 剥离带前导零或井号的编号前缀（如 `0045 - Castlevania`、`#123 - Metroid`）。
   - 对无前导零的四位数字前缀 `^\d{4}\s*[-._]\s+<Title>`：
     - 非年份段（如 `2345 - Pokemon`）优先输出去编号标题；
     - 年份段（`19xx` / `20xx`，如 `1943 - The Battle of Midway`）同时保留完整标题与去前缀标题作为候选查询，兼顾零误伤与高召回。
2. **ROM 标准括号标签识别与单字标题保护**
   - `edge_block_end` 补充 `{` / `}` 括号对支持（兼容 `(...)`、`[...]`、`{...}`、`（...）`、`【...】`）。
   - 识别标准 ROM 元标签模式：
     - 区域/语言码：`(USA)`、`(Japan)`、`(Europe)`、`(World)`、`(En,Ja,Zh)` 等；
     - 修订/版本：`(Rev 1)`、`(v1.02)`、`[v65536]`、`[v0]`；
     - 碟号/状态：`(Disc 1)`、`(Proto)`、`(Beta)`、`(Demo)`、`(Unl)`；
     - GoodTools 标记：`[!]`、`[b1]`、`[o1]`、`[h1]`、`[T+Chi]`、`[T-En]`；
     - Switch TitleID 与包类型：`[0100F2C0115B6000]`、`[BASE]`、`[UPD]`、`[DLC]`；
     - 主机序列号：`[SLPS-01234]`、`[SCUS-97113]`、`[ULJS-00001]`。
   - **单字/纯数字标题保护**：当边缘括号块命中上述明确 ROM 元标签时，将剩余核心标题最小字符门槛从 `title_letters >= 2` 放宽至 `>= 1`（或含纯数字标题如 `1942 (USA)`），解决 `零 (Japan)`、`D (USA)`、`1942 (USA)` 等短名 ROM 无法剥离标签的盲区；未知括号块仍保持 `>= 2` 安全门槛。
3. **主机序列号与 Scene 裸尾缀清洗**
   - 扩展 `without_format_suffix`，剥离末尾裸露的主机光盘/卡带序列号（如 `SLPS-01234`、`SCUS-97113`、`ULJS-00001`、`CUSA00473`）及 `<REGION/PLATFORM>-<UPPERCASE_GROUP>` 发布组尾缀（如 `NSW-VENOM`、`JPN PSP-Caravan`）。
4. **No-Intro 倒装冠词还原（Article Un-inversion）**
   - 在 `build_search_queries` 中识别 `^([^,-:]+),\s*(The|A|An)(?:\s*[-:]\s*(.+))?$`，生成正序查询并保留主标题回退：
     - 示例：`Legend of Zelda, The - The Minish Cap` → `The Legend of Zelda - The Minish Cap` + `The Legend of Zelda`。

> **外部依赖边界说明（街机 MAME 8.3 短文件名）**：MAME / FBNeo 街机 ROM 使用固定短名（如 `kof97.zip`、`mslug3.zip`、`dino.zip`），文件名本身不包含完整标题。`core` 不在二进制内硬编码数万条 MAME 名称映射表；自动刮削时将短名连同 `ctx.platform = "arcade"` 传递给插件，若通用数据源无法仅凭短名命中，保持 `unmatched`，管理员可在「在线刮削」弹窗直接输入中英文标题匹配并持久化到 `meta.json`。后续如需自动映射 MAME 短名，可由独立刮削插件扩展。

---

## 6. 高速分发与安全边界

### 6.1 单文件与单组件 HTTP `Range` 原样直传

`SourceKind::Rom` 完整复用 `core/src/distribution.rs` 的 `download_file`：
- 经 `canonical_game_file` 校验后交由 `tower_http::services::ServeFile` 原样输出：
  - 支持 `GET` / `HEAD`、`Accept-Ranges: bytes`；
  - 支持 HTTP `Range` 断点续传（`206 Partial Content` / `416 Range Not Satisfiable`）；
  - 支持 `Content-Length`、`Last-Modified` 与 `If-Range` 校验器回退。
- `Content-Disposition` 严格保留原始 ROM 文件名与扩展名（UTF-8 `filename*` + ASCII 回退），绝不追加 `.zip`。
- `Content-Type` 映射：压缩态 `.zip` → `application/zip`、`.7z` → `application/x-7z-compressed`；其余二进制 ROM 与光盘镜像统一返回 `application/octet-stream`。
- 设置 `Cache-Control: private, no-cache` 与 `Vary: Cookie`。

### 6.2 多文件/多碟 ROM 拒绝套娃流式 ZIP

- 当 `SourceKind::Rom` 包含多个外部组件（如 `.cue + .bin`、多碟镜像、Switch `Base + Update + DLC`）时：
  - 未携带 `?component=` 请求 `/api/v1/games/{id}/download` → 明确返回 **`400 Bad Request`**（提示多文件 ROM 需指定组件逐个下载，**不做二次套娃流式 ZIP 打包**）。
  - 携带 `?component=<name>` 时 → 仅在内存索引的 `game.components` 中精确查找匹配项并直传对应文件。

### 6.3 安全底线

- **零 URL 路径拼接**：所有下载与资产请求严格只使用内存索引 `Catalog` 已登记的 `PathBuf`，严禁将 URL 参数拼接到文件系统路径。
- **防符号链接与重定向逃逸**：`canonical_game_file` 逐级检查目标文件及全部祖先目录均非 symlink / 重定向挂载；扫描阶段跳过 symlink；`.cue` / `.gdi` / `.m3u` 解析严格限定在当前目录已扫到的普通文件集合内，拒绝任何含路径分隔符或 `..` 的引用。
- **PC 可执行文件扫描短路**：`GET /api/v1/admin/games/{id}/executables` 对 `SourceKind::Rom` 及有效平台非 `"pc"` 的游戏直接返回 `200 OK` 与 `{"executables": []}`，不触发目录遍历。

---

## 7. 数据模型、SQLite Schema v3 迁移与多平台刮削扩展

### 7.1 SQLite Schema 平滑演进（`SCHEMA_VERSION = 2 → 3`）

在 `core/src/db.rs` 中通过幂等迁移 `migrate_v3` 升级（遵循既有 `migrate_v2` 的 `PRAGMA table_info` 检查模式）：

- `libraries` 表新增：
  - `content_type TEXT NOT NULL DEFAULT 'pc'`
  - `platform TEXT`（可空，仅单平台专属库非空）
- `games` 表新增：
  - `platform TEXT`（可空）
  - 索引 `idx_games_platform ON games(platform)`
  - `source_kind` 列合法值扩展为 `'directory' | 'archive' | 'rom'`
- **存量平滑兼容**：迁移时自动将 `content_type = 'pc'` 库下所有 `platform IS NULL` 的既有游戏回填为 `'pc'`。存量 PC 游戏库升级**零重扫、零数据丢失、`item_id` 100% 不变**。

### 7.2 `meta.json` 覆盖与内存索引指纹

- `RawMetaFile` 新增可选 `platform: Option<String>`：
  - 仅在管理员或插件显式指定覆盖时写入 `<data_dir>/meta/<item_id>/meta.json`；
  - 省略时自动沿用库级锁定平台或扫描推断平台；
  - 存在显式值时，重扫或重建 SQLite 均优先保留人工覆盖。
- `Catalog::hash_game` 与 `LibrarySnapshot` 指纹纳入 `game.platform`、`library.content_type`、`library.platform`，保证 `ETag` 与 `304 Not Modified` 精确失效。

### 7.3 Lua 刮削插件契约扩展（保持 `api_version = 1` 向后兼容）

1. **`PluginContext` 新增可选上下文**：
   - `platform: Option<String>`（标准平台 ID，如 `"switch"`、`"ps2"`、`"arcade"`）
   - `source_kind: Option<SourceKind>`
   现有 `steam` / `vndb` / `dlsite` / `getchu` 插件无需任何改动即可继续运行。
2. **`SearchCandidate` 新增可选平台数组**：
   - `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub platforms: Vec<String>`
   - 当游戏已知 `platform` 且候选返回了 `platforms` 时，`matcher.rs` 对平台命中候选优先排序/消歧，对明确跨平台不匹配的候选适当降权，避免同名跨平台重制版混淆。
3. **`PluginManifest` 新增可选 `supported_platforms: Vec<String>`**：
   - 默认为空（表示不限平台）；纯 PC / Galgame 插件（如 `vndb`、`dlsite`、`getchu`）可声明 `["pc"]`，前端新建 ROM 库时据此智能筛选默认推荐插件。

### 7.4 多平台 ROM 数据源现实可用性评估与拆分边界

| 数据源 | 平台覆盖 | 密钥获取门槛 | 配额与多语言 | 结论 |
| --- | --- | --- | --- | --- |
| **IGDB (Twitch API v4)** | 200+ 全世代主机/掌机/街机 | **低**：用户在 Twitch 开发者控制台自助免费秒开 `Client ID` + `Client Secret`，无人工私有审批 | 4 QPS 额度充裕；`alternative_names` 中/日/英别名齐全 | **推荐作为官方主插件** |
| **SteamGridDB**（艺术图增强） | PC + 大量主机/掌机热门作 | **低**：个人设置页免费生成 API Key（项目现有 `steam` 插件已支持） | 社区高清竖版/宽版/Hero/Logo/Icon 齐备 | 推荐作为可选艺术图增强 |
| **ScreenScraper.fr** | 街机/复古主机极全 | **高**：强制要求开发者私有凭据（`devid`/`devpassword`），无法明文内嵌进开源单二进制 | 免费账号并发受限 | 暂不作为官方内置主源 |
| **TheGamesDB** | 较全 | **中**：需论坛人工审批 API Key | 月度硬配额、中文元数据稀缺 | 暂不优先内置 |

**拆分边界约定**：
- 本功能（`multi-platform-rom-hosting`）完整交付平台注册表、ROM 扫描与三层聚合、命名清洗、`Range` 直传、`PluginContext.platform` 契约与 Web 全链路交互。
- 官方 **`plugins/igdb/`** 插件（含宿主轻量内存 OAuth Token 缓存与上文 3.2 节的 IGDB Platform ID 映射）遵循仓库 `scraper-dlsite` / `scraper-getchu` 的单插件独立立项惯例，拆分为紧随其后的独立功能 **`scraper-igdb`**。

---

## 8. HTTP API 契约变更（向后兼容）

| 接口 | 变更说明 |
| --- | --- |
| `GET /api/v1/meta` | 新增 `platforms: PlatformInfo[]`（`id`, `name`, `short_name`, `family`） |
| `GET /api/v1/libraries`、`GET /api/v1/libraries/{id}`、`GET /api/v1/admin/libraries` | 每项新增 `content_type`（`"pc"` \| `"rom"`）与可选 `platform` |
| `POST /api/v1/admin/libraries`、`PUT /api/v1/admin/libraries/{id}` | 支持传入可选 `content_type`（默认 `"pc"`）与 `platform`；变更任一字段时自动标记 `needs_scan = true` 触发重扫 |
| `POST /api/v1/admin/libraries/scan-preview` | 支持传入 `content_type` 与 `platform`；`items[]` 每项新增 `source_kind`（含 `"rom"`）与推断出的可选 `platform` |
| `GET /api/v1/games` | 新增可选查询参数 `?platform=<id>`（传 `"unassigned"` 或 `"none"` 可筛选未识别平台的 ROM）；每项新增可选 `platform` 与可选 `rom_format`（仅 `source_kind == "rom"` 返回，如 `"nsp"` / `"chd"` / `"cue"` / `"m3u"` / `"zip"`） |
| `GET /api/v1/games/{id}` | 新增可选 `platform`、`platform_override`（区分自动推断与人工覆盖，供管理抽屉准确回显）、可选 `rom_format`、单文件 ROM 的 `source_file_name` 及多组件 ROM 的 `components`（`kind`: `playlist` / `cue` / `disc` / `track` / `base` / `update` / `dlc` / `rom_part`） |
| `PUT /api/v1/admin/games/{id}/meta` | 支持保存可选 `platform`（传 `null` 或 `""` 清除人工覆盖并恢复自动推断；传合法平台 ID 写入 `meta.json`） |
| `GET` / `HEAD /api/v1/games/{id}/download` | 单文件 ROM 原样直传；多组件 ROM 凭 `?component=<name>` 直传（缺省返回 `400 Bad Request`） |
| `GET /api/v1/admin/games/{id}/executables` | `source_kind == "rom"` 或有效平台非 `"pc"` 时直接返回 `200 OK` 与 `{"executables": []}` |

---

## 9. Web 前端人机交互设计（Fluent Design 2）

1. **新建 / 编辑游戏库（`LibraryEditorDialog.vue`）**
   - 「基础信息」区新增「库内容与平台」三态选择：
     - `PC 免安装游戏`（默认）
     - `多平台游戏 ROM（自动识别）`
     - `单平台专属 ROM`（展开按厂商分组的平台下拉框）
   - 切换为单平台时动态更新名称输入框占位提示；用户未手动改过插件列表时，切换至 ROM 库自动过滤掉声明为仅限 PC（`supported_platforms = ["pc"]`）的插件（若无专用 ROM 插件则保留 `steam` 并给出温和说明）。
   - 「预览扫描结果」同步映射 ROM 中文类型标签（`ROM 文件`、`多轨光盘`、`多碟 ROM`、`包裹 ROM`、`多组件 ROM`）与推断出的平台胶囊。
2. **库浏览页与卡片（`LibraryView.vue`、`GameCard.vue`）**
   - **自适应平台筛选**：仅当当前列表含 ≥ 2 种平台（或存在未指定平台 ROM）时渲染「平台」Chip 筛选行（含计数，同步 URL `?platform=`）；纯 PC 库与单平台专属库自动隐藏。
   - **轻量标识**：不在海报封面叠加遮挡贴纸；跨平台视图底部体积旁克制展示 `6.8 GB · Switch · NSP`，单平台库内省略重复平台名仅展示 `6.8 GB · NSP`；列表视图展示平台胶囊与格式胶囊；单文件 ROM 快捷菜单支持「直接下载」。
3. **ROM 游戏详情页（`GameDetailView.vue`）**
   - 头部元信息展示标准平台徽章、体积与文件/碟片摘要。
   - 主下载区：单文件 ROM 显示 `下载 ROM (<FORMAT>)` 原生直下；多轨/多碟/多包 ROM 显示 `下载全部碟片（共 N 碟）` / `下载全部文件（共 N 个）`（前端按序间隔触发直链下载）与 `复制全部直链`，下方「包含内容」列表展示组件类型胶囊与独立直链下载。
   - **自然隐藏 PC 专属元素**：当条目为 `source_kind === 'rom'` 或 `platform && platform !== 'pc'` 时，隐藏「一键安装至 Steam」按钮与 PC 启动路径 / Proton 兼容层参数区块（若存在已刮削艺术图，保留简洁的素材下载入口）。
4. **预配置与素材管理抽屉（`GameManageDrawer.vue`）**
   - 「基础信息」区新增「所属平台」下拉框：默认项显示「自动识别（当前：`<平台名>`）」，支持显式指定覆盖或一键恢复自动识别。
   - 非 PC / ROM 条目自动隐藏整个「启动项与 Steam 预配置」区块（含 `.exe` 自动发现下拉框、「刷新候选」按钮、`launch.*` 与 `Proton` 表单），且不再发起 `/executables` 请求。

---

## 10. 分阶段实施计划与验收门禁（DoD）

| 阶段 | 主要内容 | 涉及文件 | 验证门禁 |
| --- | --- | --- | --- |
| **阶段 1** | 标准平台注册表、配置模型与 SQLite Schema v3 迁移 | `core/src/catalog/platform.rs`、`config.rs`、`db.rs`、`catalog/{model,meta_io,index,storage}.rs` | `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`v2 → v3` 幂等迁移、存量 PC 库自动回填 `'pc'`、`meta.json` `platform` 覆盖与 `ETag` 指纹单测 |
| **阶段 2** | ROM 扫描发现、多轨光盘与多碟/多包聚合引擎 | `core/src/catalog/{rom,classification,discovery,scanner,tests}.rs` | 混合库目录别名与独占扩展名推断、单平台锁定库、`.cue` 多音轨 `.bin` 不裂变、`.gdi`/`.mds+.mdf`/`.ccd` 吸纳、`.m3u` 与 Redump `(Disc 1)/(Disc 2)` 多碟聚合、Switch `Base + Update + DLC` 聚合、包裹式 ROM `item_id` 稳定、路径穿越 `.cue` 拒绝及 PC 库零回归测试 |
| **阶段 3** | No-Intro / Redump / Switch 命名清洗与刮削平台上下文扩展 | `core/src/plugin/{matcher,runtime,manifest,scrape}.rs` | 前导序号（含 `0045 - ` 与 `1943 - `）、No-Intro 倒装冠词 `, The`、单字标题 `零 (Japan)`、Switch `[0100...][v0]`、主机序列号清洗、`PluginContext.platform` 注入及候选 `platforms` 同平台优先消歧单测 |
| **阶段 4** | ROM HTTP `Range` 直传分发与 API 契约集成 | `core/src/distribution.rs`、`core/src/api/{catalog,admin_libraries,admin_games,mod}.rs`、`core/tests/http.rs` | `/api/v1/meta` 平台列表、库 `content_type`/`platform` CRUD 与重扫、`scan-preview` 平台预览、`/api/v1/games?platform=`、单文件 ROM `GET`/`HEAD`/`Range` `206`/`416`/`If-Range` 与原始文件名 `Content-Disposition`、多组件 ROM 缺省 `400` 与 `?component=` 直传、符号链接拒绝及 `/executables` 空列表集成测试 |
| **阶段 5** | Web 前端交互适配、Mock 夹具与端到端闭环验收 | `web/src/`、`web/verify/` | `pnpm --dir web run typecheck`、`pnpm --dir web run build`、`web-ui-verify` 多模态截图验收（建库三态与扫描预览、混合/单平台筛选、卡片轻量标识、ROM 详情页与管理抽屉隐藏 PC 专属项）及本地实机全栈闭环抽验 |
