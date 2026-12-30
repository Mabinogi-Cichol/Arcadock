# 功能开发文档

| 功能 | 状态 | 设计 | 施工记录 |
| --- | --- | --- | --- |
| M1：多库配置与目录扫描索引 | 已完成 | [design.md](m1-config-catalog/design.md) | [progress.md](m1-config-catalog/progress.md) |
| M2：只读 API 与实时流式下载 | 已完成 | [design.md](m2-readonly-api-download/design.md) | [progress.md](m2-readonly-api-download/progress.md) |
| M3–M5：MVP 剩余阶段统一交付 | 已完成 | [design.md](m3-m5-mvp-completion/design.md) | [progress.md](m3-m5-mvp-completion/progress.md) |
| 部署与工程化：本地调试脚本、Docker 支持与 Tag 自动发布 CI | 已完成 | [design.md](deploy-docker-ci/design.md) | [progress.md](deploy-docker-ci/progress.md) |
| Web 前端 Fluent Design 2 视觉与动效重设计 | 已实现（待验收） | [design.md](web-fluent-redesign/design.md) | [progress.md](web-fluent-redesign/progress.md) |
| Web 管理员控制台、游戏库管理与全站体验打磨 | 已实现（待验收） | [design.md](web-console-and-polish/design.md) | [progress.md](web-console-and-polish/progress.md) |
| 轻量化私有本地账户与游戏库权限系统 | 已实现（待验收） | [design.md](local-auth-and-permissions/design.md) | [progress.md](local-auth-and-permissions/progress.md) |
| 游戏库管理与展示重设计（参考 Jellyfin） | 已实现（待验收） | [design.md](jellyfin-library-redesign/design.md) | [progress.md](jellyfin-library-redesign/progress.md) |
| 自适应游戏库目录扫描与官方结构规范 | 已实现（待验收） | [design.md](adaptive-library-scanning/design.md) | [progress.md](adaptive-library-scanning/progress.md) |
| 插件化多源刮削体系（Lua 脚本插件） | 已实现（待验收） | [design.md](scraper-plugins/design.md) | [progress.md](scraper-plugins/progress.md) |
| 嵌入式 SQLite 混合架构重构 | 已实现（待验收） | [design.md](sqlite-storage/design.md) | [progress.md](sqlite-storage/progress.md) |
| 刮削搜索与目录上下文消歧匹配 | 已实现（待验收） | [design.md](scraper-context-matching/design.md) | [progress.md](scraper-context-matching/progress.md) |
| Web 易用性、视觉打磨与可读路由改造 | 已完成 | [design.md](web-ux-and-routing-polish/design.md) | [progress.md](web-ux-and-routing-polish/progress.md) |
| Web UI 多模态自动化验收脚手架与 Skill | 已完成 | [design.md](web-ui-verify/design.md) | [progress.md](web-ui-verify/progress.md) |
| 系统性代码质量重构（解耦、去硬编码与性能优化） | 待实现 | [design.md](codebase-quality-audit/design.md) | [progress.md](codebase-quality-audit/progress.md) |
| 统一刮削匹配引擎重构（双向公共前缀、竞争消歧与词边界上下文） | 已完成 | [design.md](scraper-unified-matching/design.md) | [progress.md](scraper-unified-matching/progress.md) |
| DLsite 刮削源插件（含内嵌 ID 直达与独立截图画廊） | 已完成 | [design.md](scraper-dlsite/design.md) | [progress.md](scraper-dlsite/progress.md) |
| Getchu.com 刮削源插件（含多编码与防盗链宿主能力） | 已完成 | [design.md](scraper-getchu/design.md) | [progress.md](scraper-getchu/progress.md) |
| 刮削全链路吞吐量优化（连接池、限流调度、图片流水线与请求合并） | 已完成 | [design.md](scraper-throughput/design.md) | [progress.md](scraper-throughput/progress.md) |
| 压缩包归档源支持（.zip / .7z / .rar / .tar.* 与 Range 断点续传） | 已完成 | [design.md](archive-source-support/design.md) | [progress.md](archive-source-support/progress.md) |
| Web 人机交互简便性与反直觉摩擦专项优化 | 已完成 | [design.md](web-ux-ergonomics/design.md) | [progress.md](web-ux-ergonomics/progress.md) |
| 多平台游戏 ROM 托管（平台架构、多碟/多轨镜像聚合、Range 直传与刮削适配） | 已完成 | [design.md](multi-platform-rom-hosting/design.md) | [progress.md](multi-platform-rom-hosting/progress.md) |
| 游戏详情页排版与信息架构优化（全宽图集、宽屏双栏与下载/入库入口收口） | 已完成 | [design.md](game-detail-layout-polish/design.md) | [progress.md](game-detail-layout-polish/progress.md) |
| 多语言免 Key 刮削源（Bangumi / GOG / Libretro / Switch / Hasheous）与插件 API 引导 | 已完成 | [design.md](scraper-tier1-multilang/design.md) | [progress.md](scraper-tier1-multilang/progress.md) |
| 代码结构治理与超大文件模块化拆分 | 已完成 | [design.md](codebase-structure-modularization/design.md) | [progress.md](codebase-structure-modularization/progress.md) |
| 游戏库管理加载优化、扫描提速与分阶段进度、任务即时取消修复 | 已完成 | [design.md](library-scan-and-cancel/design.md) | [progress.md](library-scan-and-cancel/progress.md) |
| 多平台 ROM 刮削可靠性、性能与中文匹配专项改造 | 已实现（待验收） | [design.md](rom-scraper-reliability-and-performance/design.md) | [progress.md](rom-scraper-reliability-and-performance/progress.md) |
| 任务进度与记录弹窗排版与结果分类重设计 | 已完成 | [design.md](task-progress-layout-redesign/design.md) | [progress.md](task-progress-layout-redesign/progress.md) |

功能目录位于 `docs/features/<feature-name>/`（kebab-case），至少包含 `design.md` 和 `progress.md`，额外的调研、修复计划及验收材料也放在所属功能目录内。新增功能时同步更新本索引，具体完成范围与验证证据以各功能的施工记录为准。
