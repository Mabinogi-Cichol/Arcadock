# Arcadock

轻量、零数据库依赖的自托管 PC 免安装游戏仓库与局域网分发服务。

将 NAS 或个人服务器上已有的免安装 PC 游戏目录以**只读零侵入**的方式接入 Arcadock，即可通过内嵌 Web 界面按游戏库浏览封面墙、搜索与筛选标签、实时流式无压缩 ZIP64 打包下载，并在独立管理面板中人工修正游戏元数据、启动/Proton 预配置与 5 类 Steam 封面素材。

## 核心特性

- **单二进制零依赖**：服务端与 Web 前端打包为单个可执行文件，无需数据库或外部运行环境。
- **多游戏库 × 多目录源**：参考 Jellyfin 解耦「游戏库」与「物理目录」，支持将跨盘/跨挂载点目录聚合到同一游戏库，文件夹命名完全自由。
- **游戏源目录只读零污染**：不向游戏目录写入任何文件，所有元数据与封面统一存放在独立的 `<data_dir>/meta/<item_id>/`。
- **实时流式 ZIP64 打包下载**：下载游戏时以无压缩 Store 模式按需实时流式打包，零磁盘临时文件、低 CPU 占用，解压即玩。
- **内嵌 Fluent Web 界面**：支持深/浅色主题、桌面端与 Steam Deck（1280×800）适配、游戏详情沉浸式展示、侧滑预配置与素材管理面板以及运维状态页。

## 快速开始

### 方式一：单目录快捷启动

适合快速体验或仅有一个游戏目录的场景：

```bash
arcadock --repo-dir /mnt/nas/pc-games --data-dir ./data --listen 0.0.0.0:8080 --admin-token your-secret-token
```

### 方式二：使用 `arcadock.toml` 配置多游戏库（推荐）

创建 `arcadock.toml`：

```toml
listen = "0.0.0.0:8080"
data_dir = "./data"
# 建议通过 ARCADOCK_ADMIN_TOKEN 环境变量传入，也可在此配置
# admin_token = "your-secret-token"

[[libraries]]
id = "pc-main"
name = "PC 游戏"
paths = [
  "/mnt/disk1/pc-games",
  "/mnt/disk2/pc-games",
]

[[libraries]]
id = "indie"
name = "独立游戏"
paths = [
  "/mnt/ssd/indie-games",
]
```

启动服务：

```bash
ARCADOCK_ADMIN_TOKEN=your-secret-token arcadock --config ./arcadock.toml
```

启动后在浏览器访问 `http://<服务器IP>:8080` 即可使用。

### Docker 部署

将 `/path/to/games` 替换为游戏目录，设置管理员令牌后运行：

```bash
docker run -d --name arcadock --restart unless-stopped \
  -p 8080:8080 \
  -e ARCADOCK_REPO_DIR=/games \
  -e ARCADOCK_ADMIN_TOKEN=your-secret-token \
  -v /path/to/games:/games:ro \
  -v "$(pwd)/data:/data" \
  ghcr.io/mabinogi-cichol/arcadock:latest
```

游戏目录通过 `:ro` 只读挂载；`/data` 用于持久保存元数据和封面。

也可使用项目提供的 `docker-compose.yml`：将游戏目录挂载路径改为实际路径，设置 `ARCADOCK_ADMIN_TOKEN` 后执行 `docker compose up -d`。默认端口为 8080，可通过 `ARCADOCK_PORT` 修改宿主机端口。多游戏库模式需按文件中的注释挂载配置文件和游戏目录，并移除 `ARCADOCK_REPO_DIR`。

## 命令行参数与环境变量

优先级：**命令行参数 > 环境变量 > `arcadock.toml` > 默认值**。

| 环境变量 | 命令行参数 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `ARCADOCK_CONFIG` | `--config` | 无 | `arcadock.toml` 配置文件路径（与 `--repo-dir` 二选一） |
| `ARCADOCK_REPO_DIR` | `--repo-dir` | 无 | 单目录快捷模式，自动生成默认游戏库（`id = "default"`） |
| `ARCADOCK_DATA_DIR` | `--data-dir` | `./data` | 服务端数据目录，其下 `meta/` 保存各游戏元数据与封面 |
| `ARCADOCK_LISTEN` | `--listen` | `0.0.0.0:8080` | HTTP 服务监听地址（`host:port`） |
| `ARCADOCK_ADMIN_TOKEN` | `--admin-token` | 空（禁用管理写接口） | 保护重新扫描（`rescan`）及元数据/封面修正的管理员令牌 |

## 元数据与封面目录约定

每个游戏目录在首次扫描后会自动获得唯一 `item_id`（可在游戏详情页右上角「管理」面板中查看并复制）。服务端从以下路径读取并保存元数据与 5 类 Steam 封面素材：

```text
<data_dir>/
└── meta/
    └── <item_id>/
        ├── meta.json               # 可选：标题、版本、简介、启动项、标签与 Proton 预配置
        └── assets/                 # 可选：支持 PNG / JPEG / WebP
            ├── cover_p.png         # 竖版封面（Steam 600×900）
            ├── cover_wide.png      # 横版封面（Steam 920×430）
            ├── hero.png            # 详情页顶部背景（Steam 1920×620）
            ├── logo.png            # 透明标题 Logo
            └── icon.png            # 方形图标
```

- 尚未配置 `meta.json` 的游戏文件夹会自动以原始目录名正常展示与下载。
- 配置了 `ARCADOCK_ADMIN_TOKEN` 后，可直接在 Web 端的「管理」侧滑面板中修正元数据、选择自动发现的可执行文件、配置 Proton 启动参数并上传/替换 5 类封面图，修改会立即生效。
- 在 NAS 上增删游戏文件夹后，可在 Web 端「运维状态」页触发重新扫描即可刷新索引。
