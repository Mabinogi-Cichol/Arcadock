# 仓库开发规则

> 本文件定义 Arcadock 仓库的协作纪律、目录职责、技术边界与验证工作流。

## 功能开发工作流（核心）

1. **先文档后开发**：任何新功能必须先在 `docs/features/<feature-name>/`（kebab-case）建立 `design.md` 与 `progress.md`，并更新 [docs/features/README.md](docs/features/README.md) 索引；未实现前须在 `progress.md` 明确标注“待实现”。
2. **设计与施工严格分轮**：**禁止在同一轮对话中既编写/修改 `design.md` 又直接进入正式施工**。`design.md` 首次完成或后续修改后，必须停下交由用户确认，获得确认后再开始编码。
3. **施工中阶段性记录 `progress.md`**：每完成一个阶段（设计定稿、关键实现、测试/验证、方案调整）即刻更新 `progress.md`，**禁止全部开发完成后再统一补记**。
4. **文档分工与归位**：
   - 根目录 `README.md` **仅面向终端用户**（项目简介、部署与使用说明等），**严禁在其中写入任何开发相关文档**（开发规范、架构设计、构建/调试说明、里程碑进度等一律归入 `AGENTS.md` 或 `docs/`）。
   - `docs/` 根目录仅放项目定位、立项规范、用户指南等全局文档（如 [positioning.md](docs/positioning.md)、[mvp-v1.md](docs/mvp-v1.md)）。
   - `docs/features/<feature-name>/design.md` 只写目标、方案、边界与验收标准。
   - `docs/features/<feature-name>/progress.md` 按日期记录实际改动、验证命令与结果、待办与遗留问题（保留历史事实，不与设计混写）；专项修复计划（如 `fix-plan.md`）放在所属功能目录内。
   - 发布记录放 `docs/releases/`。
5. **小修复例外**：不引入新功能、架构或流程调整的局部修复（文案、局部 UI、测试夹具等）不单独建 `docs/features/` 目录或索引，在提交说明中记录问题、改动与验证即可；必要时更新所属功能的现有文档。

## 开发分支

- **小修复、局部规则与文档整理**直接在 `main` 完成；用户指定分支时以用户为准。
- **新功能**从 `main` 创建 `feature/<name>`；超出小修复范围的已合并功能独立缺陷创建 `fix/<name>`（后缀为小写英文连字符，与功能目录名一致）。
- **未合并功能**在开发、测试、验收中发现的问题、方案调整与文档补齐继续留在原功能分支，完成后再合并回 `main`；不因使用“修复”措辞或是否建文档而变更分支类型。

## 仓库目录职责

```text
Arcadock/
├── README.md           # 面向终端用户的项目简介与使用说明（禁止写入开发相关内容）
├── AGENTS.md           # 仓库开发规则与工程硬约束
├── Cargo.toml          # 单 Crate 后端配置
├── rust-toolchain.toml # Rust 工具链与组件声明
├── src/                # Rust 后端扁平源码（main / config / catalog / routes / web）
├── web/                # 内嵌 Web 前端源码与构建产物（dist/ 供 rust-embed 打包）
└── docs/               # 全局定位/立项文档、功能设计文档（features/）与发布记录（releases/）
```

## 架构与代码品味硬约束

1. **无数据库（Filesystem as SSOT）**：禁止私自引入 SQLite、PostgreSQL、ORM 或外部缓存中间件；NAS 文件系统是唯一数据源，服务端仅维护内存索引 `Arc<RwLock<Catalog>>`。
2. **保持单 Crate 扁平结构**：按 `src/{main,config,catalog,routes,web}.rs` 扁平组织代码；在没有明确拆包收益前，禁止提前拆分 Cargo workspace 或引入多层 Service/Repository/Factory 抽象。
3. **拒绝过度设计与重型框架（YAGNI）**：只实现当前阶段明确需要的能力，不为假设中的远期需求提前写泛化接口或冗余样板代码；前端保持轻量，禁止引入重型状态管理或与单二进制内嵌目标冲突的 SSR 框架。
4. **安全与容错底线**：
   - 游戏流式下载与资产接口必须严格通过内存索引映射出的已验证 `PathBuf` 提供服务（资产通过 `tower-http` `ServeFile` 提供，流式目录打包严格限定在索引目录根内并禁止符号链接逃逸），**严禁基于 URL 路径拼接文件系统路径**。
   - 游戏库源目录保持只读零污染，服务端元数据与封面统一存放于独立的 `data/meta/` 目录。
   - 单个目录源不可读或单个游戏 `meta.json` 损坏不得阻断全局扫描，错误统一收集并在健康检查与 Web 端展示。
   - `rescan` 必须在锁外完成配置重载与磁盘扫描，最后原子替换内存索引，避免阻塞正常读请求。
5. **严控改动边界**：禁止在未要求时修改无关代码、格式化无关文件或顺手重构任务范围外的模块。

## 本地联调、构建与验证

### Rust 后端

```bash
# 快速编译检查
cargo check

# 格式检查
cargo fmt --all -- --check

# 静态检查（零警告）
cargo clippy --all-targets -- -D warnings

# 单元测试与集成测试
cargo test

# Release 单二进制构建（需先构建 web/ 静态产物）
cargo build --release
```

### Web 前端（接入前端工程后）

- 本地开发时在 `web/` 目录启动前端开发服务器并代理 `/api/*` 至后端监听地址；
- 发布或验收单二进制内嵌时，先在 `web/` 执行生产构建产出 `web/dist/`，再运行 `cargo build --release`。

### 验证纪律

- 日常开发按改动范围做定向验证：改 Rust 代码须通过 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与受影响测试；改前端代码须通过前端类型检查/构建校验。
- 实际执行的验证命令与结果记入对应功能的 `progress.md`（小修复记入提交说明）；仅文档改动不重跑无关构建。

## Git 提交

- 按功能拆分提交，文档变更与功能代码拆分提交；同一文件跨任务时按改动块暂存。
- 沿用本次 session 已完成且未再修改的验证记录，仅对新增改动或未通过项补检。
