# 代码结构治理与超大文件模块化拆分（codebase-structure-modularization）施工记录

> 状态：**待实现**
> 设计方案：[design.md](design.md)
> 分支：`feature/codebase-structure-modularization`

## 阶段检查表

- [ ] 阶段 1：测试目录化与夹具止血（零生产改动）
- [ ] 阶段 2：后端核心存储与配置/认证模块化
- [ ] 阶段 3：插件引擎去硬编码与子模块减重
- [ ] 阶段 4：前端超大组件拆分与共享编排收敛

## 记录

### 2026-12-30
- 完成全仓（`core/`、`web/`、`plugins/` 及测试目录）只读代码结构与文件膨胀专项排查，识别 5 项 P0、9 项 P1 与 11 个 P2 预警文件。
- 基于 `main` 创建功能分支 `feature/codebase-structure-modularization`。
- 落盘 [design.md](design.md)、本施工记录并更新 [docs/features/README.md](../README.md) 索引；当前停下等待用户确认方案后再进入阶段 1 施工。
