# Web 前端 Fluent Design 2 视觉与动效重设计方案

## 1. 背景与现状问题诊断

当前 `web/` 前端已实现完整的游戏库浏览、详情展示、配置与素材管理、运维状态管理等 MVP 功能，但在视觉质感、色彩体系、材质分层与交互动效方面存在明显短板：

1. **完全缺乏交互动效与手感反馈**：按钮悬停仅使用生硬的 `filter: brightness(1.12)`，缺少按压回弹（`:active`）、路由/视图切换过渡、抽屉滑入滑出、Toast 入场/离场、卡片悬停微升、骨架屏光泽及状态切换过渡，整体交互显得僵硬干涩。
2. **违背 Fluent Design 2 材质分层规范**：
   - 将常驻侧边栏（`.sidebar`）与大型抽屉直接套用 `backdrop-filter: blur(24px)`，混淆了 **Mica / Mica Alt（应用基础层，不透明）** 与 **Acrylic（亚克力，仅限瞬态浮出表面）** 的使用边界；
   - 抽屉遮罩（`.drawer-overlay`）缺少 Fluent **Smoke（烟雾）** 语义约束；
   - 缺乏 Fluent 2 标志性的层级描边（Elevation Stroke / Subtle Highlight）与纯色回退（`FallbackColor`）机制。
3. **浅色与深色主题中性色廉价、层次扁平**：
   - 深色模式使用发灰偏青的冷蓝灰（`#171b23` / `#242a34` / `#303744`），浅色模式使用刺眼的冷白蓝灰（`#f0f3f8` / `#ffffff` / `#e8edf5`），缺乏克制高级的中性色阶与明暗层次；
   - 页面中大量使用 Unicode 符号与 Emoji（`◈`、`▦`、`▣`、`⚙`、`◐`、`⌕`、`↓`、`🎮`、`↻`）充当 UI 图标，同时存在冗余的装饰性 `eyebrow`（`YOUR COLLECTION`、`GAME SETTINGS`、`SYSTEM OVERVIEW`）与 `01 / 02 / 03` 编号，削弱了原生桌面级应用的精致度。
4. **样式工程可维护性差**：`web/src/styles/fluent.css` 被压缩为单行文本，不利于后续设计令牌（Design Tokens）迭代、动效调优与团队审查。

---

## 2. 设计原则与参考依据

本方案严格以用户指定的微软 Fluent Design 官方文档为最高视觉规范，同时融合三个项目级参考 Skill 的工程约束：

1. **微软 Fluent Design 2 材料规范**（Materials / Acrylic / Mica）：
   - **Mica / Mica Alt（基础层）**：作为应用窗口与长期存在导航区域的底层不透明材质，通过微弱环境染色建立全局层次，开销极低；
   - **Layer / Card（内容层）**：承载卡片、表单面板、列表等前景内容，通过 Subtle/Card Fill 与 1px Elevation Stroke 区分层级；
   - **Acrylic（亚克力）**：仅用于**瞬态/浮出表面**（如管理抽屉 `GameManageDrawer`、通知 `ToastHost`、浮出提示等），严格控制叠加数量，禁止多层 Acrylic 重叠，并定义 `FallbackColor`；
   - **Smoke（烟雾）**：仅用于模态遮罩层，双主题统一呈现为半透明深色，明确阻断底层交互。
2. **动效手感与微交互（`emil-design-eng`）**：
   - 所有交互进入/退出优先使用强减速曲线 `ease-out`（禁用 `ease-in`），常规 UI 动效控制在 `120ms–250ms`，抽屉/Toast 控制在 `220ms–360ms`，退出略快于进入；
   - 按钮与可点击控件具备 `:active { transform: scale(0.97) }` 的即时按压回弹；禁止从 `scale(0)` 入场；
   - 动态高频触发元素（如 Toast、筛选状态、抽屉）优先使用可中断的 CSS `transition` 而非不可中断的 `@keyframes`；
   - 仅在 `@media (hover: hover) and (pointer: fine)` 下启用悬停位移/缩放，防止触屏设备误触发。
3. **动效性能与防掉帧（`fixing-motion-performance`）**：
   - 严格只动画 GPU 合成属性（`transform`、`opacity`），**严禁**对 `width`、`height`、`top`、`left`、`margin`、`padding` 或 `backdrop-filter` 模糊半径做连续动画；
   - 不将动态变化的 CSS 变量挂载到父容器上动画（防止子孙节点全量样式重算）；
   - `will-change` 仅在明确需要的瞬态/滑入元素上克制使用，禁止全局滥用；
   - 完整支持 `@media (prefers-reduced-motion: reduce)`（保留温和的透明度与色彩过渡，移除位移动效）。
4. **高级中性色与工艺打磨（`impeccable`）**：
   - 弃用廉价冷蓝灰与 `filter: brightness()`，采用贴近 Windows 11 原生中性灰阶与克制低饱和点缀色；
   - 使用统一描边规范的轻量内联 SVG 图标替代零散 Unicode/Emoji 符号；移除无信息量的装饰性 `eyebrow` 与 `01/02/03` 编号；
   - 统一 `tabular-nums` 用于数字统计、文件大小与版本列表，优化文本对比度（正文 ≥ 4.5:1，大字 ≥ 3:1）与焦点环（`:focus-visible`）及滚动条细节。

---

## 3. Fluent 2 材质分层架构与官方光学渲染配方

当前的材质实现不仅存在**分层错误**（侧边栏滥用模糊），更关键的是**材质本身的实现过于粗糙**——仅仅用“半透明纯色 + 简单 `backdrop-filter: blur(24px)`”远远达不到微软 Fluent Design 2 官方的实体光学质感。本方案按官方配方逐层还原每种材质的物理特性：

### 3.1 Acrylic（亚克力）— 官方五层光学合成配方

适用表面：**仅限瞬态/浮出表面**（`GameManageDrawer`、`ToastHost` 等），禁止用于常驻侧边栏或大面积背景，禁止多层 Acrylic 重叠。

| 合成层级 | 对应 WinUI 官方属性 | Web CSS 精确实现 | 解决的问题 |
| --- | --- | --- | --- |
| **Layer 1 & 2**：背景采样 + 高斯模糊与饱和度保真 | Backdrop Blur | `backdrop-filter: blur(30px) saturate(180%)` | 仅用 `blur` 会让背后高对比度封面颜色发灰发死；提升 `saturate` 保持温润色彩通透感 |
| **Layer 3**：明度压平层（Luminosity） | `TintLuminosityOpacity`（Light `0.85` / Dark `0.96`） | 独立底层伪元素 `::before` 叠加高不透明度中性亮度遮罩，压平底层明暗极差 | 防止背后游戏封面亮斑/文字直接穿透导致前景文字不可读，同时保留柔和色相氛围 |
| **Layer 4**：色调覆盖层 + 边缘内折射高光 | `TintColor`（Light `#FCFCFC` / Dark `#2C2C2C`）+ `SurfaceStrokeColorFlyout` | 半透明色调覆盖 + 极细内边缘顶光 `inset 0 1px 0` + 外描边 + 双层软影（环境散射影 + 近距接触影） | 赋予浮出表面清晰的玻璃厚度、物理边界与悬空层次 |
| **Layer 5**：微噪点物理纹理层（Micro-Noise） | Acrylic Noise Texture | 静态预编码 data-URI 微噪点平铺纹理（`opacity: 0.025–0.035`，`pointer-events: none`） | 消除大面积渐变与模糊产生的色带（Color Banding），模拟真实磨砂玻璃颗粒质感 |

> **性能与回退护栏**：
> - **零运行时滤镜动画**：`backdrop-filter` 与微噪点纹理均静态声明在元素上，入场/退场动画**仅驱动 `transform` 与 `opacity`**，绝不动态改变模糊半径；
> - **静态噪点纹理**：使用轻量静态 data-URI 纹理图，禁止使用每帧重算的 SVG `feTurbulence` 滤镜动画；
> - **降级回退**：在 `@supports not (backdrop-filter: blur(1px))` 与 `@media (prefers-reduced-transparency: reduce)` 下，自动回退至纯色 `FallbackColor`（Light `#FCFCFC` / Dark `#2C2C2C`）。

### 3.2 Mica 与 Mica Alt（云母）— 多图层哑光质感与窗口失焦回退

Mica **不是**死板的纯色背景，也**不是**生硬的冷蓝色渐变，而是微软模拟“对桌面壁纸单次极高半径采样后与主题中性微染融合”的**不透明动态感基础层**。

| 材质 | 适用区域 | Light Theme 配方 | Dark Theme 配方 |
| --- | --- | --- | --- |
| **Mica（基础层）** | `body` / `.shell` 应用主画布 | 基底 `#F3F3F3` + 大半径极低饱和温润环境漫反射光晕（零实时模糊） | 基底 `#202020` + 大半径极低饱和沉静环境漫反射光晕（零实时模糊） |
| **Mica Alt（深层基础层）** | `.sidebar` 左侧导航栏 | 更浓更沉的 `#E5E5E5`～`#DADADA` 层次基底 + 右侧极细 Hairline Stroke 分隔 | 更深邃的 `#121212`～`#161616` 层次基底 + 右侧极细 Hairline Stroke 分隔 |

- **窗口焦点态回退（Active / Inactive State）**：复现微软 Mica 官方文档的核心交互特征——在 `AppShell.vue` 中轻量监听 `window` 的 `focus` / `blur` 事件，当浏览器窗口失焦时为根元素添加 `data-window-inactive` 属性，Mica / Mica Alt 平滑退回至纯粹的中性 `FallbackColor`（Light `#F3F3F3` / Dark `#202020`）；重新聚焦时恢复温润的云母微染层次。
- **零实时模糊开销**：完全移除原 `.sidebar` 上的 `backdrop-filter: blur(24px)`，保证滚动与视图切换满帧流畅。

### 3.3 Layer on Mica 与 Fluent 2 立体光源描边（Elevation Border）

原生 Windows 11 的精致感很大程度源自“方向性顶光/底边压痕”，而非四边等宽均等的扁平 1px 描边：

1. **Layer / Card 分层填充**：
   - 在 Mica 基础层之上明确区分 **Layer Fill**（内容分区底托：Light `rgba(255, 255, 255, 0.50)` / Dark `rgba(58, 58, 58, 0.30)`）与 **Card Fill**（卡片/面板：Light `rgba(255, 255, 255, 0.70)` / Dark `rgba(255, 255, 255, 0.0512)`）。
2. **Control Elevation Border（物理受光描边）**：
   - **浅色主题**：四周柔和轮廓 `rgba(0, 0, 0, 0.06)` + **底部压边** `rgba(0, 0, 0, 0.16)`，营造轻盈凸起感；
   - **深色主题**：四周微轮廓 `rgba(255, 255, 255, 0.07)` + **顶部反光** `rgba(255, 255, 255, 0.11)`，模拟顶部环境光源照在玻璃边缘；
   - **按压态（`:active`）**：高光/压边即时收敛退去，配合 `scale(0.97)` 呈现真实的物理下压反馈。
3. **TextControl 底部强调线（WinUI 3 输入框特征）**：
   - 搜索框、表单 `input`、`textarea`、`select` 在静止态底部具有 1px 略深的支撑线；聚焦态（`:focus` / `:focus-within`）底部平滑切换为 **2px Accent 强调线**（取代生硬的四周粗外框）。

### 3.4 Smoke（烟雾遮罩层）

| 材质层级 | 适用元素 | 视觉实现策略 | 语义与特性 |
| --- | --- | --- | --- |
| **Smoke（烟雾）** | `.drawer-overlay` 模态抽屉背景 | 双主题统一使用 `rgba(0, 0, 0, 0.38)` | **不具备模式感知（Mode-unaware）**，无论浅色还是深色主题都始终为半透明黑色，明确阻断底层交互；仅动画 `opacity` |

---

## 4. 高级中性色与语义配色体系

摒弃偏青蓝的廉价灰底，遵循 Fluent Design 2 中性色阶（Neutral Ramp），保证浅色通透温润、深色沉静深邃且层级分明：

### 4.1 深色主题（Dark Theme — 默认沉静炭黑中性色）

| Token 名称 | 色值 / 定义 | 用途说明 |
| --- | --- | --- |
| `--bg-mica` | `#202020` | 主画布 Mica 基础层（`SolidBackgroundFillColorBase`） |
| `--bg-mica-alt` | `#1A1A1A` | 侧边栏 Mica Alt 基底 |
| `--layer-default` | `rgba(255, 255, 255, 0.045)`（实色等价 `#2B2B2B`） | 卡片、面板默认表面（Card Background Fill Default） |
| `--layer-secondary` | `rgba(255, 255, 255, 0.068)` | 卡片/列表悬停表面 |
| `--layer-elevated` | `#2C2C2C` | 浮层、输入框容器、下拉基底 |
| `--control-rest` | `rgba(255, 255, 255, 0.055)` | 次级按钮、Chip 静止态 |
| `--control-hover` | `rgba(255, 255, 255, 0.088)` | 控件悬停态 |
| `--control-pressed` | `rgba(255, 255, 255, 0.036)` | 控件按压态 |
| `--acrylic-bg` | `rgba(44, 44, 44, 0.78)` | 深色 Acrylic 表面（参考 `#2C2C2C`） |
| `--acrylic-fallback` | `#2C2C2C` | Acrylic 回退纯色 |
| `--stroke-subtle` | `rgba(255, 255, 255, 0.075)` | 分割线、卡片轮廓线 |
| `--stroke-elevation` | `rgba(255, 255, 255, 0.12)` | 卡片顶部微高光、控件顶边 |
| `--text-primary` | `#F5F5F5` | 主标题、正文 |
| `--text-secondary` | `#B8B8B8` | 次要信息、元数据 |
| `--text-tertiary` | `#848484` | 占位符、辅助说明 |
| `--accent` | `#60CDFF`（或克制低饱和的 `#76B9ED`） | 主操作、焦点环、激活态（配 `--accent-text: #0A141E`） |
| `--accent-subtle` | `rgba(118, 185, 237, 0.14)` | 激活 Chip 柔和底色 / 导航选中底色 |
| `--success` / `--warning` / `--danger` | `#6CCB5F` / `#FCE100`（柔化 `#E8B84B`）/ `#FF99A4` | Fluent 2 深色语义状态色 |

### 4.2 浅色主题（Light Theme — 温润纸感中性灰白）

| Token 名称 | 色值 / 定义 | 用途说明 |
| --- | --- | --- |
| `--bg-mica` | `#F3F3F3` | 主画布 Mica 基础层（`SolidBackgroundFillColorBase`） |
| `--bg-mica-alt` | `#EAEAEA` | 侧边栏 Mica Alt 基底 |
| `--layer-default` | `rgba(255, 255, 255, 0.78)` | 卡片、面板默认表面 |
| `--layer-secondary` | `rgba(255, 255, 255, 0.94)` | 卡片/列表悬停表面 |
| `--layer-elevated` | `#FFFFFF` | 浮层、搜索框基底 |
| `--control-rest` | `rgba(255, 255, 255, 0.72)` | 次级按钮、Chip 静止态 |
| `--control-hover` | `rgba(249, 249, 249, 0.55)` | 控件悬停态 |
| `--control-pressed` | `rgba(249, 249, 249, 0.35)` | 控件按压态 |
| `--acrylic-bg` | `rgba(252, 252, 252, 0.82)` | 浅色 Acrylic 表面（参考 `#FCFCFC`） |
| `--acrylic-fallback` | `#FCFCFC` | Acrylic 回退纯色 |
| `--stroke-subtle` | `rgba(0, 0, 0, 0.065)` | 分割线、卡片轮廓线 |
| `--stroke-elevation` | `rgba(0, 0, 0, 0.11)` | 控件底边微阴影描边 |
| `--text-primary` | `#1A1A1A` | 主标题、正文 |
| `--text-secondary` | `#5C5C5C` | 次要信息、元数据 |
| `--text-tertiary` | `#8A8A8A` | 占位符、辅助说明 |
| `--accent` | `#005FB8` | Fluent 2 浅色主点缀蓝（配 `--accent-text: #FFFFFF`） |
| `--accent-subtle` | `rgba(0, 95, 184, 0.09)` | 激活态柔和底色 |
| `--success` / `--warning` / `--danger` | `#0F7B0F` / `#9D5D00` / `#C42B1C` | Fluent 2 浅色语义状态色 |

---

## 5. 流畅优雅的动效系统与性能护栏

### 5.1 Motion Tokens（动效令牌）

```css
/* 强减速曲线：元素入场、按压释放、状态响应 */
--ease-out-expo: cubic-bezier(0.16, 1, 0.3, 1);
--ease-out-fast: cubic-bezier(0.23, 1, 0.32, 1);
/* 平滑移动/抽屉曲线：Fluent / iOS 抽屉手感 */
--ease-drawer: cubic-bezier(0.32, 0.72, 0, 1);
/* 加速退场曲线：退出略快于进入 */
--ease-exit: cubic-bezier(0.4, 0, 1, 1);

--dur-press: 120ms;
--dur-fast: 160ms;
--dur-normal: 220ms;
--dur-drawer: 320ms;
--dur-toast: 340ms;
```

### 5.2 全站交互动效清单

1. **全局按钮与可交互控件微反馈**：
   - 使用精确属性过渡：`transition: background-color var(--dur-fast) ease, border-color var(--dur-fast) ease, transform var(--dur-press) var(--ease-out-fast), box-shadow var(--dur-fast) ease;`（严禁 `transition: all`）。
   - 按压统一反馈：`:active:not(:disabled) { transform: scale(0.97); }`。
   - 主题切换时，主容器背景与文本使用 `200ms ease` 平滑过渡，无突兀闪白/闪黑。
2. **侧边栏导航（`AppShell.vue`）**：
   - 导航项使用清晰的 Fluent 激活底色与左侧 3px 圆角指示条（`::before` 竖向 pill），指示条通过 `transform: scaleY(...)` + `opacity` 在 `180ms var(--ease-out-fast)` 内平滑显现/切换。
3. **视图路由切换（`App.vue` `<RouterView>`）**：
   - 包裹 Vue `<Transition name="page-fade" mode="out-in">`：进入 `200ms var(--ease-out-expo)`（`opacity: 0; transform: translateY(6px)` → `1 / 0`），退场 `130ms ease-in`（`opacity: 0`）。快速且克制，不拖慢导航节奏。
4. **游戏网格与卡片（`LibraryView.vue` / `GameCard.vue`）**：
   - 仅在 `@media (hover: hover) and (pointer: fine)` 下：卡片悬停时容器轻微上浮 `translateY(-3px)` 配合层次阴影增强，封面图内部柔和缩放 `scale(1.03)`（`240ms var(--ease-out-expo)`）；卡片按压 `scale(0.985)`。
   - 封面图片加载完成时平滑淡入（`opacity: 0` → `1`），避免生硬闪现。
   - 骨架屏采用低对比度的轻量 Shimmer 扫光或温和脉冲，不抢占注意力。
   - 搜索框清空按钮、筛选栏“清空筛选”按钮使用 `<Transition>` 做 `scale(0.92) + opacity` 入场/退场；标签 Chip 切换带平滑背景与按压反馈。
5. **游戏详情页（`GameDetailView.vue`）**：
   - Hero 背景与封面入场错峰微动（封面 `opacity + translateY(8px)`，文案紧随其后 40ms），保持可立即点击。
   - “一键安装至 Steam”提示条（`.hint`）使用 `<Transition>` 平滑展开淡入（`opacity + translateY(-4px)`）。
6. **管理抽屉（`GameManageDrawer.vue`）**：
   - **Smoke 遮罩** 与 **Acrylic 抽屉面板** 分离过渡：遮罩淡入/淡出 `220ms`，抽屉右侧 `translateX(100%)` → `translateX(0)` 使用 `320ms var(--ease-drawer)` 入场、`240ms var(--ease-exit)` 退场。
   - **性能关键**：抽屉面板的 `backdrop-filter` 在静态样式上声明，动画过程**仅改变 `transform` 与 `opacity`**，绝不动态修改模糊半径。
   - 环境变量行增删、候选文件提示切换均保持流畅响应。
7. **通知提示（`ToastHost.vue`）**：
   - 使用 Vue `<TransitionGroup name="toast">`：从右侧/下方轻盈滑入并微缩放（`translateY(12px) scale(0.96)` → `0 / 1`，`320ms var(--ease-out-expo)`），退场向右/下快速淡出（`200ms`），多条堆叠时 `toast-move` 平滑补位。
8. **运维面板（`OpsView.vue`）**：
   - 表格行悬停高亮平滑过渡，扫描状态结果与报错提示使用 `<Transition>` 淡入；正在扫描时刷新图标带有流畅旋转反馈。

### 5.3 无障碍与降级护栏

- `@media (prefers-reduced-motion: reduce)`：将所有位移动效（`translate` / `scale`）归零，仅保留 `150ms` 以内的 `opacity` 与色彩过渡；停止骨架屏循环动画。
- `@media (prefers-reduced-transparency: reduce)` 或不支持 `backdrop-filter`：Acrylic 自动回退为 `var(--acrylic-fallback)` 实色。

---

## 6. 代码改造范围与结构规划

### 6.1 样式模块拆分（`web/src/styles/`）

将原本单行压缩、难以维护的 `fluent.css` 拆分为清晰的模块化 CSS（在 `main.ts` 中按顺序引入，或由 `fluent.css` 统一 `@import`）：

- `web/src/styles/tokens.css`：Light/Dark 中性色与语义色阶、圆角、阴影、Motion Tokens。
- `web/src/styles/materials.css`：Mica / Mica Alt / Layer / Acrylic / Smoke 材质类与回退策略。
- `web/src/styles/motion.css`：全局 `<Transition>` / `<TransitionGroup>` 动画类、微交互规则、`prefers-reduced-motion` 适配。
- `web/src/styles/fluent.css`：基础排版、布局网格、组件样式与响应式断点（格式规范、易读可维护）。

### 6.2 组件与视图改造清单

| 文件 | 改造内容 | 保持不变的契约 |
| --- | --- | --- |
| `web/src/App.vue` | `<RouterView>` 接入 `page-fade` 视图过渡 | `refreshCatalog()` 初始化逻辑 |
| `web/src/components/AppShell.vue` | 使用统一 SVG 图标替换 Unicode/Emoji；应用 Mica Alt 侧边栏样式与导航指示条；监听窗口 `focus`/`blur` 切换 `data-window-inactive` 实现 Mica 失焦回退；主题切换按钮图标过渡 | 路由链接、游戏库计数、`dark` 切换逻辑 |
| `web/src/components/GameCard.vue` | 封面图片加载淡入态、悬停卡片抬升与封面微缩放、按压微缩放 | Props、路由跳转、占位卡片逻辑 |
| `web/src/components/GameManageDrawer.vue` | 外层 `<Transition name="drawer">` 控制 Smoke 遮罩与 Acrylic 抽屉协同入/退场；移除 `01/02/03` 与 `eyebrow` 冗余标签；SVG 图标优化 | 所有表单字段、保存/上传/删除 API 调用与校验逻辑 |
| `web/src/components/ToastHost.vue` | `<TransitionGroup name="toast">` 实现弹入、退场与列表补位动效；Acrylic 轻量化表面 | `catalog.toasts` 数据结构 |
| `web/src/views/LibraryView.vue` | 移除 `eyebrow`；搜索框 SVG 图标、清空按钮 `<Transition>`、Chip 交互态与平滑网格 | 搜索过滤、标签统计、防竞态 `requestId` 逻辑 |
| `web/src/views/GameDetailView.vue` | SVG 图标替换按钮符号；Hero 遮罩融合 Mica 背景色；提示条 `.hint` 过渡；抽屉 `<Transition>` 挂载控制 | 数据加载、下载、管理抽屉开关与时间戳刷新 |
| `web/src/views/OpsView.vue` | 移除 `eyebrow`；统计卡片 `tabular-nums` 排版；扫描按钮旋转状态与结果提示过渡 | `rescan()`、错误码映射与表格跳转 |

---

## 7. 验收标准

1. **类型与构建校验**：
   - 在 `web/` 目录执行 `pnpm run typecheck` 通过（0 错误）。
   - 在 `web/` 目录执行 `pnpm run build` 成功产出 `web/dist/`。
2. **视觉与材质光学效果核对**：
   - 浅色（`#F3F3F3` Mica / `#FCFCFC` Acrylic）与深色（`#202020` Mica / `#2C2C2C` Acrylic）主题切换自然，中性色高级克制、对比度清晰，无廉价冷蓝灰与模糊滥用。
   - **Acrylic 五层质感**：`GameManageDrawer` 与 `ToastHost` 呈现清晰的磨砂玻璃厚度、饱和度保真、明度压平（高对比封面透出时文字依然清晰可读）、细腻静态微噪点（无色带）及双层软影，且支持 `FallbackColor` 纯色回退。
   - **Mica / Mica Alt 层次与失焦回退**：主画布温润哑光、侧边栏沉稳微深；窗口失焦时平滑退回纯中性 `FallbackColor`，聚焦时恢复微染层次。
   - **Control Elevation Border 与输入框强调线**：控件具备浅色底部压边 / 深色顶部微反光的方向性立体描边，按压态高光收敛；搜索框与表单输入框聚焦态呈现标志性底部 2px Accent 强调线。
   - **Smoke 遮罩**：双主题下均为统一半透明深色。
3. **动效与性能核对**：
   - 路由切换、抽屉开关、Toast 弹入/退场、卡片悬停与按压、导航指示条均有流畅自然的动效；
   - 抽屉开关期间不触发 `backdrop-filter` 动画重算，动画仅使用 `transform` / `opacity`，无明显掉帧；
   - 开启系统“减少动态效果”（`prefers-reduced-motion: reduce`）后位移动效正确降级为温和淡入淡出。
