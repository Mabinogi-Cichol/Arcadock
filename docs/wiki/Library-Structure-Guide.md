# 游戏库目录结构指南

以下四种方案供整理 NAS 文件夹时参考。新建游戏库默认使用 `auto` 自动识别，无需选择布局，同一库也可以混排扁平目录和多层分类。方案 D 的组件识别需要为该库显式开启标准布局或配置自定义别名。源目录应指向存放游戏或分类的容器，因为扫描从源目录的直接子目录开始。

## 方案 A：扁平直铺型

适合中小型 PC、独立游戏或解压即玩库。每个游戏目录直接放在库根下。全部游戏都固定在这一层时，也可使用 `flat`。

```text
Games/
|-- Cyberpunk 2077/
|   |-- archive/
|   `-- bin/
|       `-- x64/
|           `-- Cyberpunk2077.exe
|-- Hades/
|   |-- Content/
|   `-- x64/
|       `-- Hades.exe
`-- Hollow Knight (2017)/
    |-- hollow_knight.exe
    `-- hollow_knight_Data/
```

## 方案 B：分类容器型

适合按平台、题材、会社或字母分桶的中大型库。比如按平台与题材分组，或用 `Lilith/` 按会社分组、用 `0-9/` 和 `A-C/` 按字母分桶。下面用一棵树展示这些分组如何混排。

```text
Games/
|-- PC/
|   `-- RPG/
|       `-- Persona 5 Royal/
|           `-- P5R.exe
|-- Lilith/
|   `-- Taimanin Asagi 3/
|       `-- game.exe
`-- A-C/
    `-- Clannad/
        `-- clannad.exe
```

浏览游戏库时可按 `PC / RPG` 等目录分类筛选。若所有游戏目录都在同一层，例如固定为 `会社/游戏`，也可设置 `mode = "fixed_depth"`、`depth = 2`。

## 方案 C：双态隔离型

适合同时保存离线安装包和解压即玩版本的玩家。把两种版本放在独立的目录中。

```text
Games/
|-- Installers/
|   `-- Cyberpunk 2077 (GOG)/
|       |-- setup_cyberpunk_2077.exe
|       `-- setup_cyberpunk_2077-1.bin
`-- Portable/
    `-- Cyberpunk 2077/
        |-- archive/
        `-- bin/
            `-- x64/
                `-- Cyberpunk2077.exe
```

- **分别建库**。分别以 `Games/Installers/` 和 `Games/Portable/` 为源目录，独立浏览安装包和即玩版。
- **合并建库**。以 `Games/` 为源目录，用默认 `auto` 扫描。在同一个库内按 `Installers` 或 `Portable` 筛选，两种版本各有自己的条目。

## 方案 D：单游戏多组件合包型

适合把同一游戏的即玩版、安装包、补丁和特典集中在一处。游戏目录可直接放在库根下，也可以叠加方案 B 的分类层。

```text
Games/
|-- Cyberpunk 2077 (GOG)/
|   |-- base/
|   |-- archive/
|   |-- patch/
|   `-- extras/
`-- Lilith/
    `-- Taimanin Asagi 3/
        |-- 本体/
        |-- 原始资源/
        |-- 补丁/
        `-- 附加内容/
```

标准英文槽位用 `use_standard_package_layout = true` 启用。自定义名称用 `component_subdirs = ["本体", "原始资源", "补丁", "附加内容"]` 声明，也可填 `['Installers', 'Portable']` 来识别游戏目录里的同名子目录。标准槽位与自定义名称可以同时使用。

方案 C 便于按存档形态分库或分开浏览。方案 D 将各组件归入同一条游戏记录，详情页已支持查看组件的文件数和体积，并通过「仅下载此项」单独下载本体、补丁等组件。

## 通用可选组件槽位

把组件目录放在游戏根目录的**下一层**。标准槽位默认关闭，请显式开启标准组件布局或配置要识别的自定义名称。开启后，避免让分类容器直接包含与组件同名的子目录，以免分类被识别成游戏。

| 标准槽位 | 用途 |
| --- | --- |
| `base/` | 游戏本体或解压即玩内容 |
| `dlc/` | DLC 与扩展包 |
| `patch/` | 官方或社区补丁 |
| `update/` | 版本更新包 |
| `translation/` | 汉化与其他本地化补丁 |
| `mod/` 或 `hack/` | Mod 或改版 |
| `archive/` | 原始安装包与压缩包冷备 |
| `extras/` | 特典、攻略、设定集与壁纸 |
| `manual/` | 电子手册 |
| `soundtrack/` 或 `ost/` | 原声音乐 |

## 命名与避坑

- **Windows / SMB**。文件名和目录名避开 `: ? * < > | " / \`，也避免尾部空格或句点。控制目录深度和文件名长度，给共享路径前缀及解压后的子路径留出空间。
- **No-Intro / Redump 风格**。用括号保留地区、语言和版本，例如 `Game Title (USA) (En,Fr) (Rev 1)`。
- **多碟游戏**。把各碟镜像和 `.m3u` 清单放在同一游戏目录下，清单使用相对路径，便于移动目录后继续在模拟器中使用。若该目录未被自动收录，可用 `.arcadock-game` 指定游戏根。
- **非游戏资源**。把工具、BIOS 和待整理内容分别放入 `_tools/`、`_bios/`、`_inbox/`，并配置 `exclude_patterns` 或在对应目录放置 `.arcadock-ignore`。下划线是命名习惯，排除需显式设置。

[查看扫描规则与预览方法](Adaptive-Scanning-and-Rules)
