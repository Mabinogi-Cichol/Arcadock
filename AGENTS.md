# 仓库开发规则

> 本文件**仅定义 AI 协作开发工作流**、分支纪律、验证与提交规范。项目定位、Jellyfin 对标基准、模块职责、目录划分及长期架构/工程硬约束统一以 [docs/positioning.md](docs/positioning.md) 为准。

## 必读基线文档

开始任何新功能设计、信息架构调整、UI/UX 改造或核心架构改动前，**必须先阅读 [docs/positioning.md](docs/positioning.md)**。

## 功能开发工作流（核心）

1. **先文档后开发（含 Jellyfin 对照门禁）**：任何新功能必须先在 `docs/features/<feature-name>/`（kebab-case）建立 `design.md` 与 `progress.md`，并更新 [docs/features/README.md](docs/features/README.md) 索引；未实现前须在 `progress.md` 明确标注“待实现”。
   - 凡涉及前台/控制台 UI、交互流程、信息架构或与 Jellyfin 存在对照组的功能，须先参照 [docs/positioning.md](docs/positioning.md) 中的「Jellyfin 功能对照参考」查阅 Jellyfin 对应功能或文档，并在 `design.md` 中简明说明对齐点与刻意差异点（及理由）。
   - **严禁跳过对照组分析、静默实现“极简替代版”或另起炉灶的交互**；任何偏离都必须在设计评审阶段明示并获用户确认。
2. **设计与施工严格分轮**：**禁止在同一轮对话中既编写/修改 `design.md` 又直接进入正式施工**。`design.md` 首次完成或后续修改后，必须停下交由用户确认（包括其中的 Jellyfin 对照与偏离说明），获得确认后再开始编码。
3. **施工中阶段性记录 `progress.md`**：每完成一个阶段（设计定稿、关键实现、测试/验证、方案调整）即刻更新 `progress.md`，**禁止全部开发完成后再统一补记**。
4. **文档分工与归位**：
   - 根目录 `README.md` **仅面向终端用户**（项目简介、部署与使用说明等），**严禁在其中写入任何开发相关文档**（开发规范、架构设计、构建/调试说明、里程碑进度等一律归入 `AGENTS.md` 或 `docs/`）。
   - `docs/` 根目录仅放项目定位、立项规范、用户指南等全局文档（如 [positioning.md](docs/positioning.md)、[mvp-v1.md](docs/mvp-v1.md)）。
   - `docs/features/<feature-name>/design.md` 只写目标、方案、边界与验收标准。
   - `docs/features/<feature-name>/progress.md` 按日期记录实际改动、验证命令与结果、待办与遗留问题（保留历史事实，不与设计混写）；专项修复计划（如 `fix-plan.md`）放在所属功能目录内。
   - 发布记录放 `docs/releases/`。
5. **小修复例外**：不引入新功能、架构或流程调整的局部修复（文案、局部 UI、测试夹具等）不单独建 `docs/features/` 目录或索引，在提交说明中记录问题、改动与验证即可；必要时更新所属功能的现有文档。
6. **严控改动边界**：禁止在未要求时修改无关代码、格式化无关文件或顺手重构任务范围外的模块。
7. **面向通用机制，拒绝样本过拟合**：排查与修复必须从根因和职责边界出发，用普适的模型、算法或结构规则解决问题，严禁针对已暴露的具体样本编写特判、枚举补丁或过拟合逻辑；若问题本质属于配置、输入规范或外部依赖边界，应如实说明，不得在代码层强行掩盖。

## 开发分支

- **小修复、局部规则与文档整理**直接在 `main` 完成；用户指定分支时以用户为准。
- **新功能**从 `main` 创建 `feature/<name>`；超出小修复范围的已合并功能独立缺陷创建 `fix/<name>`（后缀为小写英文连字符，与功能目录名一致）。
- **未合并功能**在开发、测试、验收中发现的问题、方案调整与文档补齐继续留在原功能分支，完成后再合并回 `main`；不因使用“修复”措辞或是否建文档而变更分支类型。

## 本地联调、构建与验证

### Rust 后端（`core/`）

以下命令默认在 `core/` 目录执行（或在仓库根目录配合 `--manifest-path core/Cargo.toml`）：

```bash
# 快速编译检查
cargo check

# 格式检查
cargo fmt --all -- --check

# 静态检查（零警告）
cargo clippy --all-targets -- -D warnings

# 单元测试与集成测试
cargo test

# Release 单二进制构建（需先在 web/ 构建产出 web/dist/，core 通过 rust-embed 内嵌 ../web/dist）
cargo build --release
```

### Web 前端（`web/`）

- 本地开发时在 `web/` 目录启动前端开发服务器并代理 `/api/*` 至 `core` 监听地址；
- 发布或验收单二进制内嵌时，先在 `web/` 执行生产构建产出 `web/dist/`，再到 `core/` 运行 `cargo build --release`（产出 `core/target/release/arcadock` / `arcadock.exe`）。

### 验证纪律

- 日常开发按改动范围做定向验证：改 Rust 代码须在 `core/` 通过 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与受影响测试；改前端代码须在 `web/` 通过类型检查与构建校验。
- **交付前完成端到端闭环自验**：编译通过与单元测试只是底线，不代表真实行为正确。凡涉及运行态链路、数据处理或界面交互的改动，交付前必须由 Agent 在真实或贴近真实的环境中走通核心路径并核验实际产出（命令行观测、接口验证或浏览器交互与视觉检查），确认无明显错漏后再交由人工验收；若缺少观测手段，优先补齐最小只读诊断能力。
- 实际执行的验证命令与结果记入对应功能的 `progress.md`（小修复记入提交说明）；仅文档改动不重跑无关构建。

## Git 提交

- 按功能拆分提交，文档变更与功能代码拆分提交；同一文件跨任务时按改动块暂存。
- 沿用本次 session 已完成且未再修改的验证记录，仅对新增改动或未通过项补检。
