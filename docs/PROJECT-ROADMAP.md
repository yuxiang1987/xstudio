# XStudio 项目周期计划与技术依赖路线图

文档版本 V1.0
适用范围 XStudio Windows V1.0 全研发周期管理（从契约预研、MVP、Demo、增量、优化、容错加固、验收至纯净打包交付）
参考基线 `docs/PRD.md:1-366`、`docs/TDD.md:1-968`、`docs/UI-DESIGN-SPEC.md:1-765`、`.agents/skills/desktop-dev-studio/SKILL.md:1-58`

---

## 1. 核心技术细节与四层强依赖拓扑分析

根据 `docs/TDD.md` 的系统架构与 `docs/PRD.md` 的验收边界，XStudio 内部模块呈自上而下的四层有向无环依赖关系（L0 至 L3）。上层契约或基座未冻结前，下层模块严禁硬编码跨模块接口。

```mermaid
flowchart TD
    subgraph L0["L0 基座契约与内核守护层 (阻塞全链路)"]
        Clock["RecordingClock 统一单调时钟 (WGC 首帧锚定)"]
        Schema["共享 Schema (project.xsc / pointer.json) 与 21 项 IPC 契约"]
        Guard["WDA 隐身回读校验 (0x11) + Windows Job Object 防僵尸守护"]
    end

    subgraph L1["L1 原生多源采集与落盘层"]
        WGC["WGC 无光标无边框采集 + 单屏 DPI 偶数裁剪 + CFR 差值编码"]
        Audio["WASAPI 麦克风 25Hz 电平 + Loopback 静音保活流与动态补零"]
        Hook["按需挂载 WH_MOUSE_LL (100ms 停录即卸) + 120Hz UIPI 穿透补采"]
    end

    subgraph L2["L2 纯算法核心与单一真源合成层"]
        Algo["autoZoomPlanner 六步规划 + pointerTrack 240Hz 零相位双向弹簧"]
        Timeline["timelineOps (0.60s 切割与波纹删除) + 显式事务 HistoryStack"]
        Render["6 层单一真源合成函数 renderCompositeFrame + DogSC tokens.css"]
    end

    subgraph L3["L3 实时预览与离线硬编交付层"]
        Preview["独立 rAF 60 FPS 渲染隔离 + Seeking 合并 + 流式 WebAudio 同源 Ducking"]
        Export["专用 exportWorker.ts + 127.0.0.1 回环二进制流 + 4 组合混音与硬编回退"]
        Pkg["精简 FFmpeg Sidecar 捆绑 + Capabilities 最小权限 + 纯净环境安装包"]
    end

    Clock --> WGC
    Clock --> Audio
    Clock --> Hook
    Schema --> WGC
    Schema --> Algo
    Schema --> Timeline
    Guard --> WGC
    Guard --> Export
    WGC --> Preview
    WGC --> Export
    Audio --> Preview
    Audio --> Export
    Hook --> Algo
    Algo --> Render
    Timeline --> Render
    Render --> Preview
    Render --> Export
    Preview --> Pkg
    Export --> Pkg
```

### 1.1 四层技术依赖明细与关键路径判定

| 依赖层级 | 核心技术模块 | 关键技术细节与参考证据 | 前置强依赖项 | 是否在关键路径 |
| :--- | :--- | :--- | :--- | :--- |
| L0 基座层 | `RecordingClock` 统一单调时钟 | 基于 `QueryPerformanceCounter` 与 Rust `Instant`，待 WGC 首帧屏幕纹理到达时才调用 `anchor_first_frame` 锚定 `t = 0`，统一扣减累计暂停时长 `total_paused_ns`（`docs/TDD.md:288-343`） | 无代码前置依赖 | 关键路径 |
| L0 基座层 | 共享数据模型与 IPC 契约 | 冻结 `*.xstudio/project.xsc`、`pointer.json`、21 个 `#[tauri::command]`、10 类后端事件与 15 类 `AppErrorCode`（`docs/TDD.md:443-743`） | `docs/PRD.md` 与 `docs/TDD.md` V1.0 | 关键路径 |
| L0 基座层 | 窗口隐身回读与内核 Job Object | 悬浮窗首次 `show()` 前调用 `SetWindowDisplayAffinity` 并回读核实 `0x00000011`（`docs/TDD.md:216-243`）；全局 Job Object 开启 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 绑定全部 `ffmpeg` 子进程（`docs/TDD.md:902-905`） | Windows 10 Build 19041+ SDK | 关键路径 |
| L1 采集层 | WGC 画面采集与实时 CFR 编码 | 显式关闭硬件光标与黄色边框（`WithoutCursor` / `WithoutBorder`），单显示器 `GetDpiForWindow` 换算与 `>= 160x120` 偶数对齐，按时钟理论帧差值喂入 `ffmpeg` 落盘 `raw_screen.mp4`（`docs/TDD.md:346-363`） | `RecordingClock`、Job Object、`256x256` 硬编探测 | 关键路径 |
| L1 采集层 | WASAPI 双路音频与静音保活 | 独立写入 48kHz `audio_sys.wav` 与 `audio_mic.wav`；同端点共享模式静音渲染流保活，配合 `max(device_buf*3, 4800)`（不少于 `100ms`）动态阈值补零及 `500ms` 热插拔重连（`docs/TDD.md:365-417`） | `RecordingClock`（恢复录制前排空硬件残留包） | 并行支路 |
| L1 采集层 | 按需鼠标钩子与 UIPI 穿透补采 | 仅在 `Recording` 态挂载 `WH_MOUSE_LL`（`catch_unwind` 保护，停录 `100ms` 内卸载）；`120Hz` 消费循环在超 `16ms` 无事件时调 `GetCursorPos` 穿透管理员窗口 UIPI 盲区，过滤悬浮岛矩形内点击（`docs/TDD.md:418-438`） | `RecordingClock`、悬浮岛物理矩形坐标 | 关键路径 |
| L2 算法层 | `autoZoomPlanner` 与 `pointerTrack` | 按 `stopTrigger` 条件剔除停止点击、`1.40s` 时间与视口空间聚类（`docs/TDD.md:750-768`）；`240Hz` 零相位双向二阶弹簧、`±0.18s` 五次多项式点击零残差锚点、跨切口 `±90ms` 平滑桥接（`docs/TDD.md:769-787`） | `src/core/types.ts`（零 DOM 依赖，可独立单测） | 关键路径 |
| L2 算法层 | `timelineOps` 与显式事务历史栈 | `0.60s` 最短切割保护、波纹删除多轨联动与 `< 0.60s` 残余缩放块清理、`Alt` 绕过磁吸、缩放时间锚点保持、`beginTransaction` / `commitTransaction` 单条撤销（`docs/TDD.md:788-807`） | `src/core/types.ts`、`docs/UI-DESIGN-SPEC.md` | 并行支路 |
| L2 合成层 | `renderCompositeFrame` 单一真源 | 严格按 6 层顺序绘制渐变背景、`20%` 最小可视边长保护、运镜与 3D 矩阵、圆角阴影、样机外框、源视频帧与高清 `Path2D` 矢量光标及涟漪（`docs/TDD.md:823-831`） | `pointerTrack`、`zoomInterpolator`、`tokens.css` | 关键路径 |
| L3 交付层 | 60 FPS 预览与同源 WebAudio 混音 | 独立 `requestAnimationFrame` 隔离 React 重渲染，`<video>` Seeking Coalescing 寻帧合并，双流式 `<audio>` 复现 `-35 dBFS` 原始人声侧链 Ducking（`docs/TDD.md:814-822`） | `assetProtocol` 动态单目录授权、`renderCompositeFrame` | 并行支路 |
| L3 交付层 | 专用导出 Worker 与硬编回退管线 | `exportWorker.ts` 驱动 `OffscreenCanvas` 合成，经 `127.0.0.1` 一次性令牌二进制流（`maxInFlight = 2`）送入 Rust FFmpeg，支持 4 组合混音、全 HEVC `hvc1` 与前 5 帧失败自动降级软编（`docs/TDD.md:832-901`） | `renderCompositeFrame`、Job Object、`hw_probe` | 关键路径 |
| L3 交付层 | Sidecar 捆绑与纯净沙盒安装包 | 静态捆绑裁剪版 `ffmpeg/ffprobe`、收紧 `capabilities/{recorder,editor}.json`、开启 Cargo `thin-LTO` 控制 `xstudio.exe <= 15 MB` 并构建 NSIS 安装包（`docs/TDD.md:250-260, 960-968`） | 全部业务代码与质量准出完成 | 关键路径 |

---

## 2. 项目阶段体系设计（5 大指定阶段 + 3 大补充护航阶段）

为兼顾研发推进速度与 Windows 原生音视频软件的交付稳定性，全周期按 **7 周（35 个工作日）** 规划为 **P0 至 P7 共 8 个阶段**。

### 2.1 阶段架构与产品管理补充说明

1. **核心必选五阶段的排序决策（`P1 MVP` -> `P2 Demo` -> `P3 增量期` -> `P4 优化期` -> `P6 验收期`）**：
   - 将 **Demo 期（P2）** 紧接在 **MVP 期（P1）** 之后、放在 **增量期（P3）** 之前。当 MVP 跑通「录制 -> 自动缩放 -> 剪辑 -> 导出」最短链路后，立即产出真机内部 Demo 供主人与产品设计总监实测运镜弹簧手感（`1.60x` 默认倍率、`0.70s` 推拉节奏、`0.70` 弹簧阻尼）与悬浮录制岛盲操顺手度。待核心物理手感校准锁定后，再进入增量期横向铺开区域框选、样机外框、多格式导出等全量功能，避免后期推翻底层状态机与插值参数。
2. **建议新增的三个关键工程护航阶段**：
   - **新增前置阶段 `P0 契约冻结与底层预研期`（置于 MVP 之前）**：解决四角色并行编码的接口阻塞，并在写业务 UI 前提前验证透明悬浮窗 `WDA_EXCLUDEFROMCAPTURE` 与鼠标穿透共存、Windows Job Object 子进程防孤儿销毁及 `256x256` 硬编探测三项系统级高风险机制。
   - **新增加固阶段 `P5 异常容错与高分屏加固期`（置于优化期与验收期之间）**：专门通过破坏性故障注入落地 `docs/PRD.md` 第 4 章定义的磁盘 `500MB / 200MB` 保护、音频外设热拔插 `500ms` 重连、目标窗口最小化与中途关闭自愈、4K 硬编前 5 帧崩溃自动降级软编以及异构多显示器高 DPI（`100% / 125% / 150% / 200%`）联调，防止未加固代码直接进入验收期引发大面积返工。
   - **新增收尾阶段 `P7 Sidecar 打包与纯净发布期`（置于代码验收准出之后）**：解决开发机全局环境变量掩盖依赖缺失的盲区，独立完成裁剪版 `ffmpeg/ffprobe` Sidecar 封装、Tauri 2 窗口最小权限收口、Release 二进制体积收敛（`<= 15 MB`）以及清空系统 `PATH` 的非管理员纯净 Windows 沙盒终验。

### 2.2 全周期进度总览表（35 工作日 / 7 周）

| 阶段编号与名称 | 阶段属性 | 周期排期 | 工期 | 核心里程碑产出 | 把关收口负责人 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `P0` 契约冻结与底层预研期 | PM 新增前置阶段 | 第 1 周（D1 至 D3） | 3 天 | Tauri 2 三窗口空壳、冻结版 `types.ts` 与 `schema.rs`、隐身与 Job Object 验证原型、`tokens.css` | 系统架构技术总监、客户端前端总监 |
| `P1` MVP 核心闭环期 | 指定核心阶段（MVP） | 第 1 至 2 周（D4 至 D10） | 7 天 | 全屏/单窗口无光标 60 FPS 录制、双 WAV 对齐采集、鼠标轨迹、自动运镜预览、主轨切割/波纹删除、1080p H.264 导出 | 系统架构技术总监、客户端前端总监 |
| `P2` Demo 演示与手感校准期 | 指定核心阶段（Demo） | 第 3 周初（D11 至 D12） | 2 天 | 首个内部真机可试用 Demo 包、3 类真实录屏样片、校准定稿的弹簧运镜与光标阻尼默认参数表 | 产品设计总监、主人试用拍板 |
| `P3` 增量功能补齐期 | 指定核心阶段（增量期） | 第 3 至 4 周（D13 至 D20） | 8 天 | 单屏自定义区域框选、UIPI 120Hz 穿透补采、全局热键与标记轨、全套美化/样机框/3D、侧链 Ducking、直存原片、4K/HEVC/M4A 导出 | 产品设计总监、双技术总监 |
| `P4` 性能与体验优化期 | 指定核心阶段（优化期） | 第 5 周（D21 至 D25） | 5 天 | 专用 `exportWorker.ts` 与回环二进制流（4K 内存 `<= 150MB`）、播放零 React 重渲染、Seeking 合并、切口 `±90ms` 光标桥接、`840x600` 响应式防裁切 | 客户端前端总监、系统架构技术总监 |
| `P5` 异常容错与高分屏加固期 | PM 新增加固阶段 | 第 6 周前半（D26 至 D28） | 3 天 | 磁盘 500/200MB 守护、热插拔 500ms 重连、窗口关闭自愈、硬编前 5 帧降级回退、125%/150%/200% 异构多屏联调 | 系统架构技术总监、质量与交付总监 |
| `P6` 量化质检与准出验收期 | 指定核心阶段（验收期） | 第 6 周后半至第 7 周初（D29 至 D32） | 4 天 | 6 套核心单测全绿、视听打板 `< 40ms` 报告、`ffprobe` 容器与 Ducking 断言报告、三档 DPI 靶标与隐身色差报告、21 条 AC 全通过记录 | 质量与交付总监（一票否决权） |
| `P7` Sidecar 打包与纯净发布期 | PM 新增交付阶段 | 第 7 周后半（D33 至 D35） | 3 天 | 捆绑精简 FFmpeg Sidecar、LTO 优化版 `xstudio.exe`（`<= 15MB`）、NSIS 安装包、无 PATH 纯净沙盒终验报告与 V1.0 正式 Tag | 质量与交付总监、主人终验发布 |

---

## 3. 各阶段详细任务拆解、角色分工与准出红线

### 3.1 P0 契约冻结与底层预研期（D1 至 D3，3 工作日）

- **阶段目标**：消除底层 Windows API 不确定性与跨团队接口歧义，建立可编译通过的前后端工程基座。
- **准入条件**：`docs/PRD.md`、`docs/UI-DESIGN-SPEC.md`、`docs/TDD.md` V1.0 已审定入库。
- **具体任务与角色分工**：
  1. `desktop-build-engineer`：初始化 Tauri 2 + React 19 + TypeScript 5 + Vite（Bun 1.4.3）工程骨架，按 `docs/TDD.md:204-211, 250-260` 配置 `recorder-island`、`region-selector`、`editor-main` 三窗口声明及 `src-tauri/capabilities/{recorder,editor}.json` 最小权限清单。
  2. `technical-director` + `frontend-editor-director`：联合审定并锁定 `src/core/types.ts`、`src-tauri/src/project/schema.rs`、`src-tauri/src/commands/error.rs`（15 类 `AppErrorCode`）与全部 IPC 命令空桩签名（`docs/TDD.md:506-743`）。
  3. `windows-capture-engineer`：完成透明悬浮窗预研，实测 `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` 设置后 `GetWindowDisplayAffinity` 回读等于 `0x00000011` 再 `show()`，并验证 `WebviewWindow::set_ignore_cursor_events` 切换点击穿透时不破坏 WebView2 `WS_EX_LAYERED` 透明合成层（`docs/TDD.md:216-248`）。
  4. `audio-media-engineer`：实装 `src-tauri/src/media/ffmpeg_cmd.rs`（`CREATE_NO_WINDOW` + 全局 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 绑定）与 `hw_probe.rs`（`256x256` 单帧实测探测 H.264/HEVC 硬件编码器，`docs/TDD.md:882-905`）。
  5. `timeline-workbench-engineer`：落地 `docs/UI-DESIGN-SPEC.md:142-358` 定义的完整浅色与深色 `src/styles/tokens.css` 变量表及 `public/fonts/` 阿里巴巴普惠体 3.0（55/65/75 三字重）本地字体加载。
- **总监收口准出红线（Exit Gate）**：
  - `cargo check` 与 `bun run typecheck`（`tsc --noEmit`）零错误通过。
  - 全屏录制实测验证预研悬浮窗在视频帧中 100% 隐身且周围无高斯阴影截断黑边（`docs/UI-DESIGN-SPEC.md:506-511`）。
  - 使用任务管理器强杀主进程时，派生的测试 `ffmpeg.exe` 子进程在毫秒级内被内核同步销毁，零残留进程。

### 3.2 P1 MVP 核心闭环期（D4 至 D10，7 工作日）

- **阶段目标**：跑通从待机悬浮岛选源开录、音画与鼠标同步落盘，到进入编辑器自动生成运镜缩放、完成切割与波纹删除并导出 1080p H.264 MP4 的端到端主干闭环。
- **准入条件**：P0 契约与隐身/进程守护基座通过双技术总监收口。
- **具体任务与角色分工**：
  1. `windows-capture-engineer`：实现两阶段零残留倒计时与 WGC 首帧锚定 `RecordingClock`（`docs/TDD.md:288-343`）；实现物理显示器与 `>= 160x120` 顶层窗口枚举及无光标无边框 WGC 60 FPS 捕获（`docs/TDD.md:346-359`）；实现录制期按需挂载 `WH_MOUSE_LL`（`100ms` 停录即卸）与基础 `pointer.json` 落盘（`docs/TDD.md:420-430`）。
  2. `audio-media-engineer`：实现麦克风采集与 `25Hz` 电平推送、WASAPI Loopback 同端点静音渲染保活流与 `>= 100ms` 动态兜底补零双 WAV 写盘（`docs/TDD.md:367-413`）；实现时钟差值驱动 CFR 实时编码 `raw_screen.mp4`（`docs/TDD.md:360-363`）、`*.xstudio/project.xsc` 原子保存加载及基础 1080p H.264 MP4 离线合成导出。
  3. `canvas-motion-engineer`：实现零 DOM 依赖的 `autoZoomPlanner.ts`（含 `stopTrigger` 条件剔除停止点击、默认 `1.60x` 与 `0.70s` 进出过渡，`docs/TDD.md:750-768`）、`pointerTrack.ts`（`240Hz` 零相位双向弹簧与 `±0.18s` 五次多项式点击零残差锚点，`docs/TDD.md:769-782`）以及基础 6 层 `compositeRenderer.ts` 与实时预览播放循环。
  4. `timeline-workbench-engineer`：开发 `RecorderIslandWindow.tsx`（待机选源、麦克风薄荷绿电平、系统音开关、3 秒倒计时遮罩、录制条暂停/停止、`RecordDoneCard.tsx`）与 `EditorMainWindow.tsx` 核心工作台（画布舞台、主视频轨与缩放轨渲染、`0.60s` 保护切割工具 `B`、波纹删除 `Delete`、`beginTransaction/commitTransaction` 撤销重做栈，`docs/TDD.md:788-807`）。
- **总监收口准出红线（Exit Gate）**：
  - 端到端实测：录制一段 30 秒包含系统播放声、麦克风解说与 5 次窗口点击的操作视频，暂停 3 秒后继续录制并停止，点击「进入编辑器自动运镜」自动生成缩放块，使用切割与波纹删除剪除中段后成功导出音画同步、无系统双光标重影的 1080p 60 FPS H.264 MP4。

### 3.3 P2 Demo 演示与手感校准期（D11 至 D12，2 工作日）

- **阶段目标**：通过真实场景试用检验产品核心生命力（运镜自然度与录制轻便感），在进入大规模增量开发前锁定物理曲线参数与交互微调项。
- **准入条件**：P1 MVP 端到端闭环通过双技术总监联调收口。
- **具体任务与角色分工**：
  1. `desktop-build-engineer` + `test-media-qa-engineer`：构建免命令行启动的内部 Demo 测试包，准备「IDE 代码编写演示」「浏览器多标签产品演示」「密集菜单点击演示」三组基准样片。
  2. `product-design-director` + `desktop-pm` + `desktop-ui-ux-designer`：陪同主人实测体验待机悬浮岛启动速度、录制状态条视觉低干扰性（单拍脉冲后常亮静止红点与秒级 `MM:SS` 计时器，`docs/PRD.md:146`）、自动缩放聚类节奏以及光标弹簧平滑跟随感。
  3. `canvas-motion-engineer`：根据 Demo 评审反馈微调 `smoothness` 到弹簧刚度/阻尼的映射系数、焦点防越界安全内边距（`safeInset = 0.12`）及点击后指针活动顺延静置时长（`0.55s`），冻结 V1.0 运镜手感基线。
- **总监收口准出红线（Exit Gate）**：
  - 产品设计总监出具手感与交互评审确认单，主人体验认可核心运镜效果与录制剪辑主路径，无架构级交互变更遗留。

### 3.4 P3 增量功能补齐期（D13 至 D20，8 工作日）

- **阶段目标**：在稳固的 MVP 骨架上，100% 补齐 `docs/PRD.md` V1.0 范围矩阵内的全部剩余必做功能与 `docs/UI-DESIGN-SPEC.md` 视觉细节。
- **准入条件**：P2 Demo 手感基线锁定。
- **具体任务与角色分工**：
  1. `windows-capture-engineer`：开发绑定单物理显示器的 `RegionSelectorWindow` 与 `GetDpiForWindow` 裁剪逻辑（`CaptureViewfinder` 四角圆弧取景框、暖陶橙描边、八手柄与尺寸胶囊 HUD，最小 `160x120`，`docs/PRD.md:135`、`docs/TDD.md:355`）；实装管理员窗口 UIPI 盲区 `120Hz / 16ms` `GetCursorPos` 自动轮询补偿与未钳制 `inBounds` 相对坐标（`docs/TDD.md:429-430`）；实装 `Ctrl+Alt+R` 与 `Ctrl+Alt+M` 全局热键作用域守卫及占用冲突查询 `get_hotkey_status`（`docs/TDD.md:432-438`）。
  2. `canvas-motion-engineer`：补齐 8 款预设背景色板、4 档画布比例 `220ms` 连续宽高变形（`16:9`、`9:16`、`1:1`、`4:3`）、`20%` 最小可视边长保护、Windows 11 现代标题栏与极简浏览器外框、屏幕 3D 透视矩阵（`docs/PRD.md:205-217`、`docs/TDD.md:817, 825-830`）；补齐 6 类系统矢量光标与聚光圆点重绘、速度倾角（最大 `9°`）、按下 `0.86` 微缩回弹与连续 `2.0s`（位移 `< 0.003`）静止 `200ms` 渐隐 / `120ms` 渐显（`docs/TDD.md:783-785`）。
  3. `timeline-workbench-engineer`：补齐独立标记轨（`26px`）与前后标记跳转、主轨 `100Hz` 音频峰值波形切换、缩放轨起止边缘拖拽与自动/固定焦点切换、`Alt` 键临时绕过 `8px` 磁吸、`Ctrl + 鼠标滚轮` 时间锚点保持缩放、左侧「片段 / 标记点」双标签可折叠导航栏、右侧钻取式检查器全部 6 个二级属性页与单段缩放详情页、顶部 4 套场景预设、浅深色主题即时切换、画布同步浮显数值胶囊、快捷键速查弹窗（全部 14 项 Windows 键位，`docs/PRD.md:298-318`）及待机岛打开 `*.xsc` 工程与编辑器「新建录制」双向闭环。
  4. `audio-media-engineer`：实装 `save_raw_recording`（`ffmpeg -c:v copy` 免重编码秒级混流双轨 WAV 输出有声原片 MP4，全程不唤醒编辑器主窗口，`docs/TDD.md:719`）；实装 4 种音轨存在性组合动态音频滤镜图与乘 `micVolume` 前的原始人声 `-35 dBFS` 侧链压缩 Ducking 及 `-1.0 dBTP` 真峰值限幅（`docs/TDD.md:868-878`）；补齐 1080p / 2K / 4K（4 种比例共 12 组偶数分辨率）、HEVC（全编码器强制 `-tag:v hvc1`）与 `256kbps` 仅音频 M4A 导出（`docs/PRD.md:279-280`、`docs/TDD.md:888-899`）。
- **总监收口准出红线（Exit Gate）**：
  - 产品设计总监与双技术总监逐项核对 `docs/PRD.md:22-35` 范围矩阵：6 大必做子模块与 14 项快捷键 100% 落地可用，6 项 Non-Goals 排除项零越界混入。

### 3.5 P4 性能与体验优化期（D21 至 D25，5 工作日）

- **阶段目标**：消除长视频与 4K 高分场景下的 UI 阻塞、内存暴涨与切口视觉闪烁，严格落实 DogSC 动效曲线与高分屏小窗口响应式防裁切规则。
- **准入条件**：P3 全量 V1.0 业务功能开发完成。
- **具体任务与角色分工**：
  1. `canvas-motion-engineer` + `audio-media-engineer`：将离线导出管线完整迁入专用 Web Worker（`src/renderer/exportWorker.ts`），接通 Rust FFmpeg 按 `TimelineClip` 流式解码供给源帧（及 `4MB` 分块 `mp4box` 备选流，严格在 `try...finally` 中执行 `videoFrame.close()` 防 GPU 纹理池耗尽）与 `127.0.0.1` 一次性 `authToken` 本地回环二进制流（有界在途帧背压 `maxInFlight = 2`），确保 4K 60 FPS 导出时主界面稳态 60 FPS 响应且全链路内存峰值 `<= 150 MB`（`docs/TDD.md:861-866`）。
  2. `canvas-motion-engineer`：实装预览期 React 零重渲染隔离（`15Hz` 文本时码节流）、时间标尺高频拖拽 `<video>` Seeking Coalescing 寻帧合并、双隐藏流式 `<audio>` + WebAudio 实时同源 Ducking（禁止 `decodeAudioData` 全量读入长 WAV）以及 `BoundedLruCache(capacity = 2)` 弹簧路径缓存（`docs/TDD.md:778, 814-822`）。
  3. `canvas-motion-engineer`：实装波纹删除切口前后 `[-0.09s, +0.09s]`（共 `180ms`）五次多项式光标坐标平滑桥接，并将点击涟漪与按压缩放严格隔离在当前所属片段 `[sourceStart, sourceEnd]` 内（`docs/PRD.md:186`、`docs/TDD.md:786`）。
  4. `timeline-workbench-engineer`：按 `docs/UI-DESIGN-SPEC.md:602-704` 校准 `840x600` 最小窗口与 1080p @ 150% DPI 下的响应式断点（顶栏长工程名省略号防挤出导出按钮、`<= 1280px` 左侧栏默认收起、`< 1120px` Overlay 抽屉侧栏、`< 580px` 播放栏图标化、扣除 32px 原生标题栏与总览条后的 `trackScale` 等比缩放保缩放轨 100% 可见），排查并清除 5 类高频交互上的违规 CSS `transition`，实装 `prefers-reduced-motion: reduce` 无障碍降级。
- **总监收口准出红线（Exit Gate）**：
  - 30 分钟长录屏工程在编辑器内连续播放与快速拖拽时间标尺稳态 60 FPS 无卡顿。
  - 执行 4K 60 FPS 导出期间，主窗口可流畅操作且点击「取消」在 `<= 1000 ms` 内终止子进程并删除 `.part.mp4`，WebView2 内存与 GPU 显存零持续增长。

### 3.6 P5 异常容错与高分屏加固期（D26 至 D28，3 工作日）

- **阶段目标**：对存储满盘、外设断连、目标窗口销毁、显卡硬编崩溃与跨屏异构 DPI 等极端边界执行故障注入与自愈加固。
- **准入条件**：P4 性能优化达标。
- **具体任务与角色分工**：
  1. `windows-capture-engineer`：实装并故障测试 `GetDiskFreeSpaceExW` 开录 `< 500 MB` 前置拦截与录制中每 `3s` 轮询 `< 200 MB` 自动安全停录封包（`docs/PRD.md:156`、`docs/TDD.md:285-287`）；验证被录单窗口中途最小化静态帧补发、目标窗口中途关闭 `1s` 内自动封包保存（`docs/PRD.md:152-153`）以及 `WDA_EXCLUDEFROMCAPTURE` 回读失败时自动隐藏录制岛收起至系统托盘降级保护（`docs/TDD.md:220`）。
  2. `audio-media-engineer`：实装并故障测试录制中途拔插 USB/蓝牙麦克风或切换默认扬声器（`AUDCLNT_E_DEVICE_INVALIDATED`）在 `500ms` 内自动重连补零并发射 `recorder://audio-alert`（`docs/TDD.md:415-417`）；实装无麦克风/无扬声器静音降级；实装采集与导出期硬编前 5 帧报错自动沿 `NVENC -> QSV -> AMF -> libx264/libx265` 透明降级从第 0 帧重跑（`docs/TDD.md:363, 900`）；实装导出前 `OutputFileLocked` 文件占用句柄预检以及应用启动清理残余 `*.xsc.tmp` 与 `*.part.mp4`（`docs/TDD.md:458, 725`）。
  3. `windows-capture-engineer` + `test-media-qa-engineer`：在主屏与左侧/上方负物理坐标副屏分别组合 `100%`、`125%`、`150%`、`200%` 异构 DPI 缩放，联调校准单屏框选与归一化鼠标坐标精度。
- **总监收口准出红线（Exit Gate）**：
  - 15 类 `AppErrorCode` 对应的故障注入场景全部触发优雅提示或自动降级自愈，零崩溃、零损坏视频容器、零系统鼠标钩子残留。

### 3.7 P6 量化质检与准出验收期（D29 至 D32，4 工作日）

- **阶段目标**：冻结业务代码，仅允许修复测试发现的缺陷，依靠自动化测试套件与 `ffprobe` / 像素分析脚本完成全部量化指标实测取证。
- **准入条件**：P5 异常加固完成，进入 Code Freeze。
- **具体任务与角色分工**：
  1. `test-media-qa-engineer`：执行并输出 `docs/TDD.md:921-931` 规定的 6 套核心自动化单测日志（`clock.rs`、`dpi.rs` 12 组奇偶极小边界表、`silence_filler.rs` 48ms 蓝牙缓冲防误补、`autoZoomPlanner.test.ts`、`pointerTrack.test.ts`、`timelineOps.test.ts`）。
  2. `test-media-qa-engineer`：运行内置视听打板测试页（跨越 3 秒完全静音与 2 秒暂停恢复并执行波纹删除后导出），用脚本提取闪光白帧与 `1000 Hz` 脉冲上升沿 `pts_time`，断言端到端音画偏差 `< 40 ms`（`docs/TDD.md:941-944`）；使用 `ffprobe 9.0.2` 与二进制 Box 扫描脚本校验 `yuv420p`、全 HEVC `codec_tag_string == "hvc1"`、`moov_offset < mdat_offset`、`astats` Ducking 区间下降 `9.0 ~ 14.0 dB` 且峰值 `<= -0.9 dBTP`、预览与导出同帧 `PSNR >= 38 dB`（`docs/TDD.md:936-947`）。
  3. `test-media-qa-engineer`：在 `125% / 150% / 200%` 三档 DPI 下执行 `#FF00FF / #00FF00 / #FF0000` 像素校准靶标测试（断言洋红越界像素计数 `= 0`、矢量光标热点误差 `<= 1.5` 物理像素）与 `#1E3A5F` 纯色背景隐身测试（断言最大单通道色差 `<= 2`，`docs/TDD.md:950-958`）。
  4. `qa-release-director`：逐条核对 `docs/PRD.md:321-358` 的 21 条 Given/When/Then 验收标准（`AC-1.1` 至 `AC-4D.2`）实测证据并督办缺陷清零。
- **总监收口准出红线（Exit Gate）**：
  - 质量与交付总监签发《V1.0 质量准出核验报告》，21 条 AC 用例与全部自动化断言 100% 通过且每项结论均附真实终端输出日志。

### 3.8 P7 Sidecar 打包与纯净发布期（D33 至 D35，3 工作日）

- **阶段目标**：产出无需配置任何外部开发环境的独立 Windows 安装包，完成纯净沙盒终验与 V1.0 基线归档。
- **准入条件**：获得 P6 质量与交付总监代码准出签字。
- **具体任务与角色分工**：
  1. `desktop-build-engineer`：将经 SHA-256 校验的精简版 `ffmpeg-x86_64-pc-windows-msvc.exe` 与 `ffprobe-x86_64-pc-windows-msvc.exe` 放入 `src-tauri/binaries/` 并配置 `bundle.externalBin`（`docs/TDD.md:962-964`）；复查生产构建 `assetProtocol` 静态作用域仅限 `$VIDEO/XStudio Projects/**` 且无任何危险通配权限（`docs/TDD.md:257-259`）。
  2. `desktop-build-engineer`：按 `docs/TDD.md:965-966` 启用 Cargo `[profile.release]`（`lto = "thin"`、`codegen-units = 1`、`opt-level = 3`、`strip = "symbols"`、`panic = "abort"`），产出 `xstudio.exe`（校验本体体积 `<= 15 MB`）与 NSIS 安装包。
  3. `test-media-qa-engineer` + `qa-release-director`：在清空系统与用户 `PATH` 中全部外部开发工具路径（无外部 `ffmpeg`、`rust`、`node`、`bun`）的标准非管理员 Windows 10/11 纯净环境中安装测试，完整跑通「区域与窗口录制 -> 暂停恢复与热键打点 -> 仅保存有声原片 -> 进入编辑器剪辑 -> 导出 H.264 / HEVC / M4A -> 强杀主进程验证零残留 `ffmpeg.exe` -> 卸载清理」（`docs/TDD.md:967-968`）。
- **总监收口准出红线（Exit Gate）**：
  - 纯净环境全链路零报错、零控制台黑框闪烁，质量与交付总监与主人共同确认签发 XStudio V1.0 正式版。

---

## 4. V1.0 之后的产品演进储备（承接 PRD 明确排除项）

为严格保护 V1.0 交付周期不被侵蚀，`docs/PRD.md:30-35` 明确排除的 Non-Goals 一律不在 P0 至 P7 期间混入代码库，统一归入 V1.0 发布后的后续独立增量周期按需立项：

| 后续规划版本 | 承接的 PRD Non-Goal 模块 | 核心技术储备方向 |
| :--- | :--- | :--- |
| `V1.1` 视觉表达增量版 | Non-Goal 4（原生 HTML 动效与外部素材库）+ Non-Goal 6（变速与定格帧） | 利用 WebView2 / `OffscreenCanvas` 同源渲染优势接入参数化 HTML 动效图层与贴图收藏库；扩展 `TimelineMap` 支持分段变速重采样与定格帧插入 |
| `V1.2` 智能口播字幕版 | Non-Goal 3（本机离线语音识别与双语字幕、SRT 导入导出） | 以按需下载插件包形式集成 `whisper.cpp` / `sherpa-onnx` 离线推理引擎，避免增大基础安装包体积，新增独立石板灰蓝字幕轨道（色板已预留在 `docs/UI-DESIGN-SPEC.md:95-110`） |
| `V1.3` 人像与 AI 协同版 | Non-Goal 1（摄像头画中画、美颜蒙版与悬浮提词器）+ Non-Goal 5（本地 AI CLI 助手与 MCP 协作） | 接入 Media Foundation 摄像头采集与 ONNX 轻量人像分割，新增隐身悬浮提词器；复刻 DogSC `Agent` / `MCP` 本地进程桥接协议，支持通过自然语言驱动时间线口播精剪 |
