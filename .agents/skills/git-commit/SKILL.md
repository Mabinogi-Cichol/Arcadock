---
name: git-commit
description: 用户明确要求提交 Git 改动时，按 Conventional Commits + 中文描述规范核对变更、精确暂存并创建本地提交。不自动推送或改写历史。
---

# 通用 Git 提交规范

## 提交说明规范

- **格式**：`<type>(<scope>): <中文摘要>`（`scope` 可选，沿用模块或目录名）。
- **常用类型**：`feat`、`fix`、`docs`、`refactor`、`test`、`build`、`chore`（按需用 `perf`、`style`、`ci`）。
- **语言**：冒号后的标题和正文均使用**简体中文**；代码标识符、专有名词、文件名和路径保留原文。
- **原则**：
  - 用户提供了提交说明时保留其意图，按本规范整理。
  - 功能代码与文档变更拆分提交；遵循项目 `AGENTS.md`（若存在）的提交约定。
  - 多行正文写清改动要点与验证情况，提交时使用 `git commit -F <file>` 传入（提交后删除临时文件）。

示例：

```text
feat(config): 支持从环境变量覆盖监听地址
fix(api): 修复空查询参数导致的边界异常
test(catalog): 补充目录扫描与损坏元数据回归测试
docs(skills): 新增通用 Git 提交技能
```

## 提交步骤与边界

1. **核对范围**：查看 `git status --short`、`git diff --stat` 与 `git diff --check`，仅包含本次任务改动；禁止用 `git add .` 或 `git add -A` 混入无关修改。
2. **复核内容**：暂存后检查 `git diff --cached --check` 与 staged 文件清单，确认说明与内容一致，且不含凭据、私钥、敏感数据或应忽略的构建产物。
3. **验证沿用**：沿用本次会话已有且未过期的验证结果，不重复跑无关检查；未执行或缺失项如实说明。
4. **本地提交**：提交后汇报 commit ID、标题摘要、验证情况与剩余工作区状态；除非用户明确要求，不 `push`、不打 `tag`、不 `amend` 或改写历史。
5. **异常处理**：遇到 `index.lock`、权限不足、`dubious ownership` 或 hook 失败时立即停止并如实报告，不绕过 hook（`--no-verify`）或擅自修改全局配置与锁文件。
