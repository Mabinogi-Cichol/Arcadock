# 部署与工程化 — 施工记录

> 当前状态：**已完成**

---

## 2026-12-19

### 已完成
- 从 `main` 创建功能分支 `feature/deploy-docker-ci`，编写设计文档 [design.md](design.md) 并确认方案。
- 新增根目录本地一键调试脚本 [debug-local.bat](../../../debug-local.bat)：支持自动构建 `web/`、debug 编译 `core/`、初始化 `.local\debug\games\SampleGame` 与 `.local\debug\data`、探测 `/api/v1/health` 就绪后打开浏览器并前台输出日志。
- 新增 Docker 支持文件：
  - [.dockerignore](../../../.dockerignore)：排除无关目录与构建缓存；
  - [Dockerfile](../../../Dockerfile)：`web-builder` → `core-builder` → `runtime` 三阶段多架构构建，内嵌 `HEALTHCHECK`；
  - [docker-compose.yml](../../../docker-compose.yml)：使用 `ghcr.io/mabinogi-cichol/arcadock:latest`、`:ro` 只读挂载游戏目录与持久化 `/data`；
  - [debug-docker.bat](../../../debug-docker.bat)：Docker 版一键构建、启动、打开浏览器并跟随日志。
- 新增 GitHub Actions 自动发布流水线 [.github/workflows/release.yml](../../../.github/workflows/release.yml)：推送 `v*` tag 时自动构建 `web`、发布 `linux-amd64` / `linux-arm64` / `windows-amd64` 二进制压缩包与 `SHA256SUMS.txt` 至 GitHub Release，并构建推送 `linux/amd64,linux/arm64` 多架构镜像至 GHCR。
- 更新终端用户文档 [README.md](../../../README.md)，补充 Docker 与 Docker Compose 部署说明。
- 更新功能文档索引 [docs/features/README.md](../README.md)。

### 验证记录
- `python -c "import yaml; yaml.safe_load(open('.github/workflows/release.yml', encoding='utf-8')); yaml.safe_load(open('docker-compose.yml', encoding='utf-8'))"`：通过（`YAML OK`）。
- `docker compose config --quiet`：通过（`exit=0`）。
- `git diff --check` 与变更边界核对：通过（无空白符问题、无越界改动）。

### 遗留/待实测项
- 本机当前未运行 Docker daemon 且环境中未安装 `cargo` / `actionlint`，`debug-local.bat`、`debug-docker.bat` 的实际运行及 `release.yml` 远端 Tag 触发需在对应环境进一步实测。
