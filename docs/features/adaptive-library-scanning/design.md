# 自适应游戏库目录扫描与官方结构规范设计方案

> 关联分支：`feature/adaptive-library-scanning` · 状态：已确认 · 对应规范：[docs/positioning.md](../../positioning.md)、[docs/mvp-v1.md](../../mvp-v1.md)

---

## 1. 背景、目标与范围边界

### 1.1 背景

当前 [core/src/catalog.rs](../../../core/src/catalog.rs) 的 `scan_single_library` 仅对每个库源路径执行**固定 1 层 `read_dir`**，将第一层所有非隐藏子目录直接视为游戏根目录。这一规则难以适配真实 NAS 场景中的复杂目录组织方式。

#### 典型痛点案例（按两个正交维度拆分）

真实 NAS 场景的问题实际上分为两个正交维度：**外层分类怎么穿透**（决定扫描要往多深走、保留什么分类）与**内层边界何时停**（决定递归下去后如何识别单个游戏根、避免把同一部游戏拆碎）：

**维度一：上层分类组织的痛点（外层树）**

| 场景类型 | 典型目录形态 | 核心痛点 |
| --- | --- | --- |
| **扁平直铺** | `/PC/Cyberpunk 2077/` | 0 层分类，游戏直接位于源路径第 1 层。 |
| **规整层级分类**（本地 NAS 实测参考：`商业游戏`） | `/商业游戏/<会社>/<游戏>/` | 固定 1 层分类（27 个会社目录，含单作品会社如 `裸足少女`）；不能把“唯一子目录”一律当成无意义套壳。 |
| **多级不规则混排 + 杂项目录** | `/Games/PC/RPG/日式RPG/P5R/` 与 `/Games/独立游戏/Hades/` 并存，混有 `_Emulators/`、`BIOS/`、`未整理/` | 同库深度不固定，固定深度模式无法兼顾；非游戏工具目录容易被误收录。 |
| **字母 / 年份 / 系列分组** | `/VN/A-C/Clannad/`、`/VN/2023/[230526] .../`、`/RPG/英雄传说系列/空之轨迹FC/` | 上层目录名承载了用户的分类心智，当前扫描直接丢弃。 |

**维度二：游戏目录自身结构与边界的痛点（内层边界）**

| 场景类型 | 典型目录形态 | 核心痛点 |
| --- | --- | --- |
| **现代 PC / 引擎子目录型** | `/PC/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe`、`/PC/Hades/x64/Hades.exe` | 游戏根目录没有直接 `.exe`，可执行文件位于 `bin/x64/`、`Binaries/Win64/` 等运行态子目录中。 |
| **多组件分仓型**（本地 NAS 实测参考：`商业游戏`） | `/<会社>/対魔忍アサギ 3/{本体,补丁,原始资源,附加内容}` | 212 个游戏根目录的直接文件数全为 0；朴素“有直接文件才算游戏、否则继续递归”会将同一游戏拆成 3～4 个独立条目。 |
| **归档 / 镜像 / 主机 ROM + DLC 陷阱型** | `/Switch/Zelda/{game.nsp, DLC/, Update/}` 或 `/Repacks/Elden Ring/{setup.exe, fg-01.bin}` | 没有 `.exe`，且 `DLC/`、`Update/` 子目录容易被递归器误判为独立游戏。 |
| **单层同名套壳型** | `Sekiro/Sekiro/sekiro.exe` | 解压时多套了一层同名目录，需在不误伤单作品分类目录的前提下收口到外层。 |

### 1.2 核心目标

1. **默认即自适应**：新旧库缺省扫描模式直接采用 `auto`（不保留旧库默认 `flat` 兼容负担），零配置即可覆盖常见扁平与多级嵌套目录。
2. **规则客观、透明、可控**：内置 `auto` 规则仅保留**客观技术签名**（引擎运行态目录与直接载荷文件），绝不硬编码主观中英文业务词表去黑盒猜测用户目录。
3. **提供复数官方推荐结构方案**：面向不同玩家习惯公布 4 套推荐布局与 1 套显式可选的多组件游戏包规范，支持用户按库配置自定义组件别名。
4. **保留分类心智与零误判预览**：自动提取上层目录 `category_path` 供前台筛选与详情展示，并提供管理员干跑预览接口（Dry-Run Preview），保存前即可核对识别结果。
5. **只读标记文件支持**：额外只读识别用户手动放置的 `.arcadock-ignore` 与 `.arcadock-game` 标记文件（服务端绝不写入源目录）。

### 1.3 In-Scope（本期范围）

- **后端（`core/`）**：
  - `config.rs`：扩展 `LibraryConfig` 增加可选 `[libraries.scan]`（`ScanConfig`），默认 `mode = "auto"`，含完整校验规则。
  - `catalog.rs`：实现三层扫描引擎（`auto` / `flat` / `fixed_depth`）、只读标记文件 `.arcadock-ignore` / `.arcadock-game` 支持、方案 D 组件子目录单遍统计（`GameComponent`）、`category_path` 提取与 `recompute_etag()` 联动、干跑预览 `preview_library_scan`。
  - `api.rs`：扩展游戏列表/详情响应（`category_path`、`components`）与 `category` 筛选参数；扩展 `GET /api/v1/games/{id}/download` 支持可选 `?component=<name>` 按组件单独流式 ZIP64 下载（严格通过内存索引映射已验证 `PathBuf`）；库 CRUD 读写 `scan` 配置；新增管理员扫描预览接口 `POST /api/v1/admin/libraries/scan-preview`。
- **前端（`web/`）**：
  - `LibraryEditorDialog.vue`：新增「目录扫描规则」区块（默认折叠、进阶规则展开、一键预览与结果明细）。
  - `LibraryView.vue`、`GameDetailView.vue`、`GameCard.vue`：展示与按 `category_path` 筛选；`GameDetailView.vue` 新增「包含内容 / 组件明细」展示面板与单组件独立下载入口。
- **文档与 Wiki CI 同步**：
  - 在本设计文档第 2 章沉淀复数官方推荐目录结构方案与命名避坑规范。
  - 在 `docs/wiki/` 编写面向终端用户的 GitHub Wiki 源文档（`Home.md`、`_Sidebar.md`、`Library-Structure-Guide.md`、`Adaptive-Scanning-and-Rules.md`）。
  - 新增 `.github/workflows/sync-wiki.yml` 实现 `main` 分支 `docs/wiki/**` 变更及手动 `workflow_dispatch` 自动同步至 GitHub 仓库 Wiki（`*.wiki.git`），并在功能施工完成后将首版 Wiki 更新至 GitHub 仓库 Wiki 页。

### 1.4 Out-of-Scope（本期不做）

- 不引入数据库或外部缓存中间件，严格保持 Filesystem as SSOT + 内存索引 `Arc<RwLock<Catalog>>`。
- 严格保持游戏库源目录**只读零污染**，服务端绝不向源目录写入任何标记、元数据或封面文件。
- 暂不做跨组件多选合并打包（本期支持整包下载与单组件独立下载）。
- 暂不引入 Lua 刮削插件或定时自动扫描。

---

## 2. 业界规范调研与官方推荐目录结构方案

### 2.1 参考依据

- **RomM**：在游戏目录内通过标准英文槽位子目录区分附加内容（`dlc/`、`patch/`、`update/`、`hack/`、`translation/`、`manual/`、`ost/`、`demo/`、`prototype/`），并提供 Structure A / Structure B 两套官方库布局，不强求唯一结构。
- **ES-DE / RetroBat**：多碟游戏使用 `.m3u` 清单配合子目录收纳原始镜像，避免扫描器拆分为多条记录；DLC/Update/Extras 与主扫描入口明确隔离。
- **No-Intro / Redump / TOSEC**：文件与目录命名沿用结构化括号元数据 `Title (Region) (Language) (Rev/Version) [Tags]`；大规模库推荐字母分桶（`0-9/`、`A/`、`B/`…）以降低单目录节点数。
- **GOG / DRM-free 离线备份实践（gogrepoc / lgogdownloader / GogStash）**：区分原始安装包归档（Installers）与解压即玩（ReadyToPlay），游戏内分离 `patches/`、`extras/`、`soundtrack/`。

### 2.2 官方推荐目录结构（复数方案，仅作整理参考）

> **零配置说明**：以下方案 A / B / C / D 是**面向用户在 NAS 硬盘整理文件夹时的参考布局建议**，**不是**新建游戏库时必须二选一的强制软件模式。新建游戏库默认采用 `auto`（自动识别），**无需用户手动指定结构方案**，即可同时自动适配方案 A、B、C（方案 D 需按需开启标准组件布局或自定义别名），甚至支持**同一游戏库内不同路径或分支混用扁平与多层嵌套**。`flat` 与 `fixed_depth` 仅作为规整大库的进阶性能/确定性调优选项提供。

#### 方案 A：扁平直铺型

适合中小型现代 PC / 独立游戏 / 解压即玩库。默认 `auto` 可直接识别，规整库也可按需改用 `mode = "flat"` 以进一步减少探测开销。

```text
<库根>/
├── Cyberpunk 2077/
│   └── bin/x64/Cyberpunk2077.exe
├── Hades/
│   └── x64/Hades.exe
└── Hollow Knight (2017)/
    └── hollow_knight_Data/
```

- 特点：零嵌套、扫描 I/O 最小、结构最直观。

#### 方案 B：分类容器型（推荐中大型库）

适合按平台、会社/发行商、年份、题材或字母分桶组织的中大型库。

```text
<库根>/
├── PC/
│   ├── Action/
│   │   └── Elden Ring/
│   └── RPG/
│       └── Persona 5 Royal/
└── _tools/            # 非游戏目录，在 exclude_patterns 中排除
```

或按字母/会社规整分桶：

```text
<库根>/
├── 0-9/
├── A-C/
│   └── Clannad/
└── Key/
    └── Kanon/
```

- 建议：深度不规则混排的库直接使用默认 `auto` 即可；层级高度规整的超大库可按需切换为 `mode = "fixed_depth"`（零误判、SMB/NAS 网络 I/O 最优）。

#### 方案 C：双态隔离型（Installers / Portable 分离）

适合同时保存冷备份原始安装包与解压即玩版本的 DRM-free / 归档玩家，在物理目录上把两种形态分开存放：

```text
/NAS/Games/
├── Installers/                      # 冷备份安装包
│   └── Cyberpunk 2077 (GOG)/
│       ├── setup_cyberpunk_2077.exe
│       ├── setup_cyberpunk_2077-1.bin
│       └── extras/
└── Portable/                        # 解压即玩
    └── Cyberpunk 2077/
        ├── bin/x64/Cyberpunk2077.exe
        └── archive/
```

- **挂载建议（二选一）**：
  - **分别建两个游戏库（推荐）**：库 1 指向 `Installers/`、库 2 指向 `Portable/`，两套列表彻底隔离，不会在同一个库里出现两份同名游戏。
  - **合并为一个游戏库**：直接指向 `/NAS/Games/`，默认 `auto` 会自动将 `Installers` / `Portable` 识别为上层分类（`category_path`），可在库内按分类筛选切换。

#### 方案 D：单游戏多组件合包型（如 `Installers` 与 `Portable` 并存）

适合希望把同一部游戏的安装包、即玩版、补丁、特典全部收拢在单个游戏目录内的玩家（可单独使用，也可叠加在方案 B 的分类容器内）：

```text
<库根>/
├── Cyberpunk 2077 (GOG)/
│   ├── base/                        # 解压即玩（或自定义命名 Portable/、本体/）
│   ├── archive/                     # 冷备安装包（或自定义命名 Installers/、原始资源/）
│   ├── patch/                       # 补丁（或自定义命名 补丁/）
│   └── extras/                      # 特典/攻略（或自定义命名 附加内容/）
└── Lilith/                          # 叠加方案 B：按会社分类
    └── 対魔忍アサギ 3/
        ├── 本体/
        ├── 补丁/
        ├── 原始资源/
        └── 附加内容/
```

- **与方案 C 的取舍对比**：
  - **优点**：同一游戏的所有形态集中在一处，库列表里只会出现 1 条游戏记录，文件整理最省心；且本期已支持在游戏详情页展示各组件明细（体积、文件数）并**按组件单独下载**（可只下 `base/`/`本体/` 或 `patch/`/`补丁/`，不再被迫连同大体积 `archive/`/`原始资源/` 一起打包）。
  - **配置与适用场景**：在扫描时需在库配置中显式开启 `use_standard_package_layout = true`（使用英文标准槽位）或填写 `component_subdirs`（使用自定义别名，如 `["Installers", "Portable"]` 或 `["本体", "补丁", "原始资源", "附加内容"]`）。方案 C 仍适合需要将冷备与即玩拆分为独立游戏库（或分别配置不同用户访问权限）的场景。

### 2.3 通用可选组件规范（Standard Package Layout）

以下为**方案 D**（以及叠加到方案 A / B 时）推荐在 `<Game Title>/` 内使用的标准化英文槽位明细：

| 标准槽位 | 用途说明 |
| --- | --- |
| `base/` | 游戏主体 / 解压即玩目录 |
| `dlc/` | DLC / 扩展包 |
| `patch/` | 官方或社区补丁、修正 |
| `update/` | 版本更新包 |
| `translation/` | 汉化 / 本地化补丁 |
| `mod/`（或 `hack/`） | Mod / 改版 |
| `archive/` | 原始安装包 / 压缩包冷备 |
| `extras/` | 特典、攻略、设定集、壁纸 |
| `manual/` | 电子手册 |
| `soundtrack/`（或 `ost/`） | 原声音乐 |

> **显式开启原则**：上述槽位**不会**在 `auto` 模式中默认启用（防止将顶层真实分类目录如 `Patch/`、`OST/`、`Mods/` 误判为单个游戏）。用户需在库配置中显式设置 `use_standard_package_layout = true` 启用；若使用自定义语言别名（例如参考 NAS 的商业 Galgame 库使用中文 `本体`、`补丁`、`原始资源`、`附加内容`），则通过 `component_subdirs = ["本体", "补丁", "原始资源", "附加内容"]` 显式声明。

### 2.4 跨方案命名与避坑建议

1. **避免路径非法字符与超长路径**：避开 Windows/SMB 保留字符 `: ? * < > | " / \`，尽量控制嵌套层数以防止超过 Windows 路径长度限制。
2. **结构化命名约定**：推荐沿用 No-Intro / Redump 风格编码地区、语言与版本信息：`Game Title (Region) (Language) (v1.0)`。
3. **多碟镜像收拢**：多碟光盘镜像建议配合 `.m3u` 清单或统一收拢在单个游戏根目录内，避免被拆成多条独立条目。
4. **非游戏资产隔离**：工具、模拟器、BIOS、未整理暂存区统一放入带前缀目录（如 `_tools/`、`_bios/`、`_inbox/`），在 `exclude_patterns` 中排除或放置 `.arcadock-ignore`。

---

## 3. 三层递进式目录识别架构

### 3.1 第一层：库级扫描策略（`ScanConfig`）

每个游戏库在 `[[libraries]]` 下通过可选 `[libraries.scan]` 独立配置：

- `mode`：
  - `auto`（**默认值**）：从源路径向下递归，依据第 3.2 节的 5 级规则链判定；**一旦判定为游戏根目录即停止向下递归**。
  - `flat`：仅取源路径下第 1 层非忽略子目录为游戏。
  - `fixed_depth`：固定取相对源路径第 `depth` 层（`1..=10`）的非忽略子目录为游戏，跳过中间层探测。
- `depth`：`fixed_depth` 模式必填，范围 `1..=10`。
- `max_depth`：`auto` 模式最大探测深度，默认 `5`，范围 `1..=10`。
- `exclude_patterns`：目录名或相对路径排除规则（支持简单 `*`/`?` glob 匹配，大小写不敏感）。
- `use_standard_package_layout`：布尔值，默认 `false`；开启后将第 2.3 节的标准英文槽位视为游戏内部组件子目录特征。
- `component_subdirs`：字符串数组，默认空；用户显式声明的自定义组件子目录名（如 `["本体", "补丁", "原始资源", "附加内容"]`）。
- `force_game_paths`：相对源路径数组；命中的目录强制判为游戏并停止递归。
- `force_category_paths`：相对源路径数组；命中的目录强制判为分类并继续递归（优先级低于排除规则）。

### 3.2 第二层：`auto` 模式 5 级判定规则链

遍历候选目录 $D$（相对于某源路径深度 $d \in [1, \text{max\_depth}]$）时，**每个目录仅执行一次单层 `read_dir`**（不做深层预探，兼顾 SMB/NAS 网络延迟），按以下优先级依次判定：

1. **规则 1：系统垃圾与排除剪枝（`Ignore`）**
   - 自动跳过 `.` 开头隐藏目录。
   - 自动跳过常见 NAS / 操作系统系统目录（大小写不敏感）：`@eaDir`、`#recycle`、`$RECYCLE.BIN`、`System Volume Information`、`__MACOSX`。
   - 跳过命中 `exclude_patterns` 的目录。
   - **只读标记文件**：若 $D$ 直接包含 `.arcadock-ignore` 文件（普通文件或符号链接指向文件均按存在判定，服务端绝不写入），直接跳过 $D$ 及其整个子树。

2. **规则 2：显式人工锚点（`Override`）**
   - 若 $D$ 的规范化相对路径命中 `force_game_paths` → 强制判为 **Game**（`matched_by = "force_game_path"`），停止递归。
   - 若 $D$ 直接包含 `.arcadock-game` 只读标记文件 → 强制判为 **Game**（`matched_by = "marker_file"`），停止递归。
   - 若 $D$ 命中 `force_category_paths` → 强制判为 **Category**，继续递归（只要 $d < \text{max\_depth}$）。

3. **规则 3：客观技术签名 + 显式组件布局**
   - 检查 $D$ 的直接子目录名（大小写不敏感）：
     - **内置客观引擎/运行态目录签名**（默认生效）：
       - Unity：存在以 `_data` 结尾的子目录（且前缀非空）
       - Unreal：同时存在 `engine` 与 `binaries` 子目录
       - PS3：存在 `ps3_game` 子目录
       - RPG Maker MV/MZ：存在 `www` 子目录
       - 现代 PC 双目录运行态：同时存在可执行容器目录（`bin` / `binaries` / `x64` / `x86` / `win64` / `win32` 之一）与资源容器目录（`content` / `data` / `engine` / `archive` / `assets` 之一），覆盖 `Cyberpunk 2077`（`bin` + `archive`/`engine`）、`The Witcher 3`（`bin` + `content`）、`Hades`（`x64` + `Content`）等根目录无 `.exe` 的常见 PC 游戏
     - **显式组件布局签名**（仅当用户配置时生效）：
       - 若 `use_standard_package_layout = true`：命中标准英文槽位（`base`、`dlc`、`patch`、`update`、`translation`、`mod`、`hack`、`archive`、`extras`、`manual`、`soundtrack`、`ost`）。
       - 若 `component_subdirs` 非空：命中其中任意自定义目录名。
   - 命中即判为 **Game** 并停止递归（分别记录 `matched_by = "engine_dir:<name>"` 或 `"component_dir:<name>"`）。

4. **规则 4：客观直接文件载荷**
   - 忽略纯说明、清单与缩略图杂项文件（大小写不敏感）：`.txt`、`.md`、`.url`、`.nfo`、`.ini`、`.jpg`、`.jpeg`、`.png`、`.webp`、`.bmp`、`.gif`、`desktop.ini`、`thumbs.db`、`.ds_store`、`.arcadock-game`、`.arcadock-ignore`。
   - 检查 $D$ 的直接文件扩展名（大小写不敏感）是否命中以下强游戏载荷集合：
     - 可执行/启动：`.exe`、`.bat`、`.cmd`、`.sh`、`.appimage`
     - 镜像与归档：`.iso`、`.mdf`、`.mds`、`.cue`、`.chd`、`.rvz`、`.rar`、`.7z`、`.zip`
     - 主机 ROM：`.nsp`、`.xci`、`.nsz`、`.cia`、`.3ds`、`.nds`、`.gba`、`.sfc`、`.smc`、`.nes`、`.pbp`、`.wbfs`
     - 引擎数据包：`.pak`、`.pck`、`.xp3`、`.arc`、`.ald`、`.ain`、`.rpa`、`.rgss3a`
   - 命中即判为 **Game**（`matched_by = "file_ext:<ext>"`）并停止递归。

5. **规则 5：叶子目录、单层同名套壳与 `max_depth` 兜底**
   - 若 $D$ 没有子目录（叶子目录）：
     - 含至少 1 个非杂项/非隐藏文件 → 判为 **Game**（`matched_by = "leaf_dir"`）。
     - 否则（纯空目录或仅含 `folder.jpg`/`readme.txt` 等）→ 跳过，不收录。
   - 若 $d == \text{max\_depth}$ 仍未判定：
     - 只要非空（含文件或非空子目录）→ 收口判为 **Game**（`matched_by = "max_depth"`），防止继续拆散游戏内部素材目录。
   - **单层同名套壳收口**：当 $D$ 仅含 1 个子目录 $C$（无直接载荷文件），且 $C$ 的名称与 $D$ 相同或归一化后存在明确同名包含关系（如 `Sekiro/Sekiro`、`Clannad/Clannad_HD`），并且对 $C$ 的单层判定结果为 **Game** 时，将外层 $D$ 收口为 **Game**（`matched_by = "wrapped_same_name"`）。**严禁**仅因“只有 1 个子目录”就收口（如 `裸足少女/プリンセスハートリンク` 必须继续归类为单作品分类目录）。

> **说明**：若某源路径下出现“规则 3/4 未命中但未达 `max_depth` 的非叶子目录”，则将其视为 **Category**，继续递归其子目录，并在向下传递时将其目录名压入 `category_path`。

### 3.3 第三层：`category_path` 分类路径与扫描预览

- **分类路径提取**：对于被识别为游戏的目录 $G$，其 `category_path: Vec<String>` 为 $G$ 相对于所属源路径的**所有祖先目录名**（不含源路径自身，也不含 $G$ 的 `folder_name`）。例如：
  - `/商业游戏/Lilith/対魔忍アサギ 3` → `category_path = ["Lilith"]`，`folder_name = "対魔忍アサギ 3"`
  - `/Games/PC/RPG/P5R` → `category_path = ["PC", "RPG"]`，`folder_name = "P5R"`
  - 扁平直铺 `/PC/Hades` → `category_path = []`，`folder_name = "Hades"`
- **扫描预览（Dry-Run Preview）**：
  - 使用与真实扫描**完全同一套判定函数**执行干跑，但不计算全目录体积/文件数（跳过 `measure_directory`），也不读取 `data/meta/`。
  - 因此预览在 SMB/NAS 上远快于全量扫描；同时设置默认返回条目上限（如 `500` 条，`truncated: bool`）以防止超大库响应过大。

---

## 4. 配置、数据模型与 HTTP API 契约

### 4.1 配置模型（`core/src/config.rs`）

```toml
[[libraries]]
id = "gal-commercial"
name = "商业 Galgame"
paths = ["//NAS453Dmini/BackUp/Backup/GAL/HGame/商业游戏"]

[libraries.scan]
mode = "auto"                              # "auto" (默认) | "flat" | "fixed_depth"
depth = 2                                  # 仅 fixed_depth 使用，范围 1..=10
max_depth = 5                              # 仅 auto 使用，默认 5，范围 1..=10
exclude_patterns = ["_tools", "_inbox"]    # 可选排除规则（目录名或相对路径 glob）
use_standard_package_layout = false        # 可选：显式启用标准英文槽位识别
component_subdirs = ["本体", "补丁", "原始资源", "附加内容"]
force_game_paths = []                      # 相对路径，强制判为游戏
force_category_paths = []                  # 相对路径，强制判为分类
```

**Rust 结构体示意**：

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanMode {
    #[default]
    Auto,
    Flat,
    FixedDepth,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScanConfig {
    pub mode: ScanMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<u8>,
    pub max_depth: u8, // 默认 5
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_patterns: Vec<String>,
    pub use_standard_package_layout: bool, // 默认 false
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub component_subdirs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub force_game_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub force_category_paths: Vec<String>,
}
```

**校验规则（`validate_scan_config`）**：
- `mode == FixedDepth` 时 `depth` 必须存在且在 `1..=10` 内。
- `max_depth` 必须在 `1..=10` 内。
- `force_game_paths` 与 `force_category_paths` 必须为非空相对路径：禁止绝对路径、盘符前缀、UNC 前缀及 `..` 父级跳转组件；归一化分隔符为 `/`，去除首尾 `/` 与重复项。
- `exclude_patterns` 与 `component_subdirs` 去除首尾空白、丢弃空项并按大小写不敏感去重。
- `LibraryConfig` 中 `#[serde(default)] pub scan: ScanConfig`，反序列化省略 `[libraries.scan]` 时自动使用 `ScanMode::Auto` 与默认值。

### 4.2 内存索引与稳定性（`core/src/catalog.rs`）

- `GameRecord` 新增字段：
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
  pub struct GameComponent {
      pub name: String,
      #[serde(skip_serializing_if = "Option::is_none")]
      pub kind: Option<String>, // 标准槽位语义（如 "base" / "dlc" / "patch" / "archive" 等），自定义别名时为 None
      #[serde(skip)]
      pub root_path: PathBuf,
      pub size_bytes: u64,
      pub file_count: u64,
  }

  // GameRecord 新增：
  pub category_path: Vec<String>,
  pub components: Vec<GameComponent>,
  ```
- **组件单遍统计**：当游戏命中方案 D（显式启用 `use_standard_package_layout` 或配置了 `component_subdirs`）时，在 `measure_directory` 遍历游戏目录期间按直接子目录归属顺带累加各组件的 `size_bytes` 与 `file_count`（零额外磁盘 I/O）；未启用组件规范或未命中组件子目录时 `components` 为空数组 `[]`。
- `Catalog::recompute_etag()` 将 `&game.category_path` 与 `&game.components` 摘要纳入哈希计算，保证分类或组件变化后 304 缓存正确失效。
- `item_id` 生成逻辑**保持不变**：`compute_item_id(library_id, &root_path)` 基于完整规范化路径哈希，天然支持任意嵌套深度，且允许不同分类目录下存在同名游戏文件夹而不冲突。
- 下载打包（`distribution.rs`）：整包下载继续以索引中的 `game.root_path` 为根；单组件下载复用同一流式 ZIP64 打包管线，以索引中精确匹配的 `component.root_path` 为根。
- 新增 `preview_library_scan(paths: &[PathBuf], scan: &ScanConfig, limit: usize) -> ScanPreviewResult`。

### 4.3 HTTP API 契约（`core/src/api.rs`）

1. **`GET /api/v1/games` 与 `GET /api/v1/games/{id}`**
   - 每个游戏对象新增 `"category_path": ["Lilith"]`（无分类时为 `[]`）。
   - `GET /api/v1/games/{id}` 新增 `"components"` 数组：
     ```json
     "components": [
       { "name": "本体", "kind": null, "size_bytes": 4509715660, "file_count": 128 },
       { "name": "补丁", "kind": null, "size_bytes": 18874368, "file_count": 3 },
       { "name": "原始资源", "kind": null, "size_bytes": 4080218931, "file_count": 1 }
     ]
     ```
     （未命中组件子目录时为 `[]`。）
   - `GET /api/v1/games` 新增可选查询参数 `?category=<path>`（`/` 分隔，例如 `category=PC/RPG`）：匹配 `game.category_path` 以该前缀开头的游戏；纳入 ETag 计算维度。
2. **`GET /api/v1/games/{id}/download`**
   - 新增可选查询参数 `?component=<name>`：严格在内存索引 `game.components` 中按名称精确查找，**严禁基于参数拼接文件系统路径**；未命中（含 `../` 等非法值）一律返回 `404`。
   - 命中后复用现有流式 ZIP64 管线打包 `component.root_path`，下载文件名建议 `<folder_name>-<component_name>.zip`；不传 `component` 时维持原整包下载行为。
3. **`GET /api/v1/admin/libraries`、`POST /api/v1/admin/libraries`、`PUT /api/v1/admin/libraries/{id}`**
   - 读写 `scan` 字段（省略时默认 `ScanConfig::default()`）。
   - 修改 `scan` 配置视同修改路径：保存后触发对应游戏库的后台异步重扫。
4. **新增 `POST /api/v1/admin/libraries/scan-preview`**（需管理员权限 `require_admin`）
   - 请求体：
     ```json
     {
       "paths": ["//NAS453Dmini/BackUp/Backup/GAL/HGame/商业游戏"],
       "scan": {
         "mode": "auto",
         "max_depth": 5,
         "exclude_patterns": ["_tools"],
         "use_standard_package_layout": false,
         "component_subdirs": ["本体", "补丁", "原始资源", "附加内容"]
       }
     }
     ```
   - 响应体（`200 OK`）：
     ```json
     {
       "total_games": 212,
       "ignored_count": 3,
       "truncated": false,
       "duration_ms": 148,
       "items": [
         {
           "relative_path": "Lilith/対魔忍アサギ 3",
           "folder_name": "対魔忍アサギ 3",
           "category_path": ["Lilith"],
           "matched_by": "component_dir:本体"
         }
       ],
       "errors": []
     }
     ```
   - 安全约束：复用 `validate_scan_config`，相对路径严格基于配置的源路径解析；干跑不读取 `data/meta/`、不写入任何文件。

---

## 5. 前端交互与 UX 设计（`web/`）

### 5.1 库编辑器：`LibraryEditorDialog.vue`

- 新增「**目录扫描规则**」区块（默认折叠，降低用户心智负担）：
  - 新建/编辑游戏库时默认**折叠**为一行轻量摘要（如：`扫描规则：自动识别（默认）` + 「预览扫描结果」按钮 + 「自定义」展开开关）。常规用户只需填写库名、选择目录即可直接保存，无需理解或选择任何目录结构方案。
  - 点击「自定义」展开后，再呈现进阶选项：
    - 扫描模式切换：`自动识别（推荐）` / `固定层级` / `扁平直铺`（仅在规整大库需要进一步提速或锁定层级时按需切换；选择 `固定层级` 时展开 `层级深度` 数字输入 1～10）
    - `最大探测深度`（默认 5）
    - `排除目录模式`（标签/行输入）
    - `启用标准组件布局` 开关（旁附简短提示列出 `base/dlc/patch/update/translation/mod/archive/extras/manual/soundtrack`）
    - `自定义组件子目录`（标签/行输入，如 `本体`、`补丁`、`原始资源`、`附加内容`）
    - `强制游戏路径` / `强制分类路径`
  - **一键「预览扫描结果」按钮**：调用 `POST /api/v1/admin/libraries/scan-preview`，在弹窗内联展示摘要（识别游戏数、跳过目录数、耗时、是否截断）及样本列表（游戏名、分类路径胶囊、命中原因标签）。如存在错误路径则就地高亮显示。

### 5.2 前台浏览：`LibraryView.vue`、`GameDetailView.vue` 与 `GameCard.vue`

- **`LibraryView.vue`**：
  - 当当前库存在至少 1 条包含非空 `category_path` 的游戏时，在工具栏展示**目录分类筛选**（下拉或层级面包屑），与搜索、排序、三视图（`poster`/`wide`/`list`）和元数据状态筛选联动；全为扁平游戏时不展示，避免界面冗余。
- **`GameDetailView.vue`**：
  - 详情页顶部或元数据区展示来源分类路径面包屑（如 `商业 Galgame / Lilith`），点击任意层可跳回对应库并激活该分类筛选。
  - 新增「**包含内容 / 组件明细**」区块：当 `game.components.length > 0` 时展示，每行呈现语义徽标/名称（标准英文槽位自动映射中文可读标签，如 `base` → 本体、`dlc` → DLC、`patch` → 补丁、`archive` → 原始归档、`extras` → 附加内容、`soundtrack` → 原声音乐；自定义别名按原名展示）、文件数、体积及「仅下载此项」按钮；顶部继续保留「下载整包」按钮。
- **`GameCard.vue`**：
  - 在 `list` 视图（以及有空间时的副标题区）紧凑展示 `category_path` 末尾或完整分类路径。

### 5.3 用户 Wiki 与 GitHub Wiki CI 自动同步

#### 1）`docs/wiki/` 页面规划（面向终端用户）

| 文件名 | 内容说明 |
| --- | --- |
| `Home.md` | Wiki 首页导览与快速入口 |
| `_Sidebar.md` | GitHub Wiki 侧边栏导航 |
| `Library-Structure-Guide.md` | 4 套官方推荐目录结构（方案 A/B/C/D）、通用可选组件槽位规范、命名与跨平台避坑指南 |
| `Adaptive-Scanning-and-Rules.md` | 默认 `auto` 识别机制、进阶配置（`fixed_depth` / `flat` / `exclude_patterns` / `component_subdirs` / 锚点路径）、`.arcadock-ignore` 与 `.arcadock-game` 只读标记文件、扫描预览及按组件单独下载指南 |

#### 2）自动同步工作流（`.github/workflows/sync-wiki.yml`）

- **触发条件**：`push` 到 `main` 分支且命中 `paths: ['docs/wiki/**', '.github/workflows/sync-wiki.yml']`，以及手动 `workflow_dispatch`。
- **权限与依赖**：声明 `permissions: contents: write`，直接使用内置 `GITHUB_TOKEN` 与原生 `git` 命令同步至 `https://github.com/${{ github.repository }}.wiki.git`，不引入多余第三方 Action。
- **同步逻辑**：
  1. 检出主仓库与目标 Wiki 仓库；
  2. 将 `docs/wiki/` 全量镜像同步至 Wiki 工作区（保留 `.git/`，清理源目录已删除的旧页面）；
  3. 仅在存在实际 diff 时自动 commit 并 `git push` 至 Wiki 仓库；无变更时跳过提交。
- **前置条件提示**：GitHub Wiki 仓库需要在仓库页面开启 Wiki 并完成至少一次页面初始化后才会存在；若克隆 `*.wiki.git` 失败，工作流需输出清晰的初始化指引并显式失败。

---

## 6. 分阶段施工计划与验收标准

### 6.1 分阶段施工计划

1. **阶段 1：配置模型与校验（`core/src/config.rs`）**
   - 新增 `ScanMode`、`ScanConfig`、`validate_scan_config`，接入 `LibraryConfig`（默认 `auto`）。
   - 补齐配置解析、默认值、非法深度、越界路径（绝对路径/`..`）与序列化往返单测。
2. **阶段 2：自适应扫描引擎、标记文件、组件统计与预览（`core/src/catalog.rs`）**
   - 实现 5 级判定规则链、`flat` / `fixed_depth` / `auto` 三种策略、`.arcadock-ignore` 与 `.arcadock-game` 只读支持、`category_path` 提取、`GameComponent` 单遍统计、`recompute_etag()` 联动与 `preview_library_scan`。
   - 补齐覆盖典型目录拓扑与组件统计的单元测试。
3. **阶段 3：HTTP API、组件下载与预览端点（`core/src/api.rs`）**
   - 扩展游戏列表/详情的 `category_path`、`components` 字段与 `?category=` 筛选。
   - 扩展 `GET /api/v1/games/{id}/download` 支持 `?component=<name>` 单组件流式 ZIP64 下载（严格索引查找，防路径穿越）。
   - 库 CRUD 读写 `scan` 配置并在变更时触发异步重扫。
   - 新增 `POST /api/v1/admin/libraries/scan-preview` 及权限/校验/越界集成测试。
4. **阶段 4：前端配置预览、组件明细与分类浏览（`web/`）**
   - 扩展 `web/src/api.ts` 类型与接口。
   - 更新 `LibraryEditorDialog.vue` 扫描规则与预览结果面板。
   - 更新 `LibraryView.vue`、`GameDetailView.vue`（含组件明细面板与单组件下载入口）、`GameCard.vue` 的分类筛选与面包屑展示。
   - 执行 `npm --prefix web run typecheck && npm --prefix web run build`。
5. **阶段 5：用户 Wiki 编写、GitHub Wiki 推送与 CI 同步**
   - 在 `docs/wiki/` 编写 `Home.md`、`_Sidebar.md`、`Library-Structure-Guide.md`、`Adaptive-Scanning-and-Rules.md`。
   - 新增 `.github/workflows/sync-wiki.yml` 自动同步工作流。
   - 功能施工完成后将首版 Wiki 更新至 GitHub 仓库 Wiki 页并核对同步结果。

### 6.2 验收标准

- **编译与静态检查**：`core/` 通过 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与全量 `cargo test`；`web/` 通过类型检查与生产构建。
- **典型场景单测全部通过**：
  1. 扁平直铺目录（`flat` 与 `auto` 下均正确识别，`category_path == []`）。
  2. 固定层级 `fixed_depth = 2`（正确停在第 2 层并填充 `category_path`）。
  3. 多级不规则混排 + 系统垃圾目录（`@eaDir`、`#recycle`）+ `exclude_patterns` 排除。
  4. 客观引擎目录签名（`*_Data`、`Engine/Binaries`、`PS3_GAME`、`www`）与直接载荷扩展名（`.exe`、`.iso`、`.nsp`、`.rar` 等），且仅含 `.txt`/`.jpg` 的分类目录不被误判为游戏。
  5. 显式组件布局：未开启 `use_standard_package_layout` 时不将顶层 `Patch/`、`OST/` 误判为游戏；开启或配置 `component_subdirs = ["本体", "补丁", "原始资源", "附加内容"]` 后，精确识别参考 NAS 结构（含单作品会社目录 `裸足少女` 不被误判为游戏本身）。
  6. 单层同名套壳收口（`Sekiro/Sekiro/sekiro.exe` 收口到外层 `Sekiro`）而不误伤不同名唯一子目录。
  7. 只读标记文件 `.arcadock-ignore` 屏蔽整个子树、`.arcadock-game` 强制收口为游戏，且扫描全过程源目录零写入。
  8. 预览接口 `scan-preview` 鉴权正确、不触发全目录体积遍历、结果与正式扫描一致。
  9. `validate_scan_config` 拒绝非法 `depth`/`max_depth` 与含 `..` 或绝对路径的锚点配置。
  10. 方案 D 组件明细与独立下载：`measure_directory` 单遍统计的各组件体积与文件数准确；`GET /api/v1/games/{id}/download?component=<name>` 仅打包目标组件目录，传入不存在名称或 `../other` 等越界值返回 `404`；详情页正确渲染组件列表与「仅下载此项」按钮。
  11. Wiki 与 CI 同步：`docs/wiki/` 四篇文档结构完整、内部链接正确；`.github/workflows/sync-wiki.yml` 语法与触发条件校验通过；首版 Wiki 已更新至 GitHub 仓库 Wiki 页（若远端 Wiki 尚未初始化，则在汇报中明确提示初始化步骤）。
- **只读与安全底线**：源目录全程零写入；下载仍通过索引记录的已验证 `root_path` 提供流式打包，无路径拼接漏洞。
