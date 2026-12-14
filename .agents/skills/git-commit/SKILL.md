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

尽量在 **2 步内**完成提交，避免将只读检查与写操作拆成多次往返：

1. **一次检查**：单条命令查看 `git status --short`、`git diff --stat` 与 `git diff --check`，确定本次任务文件范围（不混入无关修改、凭据或构建产物），并沿用本次会话已有且未过期的验证结果。
2. **一次合并提交**：范围明确无误后，合并执行精确 `git add <files>`、`git diff --cached --check`、`git commit` 与 `git log -1 --oneline; git status --short`（禁止 `git add .` / `-A`；若需在沙箱外执行 `.git` 写操作，合并为单次执行以减少审批）。

**底线**：
- 除非用户明确要求，不 `push`、不打 `tag`、不 `amend` 或改写历史。
- 遇到 `index.lock`、权限不足、`dubious ownership` 或 hook 失败时立即停止并报告，不绕过 hook（`--no-verify`）或擅自修改全局配置与锁文件。
