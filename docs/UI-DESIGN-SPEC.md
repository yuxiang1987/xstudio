# XStudio 前端界面设计规范（DogSC 设计系统 Windows WebView2 精确映射）

本文档定义 XStudio（Windows 平台 Tauri 2 + React + TypeScript + WebView2 架构）的前端视觉、几何、布局与动效实现标准。文中全部色彩浮点原值、字号字重、间距圆角、轨道调色板与动画时序参数均直接提取自 DogSC 原生源码，每一项令牌均标注对应的源码文件名与行号范围，前端组件样式与 Canvas 视觉层须严格按本规范落地。

---

## 1. 设计哲学与视觉层级总则

XStudio 延续 DogSC 的「暖中性灰表面（Soft Silver / Graphite）+ 单一暖陶橙强调 + 石墨墨色实心控件」克制视觉体系（`docs/design-system.md:3-14`、`EditorDesignTokens.swift:4-10`）。界面彻底剥离高饱和渐变背景、霓虹发光与多余的装饰分割线，依靠表面明度阶差与清晰的语义色边界组织高密度剪辑工具。

### 1.1 暖中性灰表面三层递进

工作区背景与容器严格遵循由深至浅的三层明度海拔关系（`docs/design-system.md:9`、`EditorDesignTokens.swift:7-25`）：

1. **底层工作台底色（`--bg-deep` / `backgroundDeep`）**：视觉海拔最低，用于承载中央画布舞台（`stage`）与底部多轨时间线的滚动视口底板（`EditorDesignTokens.swift:11-14, 25`）。色彩带有微弱暖调（红绿通道高于蓝通道），避免纯冷灰带来的生硬感。
2. **中层常驻面板（`--panel-surface` / `panelSurface`）**：视觉海拔高于底层一级，用于顶部工具栏（`chromeBar`）、左侧素材与标记栏、右侧钻取式检查器面板、时间线顶部控制条及左侧轨道头列（`EditorDesignTokens.swift:15-18, 24`）。常驻面板之间仅通过 `1px` 的微弱描边（`--hairline`）交汇（`EditorView.swift:135, 167, 188, 195`）。
3. **顶层抬升浮层与选中滑块（`--panel-raised` / `panelRaised`）**：视觉海拔最高，在浅色主题下为纯白纸面，在深色主题下为提亮石墨灰，用于悬浮录制岛基底、下拉菜单、气泡弹窗（Popover）、模态对话框及分段控件（Segmented Control）的当前选中底板（`EditorDesignTokens.swift:19-23`、`RecorderSurfaceStyle.swift:19-21`）。

### 1.2 单一暖陶橙强调色（`accent`）职责边界

暖陶橙（Terracotta，`--accent`）是编辑器全局唯一的品牌与焦点强调色，仅允许出现在以下四类位置（`docs/design-system.md:10`、`EditorDesignTokens.swift:9-10, 27-31, 63-65`）：

- **主操作按钮**：编辑器顶部栏右侧唯一的实心主按钮「导出」（`EditorChromeComponents.swift:116-135`）以及录制完成卡的「进入编辑器自动运镜」主按钮（`RecordingCompletionWindow.swift:423-431, 533-547`）。
- **时间线播放头与切分引导线**：时间线当前时间指针（Playhead）、时间轴拖拽进度填充以及按住修饰键时的切分瞄准线（`EditorDesignTokens.swift:27`、`EditorTimelineLayout.swift:499-508, 616-625`）。
- **选中对象轮廓与激活态文字开关**：主轨道片段选中外框、背景色板选中框、时间线工具条中已激活的「吸附」文字图标色（`EditorDesignTokens.swift:63-65`、`EditorTimelineLayout.swift:82-85`）。
- **键盘导航焦点环**：键盘 Tab 聚焦控件时的焦点外环与检查器作用域徽章浅底（`EditorDesignTokens.swift:27`、`EditorInspectorView.swift:470-478`）。

### 1.3 石墨墨色实心控件（`platinumAccent`）常态体系

除上述四类焦点场景外，全编辑页与侧边栏的常规交互控件统一采用石墨墨色（浅色模式下为深暖墨色 `#1C1C1B`，深色模式下反转为暖银白 `#ECECE9`），维持安静、稳定的工具质感（`EditorDesignTokens.swift:37-41`、`EditorInspectorPalette.swift:62-63`）：

- 画布下方的圆形播放/暂停主控按钮（`prototype/index.html:215-219`）。
- 检查器与弹窗内处于开启态（On）的胶囊拨动开关（`EditorControls.swift:598-604`）。
- 连续参数滑杆（Slider）左侧已填充的有效轨道（`EditorDesignTokens.swift:78-81`、`EditorControls.swift:41-42`）。
- 检查器顶层导航、子菜单文字、旋钮与常规缩略图选中态（`EditorInspectorPalette.swift:62-63`）。

### 1.4 状态语义色与时间线轨道身份色隔离

色彩语义严格正交，禁止跨场景混用（`docs/design-system.md:10`、`EditorInspectorPalette.swift:60-66`）：

- **录制红（`--recording` / `--recorder-take-red`）**：专用于录制触发键、停止键、录制中呼吸圆点及危险删除操作提示（`EditorDesignTokens.swift:61`、`RecorderSurfaceStyle.swift:47-51`）。
- **暂停琥珀色（`--amber` / `--recorder-amber-ink`）**：专用于录制暂停态的双竖线图标与静态指示灯（`docs/design-system.md:10`、`RecorderViews.swift:447, 462-467`）。
- **实时电平薄荷绿（`--recorder-mint` / `--success`）**：专用于录制岛麦克风实时音量动态圆环与四柱电平条（`RecorderSurfaceStyle.swift:35-39`、`RecorderSetupSurface.swift:233-264`）。
- **时间线效果轨一轨一色**：主录屏轨与音频波形保持中性石墨灰；缩放轨（青柠绿）、屏幕 3D 轨（暖琥珀黄）等效果轨各自拥有独立色相（避开高刺眼纯蓝紫），片段在时间线与画布中被选中时保留所属轨道的身份色（`docs/design-system.md:10`、`EditorInspectorPalette.swift:64-66, 74-112, 144-158`）。

---

## 2. 精确色彩令牌表（CSS Custom Properties 标准定义）

DogSC 源码通过 `NSColor(calibratedRed:green:blue:alpha:)`、`NSColor(srgbRed:green:blue:alpha:)` 与十六进制 `paletteRGB` 定义颜色。WebView2 运行于标准 sRGB 色彩空间，所有浮点分量按 `Math.round(component * 255)` 精确换算为 8-bit 整数与 Hex 色值。

### 2.1 核心表面、强调色与文字三阶溯源表

**对比度与透明度硬性约束**：`secondaryText` 与 `tertiaryText` 在源码中显式采用 sRGB 实色定义，确保小字号正文在 `panelSurface` 与 `panelRaised` 两种面板海拔上均达到 **>= 4.5:1** 的 WCAG AA 对比度（实测浅色 `tertiaryText` `#6F6E6B` 在 `#FAFAF9` 上对比度为 `4.88:1`，在 `#FFFFFF` 上为 `5.10:1`；深色 `tertiaryText` `#A6A5A2` 在 `#2D2D2B` 上为 `5.60:1`，在 `#232322` 上为 `6.36:1`）。**前端开发严禁对辅助文字再叠加 CSS `opacity`**（`docs/design-system.md:11`、`EditorDesignTokens.swift:103-112`）。

| CSS 变量名 | 浅色值（Light） | 深色值（Dark） | DogSC 源码浮点原值（Light / Dark） | 源码文件与行号证据 | 用途说明 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `--bg-deep` | `#F2F2F0` | `#1B1B1A` | `(0.949, 0.949, 0.941)` / `(0.106, 0.106, 0.102)` | `EditorDesignTokens.swift:11-14, 25` | 画布舞台与时间线视口底层背景 |
| `--panel-surface` | `#FAFAF9` | `#232322` | `(0.980, 0.980, 0.976)` / `(0.137, 0.137, 0.133)` | `EditorDesignTokens.swift:15-18, 24` | 顶栏、左右侧栏、时间线工具栏常驻面板 |
| `--panel-raised` | `#FFFFFF` | `#2D2D2B` | `(1.000, 1.000, 1.000)` / `(0.176, 0.176, 0.169)` | `EditorDesignTokens.swift:19-23`<br>`RecorderSurfaceStyle.swift:19-21` | 录制岛表面、浮层弹窗、抬升卡片 |
| `--accent` | `#C4633F` | `#DA7A52` | `(0.769, 0.388, 0.247)` / `(0.855, 0.478, 0.322)` | `EditorDesignTokens.swift:28-31, 65`<br>`RecorderSurfaceStyle.swift:26-28` | 导出主按钮、播放头、选中框、键盘焦点 |
| `--on-accent-fill` | `#FFFFFF` | `#1B1B1A` | `(1.000, 1.000, 1.000)` / `(0.106, 0.106, 0.102)` | `EditorDesignTokens.swift:33-36`<br>`RecorderSurfaceStyle.swift:56` | 暖陶橙实心按钮上的前景文字与图标 |
| `--ink` | `#1C1C1B` | `#ECECE9` | `(0.110, 0.110, 0.106)` / `(0.925, 0.925, 0.914)` | `EditorDesignTokens.swift:38-41, 78-81`<br>`RecorderSurfaceStyle.swift:16-18` | 石墨墨色（播放钮、开启态开关、滑杆填充） |
| `--on-ink` | `#FAFAF9` | `#1B1B1A` | `(0.980, 0.980, 0.976)` / `(0.106, 0.106, 0.102)` | `EditorDesignTokens.swift:46-49` | 石墨墨色实心控件上的反白前景 |
| `--media-accent` | `#F1F1EF` | `#F1F1EF` | `(0.945, 0.945, 0.937)` | `EditorDesignTokens.swift:43` | 画布对齐吸附辅助线浅色线芯 |
| `--segment-thumb` | `#FFFFFF` | `#3A3A38` | `(1.000, 1.000, 1.000)` / `(0.227, 0.227, 0.220)` | `EditorDesignTokens.swift:55-58` | 分段选择器当前选中凸起滑块底色 |
| `--slider-thumb` | `#FFFFFF` | `#F3F3F1` | `(1.000, 1.000, 1.000)` / `(0.953, 0.953, 0.945)` | `EditorDesignTokens.swift:82-85` | 连续滑杆圆形滑块本体填充色 |
| `--text-primary` | `#1C1C1B` | `#ECECE9` | 同 `platinumAccent` | `EditorDesignTokens.swift:102` | 一级正文、页面标题、激活态控件文案 |
| `--text-secondary` | `#585755` | `#BEBDB9` | `sRGB(0.345, 0.341, 0.332)` / `sRGB(0.745, 0.741, 0.725)` | `EditorDesignTokens.swift:105-108` | 二级参数名、未选中标签、常规工具图标 |
| `--text-tertiary` | `#6F6E6B` | `#A6A5A2` | `sRGB(0.435, 0.431, 0.419)` / `sRGB(0.651, 0.647, 0.635)` | `EditorDesignTokens.swift:109-112` | 三级辅助说明、时间轴刻度字、次要元数据 |
| `--text-popover-secondary` | `#686764` | `#A3A29E` | `(0.408, 0.404, 0.392)` / `(0.639, 0.635, 0.620)` | `EditorDesignTokens.swift:73-76` | 浮动气泡面板内的次级说明文字 |
| `--text-destructive` | `#B4402C` | `#E0705B` | `(0.706, 0.251, 0.173)` / `(0.878, 0.439, 0.357)` | `EditorDesignTokens.swift:113-116` | 编辑器内危险操作与麦克风中断警示字 |

### 2.2 状态洗色、描边、阴影与录制语义色溯源表

所有扁平控件共享同一套基于 `--ink`（`EditorTheme.chrome(opacity)`，暖墨色基底，绝不使用纯黑 `#000` 或纯白 `#FFF` 洗色）的状态透明度阶梯（`EditorDesignTokens.swift:118-121, 134-140`）：

| CSS 变量名 | 浅色值（Light） | 深色值（Dark） | 源码参数原值 | 源码文件与行号证据 | 用途说明 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `--hairline` | `rgba(28, 28, 27, 0.08)` | `rgba(236, 236, 233, 0.08)` | `chrome(0.08)` | `EditorDesignTokens.swift:70, 77, 86-89` | 面板分界线、滑杆底轨（`sliderRail`）、画布外框（`islandOutline`） |
| `--group-surface` | `rgba(28, 28, 27, 0.035)` | `rgba(236, 236, 233, 0.035)` | `chrome(0.035)` | `EditorDesignTokens.swift:71` | 检查器参数分组浅底 |
| `--card-fill` | `rgba(28, 28, 27, 0.04)` | `rgba(236, 236, 233, 0.04)` | `chrome(0.04)` | `EditorDesignTokens.swift:72` | 设置瓷砖（Tile）与作用域提示卡填充 |
| `--control-well` | `rgba(28, 28, 27, 0.05)` | `rgba(236, 236, 233, 0.055)` | `alpha: 0.05` / `0.055` | `EditorDesignTokens.swift:50-53` | 分段控件凹槽底、次级静默按钮背景 |
| `--selection-wash` | `rgba(28, 28, 27, 0.08)` | `rgba(236, 236, 233, 0.10)` | `alpha: 0.08` / `0.10` | `EditorDesignTokens.swift:66-69` | 工具栏激活态图标底色、主轨浅洗色 |
| `--wash-hover` | `rgba(28, 28, 27, 0.07)` | `rgba(236, 236, 233, 0.07)` | `EditorStateWash.hover = 0.07` | `EditorDesignTokens.swift:136-137` | 扁平按钮与导航行悬停态洗色（7%） |
| `--wash-open` | `rgba(28, 28, 27, 0.10)` | `rgba(236, 236, 233, 0.10)` | `EditorStateWash.open = 0.1` | `EditorDesignTokens.swift:138` | 下拉菜单/Popover 展开态触发器洗色（10%） |
| `--wash-pressed` | `rgba(28, 28, 27, 0.12)` | `rgba(236, 236, 233, 0.12)` | `EditorStateWash.pressed = 0.12` | `EditorDesignTokens.swift:139` | 扁平按钮鼠标按下态洗色（12%） |
| `--shadow-contact-color` | `rgba(0, 0, 0, 0.06)` | `rgba(0, 0, 0, 0.50)` | `alpha: 0.06` / `0.5` | `EditorDesignTokens.swift:90-93` | 紧贴表面的微接触阴影色 |
| `--shadow-soft-color` | `rgba(0, 0, 0, 0.10)` | `rgba(0, 0, 0, 0.45)` | `alpha: 0.1` / `0.45` | `EditorDesignTokens.swift:94-97` | 画布外框与弹出菜单柔和投影色 |
| `--shadow-ambient-color` | `rgba(0, 0, 0, 0.06)` | `rgba(0, 0, 0, 0.30)` | `alpha: 0.06` / `0.3` | `EditorDesignTokens.swift:98-101` | 大尺寸浮动面板环境散射阴影色 |
| `--editor-recording` | `#D9473B` | `#D9473B` | `(0.85, 0.28, 0.23)` | `EditorDesignTokens.swift:61` | 编辑器内「新建录制」点缀与删除提示 |
| `--editor-amber` | `#D9943D` | `#D9943D` | `(0.85, 0.58, 0.24)` | `EditorDesignTokens.swift:59` | 编辑器警告与暂停辅助色 |
| `--editor-success` | `#4F8A5C` | `#4F8A5C` | `(0.31, 0.54, 0.36)` | `EditorDesignTokens.swift:60` | 编辑器完成态与成功状态色 |
| `--recorder-take-red` | `#FF453B` | `#FF453B` | `(1.0, 0.27, 0.23, 1)` | `RecorderSurfaceStyle.swift:47-48` | 悬浮录制岛开录/停止实心红键与录制点 |
| `--recorder-amber-ink` | `#8C5714` | `#F2AD47` | `(0.55, 0.34, 0.08)` / `(0.95, 0.68, 0.28)` | `RecorderSurfaceStyle.swift:52-54` | 悬浮录制条暂停态双竖线与底圈色 |
| `--recorder-mint` | `#4DD98C` | `#4DD98C` | `(0.30, 0.85, 0.55, 1)` | `RecorderSurfaceStyle.swift:35-36` | 录制岛麦克风动态光环与实时音量柱 |
| `--recorder-positive-ink` | `#1A7547` | `#4DD98C` | `(0.10, 0.46, 0.28)` / `(0.30, 0.85, 0.55)` | `RecorderSurfaceStyle.swift:37-39` | 录制岛浅/深色表面上的正向状态图标色 |
| `--recorder-edge` | `rgba(0, 0, 0, 0.08)` | `rgba(255, 255, 255, 0.08)` | `black 0.08` / `white 0.08` | `RecorderSurfaceStyle.swift:58-59` | 悬浮录制岛与完成卡四周 `1px` 描边 |
| `--recorder-muted` | `#5C5C5C` | `rgba(255, 255, 255, 0.56)` | `white: 0.36` / `white 1, alpha 0.56` | `RecorderSurfaceStyle.swift:32` | 录制岛省略号、暂停态计时器、滚轮箭头 |
| `--recorder-faint` | `#808080` | `rgba(255, 255, 255, 0.32)` | `white: 0.50` / `white 1, alpha 0.32` | `RecorderSurfaceStyle.swift:33` | 录制岛已关闭的输入源斜杠图标与静音柱 |
| `--recorder-silver` | `rgba(0, 0, 0, 0.06)` | `rgba(255, 255, 255, 0.06)` | `chrome.opacity(0.06)` | `RecorderSurfaceStyle.swift:40` | 录制岛模式滚轮常态浅底 |
| `--recorder-well` | `rgba(0, 0, 0, 0.08)` | `rgba(255, 255, 255, 0.08)` | `chrome.opacity(0.08)` | `RecorderSurfaceStyle.swift:41` | 录制岛模式滚轮悬停底色 |

### 2.3 时间线轨道专属调色板溯源表（`EditorInspectorPalette.swift`）

DogSC 的 `EditorConsole.vivid(fill:lightStroke:ink:lightText:)` 函数（`EditorInspectorPalette.swift:42-58`）为每条效果轨与后期素材轨生成 6 个角色色值：
- `fill`：实心填充色（浅深色共用）。
- `stroke`：轨道图标、曲线与片段边框色（浅色用加深 `lightStroke` 保证对比度，深色直接用 `fill`）。
- `ink`：绘制在 `fill` 实心块之上的深色同色系前景。
- `soft`：时间线片段大面积柔和底色，浅色为 `fill` 叠加 `0.24` 不透明度，深色为 `fill` 叠加 `0.20` 不透明度（`EditorInspectorPalette.swift:51-53`）。
- `softInk`：绘制在 `soft` 片段底色上的文字色，浅色为 `ink`，深色为 `fill` 向纯白混合 `38%`（`c * 0.62 + 255 * 0.38`，确保选中加深底色上仍保持 `>= 5.7:1` 对比度，`EditorInspectorPalette.swift:44-46, 54`）。
- `text`：面板内小字点缀色，浅色为 `lightText`（对比度 `>= 4.5:1`），深色为 `fill`（`EditorInspectorPalette.swift:55`）。

| 轨道名称与阶段 | `fill` | `stroke`（Light / Dark） | `ink` | `soft`（Light 24% / Dark 20%） | `softInk`（Light / Dark 提亮 38%） | `text`（Light / Dark） | 源码行号证据 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **主录屏轨** `Track.primary`（MVP） | `#1C1C1B` / `#ECECE9` | `#1C1C1B` / `#ECECE9` | `#FAFAF9` / `#1B1B1A` | `rgba(28,28,27,0.08)` / `rgba(236,236,233,0.10)` | `#1C1C1B` / `#ECECE9` | `#1C1C1B` / `#ECECE9` | `EditorInspectorPalette.swift:78-86` |
| **主轨音频波形** `waveformInk`（MVP） | `rgba(0,0,0,0.34)`（Light） | `rgba(255,255,255,0.40)`（Dark） | — | — | — | — | `EditorInspectorPalette.swift:126-130` |
| **缩放轨** `Track.zoom` 青柠绿（MVP） | `#99BB81` | `#658D49` / `#99BB81` | `#2B3E1E` | `rgba(153,187,129,0.24)` / `0.20` | `#2B3E1E` / `#C0D5B1` | `#486534` / `#99BB81` | `EditorInspectorPalette.swift:87-88` |
| **屏幕 3D 轨** `Track.screenMotion` 琥珀黄（扩展） | `#BBA881` | `#8D7749` / `#BBA881` | `#3E331E` | `rgba(187,168,129,0.24)` / `0.20` | `#3E331E` / `#D5C9B1` | `#655534` / `#BBA881` | `EditorInspectorPalette.swift:89-90` |
| **摄像运动轨** `Track.cameraMotion` 珊瑚橙（扩展） | `#BB9281` | `#8D5D49` / `#BB9281` | `#3E271E` | `rgba(187,146,129,0.24)` / `0.20` | `#3E271E` / `#D5BBB1` | `#654334` / `#BB9281` | `EditorInspectorPalette.swift:91-92` |
| **叠加/贴图轨** `Track.overlay` 青绿（扩展） | `#81BBB1` | `#498D82` / `#81BBB1` | `#1E3E39` | `rgba(129,187,177,0.24)` / `0.20` | `#1E3E39` / `#B1D5CF` | `#34655D` / `#81BBB1` | `EditorInspectorPalette.swift:93-94, 101` |
| **摄像同步轨** `Track.cameraSync` 玫红（扩展） | `#BB8194` | `#8D4960` / `#BB8194` | `#3E1E29` | `rgba(187,129,148,0.24)` / `0.20` | `#3E1E29` / `#D5B1BD` | `#653444` / `#BB8194` | `EditorInspectorPalette.swift:95-96` |
| **叠加视频轨** `Track.video` 天蓝（扩展） | `#81A3BB` | `#49718D` / `#81A3BB` | `#1E313E` | `rgba(129,163,187,0.24)` / `0.20` | `#1E313E` / `#B1C6D5` | `#345165` / `#81A3BB` | `EditorInspectorPalette.swift:98-99` |
| **动效轨** `Track.animation` 丁香紫（扩展） | `#9981BB` | `#65498D` / `#9981BB` | `#2B1E3E` | `rgba(153,129,187,0.24)` / `0.20` | `#2B1E3E` / `#C0B1D5` | `#483465` / `#9981BB` | `EditorInspectorPalette.swift:102-103` |
| **字幕轨** `Track.subtitle` 石板灰蓝（扩展） | `#9199AC` | `#5C657A` / `#9199AC` | `#252A37` | `rgba(145,153,172,0.24)` / `0.20` | `#252A37` / `#BBC0CC` | `#404859` / `#9199AC` | `EditorInspectorPalette.swift:104-105` |
| **音乐轨** `Track.music` 靛蓝（扩展） | `#8189BB` | `#49528D` / `#8189BB` | `#1E223E` | `rgba(129,137,187,0.24)` / `0.20` | `#1E223E` / `#B1B6D5` | `#343B65` / `#8189BB` | `EditorInspectorPalette.swift:106-107` |
| **音效轨** `Track.soundEffect` 洋红（扩展） | `#BB81AD` | `#8D497C` / `#BB81AD` | `#3E1E36` | `rgba(187,129,173,0.24)` / `0.20` | `#3E1E36` / `#D5B1CC` | `#653459` / `#BB81AD` | `EditorInspectorPalette.swift:108-109` |
| **柔化与突出轨** `Track.region` 暖沙色（扩展） | `#B1A28B` | `#837054` / `#B1A28B` | `#3C3120` | `rgba(177,162,139,0.24)` / `0.20` | `#3C3120` / `#CFC5B7` | `#5F503A` / `#B1A28B` | `EditorInspectorPalette.swift:110-111` |

### 2.4 前端工程标准 CSS 变量文件（`src/styles/tokens.css`）

以下代码块可直接粘贴至 XStudio 前端工程，通过在 `<html data-theme="light|dark">` 上切换属性实现零闪烁主题同步：

```css
/* ==========================================================================
   XStudio Design Tokens — Exact 1:1 Mapping from DogSC DesignSystem
   Sources: EditorDesignTokens.swift, RecorderSurfaceStyle.swift,
            EditorInspectorPalette.swift, AppTypography.swift, AppPageMotion.swift
   ========================================================================== */

:root,
[data-theme="light"] {
  color-scheme: light;

  /* 1. Surfaces (EditorDesignTokens.swift:11-25, RecorderSurfaceStyle.swift:19-24) */
  --bg-deep: #F2F2F0;
  --stage-bg: var(--bg-deep);
  --panel-surface: #FAFAF9;
  --chrome-bar: var(--panel-surface);
  --panel-raised: #FFFFFF;
  --card-elevated: var(--panel-raised);

  /* 2. Brand Accent & Solid Ink Controls (EditorDesignTokens.swift:28-58, 78-85) */
  --accent: #C4633F;
  --selection-tint: var(--accent);
  --on-accent-fill: #FFFFFF;
  --ink: #1C1C1B;
  --on-ink: #FAFAF9;
  --media-accent: #F1F1EF;
  --segment-thumb: #FFFFFF;
  --slider-ink: #1C1C1B;
  --slider-thumb: #FFFFFF;

  /* 3. Typography Hierarchy — NEVER apply extra opacity to secondary/tertiary
        (EditorDesignTokens.swift:73-76, 102-116; docs/design-system.md:11) */
  --text-primary: #1C1C1B;
  --text-secondary: #585755;
  --text-tertiary: #6F6E6B;
  --text-popover-secondary: #686764;
  --text-destructive: #B4402C;

  /* 4. Chrome Washes, Hairlines & State Washes (EditorDesignTokens.swift:50-53, 66-90, 136-140) */
  --chrome-rgb: 28, 28, 27;
  --hairline: rgba(28, 28, 27, 0.08);
  --slider-rail: rgba(28, 28, 27, 0.08);
  --island-outline: rgba(28, 28, 27, 0.08);
  --group-surface: rgba(28, 28, 27, 0.035);
  --card-fill: rgba(28, 28, 27, 0.04);
  --control-well: rgba(28, 28, 27, 0.05);
  --selection-wash: rgba(28, 28, 27, 0.08);
  --wash-hover: rgba(28, 28, 27, 0.07);
  --wash-open: rgba(28, 28, 27, 0.10);
  --wash-pressed: rgba(28, 28, 27, 0.12);

  /* 5. Shadows (EditorDesignTokens.swift:90-101, 261; RecorderSurfaceStyle.swift:45, 100) */
  --shadow-contact-color: rgba(0, 0, 0, 0.06);
  --shadow-soft-color: rgba(0, 0, 0, 0.10);
  --shadow-ambient-color: rgba(0, 0, 0, 0.06);
  --shadow-thumb: 0 0.5px 3px rgba(0, 0, 0, 0.12);
  --shadow-soft: 0 8px 24px var(--shadow-soft-color), 0 1px 2px var(--shadow-contact-color);
  --shadow-island: 0 8px 24px rgba(0, 0, 0, 0.084), 0 1px 3px rgba(0, 0, 0, 0.06);

  /* 6. Semantic & Recorder Island Tokens (EditorDesignTokens.swift:59-61; RecorderSurfaceStyle.swift:32-59) */
  --editor-amber: #D9943D;
  --editor-success: #4F8A5C;
  --editor-recording: #D9473B;
  --recorder-take-red: #FF453B;
  --recorder-amber-ink: #8C5714;
  --recorder-mint: #4DD98C;
  --recorder-positive-ink: #1A7547;
  --recorder-destructive-ink: #C22921;
  --recorder-muted: #5C5C5C;
  --recorder-faint: #808080;
  --recorder-silver: rgba(0, 0, 0, 0.06);
  --recorder-well: rgba(0, 0, 0, 0.08);
  --recorder-selection: rgba(0, 0, 0, 0.075);
  --recorder-line: rgba(0, 0, 0, 0.09);
  --recorder-edge: rgba(0, 0, 0, 0.08);

  /* 7. Timeline Track Palettes (EditorInspectorPalette.swift:76-130) */
  --waveform-ink: rgba(0, 0, 0, 0.34);

  /* MVP: Zoom Track (青柠绿) */
  --track-zoom-fill: #99BB81;
  --track-zoom-stroke: #658D49;
  --track-zoom-ink: #2B3E1E;
  --track-zoom-soft: rgba(153, 187, 129, 0.24);
  --track-zoom-soft-ink: #2B3E1E;
  --track-zoom-text: #486534;

  /* Reserved: Screen 3D Track (琥珀黄) */
  --track-screen3d-fill: #BBA881;
  --track-screen3d-stroke: #8D7749;
  --track-screen3d-ink: #3E331E;
  --track-screen3d-soft: rgba(187, 168, 129, 0.24);
  --track-screen3d-soft-ink: #3E331E;
  --track-screen3d-text: #655534;

  /* Reserved: Camera Motion (珊瑚橙) */
  --track-cam-motion-fill: #BB9281;
  --track-cam-motion-stroke: #8D5D49;
  --track-cam-motion-ink: #3E271E;
  --track-cam-motion-soft: rgba(187, 146, 129, 0.24);
  --track-cam-motion-soft-ink: #3E271E;
  --track-cam-motion-text: #654334;

  /* Reserved: Overlay / Sticker (青绿) */
  --track-overlay-fill: #81BBB1;
  --track-overlay-stroke: #498D82;
  --track-overlay-ink: #1E3E39;
  --track-overlay-soft: rgba(129, 187, 177, 0.24);
  --track-overlay-soft-ink: #1E3E39;
  --track-overlay-text: #34655D;

  /* Reserved: Camera Sync (玫红) */
  --track-cam-sync-fill: #BB8194;
  --track-cam-sync-stroke: #8D4960;
  --track-cam-sync-ink: #3E1E29;
  --track-cam-sync-soft: rgba(187, 129, 148, 0.24);
  --track-cam-sync-soft-ink: #3E1E29;
  --track-cam-sync-text: #653444;

  /* Reserved: Post-production Material Tracks (视频/动效/字幕/音乐/音效/区域) */
  --track-video-fill: #81A3BB;
  --track-video-stroke: #49718D;
  --track-video-soft: rgba(129, 163, 187, 0.24);
  --track-video-soft-ink: #1E313E;

  --track-anim-fill: #9981BB;
  --track-anim-stroke: #65498D;
  --track-anim-soft: rgba(153, 129, 187, 0.24);
  --track-anim-soft-ink: #2B1E3E;

  --track-subtitle-fill: #9199AC;
  --track-subtitle-stroke: #5C657A;
  --track-subtitle-soft: rgba(145, 153, 172, 0.24);
  --track-subtitle-soft-ink: #252A37;

  --track-music-fill: #8189BB;
  --track-music-stroke: #49528D;
  --track-music-soft: rgba(129, 137, 187, 0.24);
  --track-music-soft-ink: #1E223E;

  --track-sfx-fill: #BB81AD;
  --track-sfx-stroke: #8D497C;
  --track-sfx-soft: rgba(187, 129, 173, 0.24);
  --track-sfx-soft-ink: #3E1E36;

  --track-region-fill: #B1A28B;
  --track-region-stroke: #837054;
  --track-region-soft: rgba(177, 162, 139, 0.24);
  --track-region-soft-ink: #3C3120;
}

[data-theme="dark"] {
  color-scheme: dark;

  /* 1. Surfaces */
  --bg-deep: #1B1B1A;
  --panel-surface: #232322;
  --panel-raised: #2D2D2B;

  /* 2. Brand Accent & Solid Ink Controls */
  --accent: #DA7A52;
  --on-accent-fill: #1B1B1A;
  --ink: #ECECE9;
  --on-ink: #1B1B1A;
  --media-accent: #F1F1EF;
  --segment-thumb: #3A3A38;
  --slider-ink: #ECECE9;
  --slider-thumb: #F3F3F1;

  /* 3. Typography Hierarchy */
  --text-primary: #ECECE9;
  --text-secondary: #BEBDB9;
  --text-tertiary: #A6A5A2;
  --text-popover-secondary: #A3A29E;
  --text-destructive: #E0705B;

  /* 4. Chrome Washes, Hairlines & State Washes */
  --chrome-rgb: 236, 236, 233;
  --hairline: rgba(236, 236, 233, 0.08);
  --slider-rail: rgba(236, 236, 233, 0.08);
  --island-outline: rgba(236, 236, 233, 0.08);
  --group-surface: rgba(236, 236, 233, 0.035);
  --card-fill: rgba(236, 236, 233, 0.04);
  --control-well: rgba(236, 236, 233, 0.055);
  --selection-wash: rgba(236, 236, 233, 0.10);
  --wash-hover: rgba(236, 236, 233, 0.07);
  --wash-open: rgba(236, 236, 233, 0.10);
  --wash-pressed: rgba(236, 236, 233, 0.12);

  /* 5. Shadows */
  --shadow-contact-color: rgba(0, 0, 0, 0.50);
  --shadow-soft-color: rgba(0, 0, 0, 0.45);
  --shadow-ambient-color: rgba(0, 0, 0, 0.30);
  --shadow-thumb: 0 0.5px 3px rgba(0, 0, 0, 0.28);
  --shadow-soft: 0 12px 32px var(--shadow-soft-color), 0 1px 2px var(--shadow-contact-color);
  --shadow-island: 0 8px 24px rgba(0, 0, 0, 0.24), 0 1px 3px rgba(0, 0, 0, 0.50);

  /* 6. Semantic & Recorder Island Tokens */
  --recorder-amber-ink: #F2AD47;
  --recorder-positive-ink: #4DD98C;
  --recorder-destructive-ink: #FF453B;
  --recorder-muted: rgba(255, 255, 255, 0.56);
  --recorder-faint: rgba(255, 255, 255, 0.32);
  --recorder-silver: rgba(255, 255, 255, 0.06);
  --recorder-well: rgba(255, 255, 255, 0.08);
  --recorder-selection: rgba(255, 255, 255, 0.14);
  --recorder-line: rgba(255, 255, 255, 0.09);
  --recorder-edge: rgba(255, 255, 255, 0.08);

  /* 7. Timeline Track Palettes */
  --waveform-ink: rgba(255, 255, 255, 0.40);

  --track-zoom-stroke: #99BB81;
  --track-zoom-soft: rgba(153, 187, 129, 0.20);
  --track-zoom-soft-ink: #C0D5B1;
  --track-zoom-text: #99BB81;

  --track-screen3d-stroke: #BBA881;
  --track-screen3d-soft: rgba(187, 168, 129, 0.20);
  --track-screen3d-soft-ink: #D5C9B1;
  --track-screen3d-text: #BBA881;

  --track-cam-motion-stroke: #BB9281;
  --track-cam-motion-soft: rgba(187, 146, 129, 0.20);
  --track-cam-motion-soft-ink: #D5BBB1;
  --track-cam-motion-text: #BB9281;

  --track-overlay-stroke: #81BBB1;
  --track-overlay-soft: rgba(129, 187, 177, 0.20);
  --track-overlay-soft-ink: #B1D5CF;
  --track-overlay-text: #81BBB1;

  --track-cam-sync-stroke: #BB8194;
  --track-cam-sync-soft: rgba(187, 129, 148, 0.20);
  --track-cam-sync-soft-ink: #D5B1BD;
  --track-cam-sync-text: #BB8194;

  --track-video-stroke: #81A3BB;
  --track-video-soft: rgba(129, 163, 187, 0.20);
  --track-video-soft-ink: #B1C6D5;

  --track-anim-stroke: #9981BB;
  --track-anim-soft: rgba(153, 129, 187, 0.20);
  --track-anim-soft-ink: #C0B1D5;

  --track-subtitle-stroke: #9199AC;
  --track-subtitle-soft: rgba(145, 153, 172, 0.20);
  --track-subtitle-soft-ink: #BBC0CC;

  --track-music-stroke: #8189BB;
  --track-music-soft: rgba(129, 137, 187, 0.20);
  --track-music-soft-ink: #B1B6D5;

  --track-sfx-stroke: #BB81AD;
  --track-sfx-soft: rgba(187, 129, 173, 0.20);
  --track-sfx-soft-ink: #D5B1CC;

  --track-region-stroke: #B1A28B;
  --track-region-soft: rgba(177, 162, 139, 0.20);
  --track-region-soft-ink: #CFC5B7;
}
```

---

## 3. 字体与排版规范

### 3.1 `Alibaba PuHuiTi 3.0` 三字重本地打包策略

DogSC 全界面仅注册并使用单一无衬线家族 `Alibaba PuHuiTi 3.0` 的三个固定字重，缺失时回退至系统界面字体，且界面字体绝不污染用户导出成片中的创作字幕字体（`AppTypography.swift:5-33`、`EditorDesignTokens.swift:132-133`）：

- **55-Regular**（映射 CSS `font-weight: 400`）：对应源码 `AlibabaPuHuiTi-3-55-Regular.otf`（`AppTypography.swift:12-13, 30`）。
- **65-Medium**（映射 CSS `font-weight: 500`）：对应源码 `AlibabaPuHuiTi-3-65-Medium.otf`（`AppTypography.swift:12-13, 29`）。
- **75-SemiBold**（映射 CSS `font-weight: 600` 至 `900`）：源码中 `.semibold`、`.bold`、`.heavy`、`.black` 全部收敛至 `75_SemiBold`，禁止浏览器合成伪粗体（`AppTypography.swift:28`）。

在 XStudio 前端工程中，须将上述三个字体转换为 `.woff2` 随 Tauri 静态资源本地打包（置于 `public/fonts/`），禁止从公网 CDN 异步加载，并在全局样式声明 `font-synthesis: none;`：

```css
@font-face {
  font-family: "Alibaba PuHuiTi 3.0";
  src: url("/fonts/AlibabaPuHuiTi-3-55-Regular.woff2") format("woff2");
  font-weight: 400;
  font-style: normal;
  font-display: block;
}
@font-face {
  font-family: "Alibaba PuHuiTi 3.0";
  src: url("/fonts/AlibabaPuHuiTi-3-65-Medium.woff2") format("woff2");
  font-weight: 500;
  font-style: normal;
  font-display: block;
}
@font-face {
  font-family: "Alibaba PuHuiTi 3.0";
  src: url("/fonts/AlibabaPuHuiTi-3-75-SemiBold.woff2") format("woff2");
  font-weight: 600 900;
  font-style: normal;
  font-display: block;
}
```

### 3.2 Windows 回退字体栈与等宽时码规则

1. **界面主字体栈（`--font-ui`）**：在 Windows 10/11 WebView2 下采用 `"Alibaba PuHuiTi 3.0", "Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI", sans-serif`（`AppTypography.swift:22-25`）。
2. **时码与标尺等宽字体栈（`--font-mono`）**：源码规定当 `design == .monospaced` 时跳过普惠体，直接使用系统原生等宽字体度量（`AppTypography.swift:6-7, 23-24`）。Windows 端映射为 `"Cascadia Mono", "Consolas", ui-monospace, monospace`（`prototype/index.html:70`）。
3. **动态数值等宽数字（`.tabular-nums`）**：录制计时器、时间线播放头时码、百分比、滑杆读数框、区域框选像素尺寸等一切连续变化的数值，必须强制声明 `font-variant-numeric: tabular-nums;`，防止数字跳动时引发相邻布局水平抖动（`docs/design-system.md:12`、`EditorDesignTokens.swift:143, 150`、`RecorderViews.swift:234`）。

### 3.3 紧凑字阶规范表

高密度桌面剪辑工具依靠紧凑字阶（10px 至 20px）区分层级，避免给所有标签赋予标题字重（`docs/design-system.md:12`、`EditorDesignTokens.swift:132-133, 142-155`、`AppTypography.swift:49-62`）：

| 字阶令牌 | 字号 (`px`) | 字重 (`weight`) | 行高建议 | 数字特性 | 源码定义与行号证据 | 典型应用场景 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `display` | `20px` | `600` (75-SemiBold) | `26px` | 默认 | `EditorDesignTokens.swift:146` | 引导页大标题、独立空状态主标题 |
| `stackHeader` | `18px` | `600` (75-SemiBold) | `24px` | 默认 | `EditorInspectorView.swift:465` | 右侧钻取式检查器栈顶当前页主标题 |
| `pageTitle` | `15px` | `600` (75-SemiBold) | `20px` | 默认 / 时码等宽 | `docs/design-system.md:12`<br>`EditorDesignTokens.swift:147`<br>`RecorderViews.swift:234` | 弹窗标题、录制完成卡项目标题、录制中实时计时数字 |
| `sectionTitle` / `body` | `13px` | `600` 分组标题<br>`500` 胶囊按钮<br>`400` 常规正文 | `18px` | 默认 | `docs/design-system.md:12`<br>`EditorDesignTokens.swift:148`<br>`AppTypography.swift:56`<br>`RecorderSurfaceStyle.swift:132` | 检查器分组标题、顶栏项目名、录制岛模式文案、导出按钮文案 |
| `controlLabel` / `controlValue` | `12px` | `400` 参数名<br>`500` 参数值 | `16px` | `controlValue` 强制 `tabular-nums` | `docs/design-system.md:12`<br>`EditorDesignTokens.swift:149-150`<br>`AppTypography.swift:57` | 检查器表单参数标签、滑杆右侧可编辑数值框、下拉菜单项、画布浮显胶囊 |
| `caption` / `helper` / `eyebrow` | `11px` | `400` `helper`<br>`500` `caption`/`eyebrow` | `15px` | 动态值启用 `tabular-nums` | `docs/design-system.md:12`<br>`EditorDesignTokens.swift:151-154`<br>`AppTypography.swift:58` | 辅助说明文本、快捷键 `<kbd>` 标签、舞台左上角状态 HUD、分组眉题 |
| `micro` / `caption2` | `10px` | `500` / `600` | `13px` | `tabular-nums` | `EditorDesignTokens.swift:142`<br>`AppTypography.swift:59`<br>`EditorTimelineSubcomponents.swift:43` | 时间线标尺刻度数字、轨道角标计数、录制键旁快捷键微字（`10.5px`） |

---

## 4. 几何尺寸、间距与圆角规范

### 4.1 面板与控件间距令牌（`EditorInterfaceSpacing`）

所有常驻面板与设置卡片遵守四级标准间距（`docs/design-system.md:13`、`EditorDesignTokens.swift:157-163`）：

| CSS 变量名 | 像素值 | DogSC 令牌名 | 源码文件与行号证据 | 几何约束说明 |
| :--- | :--- | :--- | :--- | :--- |
| `--space-inspector-inset` | `16px` | `EditorInterfaceSpacing.inspectorInset` | `EditorDesignTokens.swift:158` | 检查器面板左右内边距、弹窗主体内边距（紧凑窗口下外边距可压缩至 `10px`，见 `EditorWorkspaceLayout.swift:31`） |
| `--space-section-gap` | `16px` | `EditorInterfaceSpacing.sectionGap` | `EditorDesignTokens.swift:159` | 检查器相邻功能分组之间的垂直间距 |
| `--space-tile-inset` | `12px` | `EditorInterfaceSpacing.tileInset` | `EditorDesignTokens.swift:162` | 设置瓷砖（Tile）、作用域卡片与浮动通知卡（`EditorTransientNotice.swift:42`）内部四周内边距 |
| `--space-control-gap` | `8px` | `EditorInterfaceSpacing.controlGap` | `EditorDesignTokens.swift:160` | 同一分组内相邻表单行、按钮组或色块网格（`swatch-grid`）之间的间距 |

### 4.2 圆角嵌套体系（`EditorInterfaceRadius` & `RecorderStyle`）

圆角大小由组件的**容器嵌套层级**决定，内部子控件圆角必须小于外层容器圆角，唯独脱离主工作台独立悬浮于桌面上的窗口表面使用最大圆角 `14px`（`docs/design-system.md:13`、`EditorDesignTokens.swift:165-177`、`RecorderSurfaceStyle.swift:60-63`）：

| CSS 变量名 | 像素值 | DogSC 令牌名 | 源码文件与行号证据 | 适用组件层级 |
| :--- | :--- | :--- | :--- | :--- |
| `--radius-mark` | `4px` | `EditorInterfaceRadius.mark` | `EditorDesignTokens.swift:168` | 最小视觉标记：时间线标记针胶囊、快捷键 `<kbd>` 标签 |
| `--radius-control` | `6px` | `EditorInterfaceRadius.compact` / `control` | `EditorDesignTokens.swift:169-170` | 常规扁平按钮、工具栏图标按钮、分段控件内部滑块、检查器顶部作用域徽章 |
| `--radius-row` | `8px` | `EditorInterfaceRadius.row` | `EditorDesignTokens.swift:172`<br>`EditorChromeComponents.swift:132` | 整行点击导航项（`EditorSettingsOverviewRowView`）、导出主按钮、`EditorScrubField` 数值框、完成卡预览图 |
| `--radius-card` | `10px` | `group` / `card` / `floating` / `tile` / `RecorderStyle.controlRadius` | `EditorDesignTokens.swift:171, 173-176`<br>`RecorderSurfaceStyle.swift:63`<br>`EditorCanvasOverlayQuickControls.swift:18` | 检查器设置瓷砖组、下拉菜单、画布悬浮快捷条（`EditorFloatBar`）、录制岛内部 `44×44` 按钮与 `40px` 模式滚轮 |
| `--radius-island` | `14px` | `RecorderStyle.islandRadius` / `cardRadius` | `RecorderSurfaceStyle.swift:61-62`<br>`RecordingCompletionWindow.swift:13` | 独立桌面悬浮表面：待机录制岛、录制中控制条、录制完成卡 |

> **WebView2 渲染注记**：DogSC 原生使用 `RoundedRectangle(cornerRadius:style: .continuous)`（平滑超椭圆曲率）。在 Chromium / WebView2 中使用标准 CSS `border-radius` 即可，禁止混用未按内外间距递减的随意圆角值（例如外层 `14px` 录制岛内嵌 `4px` `padding` 时，内部 `44px` 控件使用 `10px` 圆角恰好实现同心圆弧：`14px - 4px = 10px`）。

### 4.3 控件标准高度序列（`EditorInterfaceHeight` & 录制/工作台高度）

| CSS 变量名 | 像素值 | DogSC 令牌或组件度量 | 源码文件与行号证据 | 适用控件 |
| :--- | :--- | :--- | :--- | :--- |
| `--h-inline` | `24px` | `EditorInterfaceHeight.inline` | `EditorDesignTokens.swift:180` | 行内紧凑数值框（`EditorNumericStepControl` 只读胶囊，`EditorControls.swift:789`）、时间线缩放彩条（`zoomBarHeight: 24px`） |
| `--h-compact` | `28px` | `EditorInterfaceHeight.compact` / `selection` | `EditorDesignTokens.swift:181-182`<br>`EditorChromeComponents.swift:102, 153` | 顶栏与时间线工具栏 `28×28` 图标按钮、分段选择器子项、`EditorSlider` 交互热区高（滑轨高 `3px`，圆滑块 `14×14px`） |
| `--h-toolbar` | `32px` | `EditorInterfaceHeight.toolbar` | `EditorDesignTokens.swift:183`<br>`EditorChromeComponents.swift:129` | 顶栏「导出」主胶囊按钮、时间线分段控件外槽（`28px + 2px*2`） |
| `--h-wheel` | `40px` | 录制岛模式滚轮高度 | `RecorderSetupSurface.swift:80` | 悬浮录制岛左侧录制源滚轮（内部裁剪视口高 `34px`，左右内边距 `10px`） |
| `--h-island-ctrl` | `44px` | 录制岛按钮 / 顶栏 / 监视器控制行 | `RecorderSetupSurface.swift:25-39, 102`<br>`RecorderSurfaceStyle.swift:135`<br>`EditorChromeComponents.swift:163, 169` | 录制岛图标按钮（`44×44px`）、`RecorderPillButtonStyle` 胶囊按钮、编辑器顶部标题栏高（`44px`）、画布下方播放传输行高（`44px`） |
| `--h-recording-bar` | `48px` | `RecordingBar` 录制态高度 | `RecorderViews.swift:193` | 正在录制/暂停态的紧凑悬浮控制条高度（内部操作按钮 `36×36px`，停止键底板 `36×36px`） |
| `--h-setup-island` | `56px` | `RecorderSetupSurface` 待机岛高度 | `RecorderSetupSurface.swift:49` | 待机准备态悬浮录制岛主体高度（左右水平内边距 `8px`，开录红键底板 `38×38px` 居中于 `44×44px` 热区） |

---

## 5. 窗口形态与工作台布局规范（Windows 适配）

XStudio 在 Windows 端拆分为三个职责独立的 Tauri WebView2 窗口，杜绝单窗口模式下因桌面透明区域遮挡引发的鼠标穿透失效问题。

### 5.1 窗口 1：无边框透明置顶悬浮录制岛（Recorder Island Window）

#### 5.1.1 Windows 原生窗口属性与阴影防裁切留白
- **Tauri 窗口配置**：`decorations: false`、`transparent: true`、`alwaysOnTop: true`、`resizable: false`、`skipTaskbar: false`。窗口创建后必须由 Rust 后端调用 Win32 `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`，确保悬浮岛与弹出配置面板绝不被录入成片画面。
- **WebView2 阴影与弹簧留白**：DogSC 的 `RecorderIslandLayout.morph` 明确指出原生透明窗口仅提供绘制画布，绝不裁切胶囊本体的弹簧过冲与投影扩散半径（`RecorderIslandLayout.swift:3-31`、`RecorderSurfaceStyle.swift:100`）。因此 Tauri 透明窗口尺寸须在录制岛可见胶囊外围预留安全透明边距（左右各 `36px`，顶部 `28px`，底部 `44px`；当上方展开 `300px` 宽的 Popover 时动态扩展窗口高度，或使用独立子透明窗口承载 Popover），彻底杜绝 WebView2 透明窗口边缘截断高斯阴影黑边，WebView `html, body` 背景强制设为 `transparent`。

#### 5.1.2 表面质感（`RecorderSurfaceShape`）
- **背景与圆角**：背景色 `var(--panel-raised)`，圆角 `14px`（`RecorderSurfaceStyle.swift:61, 98-99`）。
- **边缘微光描边**：四周叠加 `1px` 内描边 `border: 1px solid var(--recorder-edge);`（浅色 `rgba(0,0,0,0.08)`，深色 `rgba(255,255,255,0.08)`，禁止响应指针事件，`RecorderSurfaceStyle.swift:58-59, 102-106`）。
- **独立投影**：统一采用 `var(--shadow-island)`，浅色模式下为 `box-shadow: 0 8px 24px rgba(0, 0, 0, 0.084), 0 1px 3px rgba(0, 0, 0, 0.06);`，深色模式下为 `box-shadow: 0 8px 24px rgba(0, 0, 0, 0.24), 0 1px 3px rgba(0, 0, 0, 0.50);`（对应 `RecorderStyle.lift.opacity(0.6), radius: 20, y: 8`，`RecorderSurfaceStyle.swift:45, 100`）。

#### 5.1.3 待机态录制岛布局（高 `56px`，`RecorderSetupSurface.swift:19-109`）
从左至右水平排列（外层 `height: 56px; padding: 0 8px; display: inline-flex; align-items: center;`）：
1. **打开项目入口（Windows 快捷补充）**：`44×44px` 扁平图标按钮（圆角 `10px`），用于未录屏时直接打开本地工程进入编辑器（工程文件夹后缀为 `.xstudio`，文件夹内的工程清单主文件为 `project.xsc`，Windows 原生文件打开对话框按 `*.xsc` 过滤并选择 `project.xsc` 单文件，`prototype/index.html:663-666`）。
2. **录制模式滚轮（Mode Wheel）**：高 `40px`，水平内边距 `10px`，圆角 `10px`，常态背景 `var(--recorder-silver)`，悬停背景 `var(--recorder-well)`（`RecorderSetupSurface.swift:60-89`）。左侧为 `18×18px` 线性图标与 `13px` `600` 字重模式名称（「显示器」「窗口」「区域」），包裹在 `34px` 高的 `overflow: hidden` 视口中；右侧为上下双箭头（各 `10px`，悬停时 Y 轴缩放至 `1.12`）。支持点击步进、鼠标滚轮滚动（累计阈值 `26px` 触发一次切换，`RecorderSetupSurface.swift:184-191`）与上下方向键切换。
3. **输入源开关组**（左间距 `6px`，无额外背景圆盘，完全靠实心/斜杠字形与墨色/淡灰区分开关态，`RecorderSetupSurface.swift:24-36, 206-222`）：
   - **麦克风按钮（`44×44px`）**：开启时围绕 `16px` 麦克风图标绘制直径 `30px`、`1.5px` 线宽的薄荷绿动态圆环（`stroke: var(--recorder-mint)`），随实时输入电平 `level ∈ [0, 1]` 执行缩放 `scale(0.78 + 0.34 * level)` 与透明度 `min(1, level * 4)`（`RecorderSetupSurface.swift:226-244`）；点击弹出麦克风设备选择与增益面板。
   - **系统声音按钮（`44×44px`）**：`16px` 扬声器图标（WASAPI Loopback），开启为 `var(--text-primary)`，关闭为斜杠图标且颜色降为 `var(--recorder-faint)`（`RecorderSetupSurface.swift:31-33, 217`）。（MVP 阶段不设摄像头采集时省略摄像头槽位；后续扩展摄像头时插入麦克风与系统音之间，保持 `44×44px`）。
4. **更多配置按钮（`44×44px`）**：`15px` `600` 字重水平三点省略号，颜色 `var(--recorder-muted)`，点击展开宽 `300px` 的配置气泡（帧率 30/60fps、开录 3 秒倒计时开关（XStudio 首版默认开启，倒计时期间可按 `Esc` 取消）、保存目录与全局快捷键，`RecorderSetupSurface.swift:38-43`）。
5. **开录触发键（`44×44px` 热区，左间距 `4px`）**：内部居中绘制 `38×38px` 实心红底板（`background: var(--recorder-take-red)`，圆角 `10px`，叠加 `1px` `rgba(0,0,0,0.08)` 内描边，悬停提亮 `filter: brightness(1.035)`），正中为直径 `12px` 的纯白实心圆（`RecorderSetupSurface.swift:99-109`、`RecorderViews.swift:416-438`）。
6. **右侧拖拽握把（Drag Grip）**：位于胶囊最右侧边缘的窄拖拽区，按下调用 Tauri `getCurrentWindow().startDragging()` 移动悬浮岛（`RecorderSetupSurface.swift:46`）。

#### 5.1.4 录制中控制条布局（高 `48px`，`RecorderViews.swift:181-322`）
开录后胶囊通过弹簧形变收缩为 `48px` 高，左内边距 `16px`，右内边距 `6px`：
1. **状态指示与计时区**（间距 `9px`，右内边距 `12px`，`RecorderViews.swift:228-253`）：
   - **状态指示器（`18×18px`）**：底圈为 `13%` 透明度同色圆。录制态正中为 `8×8px` 圆角 `4px` 红色实心块，且在开录与继续瞬间向外扩散一次单拍脉冲环（缩放 `0.5 -> 1.32`，时长 `420ms ease-out`，落地后保持静止，不作无限闪烁以免干扰视线，`RecorderViews.swift:440-491`）；暂停态切换为 `var(--recorder-amber-ink)` 琥珀色双竖线（两根 `2.5×9px` 胶囊，间距 `2px`，`RecorderViews.swift:462-467`）。
   - **等宽计时器**：`15px` `600` 字重，`tabular-nums`，最小宽 `46px`，录制态颜色 `var(--text-primary)`，暂停态降为 `var(--recorder-muted)`，1 小时内格式 `MM:SS`，满 1 小时切换 `H:MM:SS`（`RecorderViews.swift:233-239, 362-369`）。
   - **实时四柱电平条（`RecorderLevelBars`）**：当麦克风开启且未暂停时显示，高 `14px`，由 4 根宽 `2.5px`、间距 `2px` 的圆头竖柱组成，各柱响应权重依次为 `[0.62, 1.0, 0.8, 0.5]`，柱高 `3 + 11 * min(1, level * 1.6 * weight)`，`level > 0.02` 时填充 `var(--recorder-mint)`，静音时填充 `var(--recorder-faint)`（`RecorderSetupSurface.swift:249-269`）。
2. **录制动作按钮组**（录制中控制条固定由状态计时区与以下三项动作按钮组成，总计四项核心控件；每个按钮热区 `36×36px`，圆角 `10px`，图标 `13px`，`RecorderViews.swift:270-322`）：
   - **暂停 / 继续按钮**：双竖线暂停 / 三角继续图标（`RecorderViews.swift:290-293`）。
   - **添加录制标记（实时打点）按钮**：书签图标，快捷键 `Ctrl+Alt+M`；当标记数 `> 0` 时在右上角偏移 `(-3px, 7px)` 处显示 `9px` `700` 字重等宽数字计数（`RecorderViews.swift:272-288`）。
   - **停止录制键（`36×36px`，左间距 `6px`）**：`36×36px` 实心红底板（圆角 `10px`），正中为 `12×12px` 圆角 `2.5px` 的纯白圆角方块（快捷键 `Ctrl+Alt+R`，`RecorderViews.swift:301-309, 420-429`）。

#### 5.1.5 录制完成卡（`RecordingCompletionWindow.swift:9-16, 355-438`）
停止录制后于屏幕右下角（距工作区右边缘与下边缘各 `28px`，`RecordingCompletionWindow.swift:199`）滑入独立悬浮完成卡：
- **卡片构图与摘要**：总宽 `320px`，四周内边距 `8px`，圆角 `14px`，背景 `var(--panel-raised)`，描边 `1px solid var(--hairline)`。顶部为 `304×171px`（16:9）圆角 `8px` 的首帧缩略图；中部显示 `15px` `600` 项目名称与 `13px` `tabular-nums` 等宽录制摘要（依次展示本次录制的**时长、帧率、音频源状态与轨迹打点统计**）。
- **底部双主次分流按钮**：底部并排两个高 `36px`、圆角 `8px`、间距 `8px` 的按钮，左侧次按钮「**仅保存原片**」采用 `var(--control-well)` 底色与 `var(--text-primary)` 文字，右侧主按钮「**进入编辑器自动运镜**」采用 `var(--accent)` 暖陶橙实心底色与纯白文字（表面几何与按钮样式源自 `RecordingCompletionWindow.swift:357-438, 533-548`）。

---

### 5.2 窗口 2：全屏透明区域框选与窗口高亮层（`region-selector` 单屏覆盖窗口）

`region-selector` 为单个无边框透明覆盖窗口（`decorations: false`、`transparent: true`、`alwaysOnTop: true`），每次仅绑定并铺满当前选定显示器或鼠标指针所在的**单个物理显示器边界**，严禁创建跨多屏拼接的超大透明窗口，从而避免跨屏异构 DPI 缩放引发坐标畸变。窗口创建后同样设置 `WDA_EXCLUDEFROMCAPTURE`，开录入口统一收敛至悬浮录制岛红色录制键与全局热键 `Ctrl+Alt+R`；录制锁定后该覆盖窗口立即切换为鼠标穿透模式（`SetWindowLongPtr` 添加 `WS_EX_TRANSPARENT | WS_EX_LAYERED`，对应 `CaptureAreaSelection.swift:118` 与 `CaptureWindowSelection.swift:636`）。

#### 5.2.1 `CaptureViewfinder` 四角取景框几何规范（`RecorderSurfaceStyle.swift:180-207`）
在窗口选择悬停/锁定态与显示器预览态下，围绕目标边界内缩 `inset` 绘制四个开放式相机取景圆角折线（SVG `<path>` 或 Canvas 2D `arcTo`），按 `Esc` 可退出目标选择：
- **几何参数**：默认角圆弧半径 `radius = 16px`，单臂延展长度 `arm`（随目标尺寸匹配，常规 `24px~32px`），内缩 `inset` 支持过渡动画使取景框向目标收拢（`RecorderSurfaceStyle.swift:181-188`）。
- **单角路径构造**：以左上角 `(minX, minY)` 为例，起点 `(minX, minY + arm)`，经切点 `(minX, minY)` 向终点 `(minX + arm, minY)` 绘制半径 `16px` 的 `90°` 圆弧并连线至终点；右上、右下、左下按象限符号对称绘制（`RecorderSurfaceStyle.swift:193-205`）。

#### 5.2.2 区域框选遮罩、八手柄与尺寸 HUD（`CaptureAreaSelection.swift:1110-1190`）
1. **遮罩挖空与双层描边**：准备态全屏遮罩填充 `rgba(0, 0, 0, 0.25)`，选区内部完全透明挖空（`clearRect`）。选区边缘向内偏移 `1.5px` 绘制 `3px` 宽的暖陶橙外框（`rgba(196, 99, 63, 0.96)` / 深色 `rgba(218, 122, 82, 0.96)`），再向内偏移 `2px` 绘制 `1px` 宽的 `rgba(255, 255, 255, 0.44)` 内衬高光框（`CaptureAreaSelection.swift:1116-1131`）。**最小合法选区尺寸强制为 `160 × 120` 物理像素**（对齐 GPU 硬件视频编码器最小分辨率下限，按 `Esc` 可取消框选）。
2. **八方向缩放手柄**：四角与四边中点共 8 个圆形手柄（指针捕获半径 `16px`），外圆直径 `16px` 填充暖陶橙（`alpha: 0.98`），内芯直径 `10px` 填充纯白 `#FFFFFF`（`CaptureAreaSelection.swift:1026-1031, 1133-1149`）。
3. **选区中央物理像素尺寸 HUD**：在选区几何中心绘制高 `32px`、左右内边距 `14px`、圆角 `9px`、背景 `rgba(0, 0, 0, 0.78)` 的胶囊徽章，内部以 `12.5px` `600` 字重等宽纯白数字实时显示物理录制像素 `宽 × 高`（逻辑宽高乘以当前显示器 `devicePixelRatio`，`CaptureAreaSelection.swift:1151-1174`）。
4. **录制中穿透引导框**：通过悬浮录制岛红键或 `Ctrl+Alt+R` 开录后，隐藏八方向缩放手柄与尺寸 HUD，遮罩加深至 `rgba(0, 0, 0, 0.42)`（选区外压暗提示边界，本身排除在 WGC 采集之外），选区边缘绘制 `3px` 暖陶橙实线叠合 `1px` `rgba(255, 255, 255, 0.82)` 的 `[7px, 7px]` 白色虚线（`CaptureAreaSelection.swift:239-251, 1177-1190`）。

---

### 5.3 窗口 3：主编辑器工作台（Editor Studio Window）

主编辑器采用停靠式四区工作台结构（`EditorView.swift:130-204`、`prototype/index.html:710-847`），所有相邻面板仅以 `1px` `var(--hairline)` 分隔，窗口最小逻辑尺寸约束为 **`minWidth: 840px, minHeight: 600px`**（`EditorWorkspaceLayout.swift:9`）。

#### 5.3.1 四大分区精确几何分配

1. **顶部工具栏（Top Chrome Bar）**：
   - 固定高度 **`44px`**（`EditorChromeMetrics.titleBarHeight = 44`，`EditorChromeComponents.swift:162-164`），背景 `var(--panel-surface)`，底部分割线 `1px solid var(--hairline)`，水平内边距 `14px`。
   - **左侧区**：侧栏折叠切换钮（`28×28px`）、项目标题按钮（`13px` `600`，对应 `.xstudio` 工程文件夹内的 `project.xsc` 工程名；容器强制声明 `flex: 0 1 auto; max-width: 240px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;`，窗口逻辑宽 `< 1120px` 时进一步收敛为 `max-width: 140px`，防止长项目名挤压右侧主按钮）、新建录制快捷钮、竖向分割短线（`1×16px`）、撤销（`Ctrl+Z`）与重做（`Ctrl+Y` / `Ctrl+Shift+Z`）图标按钮（`28×28px`）。
   - **右侧区**：场景预设下拉钮（高 `28px`）、明暗主题切换钮（`28×28px`）、快捷键速查钮（`28×28px`，`Ctrl+/`）、全局唯一的暖陶橙实心「导出」胶囊主按钮（高 `32px`，水平内边距 `16px`，圆角 `8px`，`13px` `600`，快捷键 `Ctrl+E`，`EditorChromeComponents.swift:116-143`）。

2. **左侧可折叠辅助栏（Collapsible Left Panel）**：
   - 展开默认宽度 **`224px`**（Windows MVP 紧凑设定，承载「片段」「标记点」列表，`prototype/index.html:145-149`；后续完整媒体库扩展态可拖拽上限为 `280px`，`EditorView.swift:88`），背景 `var(--panel-surface)`，右侧 `1px solid var(--hairline)`。
   - 支持通过顶栏左侧折叠按钮一键收起为 `0px`（`EditorView.swift:148-165`、`prototype/index.html:149`），将水平空间全部让渡给中央画布。

3. **中央自适应画布舞台与播放传输栏（Stage & Monitor Bar）**：
   - 背景 `var(--bg-deep)`，舞台四周留白内边距在常规大屏下为 **`28px`**，在紧凑窗口下线性压缩至 **`16px`**（`EditorView+ToolbarAndStage.swift:7`）。
   - **自适应画布**：在可用宽高（扣除四周内边距及底部播放栏 `44 + 15 + 12 = 71px`）内，严格按四档固定目标画幅比例（**`16:9`、`9:16`、`1:1`、`4:3`**）等比居中缩放，外覆 `1px solid var(--island-outline)` 微描边与 `var(--shadow-soft)` 投影（`EditorView+ToolbarAndStage.swift:75-78, 111-115`）。
   - **监视器底部播放栏**（`EditorCanvasBarMetrics`，`EditorChromeComponents.swift:166-205`）：
     - 上方为 **`15px` 点击热区高**（视觉轨道厚 `3px`~`4px`）的全片快速定位进度条，画布与进度条、进度条与按钮行之间间距均为 `6px`。
     - 下方为 **`44px` 高**的三段式传输控制行：左区放置画布比例切换器、3D 透视与「+ 缩放」快捷按钮（高 `30px`，圆角 `8px`；当中央舞台区净宽 `< 580px` 时，「3D 透视」「+ 缩放」自动隐藏文字退化为 `30×30px` 纯图标按钮）；中区放置上一标记、**`34×34px` 石墨墨色实心圆形播放/暂停钮**（`background: var(--ink); color: var(--on-ink)`，快捷键 `Space`）、下一标记；右区放置等宽时码 `当前时间 / 总时长` 与「流畅 / 原画」两档预览画质分段开关（高 `28px`，`EditorPreviewQualityToggle`，`EditorChromeComponents.swift:201-220`）。

4. **右侧钻取式检查器（Drill-down Inspector，默认宽 `286px`）**：
   - **宽度适配**：DogSC 在大尺寸 Retina 屏上的可调宽度为 `320px~480px`（默认 `360px`，`EditorChromeComponents.swift:77-80`）；在 Windows 端为保证 1080p 高分屏缩放下的画布可用面积，XStudio 将检查器默认初始宽度收敛为 **`286px`**（窗口逻辑宽 `>= 1120px` 时允许用户拖拽左边缘在 `280px~380px` 间调整，双击分栏线恢复 `286px`；当窗口逻辑宽 `< 1120px` 时锁定固定宽度 `286px` 不可拖宽，`prototype/index.html:235-238`）。
   - **严格两级钻取式导航架构**（`EditorInspectorView.swift:344-495`、`EditorSettingsOverview.swift:4-165`）：
     - **一级「设置」总览页（`.overview`）**：栈顶标题为 `18px` `600`「设置」，右侧挂暖陶橙 `12%` 浅底作用域胶囊「全片」。正文按三组水平细线分隔展示整行入口（MVP 包含「背景」「布局」「样机」|「光标」「声音」|「运镜」，每行最小高 `34px`，圆角 `8px`，左侧 `16px` 图标 + 项目名，右侧当前参数摘要值 + `12px` 右箭头；悬停时右箭头变为 `var(--accent)` 并向右轻移 `2px`，`EditorSettingsOverview.swift:93-164`）。
     - **二级属性页（`.settings`）与单段缩放块详情页（`.object`）**：点击任意总览行推入对应的二级全片属性页，或在时间线上直接点击某个青柠绿缩放块时推入该单段缩放块详情页（均通过 `AppPageSwap` 过渡，严禁引入三级面包屑或单段主轨独立外观覆盖作用域）。栈顶左侧出现 `26×26px`（圆角 `7px`）的 `<` 返回按钮，点击返回一级「全片设置」总览页（`EditorInspectorView.swift:450-462`）。

5. **底部多轨时间线（Multi-track Timeline）**：
   - 横跨工作台全宽，顶部分隔线 `1px solid var(--hairline)` 并叠置垂直拖拽调高热区（用户可手动拖拽高度，最小 `150px`，最大 `窗口可用高 - 220px`，双击恢复自动高度，`EditorView.swift:137-144, 195-198`）。
   - **内部纵向高度精确分配**（`EditorTimelineTransportUtilities.swift:51-80`、`prototype/index.html:310-353`）：
     - **时间线顶部工具栏（`timelineControlsHeight`）**：常规 **`44px`** / 紧凑 **`40px`**（Windows MVP 紧凑模式可取 `36px~40px`），底部分隔线采用 `1px` `EditorFadingHairline`（`EditorTimelineView.swift:1021-1023`）。左侧为「选择 / 切割 (`B`)」工具分段器与「分段 / 删除 (`Delete`) / 标记 (`M`)」剪辑操作组（移除与顶栏重复的撤销按钮）；右侧为「画面 / 波形」显示切换、「吸附」开关、「自动规划缩放」按钮，以及 `−` + 缩放滑杆 + `+` 组合（同时支持 `Ctrl+滚轮` 围绕指针锚点缩放时间线）。
     - **左侧轨道头列宽（`timelineLabelWidth`）**：展开态常规 `140px` / 紧凑 **`112px~124px`**，支持折叠为 **`52px`** 纯图标窄列以释放横向剪辑空间（`EditorTimelineTransportUtilities.swift:62-64`、`prototype/index.html:321-324`）。
     - **时间刻度标尺行（`timelineRulerHeight`）**：固定常规 **`28px`** / 紧凑 **`26px`**（不参与轨道垂直缩放，`EditorTimelineTransportUtilities.swift:58`）。
     - **独立标记子轨行（`markerTimelineHeight`）**：基准行高 **`26px`**（承载录制期 `Ctrl+Alt+M` 与编辑期 `M` 打下的标记针胶囊，`prototype/index.html:330, 350`）。
     - **主录屏轨道行（`primaryTimelineHeight`）**：基准视频条高常规 `52px` / 紧凑 `44px`，外加 `12px` 上下轨道留白，合计基准行高 **`64px`**；视频片段内部下方 `26%` 高度频带（`waveformBandFraction = 0.26`）用于渲染音频波形（`EditorTimelineTransportUtilities.swift:52, 72`、`EditorTimelineClipGeometry.swift:6, 22-26`）。
     - **缩放效果轨道行（`zoomTimelineHeight`）**：基准行高 **`32px`**（内部青柠绿缩放胶囊条高常规 **`24px`** / 紧凑 **`22px`**，上下居中留白，`EditorTimelineTransportUtilities.swift:51, 56-57`）。
     - **后续扩展轨道基准行高**：屏幕 3D 运镜轨 `32px`、摄像运动轨 `32px`、摄像同步曲线轨 `62px`（`EditorTimelineTransportUtilities.swift:51, 54-55`）。
     - **底部缩放总览导航条（`timelineOverviewHeight`）**：仅当 `timelineZoom > 1.01` 放大时间线时显现（`200ms ease-out`），常规 `20px` / 紧凑 `16px`；处于 `1.0x` 全览态时隐藏且高度计为 `0px`，不拦截指针（`EditorTimelineView.swift:1094-1110`、`EditorTimelineTransportUtilities.swift:60`）。

#### 5.3.2 Windows 1080p 与 125% / 150% DPI 及 `840×600` 最小窗口防裁切响应式规则

在 Windows 常见 `1920×1080` 显示器上，开启 **125% DPI** 时全屏逻辑分辨率为 `1536×864`（扣除 `48px` 任务栏与 `32px` Windows 原生标准标题栏后，WebView 客户区有效高度约为 **`784px`**），开启 **150% DPI** 时全屏逻辑分辨率为 **`1280×720`**（扣除任务栏与 `32px` 原生标题栏后客户区有效高度约为 **`640px`**），而在 **`840×600`** 最小窗口尺寸下客户区高度仅为 **`568px`**。为严防右侧导出/缩放控件被裁切或底部青柠绿缩放轨被遮挡，前端必须执行以下四项刚性保护约束：

1. **水平防裁切三级断点与最小舞台净宽保护**（`EditorWorkspaceLayout.swift:9, 18-29`、`EditorTimelineLayout.swift:209, 244, 275`）：
   - **顶栏长标题截断与弹性间隔**：所有顶栏与时间线工具栏中间必须放置 `flex: 1 1 auto; min-width: 12px;` 弹性间隔，所有功能按钮声明 `flex-shrink: 0; white-space: nowrap;`；顶栏项目标题容器强制设置 `flex: 0 1 auto; max-width: 240px; overflow: hidden; text-overflow: ellipsis;`（窗口逻辑宽 `< 1120px` 时收缩为 `max-width: 140px`），彻底防止超长工程名将右侧「导出」主按钮挤出视口。
   - **断点 A（窗口逻辑宽 `< 1320px`，含 1080p @ 150% 最大化 `1280px` 场景）**：激活 `compactTimelineControls = true`，时间线右侧缩放滑杆宽度由 `96px` 收缩至 `64px`（`EditorTimelineLayout.swift:209`），舞台内边距由 `28px` 线性收敛至 `16px`（`EditorView+ToolbarAndStage.swift:7`）；当窗口逻辑宽 **`<= 1280px`** 时，左侧辅助栏默认自动收起为折叠态。
   - **断点 B（窗口逻辑宽 `< 1120px`，覆盖 `840px` 最小窗口场景）**：
     - 时间线工具栏激活 `iconOnlyTimelineControls = true`，「选择 / 切割」「画面 / 波形」「吸附」「自动规划缩放」全部自动隐藏文字标签，仅保留 `16px` 图标与 `28×28px` 按钮热区（水平内边距减至 `6px`，`EditorTimelineLayout.swift:244-251, 275-283`），轨道头列自动折叠为 `52px` 图标列。
     - **浮层抽屉与舞台净宽锁定**：窗口宽 `< 1120px` 时用户手动展开的左侧栏强制切换为**浮层抽屉（Overlay Drawer，`position: absolute; z-index: 40`）**覆盖于舞台左侧边缘之上，不占用主工作区 Flex 水平流宽度；同时锁定右侧检查器固定 `286px` 不可拖宽，确保即使在 `840px` 最小窗口宽度下，中央舞台区净宽恒为 `840 - 286 - 1 = 553px`（严格满足 **`>= 520px`** 下限）。当中央舞台区净宽 **`< 580px`** 时，监视器播放栏左侧的「3D 透视」「+ 缩放」自动隐藏文字退化为纯图标按钮。

2. **垂直防遮挡预算与 `trackScale` 轨道等比缩放（确保缩放轨 100% 可见）**（`EditorWorkspaceLayout.swift:38-46`、`EditorTimelineTransportUtilities.swift:17-29, 76-80`）：
   - **时间线总高上限封顶**：设扣除 `32px` 原生标题栏与 `44px` 应用顶栏后的工作区可用高度为 `availableHeight`（1080p @ 150% 最大化下约为 `596px`，`840×600` 最小窗口下为 `524px`）。自动时间线面板高度预算公式为：
     `compactBudget = max(min(availableHeight - 260 - 18, availableHeight * 0.44), 170)`，最终默认面板高取 `min(228, compactBudget)`（在 150% DPI 下稳定落在 **`196px ~ 228px`**，在 `600px` 最小窗口下为 **`170px`**，`EditorWorkspaceLayout.swift:38-46`）。
   - **精确扣除总览条的 `trackScale` 同屏压缩公式**：时间线纯轨道视口高度必须同时扣除顶部工具栏、时间刻度标尺、分隔线以及放大态按需出现的底部总览条：
     **`viewportHeight = panelHeight - controlsHeight - rulerHeight - (overviewVisible ? overviewHeight : 0) - dividerHeight`**
     MVP 三条常驻轨道自然总高固定为：
     **`naturalTracksHeight = 标记轨 26 + 主轨 64 + 缩放轨 32 = 122px`**
     令轨道垂直缩放系数 **`trackScale = clamp(viewportHeight / naturalTracksHeight, 0.5, 2.0)`**（`EditorTimelineTransportUtilities.swift:20-29`）。各轨实际渲染高度分别为 `26 * trackScale`、`64 * trackScale`、`32 * trackScale`。即使在 `600px` 最小窗高（`panelHeight = 170px`）且放大时间线显示底部 `16px` 总览条的极限状态下，`viewportHeight = 170 - 40 - 26 - 16 - 1 = 87px`，求得 `trackScale = 87 / 122 ≈ 0.713`（仍远高于 `0.5` 下限），标记轨（`18.5px`）、主轨（`45.6px`）与底部青柠绿缩放轨（`22.8px`）之和恰好等于 `87px`，无需滚动即可 100% 完整呈现在视口之内。

---

## 6. 动效系统与禁动画红线

### 6.1 编辑器核心过渡曲线映射表（`SpringMotion`）

编辑器常规交互收敛为四组无过冲单调减速曲线与检查器导航曲线，CSS 变量与参数严格对应 `EditorDesignTokens.swift:188-244`：

| CSS 动效变量 | 时长 | CSS 缓动函数 (`timing-function`) | DogSC 源码定义 | 源码文件与行号证据 | 适用交互范围 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `--motion-micro` | `80ms` | `ease-out` | `SpringMotion.micro` / `hover`: `.easeOut(duration: 0.08)` | `docs/design-system.md:19`<br>`EditorDesignTokens.swift:198-200, 242` | 所有按钮悬停与按下态背景洗色、边框明暗变化（点击热区保持原位不动） |
| `--motion-snappy` | `100ms` | `cubic-bezier(0.2, 0, 0, 1)` | `SpringMotion.snappy` / `interactive`: `.timingCurve(0.2, 0, 0, 1, duration: 0.10)` | `docs/design-system.md:20`<br>`EditorDesignTokens.swift:202-204, 237` | 分段控件凸起滑块切换、开关拨动、数值框激活高亮、画布参数胶囊显现 |
| `--motion-fade` | `100ms` | `ease-out` | `SpringMotion.fade` / `crossfade`: `.easeOut(duration: 0.10)` | `EditorDesignTokens.swift:233-235, 239` | 浮动错误提示卡（`EditorTransientNotice`）、撤销气泡淡入淡出 |
| `--motion-standard` | `140ms` | `cubic-bezier(0.2, 0, 0, 1)` | `SpringMotion.standard` / `fluid` / `settle`: `.timingCurve(0.2, 0, 0, 1, duration: 0.14)` | `docs/design-system.md:20`<br>`EditorDesignTokens.swift:206-208, 238, 241` | 折叠分组卡片（`EditorDisclosure`）展开收起与箭头 `90°` 旋转、局部尺寸调整 |
| `--motion-emphasis` | `160ms` | `cubic-bezier(0.2, 0, 0, 1)` | `SpringMotion.emphasis` / `gentle`: `.timingCurve(0.2, 0, 0, 1, duration: 0.16)` | `EditorDesignTokens.swift:210-212, 240` | 弹出菜单（Dropdown / Popover）、模态面板入场及左侧栏展开收起 |
| `--motion-progress` | `160ms` | `linear` | `SpringMotion.progress`: `.linear(duration: 0.16)` | `EditorDesignTokens.swift:214` | 导出进度条连续采样平滑跟进 |
| `--motion-panel` | `175ms` | `cubic-bezier(0.22, 0.72, 0.12, 1)` | `SpringMotion.panel`: `.timingCurve(0.22, 0.72, 0.12, 1, duration: 0.175)` | `docs/design-system.md:21`<br>`EditorDesignTokens.swift:216-218`<br>`AppPageMotion.swift:84` | 侧栏/标签栏持久选中底板（`AppSelectionIndicator`）跨按钮平滑滑动，快速反向点击保持单调不跳变 |
| `--motion-canvas-morph` | `220ms` | `cubic-bezier(0.2, 0, 0, 1)` | `SpringMotion.canvasMorph`: `.timingCurve(0.2, 0, 0, 1, duration: 0.22)` | `docs/design-system.md:23`<br>`EditorDesignTokens.swift:224-231` | 画布横竖屏或长宽比（如 16:9 切 9:16）切换：舞台外框与 WebGL/Canvas 渲染帧在同一 `requestAnimationFrame` 时钟上插值，绝无过冲 |

### 6.2 钻取式检查器切页与列表显现规范（`AppPageMotion.swift`）

1. **钻取切页（`AppPageSwap` & `AppPageMotion`）**（`docs/design-system.md:21, 26`、`AppPageMotion.swift:6-29, 95-125`）：
   - **时序曲线**：`175ms cubic-bezier(0.25, 0.18, 0.2, 1)`（`AppPageMotion.swift:7`）。
   - **方向性位移**：仅新进入的页面发生 `12px` 位移。从总览钻入二级设置页时，新页从右侧进入（`translateX(12px -> 0)`）；点击返回回到总览页时，总览页从左侧进入（`translateX(-12px -> 0)`）。退出的旧页保持原坐标淡出，并立即设置 `pointer-events: none` 与 `aria-hidden="true"` 让出点击与焦点（`AppPageMotion.swift:94, 117-123`、`EditorInspectorView.swift:364`）。
   - **跨背景防重影淡出公式**：由于新旧检查器页面同一坐标处均有粗体文字，若两侧同时处于 `50%` 透明度会造成严重字形叠影。前端在驱动页面可见度插值变量 `v ∈ [0, 1]` 时，元素实际 `opacity` 必须按源码公式计算：
     **`opacity = Math.max(0, (v - 0.44) / 0.56)`**
     该公式使退场页在行程前 `56%` 内基本淡入面板底色，入场页在后 `56%` 内显现，将双页重叠严格限制在行程中心的 `12%` 区间内且不产生空白闪帧；同时**严禁在子层再挂隐式 `transition: opacity`**，以免位移结束后透明度仍在追赶上一帧（`AppPageMotion.swift:19-27`）。
2. **原地内容刷新（`AppContentReveal`）**（`docs/design-system.md:22`、`AppPageMotion.swift:40-53`）：
   - 切换筛选条件、网格/列表视图或导出格式时，保留容器滚动位置与 DOM 焦点，对结果区域执行 Web Animations API 关键帧动画：起始不透明度 **`0.55`**，在 **`140ms`** 内三次曲线过渡至 **`1.0`**。搜索框逐字输入与单个缩略图加载完成不触发整区动画。

### 6.3 录制岛弹簧与按压物理参数（`RecorderMotion` & `RecorderPressFeedback`）

录制岛属于桌面级拟物微胶囊，采用欠阻尼柔和弹簧驱动外形与内部标签（`RecorderSurfaceStyle.swift:68-82, 118-166, 222-235`）：

1. **胶囊宽度形变（`RecorderMotion.morphSpring`）**：阻尼弹簧 `response = 0.50s, dampingRatio = 0.82`（`RecorderSurfaceStyle.swift:70`）。在 Web 前端可通过 CSS `linear(...)` 弹簧采样或 Framer Motion / Web Animations 物理弹簧（换算刚度 `stiffness = (2π / 0.5)^2 ≈ 157.9`，阻尼系数 `damping = 4π * 0.82 / 0.5 ≈ 20.6`，质量 `mass = 1`）驱动待机岛与录制条的宽度过渡。
2. **模式滚轮与计数落位（`RecorderMotion.settleSpring`）**：`response = 0.36s, dampingRatio = 0.84`（换算 `stiffness ≈ 304.6, damping ≈ 29.3, mass = 1`，`RecorderSurfaceStyle.swift:71`、`RecorderSetupSurface.swift:118`）。
3. **快捷状态响应（`RecorderMotion.quick`）**：`response = 0.26s, dampingRatio = 0.86`（换算 `stiffness ≈ 584.0, damping ≈ 41.6, mass = 1`，`RecorderSurfaceStyle.swift:79`），用于输入源图标开关切换与胶囊按钮按下。
4. **录制岛图标按钮按压反馈（`RecorderPressFeedback`）**（`RecorderSurfaceStyle.swift:222-235`）：
   - 按下瞬间在固定点击热区内将图标内容缩放至 **`scale(0.92)`**，不透明度降至 **`0.62`**（下压弹簧 `response: 0.14s, dampingRatio: 0.70`；松手回弹弹簧 `response: 0.30s, dampingRatio: 0.70`）。
5. **录制岛胶囊按钮四级权重（`RecorderPillButtonStyle`）**（`RecorderSurfaceStyle.swift:118-166`）：
   - 统一高度 `44px`，圆角 `10px`，字号 `13px` `600`，按下缩放 **`scale(0.96)`**，禁用态整体 `opacity: 0.4`：
     - `record`（录制红重按钮）：白字，底色 `--recorder-take-red`（常态 `1.0` / 悬停 `0.9` / 按下 `0.8` 不透明度）。
     - `primary`（确认主按钮）：`--on-accent-fill` 字，底色 `--accent`（常态 `1.0` / 悬停 `0.9` / 按下 `0.8` 不透明度）。
     - `soft`（次级柔底按钮，水平内边距 `18px`）：`--text-primary` 字，底色在浅色下为 `rgba(0,0,0, 0.10 / 0.15 / 0.20)`，深色下为 `rgba(255,255,255, 0.10 / 0.15 / 0.20)`（常态/悬停/按下）。
     - `quiet`（静默按钮，水平内边距 `14px`）：`--text-primary` 叠 `0.78` 不透明度字，底色常态透明 / 悬停 `0.09` / 按下 `0.14` 铬色洗色。

### 6.4 严禁添加过渡动画的高频交互红线

源码明确规定：**除上述显式列出的过渡外，其余一切高频几何与时间交互必须 0ms 瞬时响应，严禁挂载 CSS `transition: all` 或任何位置/尺寸缓动**（`docs/design-system.md:22-23`、`EditorDesignTokens.swift:188-189`、`EditorTimelineLayout.swift:547-550`）：

1. **播放头（Playhead）移动与时间轴拖拽定位（Scrubbing）**：播放头 `transform: translate3d(x, 0, 0)` 必须与指针坐标或音频硬件时钟 1:1 刚性锁定，零延迟更新（`EditorDesignTokens.swift:188-189`、`EditorTimelineLayout.swift:720-725`）。
2. **时间线连续缩放（Timeline Zoom）与横向滚动**：缩放滑杆或滚轮缩放改变时间线总宽时，片段位置、波形遮罩、修剪手柄与标尺刻度必须在同一次重绘帧内同步更新，保持指针正下方的时间锚点不动，严禁片段带弹簧追赶（`docs/design-system.md:31`、`EditorTimelineLayout.swift:547-550`）。
3. **所有指针拖拽操作（Drags）**：时间线片段移动与两端裁切、缩放块拖拽创建与修剪、区域录屏选区框拉拽与八手柄缩放、检查器滑杆圆钮跟手位置、面板分栏线拖拽调宽调高，一律禁止过渡动画（`EditorDesignTokens.swift:188`、`CaptureAreaSelection.swift:622`）。
4. **编辑器宿主窗口拖拽缩放与画布对象直接操纵**：调整编辑器窗口大小时，冻结非必要重排动画，画布内屏幕/贴图/缩放焦点的拖拽坐标与浮显数值胶囊（`.transaction { $0.animation = nil }`，`EditorCanvasDragFeedback.swift:119`）零延迟同步。

### 6.5 `prefers-reduced-motion: reduce` 无障碍降级规则

当 Windows 系统开启「减少动画 / 关闭动画效果」（WebView2 匹配 `@media (prefers-reduced-motion: reduce)`）时，必须执行以下降级（`docs/design-system.md:26, 34`、`EditorDesignTokens.swift:193-235`、`RecorderSurfaceStyle.swift:141, 230-233`）：

- 取消全部弹簧物理弹性、页面切换 `12px` 位移、按钮按压 `0.92 / 0.96` 缩放、开录单拍扩散脉冲环、麦克风圆环动态缩放以及 `AppContentReveal` 闪烁（`--motion-snappy` 至 `--motion-canvas-morph` 全部降级为 `0ms` 直接切换）。
- 仅保留按钮悬停/按下的明暗与不透明度变化（如 `RecorderPressFeedback` 保留 `opacity: 0.62`，`SpringMotion.micro` 缩短为 `10ms linear`），并完整保留数字读数、选中描边轮廓与录制/暂停静态图标形状（暂停必须同时展示琥珀色与双竖线形状，不能仅靠颜色表达状态，`docs/design-system.md:34`）。

```css
:root {
  --motion-micro: 80ms ease-out;
  --motion-snappy: 100ms cubic-bezier(0.2, 0, 0, 1);
  --motion-fade: 100ms ease-out;
  --motion-standard: 140ms cubic-bezier(0.2, 0, 0, 1);
  --motion-emphasis: 160ms cubic-bezier(0.2, 0, 0, 1);
  --motion-progress: 160ms linear;
  --motion-panel: 175ms cubic-bezier(0.22, 0.72, 0.12, 1);
  --motion-page-swap: 175ms cubic-bezier(0.25, 0.18, 0.2, 1);
  --motion-canvas-morph: 220ms cubic-bezier(0.2, 0, 0, 1);
}

@media (prefers-reduced-motion: reduce) {
  :root {
    --motion-micro: 10ms linear;
    --motion-snappy: 0ms linear;
    --motion-fade: 0ms linear;
    --motion-standard: 0ms linear;
    --motion-emphasis: 0ms linear;
    --motion-progress: 0ms linear;
    --motion-panel: 0ms linear;
    --motion-page-swap: 0ms linear;
    --motion-canvas-morph: 0ms linear;
  }
}
```

---

## 7. 共用微组件质感细则

### 7.1 `EditorRaisedThumb` 凸起选中滑块（`EditorDesignTokens.swift:248-264`、`EditorTimelineLayout.swift:286-294`）

所有分段选择器（如时间线工具栏「选择 / 切割」、「画面 / 波形」、监视器「流畅 / 原画」、侧栏顶部 Tab）共享同一种无彩色染色的实体凸起底板：

- **外槽容器**：内边距 `2px`，圆角 `8px ~ 9px`，背景 `var(--control-well)`。
- **凸起滑块本体**：背景填充 `var(--segment-thumb)`（浅色 `#FFFFFF` 纯白纸片，深色 `#3A3A38` 提亮石墨板），圆角 `6px ~ 7px`，外覆 `0.5px`（WebView2 高分屏可用 `0.5px` 或 `1px`）微描边 `rgba(var(--chrome-rgb), 0.075)`，投影 `box-shadow: 0 0.5px 3px rgba(0, 0, 0, 0.12);`（或紧凑段内 `0 1px 2px rgba(0, 0, 0, 0.08)`），`pointer-events: none;`。严禁给分段滑块添加发光或彩色背景。

### 7.2 `EditorFadingHairline` 两端渐隐分割线（`EditorDesignTokens.swift:266-288`）

用于时间线顶部控制栏与轨道视口交界处（`EditorTimelineView.swift:1022`）及面板内优雅分隔，中部清晰、两端归零，不直撞两侧边框：

- **几何与可访问性**：水平态高 `1px`（垂直态宽 `1px`），`pointer-events: none;`，设置 `aria-hidden="true"`。
- **四停点线性渐变公式**（默认峰值不透明度 `0.08`）：

```css
.fading-hairline-h {
  height: 1px;
  width: 100%;
  pointer-events: none;
  background: linear-gradient(
    90deg,
    rgba(var(--chrome-rgb), 0) 0%,
    rgba(var(--chrome-rgb), 0.08) 18%,
    rgba(var(--chrome-rgb), 0.08) 82%,
    rgba(var(--chrome-rgb), 0) 100%
  );
}
```

### 7.3 检查器参数控件与画布同步浮显数值提示

1. **连续滑杆（`EditorSlider`）与内联可编辑读数框（`EditorInspectorParameterReadout`）**（`EditorControls.swift:7-96, 123-276`）：
   - 滑杆交互行高 `28px`，底轨高 `3px` 圆头胶囊（`var(--slider-rail)`），左侧填充轨高 `3px`（`var(--slider-ink)`），圆形滑块 `14×14px`（填充 `var(--slider-thumb)`，描边常态 `rgba(var(--chrome-rgb), 0.12)` / 悬停聚焦态 `0.28`，阴影 `0 1px 3px rgba(0,0,0,0.18)`，按住拖拽时滑块放大至 `scale(1.12)`）。整段连续拖拽合并为单次撤销事务（`docs/design-system.md:33`）。
   - 参数标题行右侧配单一定位读数胶囊（最小宽 `44px`，高 `26px`，左右内边距 `7px`，圆角 `7px`，`12px~12.5px` 等宽字体）：静止态浅底 `rgba(var(--chrome-rgb), 0.045)`，悬停或拖拽滑杆时加深至 `0.08`，点击原地切换为精确数字输入框（底色加深至 `0.10`，Enter 提交，Esc 取消并还原草稿，非法输入文字变红并加 `1px` 红框，`EditorControls.swift:202-276`）。
2. **石墨胶囊开关（`EditorToggle`）**（`EditorControls.swift:597-624`）：
   - 外尺寸 **`30×18px`** 圆头胶囊，内嵌 `2px` 边距的 **`14×14px`** 纯白圆形滑块（带 `0.5px` `rgba(0,0,0,0.06)` 描边与 `0 0.5px 2px rgba(0,0,0,0.14)` 阴影）。关闭态底色为 `rgba(var(--chrome-rgb), 0.11)`（悬停 `0.16`），开启态底色为 `var(--ink)`，切换动画使用 `--motion-snappy`（`100ms`）。
3. **画布同步浮显数值胶囊（`CanvasParameterPill` & `CanvasManipulationReadout`）**（`docs/design-system.md:33`、`EditorCanvasDragFeedback.swift:7-36, 106-128`）：
   - 当用户在检查器拖拽外观/尺寸/圆角/边距/缩放比例滑杆，或在画布上直接拖拽屏幕位置、缩放焦点时，**必须在画布舞台中央顶部（距画布顶边 `26px`，水平居中 `left: 50%; transform: translateX(-50%)`）同步浮显深色半透明胶囊提示**。
   - **智能防遮挡避让**：若当前被拖拽对象的归一化纵坐标位于画布顶部四分之一区域（`objectY < 0.25` 且画布高 `> 120px`），数值胶囊自动跳至画布底部居中（距画布底边 `26px`），避免遮挡正在操作的画面元素（`EditorCanvasDragFeedback.swift:113-118`）。
   - **视觉样式与生命周期**：胶囊采用深色半透明磨砂底（`rgba(28, 28, 27, 0.78)` + `backdrop-filter: blur(8px)`），左侧参数标题为 `rgba(255, 255, 255, 0.70)`，右侧数值与输入框完全一致（带相同单位，如 `1.50×`、`24 px`、`X 50% · Y 50%`），采用 `12px` `600` 字重纯白 `tabular-nums` 等宽数字。松开鼠标结束拖拽、切换控件或离开当前检查器页面后立即以 `100ms` 淡出收起（`docs/design-system.md:33`、`EditorCanvasDragFeedback.swift:27-35`）。
4. **画布对齐吸附辅助线（`canvasSnapGuide`）**（`docs/design-system.md:32`、`EditorCanvasDragFeedback.swift:93-104, 274-292`）：
   - 拖拽画面元素靠近画布中心或边缘吸附时绘制双层虚线（`stroke-dasharray: 3 3`）：底层为 `2.5px` 宽的 `rgba(0, 0, 0, 0.46)` 深色衬底，上层叠合 `1px` 宽的 `var(--media-accent)`（`#F1F1EF`）浅色线芯，交叉点绘制直径 `7px`（填充 `var(--bg-deep)`，描边 `1.25px var(--media-accent)`）的圆点。按住 `Alt` 键（对应 macOS `Option`）临时略过吸附；辅助线属于纯编辑器覆盖层，绝不参与成片导出。

### 7.4 Windows 快捷键键帽标签 `<kbd>` 规范（`EditorShortcutCheatsheet.swift:99-111`、`RecorderSurfaceStyle.swift:169-175`）

1. **快捷键速查面板与菜单内键帽样式**：
   - 采用扁平雕切键帽外观（`EditorShortcutCheatsheet.swift:99-111`）：字号 **`11px`**，字重 `500`，字体 `var(--font-mono)`，颜色 `var(--text-secondary)`（速查表内为 `var(--text-primary)`），内边距 `padding: 3px 8px`（菜单行内紧凑版为 `padding: 1px 5px`，字号 `10.5px`，圆角 `4px`，见 `prototype/index.html:572-576`），圆角 **`6px`**，背景 `var(--panel-surface)`（或 `var(--control-well)`），外覆 `1px solid rgba(var(--chrome-rgb), 0.12)` 边框并赋予微弱底边厚度 `box-shadow: 0 1px 0 rgba(var(--chrome-rgb), 0.10)`。
   - **录制岛实心按钮内联键位提示（`RecorderKeyHint`）**：直接跟随在实心按钮文字右侧，字号 `10.5px`，字重 `600`，无外框，不透明度 `0.62`，设置 `aria-hidden="true"`（`RecorderSurfaceStyle.swift:169-175`）。
2. **Windows 原生键位符号统一映射与 MVP 14 项正式快捷键集（严禁在 Windows 界面残留 `⌘` `⌥` `⌃` 符号）**：
   - **修饰键转换规则**：macOS `⌘` (Command) 统一映射为 `Ctrl`，`⌥` (Option) 统一映射为 `Alt`，全局录制热键 `⌃⌥` (Control + Option) 统一映射为 `Ctrl + Alt`。
   - **采集与全局控制（3 项）**：`Ctrl + Alt + R`（全局开始 / 停止录制）、`Ctrl + Alt + M`（录制中全局实时打点标记）、`Esc`（取消开录倒计时 / 退出区域或窗口选择 / 关闭当前弹窗）。
   - **播放与时间线剪辑（5 项）**：`Space`（播放 / 暂停）、`B`（切换时间线切割工具）、`M`（在当前播放头添加剪辑标记）、`Delete`（波纹删除选中主轨片段或删除选中缩放块与标记）、按住 `Alt`（拖拽时间线片段或画布元素时临时绕过磁吸吸附）。
   - **工程通用与视图缩放（6 项）**：`Ctrl + Z`（撤销）、`Ctrl + Y`（重做）、`Ctrl + Shift + Z`（重做）、`Ctrl + E`（打开导出面板）、`Ctrl + /`（打开快捷键速查面板）、`Ctrl + 滚轮`（以鼠标指针为锚点缩放时间线）。
