# 部署与工程化：本地调试脚本、Docker 支持与 Tag 自动发布 CI

> 本文档定义 Arcadock 的本地一键调试脚本、Docker 容器化部署方案与 GitHub Actions Tag 自动发布流水线设计。

---

## 1. 目标与范围

### 1.1 目标

1. **本地快速调试（`debug-local.bat`）**：在仓库根目录提供一键构建、启动并自动打开 Web 界面的 Windows 批处理脚本，降低本地开发与验证门槛。
2. **Docker 容器化与本地容器调试（`Dockerfile`、`.dockerignore`、`docker-compose.yml`、`debug-docker.bat`）**：提供标准的多阶段构建镜像与 Compose 部署示例，并在根目录提供 Docker 版一键本地调试脚本。
3. **Tag 自动发布 CI（`.github/workflows/release.yml`）**：当推送 `v*` 标签时，自动完成前端校验与构建、多平台单二进制产物打包、多架构 Docker 镜像构建推送（GHCR）以及 GitHub Release 创建。
4. **用户文档同步**：施工完成后在 `README.md` 中补充 Docker / Docker Compose 部署说明（本设计阶段不修改 `README.md`）。

### 1.2 非目标（Out-of-Scope）

- 不引入数据库或外部缓存中间件，继续保持“单二进制、零数据库、游戏源只读”的架构原则。
- 不修改 `core/` 核心业务 API、数据模型或前端交互逻辑。
- 不在仓库中配置第三方私有镜像源密钥（Docker 镜像默认发布到 GitHub Container Registry `ghcr.io`，复用 `GITHUB_TOKEN`）。

---

## 2. 本地一键 Debug 脚本（`debug-local.bat`）

### 2.1 文件位置与运行环境

- **文件路径**：仓库根目录 `debug-local.bat`。
- **编码与目录定位**：脚本开头执行 `chcp 65001 >nul` 与 `setlocal EnableExtensions`，通过 `cd /d "%~dp0"` 锁定到仓库根目录。

### 2.2 执行流程

1. **工具链检查**：检查 `pnpm` 与 `cargo` 是否在 `PATH` 中可用；若缺失则输出明确安装/配置提示并 `pause` 后退出（非零退出码）。
2. **前端构建**：进入 `web\` 目录，若缺少 `node_modules` 则先执行 `pnpm install`，随后执行 `pnpm build` 生成 `web\dist\`（供 `core` 的 `rust-embed` 内嵌）。
3. **后端编译**：进入 `core\` 目录执行 `cargo build`（使用 debug 模式以缩短本地高频编译耗时）。
4. **隔离调试目录准备**：
   - 使用 `.local\debug\games` 作为游戏源目录，`.local\debug\data` 作为服务数据目录（`.local/` 已在 `.gitignore` 中忽略，不污染工作区）。
   - 若 `.local\debug\games` 下没有任何子目录，自动创建示例游戏目录 `.local\debug\games\SampleGame\` 并写入一个 `readme.txt`，确保首次启动即可在 Web 端看到游戏卡片并验证流式打包下载。
5. **可覆盖环境变量**：
   - `ARCADOCK_PORT`：默认 `8080`（监听 `127.0.0.1:%ARCADOCK_PORT%`）。
   - `ARCADOCK_ADMIN_TOKEN`：默认 `dev-admin-token`（启动前在控制台打印提示）。
   - 若调用前已在外部设置上述环境变量，则保留外部值。
6. **就绪探测与自动打开浏览器**：
   - 在后台启动一次性 PowerShell 探测任务，轮询 `http://127.0.0.1:%ARCADOCK_PORT%/api/v1/health`（超时 30 秒，间隔 500ms）；
   - 探测成功后自动执行 `start "" "http://127.0.0.1:%ARCADOCK_PORT%"` 打开默认浏览器。
7. **前台运行服务**：
   - 执行 `core\target\debug\arcadock.exe --repo-dir ".local\debug\games" --data-dir ".local\debug\data" --listen "127.0.0.1:%ARCADOCK_PORT%" --admin-token "%ARCADOCK_ADMIN_TOKEN%"`；
   - 日志直接输出到当前控制台，按 `Ctrl+C` 即可优雅停止服务。

---

## 3. Docker 容器化与 `debug-docker.bat`

### 3.1 `.dockerignore`

位于仓库根目录，排除无关或体积较大的目录/文件，避免污染构建上下文并提升缓存命中率：
- `.git`、`.github`、`.vscode`、`.agents`
- `.local`、`test-repo`、`games-repo`、`.test-repo`、`.artifacts`、`.tools`
- `target`、`core/target`
- `web/node_modules`、`web/dist`、`web/.vite`、`web/.cache`
- `docs`、`*.bat`、`*.md`（保留必要构建文件外，避免文档修改触发镜像重建）

### 3.2 `Dockerfile`（三阶段多架构构建）

1. **Stage 1 — `web-builder`**：
   - 基础镜像：`FROM --platform=$BUILDPLATFORM node:22-bookworm-slim AS web-builder`
   - 启用 `corepack enable`，先仅复制 `web/package.json`、`web/pnpm-lock.yaml`、`web/pnpm-workspace.yaml` 并执行 `pnpm install --frozen-lockfile`（利用层缓存）。
   - 再复制 `web/` 源码并执行 `pnpm build`，产出 `/app/web/dist`。
2. **Stage 2 — `core-builder`**：
   - 基础镜像：`FROM rust:1-bookworm AS core-builder`
   - 复制 `rust-toolchain.toml`、`core/Cargo.toml`、`core/Cargo.lock`、`core/build.rs`、`core/src` 以及来自 `web-builder` 的 `/app/web/dist`。
   - 在 `/app/core` 执行 `cargo build --release`，产出 `/app/core/target/release/arcadock`。
3. **Stage 3 — `runtime`**：
   - 基础镜像：`FROM debian:bookworm-slim AS runtime`
   - 安装 `ca-certificates` 与 `curl`（用于容器 `HEALTHCHECK`），清理 `/var/lib/apt/lists/*`。
   - 从 `core-builder` 复制 `/app/core/target/release/arcadock` 到 `/usr/local/bin/arcadock`。
   - 创建 `/data`、`/games`、`/config` 目录。
   - 设置默认环境变量：`ARCADOCK_LISTEN=0.0.0.0:8080`、`ARCADOCK_DATA_DIR=/data`。
   - 暴露端口 `EXPOSE 8080`。
   - 配置 `HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 CMD curl -fsS http://127.0.0.1:8080/api/v1/health || exit 1`。
   - 设置 `ENTRYPOINT ["/usr/local/bin/arcadock"]`（不硬编码 `--config` 或 `--repo-dir`，由环境变量或启动参数决定单目录/多库模式）。

### 3.3 `docker-compose.yml`

位于仓库根目录，提供标准部署模板：
- 默认镜像：`ghcr.io/mabinogi-cichol/arcadock:latest`（注释标注 `build: .` 本地构建选项）。
- 端口映射：`${ARCADOCK_PORT:-8080}:8080`。
- 卷挂载：
  - 游戏源目录以 `:ro` 只读挂载（例如 `./games:/games:ro`）；
  - 数据目录读写挂载持久化（`./data:/data`）；
  - 注释给出多游戏库配置文件挂载示例（`./arcadock.toml:/config/arcadock.toml:ro` 配合 `ARCADOCK_CONFIG=/config/arcadock.toml`）。
- 环境变量：默认配置 `ARCADOCK_REPO_DIR=/games`、`ARCADOCK_DATA_DIR=/data`、`ARCADOCK_ADMIN_TOKEN=${ARCADOCK_ADMIN_TOKEN:-}`。
- 重启策略：`restart: unless-stopped`。

### 3.4 `debug-docker.bat`（Docker 版一键本地调试）

位于仓库根目录，执行流程如下：
1. 设置 `chcp 65001 >nul` 与 `setlocal EnableExtensions`，切换到 `%~dp0`。
2. 检查 `docker` 命令及守护进程状态（`docker info >nul 2>&1`）；若 Docker 未启动则提示用户启动 Docker Desktop 并退出。
3. 复用 `.local\debug\games`（若为空自动创建 `SampleGame\readme.txt`）与 `.local\debug\data`。
4. 支持通过环境变量覆盖 `ARCADOCK_PORT`（默认 `8080`）与 `ARCADOCK_ADMIN_TOKEN`（默认 `dev-admin-token`）。
5. 构建本地调试镜像：`docker build -t arcadock:debug .`。
6. 清理同名旧容器：`docker rm -f arcadock-debug >nul 2>&1`。
7. 后台启动容器：
   - `-d --name arcadock-debug`
   - `-p %ARCADOCK_PORT%:8080`
   - `-e ARCADOCK_REPO_DIR=/games`、`-e ARCADOCK_DATA_DIR=/data`、`-e ARCADOCK_ADMIN_TOKEN=%ARCADOCK_ADMIN_TOKEN%`
   - `-v "<repo>\.local\debug\games:/games:ro"`、`-v "<repo>\.local\debug\data:/data"`
8. 轮询 `http://127.0.0.1:%ARCADOCK_PORT%/api/v1/health` 就绪后，调用 `start "" "http://127.0.0.1:%ARCADOCK_PORT%"` 打开浏览器。
9. 输出停止/清理命令提示（`docker rm -f arcadock-debug`），随后执行 `docker logs -f arcadock-debug` 实时输出容器日志。

---

## 4. GitHub Actions Tag 自动发布 CI（`.github/workflows/release.yml`）

### 4.1 触发与权限

- **触发条件**：
  - `push.tags: ['v*']`（匹配 `v0.1.0`、`v1.0.0-rc.1` 等版本标签）；
  - `workflow_dispatch`（允许手动触发验证构建流程；仅当 `startsWith(github.ref, 'refs/tags/v')` 时执行正式 Release 创建与推送）。
- **Workflow 权限**：
  - `contents: write`（创建 GitHub Release 与上传构建资产）
  - `packages: write`（向 GHCR 推送容器镜像）

### 4.2 Job 编排

1. **`build-web`**（`ubuntu-latest`）：
   - 检出代码，安装 Node 22 与 pnpm；
   - 在 `web/` 下执行 `pnpm install --frozen-lockfile`、`pnpm typecheck`、`pnpm build`；
   - 将 `web/dist/` 上传为构建产物（`actions/upload-artifact`）供后续二进制构建复用。
2. **`build-binaries`**（依赖 `build-web`，矩阵构建）：
   - `x86_64-unknown-linux-gnu`（`ubuntu-latest`）→ `arcadock-<tag>-linux-amd64.tar.gz`
   - `aarch64-unknown-linux-gnu`（`ubuntu-latest`，安装 `gcc-aarch64-linux-gnu`，设置 `CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc` 交叉编译）→ `arcadock-<tag>-linux-arm64.tar.gz`
   - `x86_64-pc-windows-msvc`（`windows-latest`）→ `arcadock-<tag>-windows-amd64.zip`
   - 构建前下载 `web/dist` 至 `web/dist/`，使用 `Swatinem/rust-cache` 缓存 Cargo 依赖，打包时附带可执行文件与 `README.md`，最后上传为 artifact。
3. **`docker`**（与 `build-binaries` 并行）：
   - 使用 `docker/setup-qemu-action`、`docker/setup-buildx-action`；
   - 登录 `ghcr.io`（`github.actor` + `secrets.GITHUB_TOKEN`）；
   - 目标镜像：`ghcr.io/mabinogi-cichol/arcadock`；
   - 目标平台：`linux/amd64,linux/arm64`；
   - 使用 `docker/metadata-action` 生成镜像标签：
     - 正式版本 tag（如 `v0.1.0`）生成 `v0.1.0`、`0.1.0`、`0.1`、`latest`；
     - 预发布 tag（包含 `-`，如 `v0.1.0-rc.1`）仅生成对应版本 tag，不更新 `latest`；
   - 使用 `docker/build-push-action` 构建并推送（非 tag 的 `workflow_dispatch` 仅构建不推送），开启 `cache-from: type=gha` 与 `cache-to: type=gha,mode=max`。
4. **`release`**（依赖 `build-binaries` 与 `docker`，仅在 `startsWith(github.ref, 'refs/tags/v')` 时运行）：
   - 下载全部二进制压缩包并生成 `SHA256SUMS.txt`；
   - 使用 `softprops/action-gh-release` 创建 GitHub Release：
     - 开启 `generate_release_notes: true`；
     - 若 tag 名称包含 `-`，自动标记 `prerelease: true`；
     - 附上全部二进制压缩包与 `SHA256SUMS.txt`；
     - 在 Release 正文中附加对应版本的 `docker pull ghcr.io/mabinogi-cichol/arcadock:<tag>` 指引。

---

## 5. 验收标准与验证计划

1. **本地调试脚本（`debug-local.bat`）**：
   - 运行 `debug-local.bat` 能自动完成 `web` 构建、`core` debug 编译、初始化 `.local\debug\games\SampleGame` 并拉起服务；
   - `/api/v1/health` 返回正常后自动打开浏览器，页面可浏览 `SampleGame` 并正常触发下载，按 `Ctrl+C` 可正常退出。
2. **Docker 支持与调试脚本（`Dockerfile`、`.dockerignore`、`docker-compose.yml`、`debug-docker.bat`）**：
   - `docker build -t arcadock:debug .` 成功构建镜像；
   - `docker compose config` 校验 `docker-compose.yml` 语法无误；
   - 运行 `debug-docker.bat` 能构建并启动容器，自动打开浏览器访问健康服务且游戏源目录以 `:ro` 挂载。
3. **CI 流水线（`.github/workflows/release.yml`）**：
   - YAML 语法与 GitHub Actions schema 校验无误；
   - Job 依赖、矩阵目标三元组、产物命名与 GHCR 小写镜像名、tag/latest 策略与设计一致。
4. **文档同步**：
   - `README.md` 补充 Docker / Docker Compose 部署说明（仅面向终端用户，不混入开发规范）；
   - `docs/features/deploy-docker-ci/progress.md` 记录完整改动与验证结果。
