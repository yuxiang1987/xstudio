# XStudio P2 阶段 Demo 试用评审与参数微调清单

- **任务编号**：`P2-T2`（组织产品设计总监与主人真机试用评审，检验运镜节奏与录制盲操体验）
- **所属阶段**：`P2 Demo 演示与手感校准期`
- **评审日期**：`2026-12-17`
- **执行角色**：`desktop-pm`（协同只读视觉 QA 子代理）
- **收口评审总监**：`product-design-director`
- **规范基线**：`docs/PRD.md:146, 179, 197-204`、`docs/UI-DESIGN-SPEC.md:505-540`、`docs/PROJECT-ROADMAP.md:136-146`、`docs/TDD.md:750-782`
- **核查手段**：Node.js 只读工程统计、`cua-driver 0.73.7` 后台无抢焦点 GUI 自动化核查、`ffmpeg` 关键帧抽帧、主人真机目视与主观体验拍板
- **仓库改动边界**：本任务未修改 `src/`、`src-tauri/` 下任何业务源码，未重新构建安装包，未修改三类原始 `.xstudio` 样片目录与桌面导出 MP4，未执行 `git commit` 或 `git push`

---

## 一、前置交付物与样片文件核验

经只读文件系统核查，前置任务 `P2-T1` 交付物均真实存在且完整：

1. **免命令行内部 Demo 包**（`src-tauri/target/demo-p2/`）
   - `xstudio.exe`：`21,815,296` 字节（约 `20.8 MB`）
   - `README-DEMO.md`：`2,003` 字节
   - 依赖同目录或系统 `PATH` 中的 `ffmpeg` / `ffprobe`

2. **三类基准样片工程**（`C:\Users\Administrator\Videos\XStudio Projects\`）
   - 样片 A（IDE 代码编写）：`20261217_140812.xstudio`
   - 样片 B（浏览器多标签）：`20261217_142221.xstudio`
   - 样片 C（密集菜单点击）：`20261217_143435.xstudio`
   - 每份工程目录均完整包含 `project.xsc`、`raw_screen.mp4`、`pointer.json`、`audio_mic.wav`、`audio_sys.wav` 五个文件。

3. **三份导出成片 MP4**（实际位于桌面 `C:\Users\Administrator\Desktop\`）
   - `样片A.mp4`：`3,974,691` 字节
   - `样片B.mp4`：`15,437,006` 字节
   - `样片C.mp4`：`2,922,120` 字节

---

## 二、三类基准样片量化指标

三份工程的 `sourceMedia` 均为 `3840×2160`、`60 fps`，`cursor` 配置均为 `style: "system"`、`scale: 1.35`、`smoothness: 0.7`、`clickRipple: true`、`autoHideIdle: false`，`pointer.json` 的 `stopTrigger` 均为 `"islandButton"`，生成的所有自动缩放块 `enterDuration = 0.7`、`exitDuration = 0.7`、`scale = 1.6`、`easing = "spring"`、`mode = "fixed"`。

| 样片与工程目录 | 视频时长 | 事件总数与按键统计 | 缩放块数量与总占比 | 缩放块起止区间、时长与焦点坐标 |
| :--- | :--- | :--- | :--- | :--- |
| 样片 A（IDE）<br>`20261217_140812.xstudio` | `41.338s` | `2105`（`move 2094` / `leftClick 5` / `leftUp 6`） | `3` 个，`9.120s`（`22.1%`） | `auto-zoom-1`: `[3.674, 6.557]` `2.884s` `(0.3039, 0.1426)`<br>`auto-zoom-2`: `[20.781, 24.717]` `3.936s` `(0.4686, 0.3481)`<br>`auto-zoom-3`: `[28.541, 30.841]` `2.300s` `(0.3156, 0.2389)` |
| 样片 B（浏览器）<br>`20261217_142221.xstudio` | `40.260s` | `3326`（`move 3310` / `leftClick 7` / `leftUp 7` / `rightClick 1` / `rightUp 1`） | `4` 个，`23.372s`（`58.1%`） | `auto-zoom-1`: `[6.615, 13.236]` `6.622s` `(0.1500, 0.5731)`<br>`auto-zoom-2`: `[14.350, 26.500]` `12.150s` `(0.5993, 0.2042)`<br>`auto-zoom-3`: `[28.768, 31.068]` `2.300s` `(0.5661, 0.2917)`<br>`auto-zoom-4`: `[32.518, 34.818]` `2.300s` `(0.5935, 0.3199)` |
| 样片 C（密集菜单）<br>`20261217_143435.xstudio` | `24.760s` | `2015`（`move 1997` / `leftClick 9` / `leftUp 9`） | `3` 个，`21.018s`（`84.9%`） | `auto-zoom-1`: `[0.000, 2.262]` `2.262s` `(0.1200, 0.1200)`<br>`auto-zoom-2`: `[2.935, 9.148]` `6.213s` `(0.1200, 0.2641)`<br>`auto-zoom-3`: `[10.877, 23.420]` `12.543s` `(0.2387, 0.2419)` |

---

## 三、`cua-driver` 自动化 GUI 核查与视觉抽帧证据

### 3.1 `cua-driver 0.73.7` 后台无抢焦点 GUI 核查

通过 `cua-driver` 启动 `src-tauri/target/demo-p2/xstudio.exe`（PID `31056`），会话标签 `p2-t2-review`，所有点击均以 `delivery_mode: "background"` 一次执行成功：

1. **待机态**（窗口 HWND `10095728`，标题 `"Tauri App"`，物理尺寸 `720×540`，对应 150% DPI 下逻辑 `480×360`）：无障碍树包含 `打开工程`、`刷新`、`关闭应用`、`全屏`、`窗口`、`选择显示器`、`选择麦克风`、`系统音`、`帧率`、`开始录制`。
2. **倒计时**：点击 `开始录制` 后切换至倒计时视图（文本 `1`、`即将开始录制...`、`取消` 按钮）。
3. **录制中与暂停/继续**：进入录制态后计时器由 `00:05` 递增至 `00:10`，包含 `暂停`、`打点`、`停止` 按钮；点击 `暂停` 后（`00:13`）按钮切换为 `继续`；点击 `继续` 后（`00:17`）恢复为 `暂停`。
4. **录制完成卡**：点击 `停止` 后呈现 `录制完成摘要`（总时长 `00:20.5`、`60 FPS`、`系统音 + 麦克风`、`光标采样 1 条`、`点击次数 0 次`、`手动标记 0 个`、`仅保存原片（暂未开放）` 处于禁用态且提示将在 `P3-T4` 开放、`进入编辑器自动运镜`）。
5. **双视图切换**：点击 `进入编辑器自动运镜` 后，约 `6263 ms` 出现编辑器主窗口（HWND `9439314`，标题 `"XStudio"`，物理尺寸 `2164×1397`），悬浮录制岛窗口自动隐藏。
6. **退出与进程清理**：调用 `CloseMainWindow()` 优雅退出成功，无残留 `xstudio` 或 `ffmpeg` 进程。
7. **防录制隐身保护（`WDA_EXCLUDEFROMCAPTURE`）实测证明**：`gui_01_idle.png` 至 `gui_07_done.png` 中，窗口截屏完全穿透悬浮录制岛，仅显示底层 VS Code 窗口局部，无黑块、无阴影残留，证实 `WDA_EXCLUDEFROMCAPTURE` 生效。因软件截屏无法捕获悬浮录制岛自身像素，其阴影与红点视觉由主人目视确认。
8. **编辑器主窗口画面**（`gui_08_editor.png`，`364,703` 字节）：完整渲染无黑屏，蓝色渐变背景、圆角边框、阴影、顶部工具栏、播放控制条（`00:00.00 / 00:20.47`、`留白 54px`）与底部时间线（`主视频` 轨 `录制片段 1` 标注 `20.48s`）清晰无错位。该测试截图中出现的较小浅绿色光标为 `cua-driver` 默认开启的合成 Agent 覆盖层光标，三份真实样片 MP4 中均仅存在单一白色合成光标，无双光标重影。
9. **临时测试工程说明**：本次自动化录制在 `C:\Users\Administrator\Videos\XStudio Projects\` 下新增 `20261217_150659.xstudio`（含 `raw_screen.mp4` `19,896,799` 字节及双轨 WAV），未触碰三类原始样片。

### 3.2 桌面导出 MP4 关键抽帧核查

由只读视觉 QA 子代理审阅 7 张 `ffmpeg` 关键抽帧：

- `sampleA_03.32_unpaired_leftUp.jpg`：`1.0x` 全局视角，下方 `(0.308, 0.794)` 附近白色光标无异常点击涟漪，无异常窗口元素。
- `sampleA_04.37_click1.jpg`：处于放大状态，光标与半透明白色点击涟漪位于代码行处（输出画面约横向 `50%`、纵向 `38%`），对齐准确完整。
- `sampleB_15.05_zoom2_start.jpg`：处于放大状态，光标位于正文左侧（约横向 `18%`、纵向 `53%`）。
- `sampleB_24.01_zoom2_far_click.jpg`：在 `12.150s` 的 `auto-zoom-2` 固定视角下，点击顶部 `Twerking - Wikipedia` 标签页时，光标与涟漪位于输出画面右上象限（约横向 `83%`、纵向 `26%`），未裁剪但明显偏离中心。
- `sampleB_36.87_stripped_click.jpg`：已回到 `1.0x` 全局视角，光标位于正文右侧空白区（约横向 `68%`、纵向 `63%`），未触发放大。
- `sampleC_17.53_zoom3_far_click.jpg`：在 `12.543s` 的 `auto-zoom-3` 固定视角下，点击 `AGENTS.md` 标签页关闭按钮 `×` 时，光标与涟漪位于右上象限（约横向 `69%`、纵向 `28%`），完整可见。
- `sampleC_20.97_stripped_click.jpg`：保持与上一帧相同的固定视角，点击保存确认弹窗 `Don't Save` 按钮时，光标与涟漪位于右下角（约横向 `83%`、纵向 `89%`），光标底部距下边缘仅约 `6%`，已逼近画面边缘。

---

## 四、专项排查与客观发现

1. **样片 A 遗留 `leftUp` 多 1 次专项排查**
   - 精确位置：`pointer.json` 索引 `#441`，时间戳 `t = 3.3227s`，归一化坐标 `(0.3083, 0.7935)`（对应 `3840×2160` 屏幕约 `(1184, 1714)`），`inBounds: true`。前驱事件 `#440`（`t = 3.2664s`）位于相同坐标，此前无对应的 `leftClick`。
   - 关联现象：样片 A 末尾停止点击 `#2103`（`t = 41.2276s` `leftClick`）与 `#2104`（`t = 41.3337s` `leftUp`）位于 `(0.3461, 0.7991)`（约 `(1329, 1726)`），未被采集期 `island_phys_rect` 过滤（见 `src-tauri/src/commands/capture_cmd.rs:261-264`、`src-tauri/src/input/cursor_probe.rs:77-81`）。
   - 原因归类：结合坐标位置与 `src-tauri/src/clock.rs:87-91`（非 `Recording` 态 `sample_pts_ns` 返回 `None`），该孤立 `leftUp` 属于跨暂停/恢复边界或跨 `island_phys_rect` 过滤边界的半边按键事件。
   - 影响评估：经核对 `src/core/pointerTrack.ts:484-512` 与 `src/core/autoZoomPlanner.ts:65-67`，以及 `sampleA_03.32_unpaired_leftUp.jpg` 抽帧，孤立 `leftUp` 不会触发点击涟漪、不会导致按压缩放卡死，也不会触发自动缩放。

2. **末尾业务点击无条件剔除风险**
   - 代码依据：`src/core/autoZoomPlanner.ts:148-150` 在 `stopTrigger === 'islandButton'` 时无条件剔除 `sortedEvents` 中最后一次点击 `latestRawClick`，未校验点击是否落在录制结束前 `300 ms` 保护区内（对照 `docs/PRD.md:198` 与 `docs/TDD.md:757`）。
   - 实测表现：样片 A `latestRawClick`（`41.2276s`）距结束 `0.111s` 属正常剔除；样片 B `latestRawClick`（`36.8669s`）距结束 `3.393s`，样片 C `latestRawClick`（`20.9722s`）距结束 `3.787s`，均因停止点击本身未进入 `pointer.json` 而导致正常业务点击被误删。

3. **自动缩放默认焦点模式与 PRD 差异**
   - 代码依据：`src/core/autoZoomPlanner.ts:304` 将自动生成的 `ZoomClip` 默认设为 `mode: 'fixed'`，而 `docs/PRD.md:204` 规定默认值为 `自动跟随光标`（`'auto'`）。在长合并区间（样片 B `auto-zoom-2` `12.150s`、样片 C `auto-zoom-3` `12.543s`）中导致点击目标偏离中心甚至逼近画面下边缘 `6%`。

4. **其余非阻塞观察项**
   - `cursor.smoothness`：工程默认值为 `0.7`，`docs/PRD.md:179` 规定默认 `72%`（`0.72`）。经 `src/core/pointerTrack.ts:72-74` 按 `0.05` 量化后二者等价（`stiffness = 472`，`damping ≈ 42.58`）。
   - 悬浮录制岛视觉形态与标题：当前待机态为 `720×540` 物理窗口内的多行卡片式面板、窗口标题 `"Tauri App"`，与 `docs/UI-DESIGN-SPEC.md:513-522` 的 `56px` 单行胶囊布局存在差异。
   - 时码舍入差异：编辑器播放条显示总时长 `00:20.47`，时间线 `录制片段 1` 标签显示 `20.48s`，存在 `0.01s` 舍入差异。

---

## 五、主人真机试用反馈与拍板结论

以下严格记录主人于 `2026-12-17` 提供的真实回复，未作任何臆测或补全：

| 评审维度 | 主人评分 / 结论 | 备注说明 |
| :--- | :--- | :--- |
| 1. 悬浮录制岛视觉与盲操体验 | `5 / 5` | 认可当前悬浮录制岛视觉与盲操表现（阴影与红点因隐身保护无法截屏，由主人目视确认） |
| 2. 完成卡与双视图切换顺畅度 | `5 / 5` | 认可完成卡与切换体验 |
| 3. 自动运镜节奏 | 全部保持默认参数 | 主人明确拍板 `zoomScale`、`enterDuration`、`exitDuration`、`holdDuration`、`ACTIVITY_TAIL_DURATION`、`clickGroupGap`、`safeInset` 均保持默认（未单独填报数字评分） |
| 4. 光标平滑跟随观感 | `5 / 5` | 认可默认 `smoothness = 0.70` 弹簧跟随观感 |
| 5. 额外问题拍板 | 全部按建议方案执行 | 详见第六节具体归属与改动清单 |

---

## 六、参数微调与代码改动清单（`P2-T3` 唯一输入依据）

### 6.1 物理手感与运镜常量（全部保持默认，供 `P2-T3` 冻结）

| 文件与行号 | 代码常量 / 公式 | 当前基线值 | `P2-T3` 目标值 | 决策结论 |
| :--- | :--- | :--- | :--- | :--- |
| `src/core/autoZoomPlanner.ts:24` | `DEFAULT_AUTO_ZOOM_OPTIONS.zoomScale` | `1.6` | `1.6` | 保持默认 |
| `src/core/autoZoomPlanner.ts:25` | `DEFAULT_AUTO_ZOOM_OPTIONS.enterDuration` | `0.7` | `0.7` | 保持默认 |
| `src/core/autoZoomPlanner.ts:26` | `DEFAULT_AUTO_ZOOM_OPTIONS.holdDuration` | `0.9` | `0.9` | 保持默认 |
| `src/core/autoZoomPlanner.ts:27` | `DEFAULT_AUTO_ZOOM_OPTIONS.exitDuration` | `0.7` | `0.7` | 保持默认 |
| `src/core/autoZoomPlanner.ts:28` | `DEFAULT_AUTO_ZOOM_OPTIONS.clickGroupGap` | `1.4` | `1.4` | 保持默认 |
| `src/core/autoZoomPlanner.ts:29` | `DEFAULT_AUTO_ZOOM_OPTIONS.safeInset` | `0.12` | `0.12` | 保持默认 |
| `src/core/autoZoomPlanner.ts:30` | `DEFAULT_AUTO_ZOOM_OPTIONS.easing` | `'spring'` | `'spring'` | 保持默认 |
| `src/core/autoZoomPlanner.ts:33` | `ACTIVITY_TAIL_DURATION` | `0.55` | `0.55` | 保持默认 |
| `src/core/autoZoomPlanner.ts:34` | `MIN_ZOOM_CLIP_DURATION` | `0.6` | `0.6` | 保持默认 |
| `src/core/pointerTrack.ts:78-80` | `deriveSpringParams`（`mass` / `stiffness` / `damping`） | `mass = 1.0`<br>`stiffness = 1200 - quantized * 1040`<br>`damping = 2 * Math.sqrt(mass * stiffness) * 0.98` | 不变（`smoothness = 0.70` 对应 `stiffness = 472`，`damping ≈ 42.58`） | 保持默认 |

### 6.2 纳入 `P2-T3` 修复的前端逻辑项（2 项）

1. **末尾停止点击剔除守卫收窄**
   - **代码位置**：`src/core/autoZoomPlanner.ts:148-150`
   - **当前行为**：`stopTrigger === 'islandButton'` 时无条件剔除 `latestRawClick`。
   - **目标修改**：新增尾段保护区常量 `STOP_CLICK_TAIL_WINDOW = 0.3`（单位秒，对应 `docs/PRD.md:198` 的 `300 ms`），仅当 `stopTrigger === 'islandButton'` 且 `latestRawClick` 距录制结束时间（`segments` 末尾 `sourceEnd` 或末条事件时间）`<= 0.3s` 时才剔除。补充单元测试覆盖：距结束 `0.11s` 的停止点击应剔除；距结束 `3.39s`（样片 B）与 `3.79s`（样片 C）的末尾业务点击应保留。

2. **自动缩放块默认焦点模式改为 `'auto'`**
   - **代码位置**：`src/core/autoZoomPlanner.ts:304`
   - **当前行为**：`mode: 'fixed'`。
   - **目标修改**：改为 `mode: 'auto'`（对齐 `docs/PRD.md:204` 默认「自动跟随光标」），保留已计算的 `focus` 作为初始锚点；补充单元测试验证自动生成缩放块的 `mode` 为 `'auto'`，并确认渲染阶段长合并区间（如样片 B `auto-zoom-2` 与样片 C `auto-zoom-3`）镜头随光标平滑跟随且不再出现点击目标逼近边缘 `6%` 的现象。

### 6.3 跨模块延后跟踪项（不阻塞 `P2-T3` 冻结）

为保持 `P2-T3` 仅改动前端 `src/core/` 的职责边界，以下跨模块项按主人拍板归入后续对应任务：

| 事项 | 涉及文件 | 归属任务与角色 |
| :--- | :--- | :--- |
| 样片 A 孤立 `leftUp` 过滤与 `island_phys_rect` 拖拽/状态切换实时同步 | `src-tauri/src/commands/capture_cmd.rs:261-264, 275-292`<br>`src-tauri/src/input/cursor_probe.rs:77-81` | `P3-T1`（`windows-capture-engineer`）或在 `P6` 回归验收 |
| 悬浮录制岛窗口标题由 `"Tauri App"` 改为 `"XStudio 录制"`；待机态多行卡片重构为 `56px` 单行胶囊 | `src-tauri/tauri.conf.json`、`RecorderIslandWindow.tsx` | `P3-T1` / `P3-T3` |
| 编辑器播放条总时长 `00:20.47` 与片段标签 `20.48s` 的 `0.01s` 舍入差异 | 编辑器时间线与播放条组件 | `P3-T3` / `P6` |

---

## 七、已知非阻塞项（本阶段 MVP 已预期行为）

以下项目属于既定后续阶段排期，不列为 `P2-T2` 阻塞缺陷：

- 导出 `样片A.mp4` 至 `样片C.mp4` 暂仅含视频流，以及录制完成卡「仅保存原片」免重编码混流：归属 `P3-T4`。
- `xstudio.exe` 体积为 `20.8 MB`（`21,815,296` 字节），体积裁剪与 Sidecar 捆绑打包：归属 `P7-T2`。
- 自定义矩形区域框选（八手柄取景器）与全局热键 `Ctrl+Alt+R` / `Ctrl+Alt+M`：归属 `P3-T1`。
- 8 款背景色板、样机外框、3D 透视、独立标记轨与钻取式检查器：归属 `P3-T2`、`P3-T3`。
- 离线导出性能优化（Worker 管线）：归属 `P4-T1`。

---

## 八、收口审查签字区

- **产品设计总监（`product-design-director`）审查结论**：`评审通过`
- **审查日期**：`2026-12-17`
- **审查意见**：经独立只读核验，`docs/P2-DEMO-REVIEW.md` 如实记录了主人真机评分与拍板结论，未编造未填报项，并清晰说明了 `WDA_EXCLUDEFROMCAPTURE` 导致的软件截屏穿透限制与目视确认边界。文中所引 `src/core/autoZoomPlanner.ts` 与 `src/core/pointerTrack.ts` 行号、常量名、基线值及 `stiffness = 472`、`damping ≈ 42.58` 派生结果均与当前源码一致，无模糊表述。任务严格守住只读评审边界，跨模块项与后续阶段缺口隔离合理，未出现范围蔓延。同意冻结第六节 6.1 全部默认物理与运镜常量，并按 6.2 节 2 项改动清单放行进入 `P2-T3`；`P2-T3` 实现尾段 `0.3s` 保护区时建议以 `Math.max(maxSegmentSourceEnd, lastEventTime)` 作为录制结束基准时间，并留意同步 `docs/TDD.md:757` 中 `0.25s` 与 `docs/PRD.md:198` 中 `300 ms` 的文档差异；进入 P3 排期时建议在台账中将 6.3 节双选归属收敛为唯一主责任务。

---

## 九、会后补充交互变更（已落地）

- **提出时间**：`2026-12-17`（`P2-T2` 验收后主人补充使用习惯需求）
- **需求描述**：导出完成后自动切回悬浮录制岛窗口，便于连续录制。
- **主人拍板方案**：在导出弹窗增加「导出完成后返回录制」复选框（默认勾选），导出完成后提示并延迟 `1000 ms` 自动切回悬浮录制岛。
- **实际改动**：
  - `src/components/ExportModal.tsx`：新增 `returnToRecorder` 状态（默认 `true`）与复选框控件，`onComplete` 回调透传 `(outputPath, returnToRecorder)`。
  - `src/windows/EditorMainWindow.tsx`：复用 `handleBackToRecorder()`（`ipcClient.switchAppWindow({ target: 'recorder' })`），勾选时先提示「导出完成，即将返回录制」并延迟 `1000 ms` 切换，同时维护 `returnTimerRef` 在手动返回或卸载时清理定时器。
- **生效说明**：本改动仅修改前端源码与本文档，需后续重新执行 `bun run tauri build --no-bundle` 后方可反映到 `src-tauri/target/demo-p2/xstudio.exe`。
