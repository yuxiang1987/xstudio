# XStudio 技术设计文档（TDD）

版本：v1.0  
适用范围：XStudio Windows MVP（原生音视频与光标采集、多轨非线性剪辑、自动运镜与光标平滑、同源 60 FPS 预览与 FFmpeg 硬件编码导出）  
对标基准：DogSC `RecorderCore` 核心算法源码与 `prototype/index.html` 已确认交互原型

---

## 1. 系统总体架构与技术选型

### 1.1 本机已核实环境基线

XStudio 的构建、联调与自动化质检直接基于以下已核实的本机工具链版本，禁止在配置文件中降低目标平台基线或引入未经核实的外部运行时依赖。

| 类别 | 组件名称 | 已核实版本 / 规格 | 用途说明 |
| :--- | :--- | :--- | :--- |
| 操作系统 | Windows | `x86_64-pc-windows-msvc`（Windows 10 2004 Build 19041 及以上 / Windows 11） | WGC 画面采集、`WDA_EXCLUDEFROMCAPTURE` 窗口隐身、WASAPI 音频架构 |
| 原生编译器 | Rust / Cargo | `rustc 1.100.1`、`cargo 1.100.1` | Tauri 2 核心后端、原生系统 API 调用、多线程音视频管道 |
| C++ 生成工具 | MSVC | Visual Studio 生成工具 2026（MSVC） | Windows SDK 链接与 Rust 原生 crate 编译 |
| 前端运行时 | Node / Bun | `node v24.21.0`、`bun 1.4.3` | 前端依赖安装、脚本执行、Vitest / Bun 单元测试与 Vite 打包 |
| 宿主渲染引擎 | WebView2 | `159.0.4402.55` | Tauri 2 多窗口 UI 承载、Canvas 2D / OffscreenCanvas 渲染、WebCodecs 硬解 |
| 媒体编解码工具 | FFmpeg / FFprobe | `ffmpeg 9.0.2`、`ffprobe 9.0.2` | 采集期低开销实时落盘、导出期硬件编码混流、成片自动化参数核验 |

### 1.2 核心技术栈选型

1. 桌面应用框架采用 Tauri 2，利用多窗口管理能力同时承载悬浮录制岛、区域框选遮罩与主编辑器工作台。
2. 原生系统层采用 Rust（2021/2024 Edition），核心依赖包括 `windows`（官方 Win32 与 WinRT 绑定，覆盖 `SetWindowDisplayAffinity`、`WH_MOUSE_LL`、`GetCursorInfo`、`RegisterHotKey`、`GetDpiForMonitor`、WASAPI）、`windows-capture`（封装 Windows Graphics Capture D3D11 帧捕获会话）、`hound`（WAV 流式写盘）、`crossbeam-channel`（钩子与编码线程有界无锁队列）、`parking_lot`（低开销同步原语）以及 `serde` / `serde_json`。
3. 前端视图与交互层采用 React 19 + TypeScript 5 + Vite，使用 `bun 1.4.3` 管理依赖与构建脚本，使用 Zustand 维护编辑器面板与时间线状态，样式层直接继承 `prototype/index.html:8-62` 已验证的浅色与深色双主题 CSS 变量体系。
4. 预览与离线合成层采用 HTML5 Canvas 2D / `OffscreenCanvas` 纯函数同源渲染管线，结合 WebView2 `159.0.4402.55` 原生支持的 WebCodecs `VideoDecoder`（配合 `mp4box` 解复用本地 MP4）与 Web Audio API 双轨实时混音。

### 1.3 前后端职责边界与零帧 JSON IPC 准则

```mermaid
flowchart TB
    subgraph Frontend["WebView2 前端 (React 19 + TypeScript)"]
        UI["多窗口 UI 层<br/>RecorderIsland (+RecordDoneCard) / RegionSelector / EditorMain"]
        Store["Zustand 状态与显式事务历史栈<br/>ProjectSchema / RecorderState"]
        Core["纯算法核心 (src/core)<br/>autoZoomPlanner / pointerTrack / timelineOps"]
        Worker["同源合成与导出 Worker (src/renderer)<br/>renderCompositeFrame / exportWorker.ts"]
    end

    subgraph IPC["Tauri 2 通信边界"]
        Cmd["控制类 JSON Command / Event<br/>状态控制 / 元数据 / 25Hz 电平 / 进度"]
        Asset["Tauri asset:// 动态单目录授权协议<br/>预览期流式加载 raw_screen.mp4 & WAV"]
        LoopbackPipe["127.0.0.1 一次性令牌二进制流<br/>导出期 Worker 直连推送 RGBA 帧 (maxInFlight=2)"]
    end

    subgraph Backend["Rust 原生后端 (src-tauri)"]
        Clock["统一单调时钟 RecordingClock (WGC 首帧锚定)"]
        WGC["WGC 无光标无边框采集 + WDA 隐身回读校验"]
        Audio["WASAPI 麦克风 + Loopback 保活与动态缓冲补零"]
        Input["按需挂载 WH_MOUSE_LL + 120Hz UIPI 补采 + 作用域热键"]
        FFmpeg["FFmpeg 9.0.2 进程管线 (Job Object 防僵尸守护)<br/>实时编码 / 256x256 硬编探测与回退 / 离线混音压制"]
    end

    UI --> Store
    Store --> Core
    Core --> Worker
    UI <--> Cmd <--> Backend
    Asset --> Worker
    Worker --> LoopbackPipe --> FFmpeg
    Clock --> WGC
    Clock --> Audio
    Clock --> Input
    WGC --> FFmpeg
```

前后端严格遵循以下架构边界：

1. **严禁通过 Tauri JSON IPC 传输高分辨率视频帧**。Tauri 标准 JSON 命令仅用于传输轻量控制指令、设备列表、`project.xsc` 工程清单配置、`pointer.json` 轨迹数据以及 20Hz 至 25Hz 节流后的计时与音量电平。
2. 录制采集期，WGC 捕获的 D3D11 纹理在 Rust 进程内映射为紧凑字节流后，直接通过操作系统匿名管道写入采集期 `ffmpeg` 子进程 `stdin` 落盘为 `raw_screen.mp4`，视频帧全程不经过前端 WebView2。
3. 编辑预览期，前端通过 Tauri `convertFileSrc` 映射并经单目录动态授权的 `asset://localhost/...` 协议直接流式读取本地磁盘上的 `*.xstudio/raw_screen.mp4`、`audio_sys.wav` 与 `audio_mic.wav`。
4. 离线导出期，专用 Web Worker（`exportWorker.ts`）驱动 `OffscreenCanvas` 复用预览期同一套 `renderCompositeFrame` 函数逐帧产出紧凑 RGBA 字节流，通过 `start_export_session` 建立的 `127.0.0.1` 一次性鉴权令牌本地回环二进制流直接写入 Rust 导出会话与 `ffmpeg` 子进程 `stdin`（有界在途帧背压 `maxInFlight = 2`），全程绕开 WebView2 主界面线程，禁止 Base64 编码或 JSON 数值数组序列化。

---

## 2. 推荐工程目录结构与团队无冲突开发边界

### 2.1 目录结构设计

遵循 `AGENTS.md` 简单优先原则，按职责切分后端与前端模块，不设多余的中间抽象层：

```text
xstudio/
├── AGENTS.md
├── package.json
├── bun.lock
├── tsconfig.json
├── vite.config.ts
├── index.html                        # 多窗口共用 HTML 入口（按 window label 挂载对应根组件）
├── public/
│   └── fonts/                        # 本地打包界面与等宽数字字体资源
├── docs/
│   ├── UI-DESIGN-SPEC.md             # 视觉设计令牌与组件尺寸规范
│   └── TDD.md                        # 本技术设计文档
├── prototype/
│   └── index.html                    # 已验收交互原型基线（只读参考）
├── src/                              # 前端源码根目录
│   ├── main.tsx                      # 读取 getCurrentWebviewWindow().label 分发三窗口入口
│   ├── core/                         # 纯算法核心（零 DOM / 零 React 依赖，可独立单测）
│   │   ├── types.ts                  # ProjectSchema / PointerEvent / IPC 共享类型定义
│   │   ├── autoZoomPlanner.ts        # 对标 DogSC AutoZoomPlanner.swift 自动运镜规划
│   │   ├── pointerTrack.ts           # 对标 DogSC PointerTrack.swift 零相位弹簧与跨切口桥接
│   │   ├── zoomInterpolator.ts       # 弹簧与三次贝塞尔缩放插值器
│   │   ├── timelineOps.ts            # 分割（0.6s 保护）、波纹删除、边缘吸附、缩放锚点保持
│   │   ├── historyStack.ts           # beginTransaction / commitTransaction 显式事务历史栈
│   │   └── lruCache.ts               # 双槽容量缓存 BoundedLruCache
│   ├── renderer/                     # 同源画面合成与播放导出驱动
│   │   ├── compositeRenderer.ts      # renderCompositeFrame 纯渲染主入口（含最小可视边长保护）
│   │   ├── backgroundLayer.ts        # 8 套预设渐变背景绘制
│   │   ├── frameMockupLayer.ts       # 圆角阴影、Windows 11 标题栏、极简浏览器外框
│   │   ├── cursorVectorLayer.ts      # 矢量化光标、聚光圆点、倾角旋转、按压缩放、淡入淡出与涟漪
│   │   ├── playbackController.ts     # 独立 rAF 播放循环、Seeking 合并与流式 WebAudio 同源混音
│   │   ├── offlineExporter.ts        # 主线程导出会话控制器（管理 Worker 生命周期与进度同步）
│   │   └── exportWorker.ts           # 专用 Web Worker：流式帧接收 + OffscreenCanvas + 回环二进制推送
│   ├── windows/                      # Tauri 三窗口顶层视图与录制域悬浮组件
│   │   ├── RecorderIslandWindow.tsx  # 悬浮录制岛、配置气泡与打点 Toast（同隐身 HWND 承载）
│   │   ├── RecordDoneCard.tsx        # 录制完成采集摘要卡（仅保存有声原片 / 进入编辑器自动运镜）
│   │   ├── RegionSelectorWindow.tsx  # 单显示器物理像素区域框选、倒计时与穿透虚线框
│   │   └── EditorMainWindow.tsx      # 编辑器主工作台顶层装配
│   ├── editor/                       # 编辑器业务面板组件
│   │   ├── TopBar.tsx                # 工程标题、新建录制、撤销重做、场景预设、主题、导出入口
│   │   ├── LeftSidebar.tsx           # 「片段」与「标记点」双标签页侧栏
│   │   ├── StageViewport.tsx         # 预览 Canvas 容器（220ms 比例过渡）与实时倍率/帧率 HUD
│   │   ├── TransportBar.tsx          # 进度拖拽条、比例切换、3D 开关、播放控制、画质切换
│   │   ├── InspectorPanel.tsx        # 钻取式检查器（全片概览 + 二级属性页）
│   │   ├── TimelinePanel.tsx         # 多轨时间线（工具栏、时间标尺、标记轨、主轨道、缩放轨）
│   │   ├── ExportModal.tsx           # 导出配置、硬编状态提示与实时进度弹窗
│   │   └── ShortcutModal.tsx         # 快捷键速查弹窗
│   ├── store/                        # 状态与后端通信封装
│   │   ├── projectStore.ts           # 工程状态、时间线操作动作与自动保存触发器
│   │   ├── recorderStore.ts          # 录制岛状态与后端实时事件订阅
│   │   └── ipcClient.ts              # Tauri invoke 封装客户端
│   └── styles/
│       ├── tokens.css                # 严格对齐 UI-DESIGN-SPEC.md 的浅色/深色主题 CSS 设计令牌
│       └── global.css                # 基础排版与通用控件样式
└── src-tauri/                        # Rust 后端根目录
    ├── Cargo.toml                    # Release 开启 thin-LTO / strip / abort 优化配置
    ├── tauri.conf.json               # 多窗口声明、externalBin Sidecar 与最小 asset 协议配置
    ├── capabilities/                 # Tauri 2 多窗口最小权限隔离声明
    │   ├── recorder.json             # 仅授予 recorder-island 与 region-selector 采集侧权限
    │   └── editor.json               # 仅授予 editor-main 工程读写、对话框与导出权限
    ├── binaries/                     # Tauri Sidecar 外部二进制存放目录
    │   ├── ffmpeg-x86_64-pc-windows-msvc.exe
    │   └── ffprobe-x86_64-pc-windows-msvc.exe
    └── src/
        ├── main.rs
        ├── lib.rs                    # AppState、Job Object 初始化、隐身校验后显示、退出清理
        ├── clock.rs                  # RecordingClock 单调时钟（首帧锚定）与五态状态机
        ├── capture/                  # 屏幕采集与窗口隐身子系统
        │   ├── mod.rs
        │   ├── sources.rs            # 显示器与 >=160x120 可见顶层窗口枚举
        │   ├── dpi.rs                # 单显示器 GetDpiForWindow 换算与 >=160x120 偶数对齐
        │   ├── window_affinity.rs    # WDA_EXCLUDEFROMCAPTURE 设置、回读校验与托盘降级策略
        │   └── wgc_session.rs        # 无光标无边框 WGC 会话、磁盘空间守护、最小化补帧
        ├── input/                    # 全局鼠标轨迹与热键子系统
        │   ├── mod.rs
        │   ├── mouse_hook.rs         # 按需挂载 WH_MOUSE_LL（catch_unwind + 100ms 停录即卸）
        │   ├── cursor_probe.rs       # 120Hz 轨迹消费、UIPI 16ms 轮询补采与录制岛点击剔除
        │   └── hotkeys.rs            # RegisterHotKey 作用域守卫、占用检测与 Drop 确定性注销
        ├── audio/                    # 多源音频采集与静音补偿子系统
        │   ├── mod.rs
        │   ├── mic_capture.rs        # 麦克风采集、RecordingClock 对齐与断连重连
        │   ├── loopback_capture.rs   # WASAPI Loopback 采集 + 同端点静音渲染保活流
        │   ├── silence_filler.rs     # 动态缓冲阈值 max(buf*3, 4800) 兜底零帧填充器
        │   ├── level_meter.rs        # RMS / Peak 电平计算与 25Hz 事件节流器
        │   └── wav_writer.rs         # 48kHz 独立双轨 WAV 流式写盘与波形峰值提取
        ├── media/                    # FFmpeg 编解码子系统
        │   ├── mod.rs
        │   ├── ffmpeg_cmd.rs         # CREATE_NO_WINDOW + Job Object 防僵尸进程构建器
        │   ├── hw_probe.rs           # 1 帧 256x256 硬编实测探测与运行时自动降级控制器
        │   ├── realtime_encoder.rs   # 采集期 CFR 差值驱动编码管道与前 5 帧失败回退
        │   └── export_pipeline.rs    # 回环二进制帧接收、流式源帧解码、4 组合混音与免重编保存原片
        ├── project/                  # 工程文件序列化与磁盘管理
        │   ├── mod.rs
        │   ├── schema.rs             # ProjectSchema / PointerTrackFile 精简数据结构
        │   └── storage.rs            # *.xstudio/project.xsc 原子写盘、残余临时文件清理
        └── commands/                 # Tauri IPC 命令入口（按域拆分为独立文件防冲突）
            ├── mod.rs
            ├── error.rs              # AppError 与 AppErrorCode 统一序列化
            ├── capture_cmd.rs        # 采集源、磁盘预检、两阶段倒计时与录制控制命令
            ├── audio_cmd.rs          # 音频设备与波形峰值命令
            ├── project_cmd.rs        # project.xsc 打开（含动态 asset 授权）、保存、原片直存命令
            └── export_cmd.rs         # 硬编探测、文件锁预检、回环导出会话管理命令
```

### 2.2 四角色并行开发目录边界

阶段 C 并行编码时，四位执行工程师严格按以下文件归属边界修改代码，跨边界接口一律以本文档第 5 节数据模型与第 6 节 IPC 契约为准：

| 执行角色 | 允许新增与修改的独占路径 | 只读引用路径 |
| :--- | :--- | :--- |
| `windows-capture-engineer` | `src-tauri/src/clock.rs`、`src-tauri/src/capture/**`、`src-tauri/src/input/**`、`src-tauri/src/commands/capture_cmd.rs`、`src-tauri/capabilities/recorder.json` | `src-tauri/src/project/schema.rs`、`src-tauri/src/media/realtime_encoder.rs` |
| `audio-media-engineer` | `src-tauri/src/audio/**`、`src-tauri/src/media/**`、`src-tauri/src/project/**`、`src-tauri/src/commands/{audio_cmd,project_cmd,export_cmd,error}.rs`、`src-tauri/capabilities/editor.json` | `src-tauri/src/clock.rs` |
| `canvas-motion-engineer` | `src/core/{autoZoomPlanner,pointerTrack,zoomInterpolator,lruCache}.ts`、`src/renderer/**` | `src/core/types.ts`、`src/core/timelineOps.ts` |
| `timeline-workbench-engineer` | `src/core/{types,timelineOps,historyStack}.ts`、`src/windows/**`、`src/editor/**`、`src/store/**`、`src/styles/**`、`public/fonts/**`、`src/main.tsx` | `src/renderer/playbackController.ts`、`src/renderer/offlineExporter.ts` |

---

## 3. Tauri 2 多窗口架构与防录制隐身机制

### 3.1 三窗口职责与配置清单

应用在 `src-tauri/tauri.conf.json` 中声明三个窗口，共用同一个前端构建包，由 `src/main.tsx` 根据 `getCurrentWebviewWindow().label` 挂载对应根组件：

| 窗口 Label | `tauri.conf.json` 初始可见性 | 窗口属性配置 | 核心职责与生命周期 |
| :--- | :--- | :--- | :--- |
| `recorder-island` | `false`（通过隐身回读校验后由 Rust 调用 `show()` 显示） | `width: 480, height: 360`（透明画布容纳底部 56px 岛体、上方 280px 配置气泡、打点 Toast 及录制完成卡）、`decorations: false`、`transparent: true`、`alwaysOnTop: true`、`resizable: false`、`shadow: false` | 定位在目标显示器工作区底部居中偏上 28px 处。承载待机录制岛、录制中紧凑控制条以及停止录制后的 `RecordDoneCard.tsx`（提供「仅保存原片」与「进入编辑器自动运镜」两个出口）。录制停止后不提前唤醒 `editor-main`，仅在用户点击「进入编辑器自动运镜」或待机岛「打开已有工程」时才隐藏本窗口并唤醒 `editor-main`。 |
| `region-selector` | `false`（切至区域模式或倒计时阶段显示） | 每次仅绑定并铺满当前目标**单个物理显示器**的 `rcMonitor` 物理像素矩形、`decorations: false`、`transparent: true`、`alwaysOnTop: true`、`skipTaskbar: true` | 在待机区域模式下接收当前显示器内的鼠标拖拽，绘制最小 `160 × 120` 物理像素的选区虚线框并展示尺寸标签，在 3 秒倒计时阶段居中展示倒计时大字遮罩。进入 `Recording` 状态后立即调用 `WebviewWindow::set_ignore_cursor_events(true)` 切换为全窗鼠标点击穿透，仅保留选区外围虚线提示。 |
| `editor-main` | `false`（点击进入编辑器或打开 `*.xsc` 工程时显示） | `width: 1440, height: 900`、**`minWidth: 840, minHeight: 600`**（适配 1080p @ 150% DPI 屏幕扣除任务栏后的 `1280 × 672` 逻辑可用工作区）、`decorations: true`、`resizable: true`、`center: true` | 承载完整非线性剪辑工作台（顶部工具栏、左侧「片段 / 标记点」双标签侧栏、中央 60 FPS 预览画布与播放条、右侧钻取式检查器、底部三轨时间线及导出弹窗）。 |

### 3.2 防录制隐身保护、回读校验与统一鼠标穿透

为确保 `recorder-island`（含内部渲染的配置气泡、实时打点 Toast、`RecordDoneCard`）与 `region-selector` 虚线框绝不被 Windows Graphics Capture 录进 `raw_screen.mp4`，严格执行「先隐身校验、后显示」与「单隐身 HWND 内部弹层」两条纪律。

1. **先设置后回读校验再显示（严禁新建未隐身弹窗）**：
   - `recorder-island` 与 `region-selector` 在 `tauri.conf.json` 中初始均设为 `visible: false`。
   - Rust 启动钩子获取窗口原生 `HWND` 后，调用 `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`，并立即调用 `GetWindowDisplayAffinity(hwnd, &mut current)` 回读核实返回值严格等于 `0x00000011`，校验通过后再调用 `window.show()`。
   - 录制期间所有二级配置面板、打点 Toast 提示以及停止后的录制完成卡片全部在已通过校验的 `recorder-island` 既有 `HWND` 内部由 React DOM 渲染，严禁在录制期动态创建任何新的顶层原生窗口或系统子菜单。
   - **回读失败自动降级保护**：若在老旧显卡驱动或异常远程桌面会话下 `SetWindowDisplayAffinity` 返回错误或 `GetWindowDisplayAffinity` 回读值不等于 `0x00000011`，记录 `stealth_verified = false`。进入 `Recording` 态前自动调用 `recorder_island.hide()` 与 `region_selector.hide()` 完全隐藏悬浮窗口，并降级为通过系统托盘图标右键菜单及全局热键 `Ctrl+Alt+R` 控制停录，确保成片画面零 UI 污染。

```rust
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowDisplayAffinity, SetWindowDisplayAffinity, WINDOW_DISPLAY_AFFINITY,
};

pub const WDA_EXCLUDEFROMCAPTURE_RAW: u32 = 0x00000011;

pub fn apply_and_verify_exclude_from_capture(hwnd: HWND) -> bool {
    // SAFETY: hwnd 来自 Tauri 已创建的有效顶层窗口句柄，首次 show() 前调用
    unsafe {
        if SetWindowDisplayAffinity(hwnd, WINDOW_DISPLAY_AFFINITY(WDA_EXCLUDEFROMCAPTURE_RAW)).is_err() {
            return false;
        }
        let mut readback: u32 = 0;
        if GetWindowDisplayAffinity(hwnd, &mut readback).is_err() {
            return false;
        }
        readback == WDA_EXCLUDEFROMCAPTURE_RAW
    }
}
```

2. **统一使用 Tauri 2 内置 `set_ignore_cursor_events` 穿透机制**：
   - 禁止手写 Win32 `GetWindowLongPtrW / SetWindowLongPtrW(GWL_EXSTYLE)` 位运算清除 `WS_EX_LAYERED`（误清除 `WS_EX_LAYERED` 会直接破坏 WebView2 透明合成层导致窗口变成黑底块）。
   - `recorder-island` 外围透明阴影留白区域由前端监听指针相对岛体卡片矩形的命中状态，直接调用 `@tauri-apps/api/webviewWindow` 的 `getCurrentWebviewWindow().setIgnoreCursorEvents(ignore)`；`region-selector` 在 `Recording` 态同样由后端统一调用 `WebviewWindow::set_ignore_cursor_events(true)`，无需额外自定义穿透 IPC 命令。

### 3.3 Tauri 2 多窗口最小权限（Capabilities）与 Asset 作用域隔离

遵循 Tauri 2 安全模型，按窗口角色拆分 `src-tauri/capabilities/` 权限清单并收窄本地文件流访问边界：

1. **`src-tauri/capabilities/recorder.json`**（`windows: ["recorder-island", "region-selector"]`）：
   - 仅授予 `core:window:allow-set-ignore-cursor-events`、`core:window:allow-start-dragging`、`dialog:allow-open`、`dialog:allow-save`（供「打开已有工程」与「仅保存原片」选择路径）以及采集域命令白名单（`list_capture_sources`、`list_audio_devices`、`set_mic_preview`、`set_region_selector_state`、`switch_app_window`、`get_hotkey_status`、`start_recording`、`cancel_countdown`、`pause_recording`、`resume_recording`、`add_live_marker`、`stop_recording`、`save_raw_recording`）。
2. **`src-tauri/capabilities/editor.json`**（`windows: ["editor-main"]`）：
   - 仅授予编辑器窗口尺寸控制、`dialog:allow-open`、`dialog:allow-save` 以及编辑导出域命令白名单（`switch_app_window`、`load_project`、`load_pointer_track`、`load_waveform_peaks`、`save_project`、`probe_hardware_encoders`、`start_export_session`、`finish_export_session`、`cancel_export_session`）。
3. **`assetProtocol` 动态单目录最小授权**：
   - `tauri.conf.json` 中启用 `app.security.assetProtocol.enable = true`，静态 `scope` 仅包含默认工程根目录 `$VIDEO/XStudio Projects/**`，禁止配置 `**` 全盘通配符。
   - 当用户通过系统打开对话框选中任意外部磁盘目录下的 `project.xsc` 时，Rust `load_project` 在校验文件头合法后，获取其父目录 `project_dir` 并调用 `app_handle.asset_protocol_scope().allow_directory(&project_dir, false)` 动态授予该单个 `.xstudio` 目录只读流式访问权限。

---

## 4. 原生采集与统一单调时钟设计

### 4.1 统一单调时钟 `RecordingClock` 与状态机

多源异构采集（WGC 视频帧、WASAPI 系统音、麦克风、全局鼠标轨迹、`Ctrl+Alt+M` 手动打点）各自运行在独立操作系统线程与硬件时钟域中。若各模块自行计时或未统一扣减暂停区间，剪辑与导出必然出现音画错位和点击落点漂移。

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Countdown : start_recording (磁盘>=500MB, countdown=3s, 零磁盘/零进程/零钩子)
    Idle --> Recording : start_recording (磁盘>=500MB, countdown=0, 建目录起流 + WGC首帧锚定)
    Countdown --> Idle : cancel_countdown / Esc (内存直接复位, 磁盘零残留)
    Countdown --> Recording : 倒计时归零 (建 .xstudio 目录起流 + WGC首帧锚定 start_instant)
    Recording --> Paused : pause_recording (校验有效时长>0.1s, 记录 pause_began)
    Paused --> Recording : resume_recording (排空音频残留缓冲 + 累加 total_paused_ns)
    Recording --> Stopped : stop_recording / 目标窗口销毁 / 磁盘<200MB自动停录
    Paused --> Stopped : stop_recording / 磁盘<200MB自动停录
    Stopped --> Idle : 100ms内卸鼠标钩子, project.xsc 落盘并弹出 RecordDoneCard
```

`src-tauri/src/clock.rs` 与两阶段录制启动规范如下：

1. **磁盘空间预检与录制期轮询守护**：
   - 调用 `start_recording` 时，首先通过 Win32 `GetDiskFreeSpaceExW` 查询工程存储目标分区的当前用户可用字节数。若可用空间 `< 500 MB`（`524_288_000` 字节），立即中止并返回 `AppErrorCode::InsufficientDiskSpace`。
   - 进入 `Recording` 或 `Paused` 态后，后台守护任务每 `3s` 调用一次 `GetDiskFreeSpaceExW`。一旦监测到可用空间 `< 200 MB`（`209_715_200` 字节），立即自动执行安全停录收尾流程，发射带 `stopReason: 'lowDiskSpace'` 的 `recorder://state-changed` 事件并在 `RecordDoneCard` 中展示低空间停录提示，确保已录制的 `raw_screen.mp4` `moov` 索引与 `project.xsc` 完整封包不损坏。
2. **两阶段倒计时延迟初始化（取消零磁盘残留）与 WGC 首帧时钟锚定**：
   - 当 `countdownSec > 0` 时，第一阶段仅在内存中将状态机切换为 `Countdown` 并启动倒计时定时器，**严禁在磁盘上创建 `.xstudio` 目录、严禁拉起 `ffmpeg` 编码子进程、严禁挂载 `WH_MOUSE_LL` 鼠标钩子**。若用户在倒计时期间点击取消或按下 `Esc` 调用 `cancel_countdown`，仅停止内存定时器切回 `Idle`，磁盘不产生任何空文件夹或垃圾文件。
   - 倒计时归零（或 `countdownSec == 0` 直接开录）时执行第二阶段初始化：创建 `*.xstudio/` 工程目录、拉起采集期 `ffmpeg` 与 WASAPI 音频线程、挂载 `WH_MOUSE_LL` 鼠标钩子并启动 WGC 捕获会话。此时 `start_instant` 保持 `None`，待 **WGC 捕获回调交付第 1 帧有效屏幕纹理的时刻**调用 `clock.anchor_first_frame(frame_instant)` 正式将 `start_instant` 锚定为该帧到达时刻并开放音频与鼠标轨迹写盘，彻底消除 WGC 会话冷启动 `30~120ms` 等待期造成的首段黑帧与音画初相位偏移。
3. **底层时钟源与数据结构**：统一使用 Rust `std::time::Instant`（底层封装 `QueryPerformanceCounter` 与 `QueryPerformanceFrequency`）：

```rust
use parking_lot::RwLock;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RecorderPhase {
    Idle,
    Countdown,
    Recording,
    Paused,
    Stopped,
}

struct ClockInner {
    phase: RecorderPhase,
    start_instant: Option<Instant>, // 在 WGC 首帧就绪时锚定
    pause_began: Option<Instant>,
    total_paused_ns: u64,
    final_duration_ns: u64,
}

pub struct RecordingClock {
    inner: RwLock<ClockInner>,
}

impl RecordingClock {
    /// 供视频回调、音频写盘、鼠标消费线程与实时打点统一查询有效录制时间戳（单位：纳秒）
    /// 若当前未进入 Recording 或尚未完成 WGC 首帧锚定，返回 None，调用方直接丢弃该采样。
    pub fn sample_pts_ns(&self, event_instant: Instant) -> Option<u64> {
        let guard = self.inner.read();
        if guard.phase != RecorderPhase::Recording {
            return None;
        }
        let start = guard.start_instant?;
        if event_instant <= start {
            return Some(0);
        }
        let raw_ns = event_instant.duration_since(start).as_nanos() as u64;
        Some(raw_ns.saturating_sub(guard.total_paused_ns))
    }

    pub fn sample_pts_sec(&self, event_instant: Instant) -> Option<f64> {
        self.sample_pts_ns(event_instant)
            .map(|ns| ns as f64 / 1_000_000_000.0)
    }
}
```

4. **暂停保护阈值与恢复语义**：调用 `pause_recording` 时除校验当前状态为 `Recording` 外，必须校验当前累计有效录制时长 `sample_pts_sec(Instant::now()) > 0.1` 秒（不足 `0.1s` 时返回 `InvalidStateTransition`），防止开录首帧尚未写入时瞬时暂停导致空流异常。在 `Paused` 期间，视频、音频及鼠标事件均因 `sample_pts_ns` 返回 `None` 而静默丢弃。调用 `resume_recording` 时，**先通知 WASAPI 系统音与麦克风线程排空硬件端点内积压的旧缓冲包**，再累加 `total_paused_ns += resume_instant.duration_since(pause_began).as_nanos() as u64` 切回 `Recording`，保证暂停前后音画在 `effective_pts` 上无缝拼接。

### 4.2 WGC 画面采集与实时低开销管道编码

1. **无光标无边框会话配置**：
   - WGC 捕获会话初始化时，显式配置 `CursorCaptureSettings::WithoutCursor`（对应 WinRT `GraphicsCaptureSession.IsCursorCaptureEnabled = false`）与 `DrawBorderSettings::WithoutBorder`（对应 `IsBorderRequired = false`）。
   - 关闭硬件光标捕获确保系统原生鼠标图标不被烧录进 `raw_screen.mp4` 底片，从而允许编辑期自由隐藏光标、更换聚光圆点样式或放大光标而不出现双光标重影。

2. **三类采集源、单显示器 DPI 换算与 `160 × 120` 最小偶数尺寸约束**：
   - **显示器采集（`Display`）**：通过 `EnumDisplayMonitors` 与 `GetMonitorInfoW` 获取 `HMONITOR`、设备名称及物理像素矩形 `rcMonitor`。
   - **单窗口采集（`Window`）**：通过 `EnumWindows` 枚举可见、非最小化、标题非空且未带 `WS_EX_TOOLWINDOW` 的顶层 `HWND`，使用 `DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS)` 获取真实物理像素矩形，**直接过滤排除物理宽 `< 160` 或物理高 `< 120` 的微型悬浮窗与状态提示窗**。单窗口录制期间处理两类事件：
     - 目标窗口最小化（`IsIconic(hwnd) == true`）：采集线程保留最小化前最后一帧有效纹理，按 CFR 节拍持续向编码管道补发静态帧，同时发射 `recorder://target-window-alert`（`kind: 'minimized'`），窗口恢复后无缝接回实时纹理。
     - 目标窗口关闭销毁（触发 WGC `Closed` 回调或 `IsWindow(hwnd) == false`）：立即触发安全停录封包并发射 `recorder://target-window-alert`（`kind: 'closed'`），在 `recorder-island` 内展示 `RecordDoneCard`。
   - **区域采集（`Region`，单物理显示器绑定换算）**：`region-selector` 遮罩窗口每次仅绑定并铺满当前选定的单个目标显示器物理矩形 `rcMonitor`，前端选区框仅在该显示器边界内拖拽（最小逻辑尺寸对应物理 `160 × 120`）。Rust 侧直接对该遮罩窗口调用 `GetDpiForWindow(selector_hwnd) as f64 / 96.0` 获得精确单屏缩放因子 `dpi_scale`，将前端传回的窗口内局部无符号逻辑坐标 `(css_x, css_y, css_w, css_h)` 换算为目标显示器纹理内的局部无符号物理裁剪矩形：
     `crop_x = (css_x * dpi_scale).round() as u32`、`crop_y = (css_y * dpi_scale).round() as u32`，彻底规避跨异构 DPI 多屏幕虚拟桌面负坐标与缩放跳变导致的选区偏移。
   - **最小尺寸与偶数向下对齐**：所有采集模式送入编码器的物理宽高统一强制向下取偶数并满足 `160 × 120` 下限（避开硬件编码器最小分辨率限制并满足 `yuv420p` 偶数要求）：
     `aligned_w = (crop_w & !1).max(160)`，`aligned_h = (crop_h & !1).max(120)`。

3. **有界缓冲池、时钟差值 CFR 馈送与硬编失败实时降级**：
   - WGC D3D11 回调将 `DXGI_FORMAT_B8G8R8A8_UNORM` 纹理拷贝至 Staging Texture，剥离 `RowPitch` 行尾填充字节后写入 4 槽循环复用的预分配帧缓冲池（`crossbeam_channel::bounded(3)`），队列满时立即回收丢弃冗余帧，内存占用恒定。
   - **时钟差值驱动 CFR 馈送**：Windows 默认线程 `sleep` 精度约为 `15.6ms`，直接 `sleep(16ms)` 会导致 60 FPS 采集严重掉帧。编码馈送线程维护已写入总帧数 `written_video_frames: u64`，每次循环读取 `pts_ns = clock.sample_pts_ns(Instant::now())`，计算当前时刻理论应写总帧数 `target_frames = ((pts_ns as u128 * fps as u128) / 1_000_000_000) as u64`。当 `written_video_frames < target_frames` 时立即取出最新到达帧（无新帧则复用 `last_frame_buf`）写入 FFmpeg `stdin` 并递增 `written_video_frames`；当 `written_video_frames >= target_frames` 时仅执行 `1~2ms` 短睡眠让出时间片。
   - **采集编码参数与前 5 帧失败自动回退**：优先采用 `hw_probe.rs` 探测通过的首选 H.264 硬件编码器（如 `h264_nvenc -preset p1 -tune ull -rc constqp -qp 18 -g 30`）；若硬编进程在启动或写入前 5 帧内发生非零退出/管道断开（如显卡并发编码会话耗尽），`realtime_encoder.rs` 自动捕获错误并沿回退链切换至下一候选编码器（直至 `libx264 -preset ultrafast -crf 18 -g 30`），利用 `last_frame_buf` 从第 0 帧无缝重建 `raw_screen.mp4` 管道，录制不中断。

### 4.3 多源音频采集、静音保活流与设备热插拔容错

1. **双音轨独立落盘与麦克风时钟对齐**：
   - 系统声音内录保存为 `{project_dir}/audio_sys.wav`（`48000 Hz` 立体声 `16-bit PCM`），麦克风保存为 `{project_dir}/audio_mic.wav`（`48000 Hz` 单声道 `16-bit PCM`），编辑期可自由调节独立音量（`0%~150%`）与侧链人声压低。
   - `mic_capture.rs` 同步接入 `RecordingClock`：首包有效音频到达时根据 `clock.sample_pts_ns` 计算相对视频首帧的微秒偏移并补齐前导静音零帧；录制中途若麦克风驱动发生瞬时断流，同样按时钟差值补零，确保 `audio_mic.wav` 与 `raw_screen.mp4` 严丝合缝。
   - 麦克风电平每 `40ms`（`25Hz`）计算一次对数归一化值推送 `recorder://audio-level` 事件。

2. **WASAPI Loopback 静音渲染保活流 + 大缓冲安全补零防线**：
   - **第一重保障（同端点静音渲染保活流）**：启动 Loopback 采集的同时，在同一默认播放端点（`eRender, eConsole`）启动一路共享模式 `IAudioRenderClient` 保活线程，持续写入全 `0.0` 静音缓冲帧。该保活流对用户耳机/扬声器完全无声，但能促使 Windows 音频引擎混音器在系统无任何其他媒体发声时依然按固定硬件周期向 Loopback 推送静音数据包。
   - **第二重保障（动态高阈值兜底补零器 `silence_filler.rs`）**：蓝牙耳机或 HDMI 显示器音频端点的硬件缓冲周期可达 `30~60ms`，过小的 `20ms` 补零阈值会在正常硬件缓冲间隔内误插入零帧引发周期性爆音。兜底补零阈值动态设定为 `gap_threshold_frames = (device_buffer_frames_at_48k * 3).max(4800)`（即至少 `100ms` 持续无包才触发补零）：

```rust
let gap_threshold_frames: u64 = (device_buffer_frames_at_48k * 3).max(4_800);

loop {
    if stop_flag.load(Ordering::Acquire) {
        break;
    }
    // 恢复录制瞬间若置位了 drain_on_resume 标志，先排空暂停期硬件残留旧包
    if drain_flag.swap(false, Ordering::AcqRel) {
        while loopback_client.read_next_packet()?.is_some() {}
    }

    let now = Instant::now();
    while let Some(packet) = loopback_client.read_next_packet()? {
        if clock.sample_pts_ns(now).is_some() {
            if packet.is_silent_flag {
                wav_writer.write_zeros(packet.frames_at_48k * channels)?;
            } else {
                let resampled = resampler.process_to_48k(&packet.samples);
                wav_writer.write_samples(&resampled)?;
            }
            written_frames += packet.frames_at_48k as u64;
        }
    }

    // 仅当保活流异常失效或设备切换导致缺口超出 max(device_buf*3, 100ms) 时执行兜底补零
    if let Some(pts_ns) = clock.sample_pts_ns(Instant::now()) {
        let expected_frames = ((pts_ns as u128 * 48_000) / 1_000_000_000) as u64;
        if expected_frames > written_frames + gap_threshold_frames {
            let gap_frames = expected_frames - written_frames;
            wav_writer.write_zeros((gap_frames as usize) * channels)?;
            written_frames += gap_frames;
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(10));
}
// 停录收尾时按 clock.final_duration_ns 精确对齐最后尾帧
```

3. **音频设备热插拔自动重连（`AUDCLNT_E_DEVICE_INVALIDATED`）**：
   - 录制中若用户拔出 USB/蓝牙耳机或系统切换默认播放/录音设备，WASAPI 返回 `AUDCLNT_E_DEVICE_INVALIDATED`（`0x88890004`）。音频线程捕获该错误后不中断录制，立即释放失效 COM 接口并在 **`500ms` 内**重新调用 `IMMDeviceEnumerator::GetDefaultAudioEndpoint` 初始化新默认端点与重采样器（切换空窗期由 `RecordingClock` 差值自动补齐静音帧），同时发射 `recorder://audio-alert` 事件在悬浮岛提示设备已无缝切换。

### 4.4 按需挂载全局鼠标钩子、120Hz UIPI 穿透补采与作用域热键

1. **按需生命周期与 `catch_unwind` 零阻塞 `WH_MOUSE_LL`（`mouse_hook.rs`）**：
   - **严格按需挂载与 `100ms` 极速卸载**：应用启动、待机态、3 秒倒计时态以及编辑器剪辑态下**一律不挂载 `WH_MOUSE_LL` 钩子**（零系统输入钩子驻留）。仅在正式切入 `Recording` 态时拉起专用钩子线程调用 `SetWindowsHookExW(WH_MOUSE_LL, ...)`；一旦触发 `stop_recording` 进入收尾阶段，立即向钩子线程 `PostThreadMessageW(hook_tid, WM_QUIT, 0, 0)`，在 **`100ms` 内**完成 `UnhookWindowsHookEx` 并回收线程。
   - **FFI 异常安全与零阻塞队列**：全局无锁通道通过 `static RAW_MOUSE_CH: OnceLock<(Sender<RawMouseEvent>, Receiver<RawMouseEvent>)>` 初始化（容量 `16384`）。`low_level_mouse_proc` 顶层强制使用 `std::panic::catch_unwind` 保护，防止任何意外 panic 跨越 Win32 `extern "system"` 回调边界引发进程崩溃；内部仅读取 `MSLLHOOKSTRUCT.pt`、`wParam` 与 `Instant::now()` 执行 `try_send` 后立即调用 `CallNextHookEx` 返回。

2. **120Hz 消费线程、管理员窗口 UIPI 盲区轮询补采与真实框外坐标（`cursor_probe.rs`）**：
   - 消费线程按 **`8ms`（`120Hz`）** 固定节拍运行 `recv_timeout(Duration::from_millis(8))`：
     - 录制首帧锚定 `t = 0.0` 时主动采集一条起始 `move` 种子点（对齐 `PointerTrack.swift:134-135`）。
     - **完整保留五类事件**：将 `Move`、`LeftDown`、`RightDown`、`LeftUp`、`RightUp` 完整映射为 `move`、`leftClick`、`rightClick`、`leftUp`、`rightUp`（其中 `move` 事件按 `>= 4ms` 或位移 `>= 1px` 抽稀，四类按下/抬起按键事件 100% 保留精确时间戳），供后期按压缩放与拖拽时长分析。
     - **录制岛自身点击过滤**：维护 `recorder-island` 当前物理屏幕矩形 `island_phys_rect`。当 `recorder-island` 可见时，凡物理坐标 `(phys_x, phys_y)` 命中 `island_phys_rect` 内部的 `LeftDown / LeftUp / RightDown / RightUp`（例如用户点击悬浮岛上的暂停、打点或停止按钮），直接在采集侧丢弃，绝不作为演示点击写入 `pointer.json`。
     - **UIPI 权限隔离盲区 `16ms` 自动轮询补偿**：由于 XStudio 以普通用户权限运行，当鼠标移入管理员权限窗口（如任务管理器、管理员终端）上方时，Windows 用户界面特权隔离（UIPI）会静默拦截 `WH_MOUSE_LL` 钩子投递。当消费线程处于 `Recording` 态且距上一次收到钩子事件超过 **`16ms`** 时，自动回退调用不受 UIPI 限制的 `GetCursorPos` + `GetCursorInfo`，若物理位置相比上一采样点发生变化则补入一条 `move` 采样点，彻底消除管理员窗口上方的光标冻结断轨。
     - **6 类收敛光标形态与未钳制 `inBounds` 坐标**：每 `16ms` 或按键触发时调用 `GetCursorInfo`，将系统句柄收敛映射为 6 类标准枚举 `'arrow' | 'ibeam' | 'hand' | 'crosshair' | 'wait' | 'other'`。相对采集源物理矩形 `(src_x, src_y, src_w, src_h)` 计算**未钳制的真实相对坐标** `rx = (phys_x - src_x) as f64 / src_w as f64`、`ry = (phys_y - src_y) as f64 / src_h as f64`，同时记录布尔标记 `inBounds = (0.0..=1.0).contains(&rx) && (0.0..=1.0).contains(&ry)`，使窗口/区域录制下光标移出边界时自然滑出画面边缘，不会死贴在边框上滑动。

3. **热键独立线程、作用域守卫与状态查询（`hotkeys.rs`）**：
   - 全局热键线程与鼠标钩子生命周期完全解耦，随应用主进程启动驻留并在 `Drop` / `RunEvent::Exit` 时投递 `WM_QUIT` 确定性执行 `UnregisterHotKey`。
   - **严格作用域守卫**：
     - `Ctrl + Alt + R`：仅当① `recorder-island` 可见、未处于 `RecordDoneCard` 完成卡状态且 `phase == Idle`（触发开录），或② `phase == Recording || phase == Paused`（触发停录，记录 `stopTrigger = 'hotkey'`）时生效。当展示录制完成卡、`editor-main` 处于激活工作态或离线导出进行中时严格忽略该热键。
     - `Ctrl + Alt + M`：当 `phase == Recording` 时立即向 `RecordingClock` 取时写入实时标记点并发射 `recorder://live-marker-added`；当 `phase == Idle` 且 `editor-main` 处于激活聚焦态时，向 `editor-main` 发射 `editor://shortcut-add-marker` 事件在当前播放头处打点。
   - 若启动时某个热键已被其他软件占用，不阻塞应用启动，将冲突结果存入 `HotkeyRegistryState` 供前端调用 `get_hotkey_status` 查询并在悬浮岛配置面板展示提醒。

---

## 5. 工程文件结构与 TypeScript / Rust 共享数据模型

### 5.1 `*.xstudio` 工程目录与 `project.xsc` 清单规范

每个录制或保存的工程对应磁盘上一个以 `.xstudio` 为后缀的文件夹（默认存放于用户视频目录下的 `Videos/XStudio Projects/<YYYYMMDD_HHmmss>.xstudio/`），目录内的工程主清单文件统一命名为 **`project.xsc`**，以便用户在 Windows 原生文件打开对话框中按 `*.xsc` 扩展名过滤并直接双击或选中单文件载入整套同目录媒体：

```text
20261217_143022.xstudio/
├── project.xsc           # 工程主清单（JSON UTF-8 格式：剪辑片段、缩放块、标记点、美化、光标与混音配置）
├── raw_screen.mp4        # WGC 无光标无边框采集期编码的高画质短 GOP 视频原片
├── audio_sys.wav         # 48kHz 系统回环独立音轨（含保活与补零对齐；关闭系统音时不存在）
├── audio_mic.wav         # 48kHz 麦克风独立音轨（含首帧时钟对齐；关闭麦克风时不存在）
├── pointer.json          # 120Hz 归一化鼠标轨迹、五类按键事件、inBounds 与系统光标形态序列
└── waveform_peaks.json   # 100Hz 预提取音频包络数组 [0..1]，加速时间线波形渲染
```

1. **`project.xsc` 原子替换写盘**：每次保存先序列化并刷盘（`File::sync_all`）至同目录下的临时文件 `project.xsc.tmp`，随后调用 `std::fs::rename("project.xsc.tmp", "project.xsc")` 原子覆盖目标清单。
2. **启动与载入期残余临时文件清理**：应用启动扫描默认工程根目录及调用 `load_project` 打开任意工程目录时，自动清理异常断电遗留的 `*.xsc.tmp` 与 `*.part.mp4` 半成品临时文件。

### 5.2 TypeScript 数据模型定义（`src/core/types.ts`）

遵循 `AGENTS.md` 简单优先准则，剔除所有未在 UI 暴露的投机性配置字段。Rust 端 `src-tauri/src/project/schema.rs` 使用 `#[derive(Serialize, Deserialize, Clone, Debug)]` 与 `#[serde(rename_all = "camelCase")]` 严格镜像以下全部字段与枚举值。

```typescript
export interface NormalizedPoint {
  x: number; // 相对采集源宽度的浮点坐标（框内为 [0.0, 1.0]，移出窗口/选区边界时保留真实框外值）
  y: number; // 相对采集源高度的浮点坐标
}

export type CursorKind = 'arrow' | 'ibeam' | 'hand' | 'crosshair' | 'wait' | 'other';

export type PointerEventKind = 'move' | 'leftClick' | 'rightClick' | 'leftUp' | 'rightUp';

export type StopTrigger = 'islandButton' | 'hotkey' | 'targetClosed' | 'lowDiskSpace';

export interface PointerEventRecord {
  time: number;            // 相对 raw_screen.mp4 首帧锚点的有效录制秒数 (>= 0)
  location: NormalizedPoint;
  inBounds: boolean;       // 0 <= location.x <= 1 && 0 <= location.y <= 1
  kind: PointerEventKind;
  cursorKind?: CursorKind; // 采集期 GetCursorInfo 识别并收敛的 6 类系统光标形态
}

export interface PointerTrackFile {
  schemaVersion: 1;
  captureWidth: number;
  captureHeight: number;
  stopTrigger: StopTrigger;
  events: PointerEventRecord[];
}

export interface SourceMediaInfo {
  videoFile: string;              // 固定相对路径 "raw_screen.mp4"
  systemAudioFile: string | null; // "audio_sys.wav" 或 null
  micAudioFile: string | null;    // "audio_mic.wav" 或 null
  pointerFile: string;            // "pointer.json"
  waveformFile: string | null;    // "waveform_peaks.json" 或 null
  width: number;                  // 原片物理像素宽度（偶数，>= 160）
  height: number;                 // 原片物理像素高度（偶数，>= 120）
  fps: 30 | 60;
  durationSec: number;            // 原片有效总时长（秒）
  hasSystemAudio: boolean;
  hasMicAudio: boolean;
}

/**
 * 主轨道视频片段（对标 DogSC ProjectTimeline.swift:89-146 RecordingSegment）
 * 数组排列顺序即输出时间线顺序，outputStart 由前序片段累加 (sourceEnd - sourceStart) 派生，
 * 从结构根源消除切割与波纹删除后的时间轴缝隙或重叠不一致。
 */
export interface TimelineClip {
  id: string;
  label: string;
  sourceStart: number; // 在 raw_screen.mp4 中的起点秒数
  sourceEnd: number;   // 在 raw_screen.mp4 中的终点秒数 (sourceEnd - sourceStart >= 0.60)
}

export interface Marker {
  id: string;
  time: number;   // 输出时间轴上的位置（秒）
  label: string;
}

export type ZoomFocusMode = 'auto' | 'fixed';
export type ZoomOrigin = 'automatic' | 'manual';
export type ZoomEasing = 'spring' | 'cubic' | 'linear';
export type ZoomMotionType = '2d' | '3d';
export type Motion3DIntensity = 'subtle' | 'default' | 'strong';
export type Motion3DTiltPreset = 'auto' | 'left' | 'right' | 'top' | 'bottom' | 'custom';

/**
 * 运镜缩放块（统一承载 2D 平面缩放与 3D 空间运镜）
 * [startTime, endTime] 直接定义为时间线上的完整视觉起止边界（包含推近、停留与拉远回归全过程）。
 * 单块最短允许时长为 0.60s（手动新增默认跨度 2.80s）；
 * 渲染解算时推近与拉远时长动态钳制为 min(enterOrExitDuration, (endTime - startTime) * 0.45)。
 */
export interface ZoomClip {
  id: string;
  startTime: number;               // 输出时间轴上的完整缩放块起始秒数（推近起点）
  endTime: number;                 // 输出时间轴上的完整缩放块结束秒数（拉远回归终点，endTime - startTime >= 0.60）
  enterDuration: number;           // 期望推近过渡时长（慢 1.10s / 中 0.70s / 快 0.45s / 极快 0.25s）
  exitDuration: number;            // 期望拉远回归时长（同上）
  scale: number;                   // 放大倍率 [1.00, 4.00]，默认 1.60（1.00 支持纯 3D 透视）
  mode: ZoomFocusMode;             // 'auto' 跟随平滑光标，'fixed' 锁定 focus 坐标并开放手动偏移
  focus: NormalizedPoint;
  origin: ZoomOrigin;
  easing: ZoomEasing;
  motionType?: ZoomMotionType;     // '2d'（默认）或 '3d'
  intensity?: Motion3DIntensity;   // 'subtle' (±7°) | 'default' (±13°) | 'strong' (±20°)
  tiltPreset?: Motion3DTiltPreset; // 'auto' | 'left' | 'right' | 'top' | 'bottom' | 'custom'
  rotateX?: number;                // 自定义俯仰角 [-25, 25] 度
  rotateY?: number;                // 自定义偏航角 [-25, 25] 度
  rotateZ?: number;                // 自定义滚转角 [-15, 15] 度
  offsetX?: number;                // 手动空间 X 偏移 [-0.35, 0.35]（画布宽占比）
  offsetY?: number;                // 手动空间 Y 偏移 [-0.35, 0.35]（画布高占比）
}

export type AspectRatioPreset = '16:9' | '9:16' | '1:1' | '4:3';
export type FrameStyle = 'none' | 'win11' | 'browser';
export type BackgroundPresetId =
  | 'ocean'
  | 'cobalt'
  | 'sunset'
  | 'forest'
  | 'warmpaper'
  | 'slate'
  | 'violet'
  | 'mint';

export interface AppearanceConfig {
  backgroundId: BackgroundPresetId;
  aspectRatio: AspectRatioPreset;
  padding: number;         // [0, 110] 基准 1280 宽度下的留白像素，默认 54
  cornerRadius: number;    // [0, 32] 圆角半径，默认 16
  shadowIntensity: number; // [0, 80] 阴影强度百分比，默认 38
  frameStyle: FrameStyle;  // 样机外框，默认 'win11'
  tilt3D: boolean;         // 3D 透视姿态开关，默认 false
}

export type CursorRenderStyle = 'system' | 'dot' | 'hidden';

/**
 * 光标渲染与平滑配置（仅持久化 UI 实际暴露的 5 项属性；
 * 底层弹簧刚度、阻尼、倾角强度、按下缩放与 2.0s 静止阈值由 smoothness 按纯函数确定性派生）
 */
export interface CursorConfig {
  style: CursorRenderStyle; // 默认 'system'
  scale: number;            // [0.80, 2.40]，默认 1.35
  smoothness: number;       // [0.00, 1.00] 按 0.05 步进量化，默认 0.70
  clickRipple: boolean;     // 点击涟漪开关，默认 true
  autoHideIdle: boolean;    // 静止 2 秒自动淡出隐藏开关，默认 false
}

export interface AudioMixConfig {
  systemVolume: number;    // [0, 150] 百分比，默认 90
  micVolume: number;       // [0, 150] 百分比，默认 100
  duckingEnabled: boolean; // 人声说话时自动压低系统音，默认 true
}

export type ExportFormat = 'mp4_h264' | 'mp4_hevc' | 'm4a_audio';
export type ExportResolution = '1080p' | '2k' | '4k';

export interface ExportConfig {
  format: ExportFormat;         // 默认 'mp4_h264'
  resolution: ExportResolution; // 默认 '1080p'
  fps: 30 | 60;                 // 默认 60
}

export interface ProjectSchema {
  schemaVersion: 1;
  projectId: string;
  title: string;
  createdAt: string; // ISO-8601
  updatedAt: string; // ISO-8601
  sourceMedia: SourceMediaInfo;
  clips: TimelineClip[];
  markers: Marker[];
  zooms: ZoomClip[];
  appearance: AppearanceConfig;
  cursor: CursorConfig;
  audioMix: AudioMixConfig;
  exportPreset: ExportConfig;
}
```

### 5.3 Rust 核心 Schema 映射示例（`src-tauri/src/project/schema.rs`）

```rust
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineClip {
    pub id: String,
    pub label: String,
    pub source_start: f64,
    pub source_end: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorConfig {
    pub style: String,
    pub scale: f64,
    pub smoothness: f64,
    pub click_ripple: bool,
    pub auto_hide_idle: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSchema {
    pub schema_version: u32,
    pub project_id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub source_media: SourceMediaInfo,
    pub clips: Vec<TimelineClip>,
    pub markers: Vec<Marker>,
    pub zooms: Vec<ZoomClip>,
    pub appearance: AppearanceConfig,
    pub cursor: CursorConfig,
    pub audio_mix: AudioMixConfig,
    pub export_preset: ExportConfig,
}
```

---

## 6. Tauri IPC 契约全表

### 6.1 统一结构化错误码枚举（`commands/error.rs`）

所有 `#[tauri::command]` 统一返回 `Result<T, AppError>`。`AppError` 序列化为 `{ code: AppErrorCode, message: string, detail?: string }`，前端按 `code` 精确展示中文提示并执行恢复逻辑：

```rust
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AppErrorCode {
    CaptureSourceNotFound,     // 指定的显示器或窗口 HWND 已不存在
    CaptureTargetClosed,       // 录制目标窗口已关闭
    WgcInitFailed,             // Windows Graphics Capture 会话或 D3D11 设备初始化失败
    InvalidRegionBounds,       // 框选区域或窗口小于 160x120 物理像素，或超出目标显示器边界
    InsufficientDiskSpace,     // 开录预检目标分区可用磁盘空间小于 500 MB
    AudioDeviceUnavailable,    // 麦克风或 WASAPI 默认播放端点不可用
    MouseHookInstallFailed,    // SetWindowsHookExW(WH_MOUSE_LL) 挂载失败
    HotkeyConflict,            // Ctrl+Alt+R 或 Ctrl+Alt+M 已被其他进程占用
    FfmpegNotFound,            // Sidecar 路径与本机 PATH 均未找到 ffmpeg/ffprobe
    EncoderInitFailed,         // 全部软硬件编码器回退链均启动失败或管道异常断开
    OutputFileLocked,          // 导出或原片另存目标文件正被外部播放器或其他进程独占锁定
    ExportCancelled,           // 用户主动取消导出
    ProjectIoError,            // *.xstudio 目录或 project.xsc 读写失败
    SchemaVersionMismatch,     // project.xsc 版本不受当前客户端支持
    InvalidStateTransition,    // 状态机非法调用（例如录制不足 0.1s 调用 pause 或在 Idle 态调用 stop）
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub code: AppErrorCode,
    pub message: String,
    pub detail: Option<String>,
}
```

### 6.2 `#[tauri::command]` 命令全表

| 命令名称 | 所属模块 | 请求参数（TypeScript 视图） | 返回值类型 | 职责说明 |
| :--- | :--- | :--- | :--- | :--- |
| `list_capture_sources` | `capture_cmd` | `void` | `{ displays: DisplayInfo[], windows: WindowInfo[] }` | 枚举全部物理显示器（含 `monitorId`、`rcMonitor`、`dpiScale`、是否主屏）与物理尺寸 `>= 160×120` 的可见顶层窗口 |
| `list_audio_devices` | `audio_cmd` | `void` | `{ mics: AudioDeviceInfo[], hasDefaultLoopback: boolean }` | 枚举可用麦克风输入设备列表与默认系统输出端点状态 |
| `set_mic_preview` | `audio_cmd` | `{ enabled: boolean, deviceId: string \| null }` | `void` | 在悬浮录制岛待机态开启或关闭麦克风低功耗电平监听 |
| `get_hotkey_status` | `capture_cmd` | `void` | `{ toggleRecOk: boolean, liveMarkerOk: boolean, conflicts: string[] }` | 查询全局热键 `Ctrl+Alt+R` 与 `Ctrl+Alt+M` 注册状态与占用冲突列表 |
| `set_region_selector_state` | `capture_cmd` | `{ visible: boolean, monitorId?: string, passthrough: boolean }` | `void` | 将 `region-selector` 绑定铺满指定单个物理显示器 `rcMonitor`，控制显隐与 `set_ignore_cursor_events` 穿透 |
| `switch_app_window` | `capture_cmd` | `{ target: 'recorder' \| 'editor', projectFilePath?: string, autoPlanZoom?: boolean }` | `void` | 在悬浮录制岛与主编辑器窗口之间切换显隐与焦点；切入 `editor-main` 时按需发射 `editor://open-project` |
| `start_recording` | `capture_cmd` | `StartRecordingRequest`（含 `source`、`fps: 30\|60`、`countdownSec: 0\|3`、`captureSystemAudio: boolean`、`micDeviceId: string \| null`） | `{ sessionId: string }` | 预检可用磁盘 `>= 500 MB`；`countdownSec > 0` 时仅进入零磁盘内存倒计时，归零后建 `.xstudio` 目录、起流并在 WGC 首帧到达时锚定 `RecordingClock` |
| `cancel_countdown` | `capture_cmd` | `void` | `void` | 在 3 秒倒计时阶段取消开录并退回 `Idle`（磁盘零残留） |
| `pause_recording` | `capture_cmd` | `void` | `void` | 校验有效录制时长 `> 0.1s` 后暂停录制时钟 |
| `resume_recording` | `capture_cmd` | `void` | `void` | 先排空 WASAPI 硬件残留缓冲包，再累加暂停时长切回 `Recording` |
| `add_live_marker` | `capture_cmd` | `{ label?: string }` | `Marker` | 在录制进行中读取 `RecordingClock` 当前有效秒数记录实时标记点 |
| `stop_recording` | `capture_cmd` | `void` | `RecordingSummary`（含 `projectFilePath`、`projectDir`、`durationSec`、`pointerSampleCount`、`clickCount`、`liveMarkerCount`、`stopReason`） | `100ms` 内卸载鼠标钩子，安全收尾 FFmpeg `stdin`、对齐音频尾帧、写入 `pointer.json` 与 `project.xsc`，返回摘要供 `recorder-island` 内 `RecordDoneCard` 展示（不提前显示 `editor-main`） |
| `save_raw_recording` | `project_cmd` | `{ projectFilePath: string, targetMp4Path: string }` | `{ outputPath: string, fileSizeBytes: number }` | 供录制完成卡「仅保存原片」调用：预检目标文件未锁定后，调用 FFmpeg `-c:v copy` 免重编码拷贝 `raw_screen.mp4` 视频流并混入已启用的 `audio_sys.wav` / `audio_mic.wav`（`-c:a aac -b:a 192k -movflags +faststart`），完成后重置回待机岛 `Idle` |
| `load_project` | `project_cmd` | `{ projectFilePath: string }` | `{ project: ProjectSchema, assetUrls: ProjectAssetUrls }` | 接收 `project.xsc` 文件绝对路径，清理同目录残余 `.tmp`/`.part.mp4`，对父目录执行 `assetProtocol` 动态单目录授权，校验并返回工程数据与 `asset://` 媒体路径 |
| `load_pointer_track` | `project_cmd` | `{ projectFilePath: string }` | `PointerTrackFile` | 读取与 `project.xsc` 同目录下的 `pointer.json` 完整指针轨迹 |
| `load_waveform_peaks` | `audio_cmd` | `{ projectFilePath: string, bucketCount: number }` | `{ peaks: number[] }` | 读取或首次生成 100Hz 归一化音频峰值数组供时间线主轨道绘制波形 |
| `save_project` | `project_cmd` | `{ projectFilePath: string, project: ProjectSchema }` | `{ updatedAt: string }` | 执行 `project.xsc.tmp` 刷盘 + `rename` 原子覆盖保存 `project.xsc` |
| `probe_hardware_encoders` | `export_cmd` | `{ forceRefresh?: boolean }` | `HardwareEncoderReport` | 执行 `256×256` 单帧实测探测，返回本机可用的 H.264 / HEVC 硬编列表与首选编码器 |
| `start_export_session` | `export_cmd` | `StartExportRequest`（含 `projectFilePath`、`outputPath`、`width`、`height`、`fps`、`format`、`totalFrames`、`clips`、`audioMix`） | `{ exportId: string, frameStreamPort: number, authToken: string, selectedEncoder: string }` | 预检 `outputPath` 未被锁定（否则返回 `OutputFileLocked`），拉起绑定了 Job Object 的导出 FFmpeg 子进程与 `127.0.0.1` 一次性令牌二进制帧流服务（`m4a_audio` 模式直接后台完成音频导出） |
| `finish_export_session` | `export_cmd` | `{ exportId: string }` | `{ outputPath: string, fileSizeBytes: number }` | 关闭二进制帧接收流与 FFmpeg `stdin`，等待 `exit code == 0` 后将 `.part.mp4` 原子重命名为目标成片路径 |
| `cancel_export_session` | `export_cmd` | `{ exportId: string }` | `void` | 中止导出流，终止 FFmpeg 子进程并立即删除 `.part.mp4` 半成品文件 |

### 6.3 后端向前端发射的 Events 全表

| Event 名称 | 发射频率 | Payload 类型定义 | 订阅窗口与用途 |
| :--- | :--- | :--- | :--- |
| `recorder://state-changed` | 状态变更即时 | `{ phase: 'idle' \| 'countdown' \| 'recording' \| 'paused' \| 'stopped', countdownRemaining?: number, stopReason?: StopTrigger, summary?: RecordingSummary }` | `recorder-island`、`region-selector` 同步 UI 状态、穿透模式与自动停录完成卡（含 `< 200 MB` 低磁盘空间自动停录） |
| `recorder://tick` | 20Hz（录制中） | `{ elapsedSec: number, clickCount: number, markerCount: number }` | `recorder-island` 刷新 `00:00.00` 单调计时器与打点徽标 |
| `recorder://audio-level` | 25Hz（监听/录制中） | `{ micLevel: number, sysLevel: number }` | `recorder-island` 刷新麦克风实时跳动绿条 |
| `recorder://audio-alert` | 设备变更即时 | `{ stream: 'mic' \| 'system', status: 'reconnected' \| 'lost', deviceName?: string }` | `recorder-island` 提示音频外设热插拔 `500ms` 自动重连状态 |
| `recorder://live-marker-added` | 触发即时 | `{ marker: Marker, totalCount: number }` | `recorder-island` 在同一隐身 HWND 内展示打点 Toast 提示并递增计数 |
| `recorder://target-window-alert` | 异常发生即时 | `{ kind: 'minimized' \| 'restored' \| 'closed', windowTitle: string, autoSavedSummary?: RecordingSummary }` | `recorder-island` 提示被录单窗口最小化或关闭；窗口关闭时直接在录制岛展示 `RecordDoneCard` |
| `editor://open-project` | 窗口切换即时 | `{ projectFilePath: string, autoPlanZoom: boolean }` | `editor-main` 载入指定 `project.xsc` 并在新录制首次进入时执行自动运镜规划 |
| `editor://shortcut-add-marker` | 热键触发即时 | `void` | `editor-main` 处于激活态时响应全局 `Ctrl+Alt+M` 在当前播放头位置添加标记点 |
| `media://encoders-probed` | 启动完成一次 | `HardwareEncoderReport`（`{ h264: string[], hevc: string[], preferredH264: string, preferredHevc: string }`） | `editor-main` 导出弹窗显示硬件加速就绪状态 |
| `export://progress` | 10Hz 节流 | `{ exportId: string, encodedFrames: number, totalFrames: number, percent: number, speedFps: number, activeEncoder: string }` | `editor-main` `ExportModal` 更新进度条、百分比与当前实际工作的编码器（含回退通知） |

---

## 7. 纯算法核心（`src/core/`）移植设计（对标 DogSC `RecorderCore`）

`src/core/` 目录下的模块均为无副作用纯 TypeScript 实现，不依赖浏览器 DOM 或 Tauri API，确保可在 Node / Bun 测试运行器中做毫秒级确定性单元测试。

### 7.1 自动运镜规划器 `autoZoomPlanner.ts`（对标 `AutoZoomPlanner.swift`）

完整复刻 DogSC `AutoZoomPlanner.swift` 核心策略，并针对 Windows 悬浮录制岛、热键停录与框外移动场景做精确边界收敛：

1. **框外点击过滤与按停录触发源有条件剔除末尾点击**（依据 `AutoZoomPlanner.swift:16-19` 与 `AutoZoomPlanner.swift:54-56`）：
   - 采集期已在 `cursor_probe.rs` 中直接忽略所有命中 `recorder-island` 物理矩形内部的鼠标点击。
   - 规划器预处理阶段首先过滤排除所有 `event.inBounds === false`（落在被录窗口或自定义区域框之外）的点击事件。
   - **条件化剔除停止点击**：仅当 `pointerTrackFile.stopTrigger === 'islandButton'` 且原始序列中时间最晚的一次点击落在录制结束基准时间 `recordingEndTime = Math.max(maxSegmentSourceEnd, lastEventTime)` 前的 `0.3s`（`300 ms`，对齐 `docs/PRD.md:198`）收尾保护区内（`recordingEndTime - event.time <= 0.3`，常量 `STOP_CLICK_TAIL_WINDOW = 0.3`）时，才移除该点击；当 `stopTrigger === 'hotkey'`（用户按 `Ctrl+Alt+R` 停录）、`'targetClosed'` 或 `'lowDiskSpace'` 时，完整保留用户在停录前执行的最后一次真实业务点击。

2. **时间聚类与视口自适应空间聚类**（依据 `AutoZoomPlanner.swift:475-522` 与 `AutoZoomPlanner.swift:550-610`）：
   - 默认规划参数：`zoomScale = 1.60`、`enterDuration = 0.70` 秒、`holdDuration = 0.90` 秒、`exitDuration = 0.70` 秒、`clickGroupGap = 1.40` 秒、`safeInset = 0.12`、`easing = 'spring'`。
   - **时间分组**：遍历有效框内点击序列，若 `click.time - prevClick.time <= 1.40`，归入同一时间组 `temporalGroup`，否则开启新时间组。
   - **空间焦点分组**：在每个 `temporalGroup` 内计算当前放大倍率下的可见视口跨度 `visibleExtent = 1 / Math.max(zoomScale, 1)`，设定稳定区域包围盒容差 `maximumSpanX = visibleExtent * 0.50`、`maximumSpanY = visibleExtent * 0.70`（`AutoZoomPlanner.swift:508-513`）。只要加入新点击后 `(maxX - minX) <= maximumSpanX && (maxY - minY) <= maximumSpanY`，即合并共享稳定镜头焦点 `focus = { x: (minX + maxX) / 2, y: (minY + maxY) / 2 }`，并通过 `clamp(v, safeInset, 1 - safeInset)` 约束在 `[0.12, 0.88]` 安全区内（`ZoomAnimation.swift:12-18`）。

3. **点击后持续指针活动顺延、相连包络合并与 `[startTime, endTime]` 完整边界输出**（依据 `AutoZoomPlanner.swift:307-370` 与 `AutoZoomPlanner.swift:438-469`）：
   - 内部计算阶段按 DogSC 模型对每个簇的最后一次点击向后扫描框内连续指针移动（相邻间隔 `<= 1.40s` 且未越过下一簇起点），将停留结束时刻顺延至 `activityEndTime + 0.55s`，随后将相邻无退出的自动簇折叠合并为单一连续镜头包络。
   - **输出为统一完整区间 `ZoomClip`**：在产出给 `ProjectSchema.zooms` 时，将内部停留结束时间加上实际退出回归时长转换为时间线上的**完整起止边界** `[startTime, endTime]`（即 `endTime = holdEndTime + actualExitDuration`），确保时间线 UI 缩放块左右边缘与画面开始推近、完全回到 `1.00x` 的视觉边界 100% 重合。
   - **最短 `0.60s` 过滤与跨切割点钳制**（依据 `AutoZoomPlanner.swift:21-39`）：所有生成的 `ZoomClip` 严格钳制在所属 `TimelineClip` 的输出区间 `[segOutStart, segOutEnd]` 内部，钳制后总跨度 `endTime - startTime < 0.60s` 的碎块直接丢弃。渲染解算时推近与拉远过渡时长动态按 `effectiveEnter = Math.min(enterDuration, (endTime - startTime) * 0.45)` 与 `effectiveExit = Math.min(exitDuration, (endTime - startTime) * 0.45)` 钳制，保证任意 `>= 0.60s` 的缩放块进出曲线平滑不重叠。

#### 7.1.1 2D/3D 运镜相机求值与 3x3 逆单应性矩阵（`zoomInterpolator.ts` & `scene_eval.rs`）

为保证前端实时预览与后端 wgpu 离线导出像素级同源，TypeScript 端 `src/core/zoomInterpolator.ts` 与 Rust 端 `src-tauri/src/media/scene_eval.rs` 严格共享同一套纯数学求值公式：

1. **强度与目标欧拉角映射**：
   - `subtle` -> `maxDeg = 7.0°`，`default` -> `maxDeg = 13.0°`，`strong` -> `maxDeg = 20.0°`。
   - `tiltPreset == 'auto'` 时，令 `dx = clamp(focus.x - 0.5, -0.5, 0.5) * 2`、`dy = clamp(focus.y - 0.5, -0.5, 0.5) * 2`，采用连续无跳变混合公式：
     - `targetRx = dy * maxDeg * 0.72 + maxDeg * 0.14 * (1 - |dy|)`
     - `targetRy = -dx * maxDeg * 0.85 + maxDeg * 0.22 * (1 - |dx|)`
     - `targetRz = -dx * dy * maxDeg * 0.12`
   - `left / right / top / bottom` 映射为对应轴向固定比例角度；`custom` 直接读取钳制后的 `(rotateX, rotateY, rotateZ)`。
   - 任意时刻 `t` 的实时角度与偏移随片段缓动进度 `p ∈ [0, 1]` 线性插值：`angle(t) = targetAngle * p`，`offset(t) = (mode == 'fixed' ? offset : 0) * p`。
2. **显式 3x3 透视单应性矩阵 `H` 与解析逆矩阵 `H⁻¹`**：
   - 设透视相机焦距 `f = 1.65 * max(W, H)`（分辨率自适应，保证 1080p / 2K / 4K 与预览窗口透视观感一致），3D 旋转矩阵 `R = Rz(rz) * Ry(ry) * Rx(rx)` 仅取作用在 `z = 0` 卡片平面上的前两列 `(r00..r21)`。
   - 令 `c0 = -anchorX * scale + offsetX * W`、`c1 = -anchorY * scale + offsetY * H`、`cx = W * 0.5`、`cy = H * 0.5`，则卡片局部像素 `(px, py, 1)` 到输出画布齐次坐标 `(ox*w, oy*w, w)` 的正向 3x3 矩阵为：
     - `h20 = -(r20 * scale) / f`，`h21 = -(r21 * scale) / f`，`h22 = 1 - (r20 * c0 + r21 * c1) / f`
     - `h00 = r00 * scale + cx * h20`，`h01 = r01 * scale + cx * h21`，`h02 = r00 * c0 + r01 * c1 + cx * h22`
     - `h10 = r10 * scale + cy * h20`，`h11 = r11 * scale + cy * h21`，`h12 = r10 * c0 + r11 * c1 + cy * h22`
   - 通过 3x3 解析伴随矩阵除以行列式直接得到逆单应性矩阵 `H⁻¹`。当 `rx = ry = rz = 0`（2D 模式）时，`h20 = h21 = 0, h22 = 1`，`H⁻¹` 精确退化为 2D 仿射逆矩阵，实现 2D 与 3D 渲染管线零分支统一。

### 7.2 光标轨迹重构与零相位弹簧引擎 `pointerTrack.ts`（对标 `PointerTrack.swift`）

完整复刻 DogSC `PointerTrack.swift` 物理平滑机制，并补齐静止淡入淡出与跨剪辑切口平滑桥接：

1. **连续移动判定与静止期防偷跑**（依据 `PointerTrack.swift:67-73` 与 `PointerTrack.swift:853-865`）：
   - 连续输入最大间隔 `MAXIMUM_CONTINUOUS_INPUT_GAP = 0.12` 秒（120ms），慢速微移豁免间隔 `MAXIMUM_SLOW_MOVE_GAP = 0.50` 秒与最大归一化距离 `MAXIMUM_SLOW_MOVE_DISTANCE = 0.03`。
   - 超出阈值时判定为指针静止，在下一真实移动事件到来前弹簧目标锁定在 `lower.location`，杜绝光标与自动跟随镜头提前偷跑。

2. **`0.05` 量化零相位双向二阶弹簧与双槽缓存**（依据 `PointerTrack.swift:89-100` 与 `PointerTrack.swift:399-541`）：
   - UI `smoothness` 先按 `quantized = Math.round(clamp(smoothness, 0, 1) * 20) / 20` 做 `0.05` 步进量化，再确定性派生 `mass = 1.0`、`stiffness = 1200 - quantized * 1040`、`damping = 2 * Math.sqrt(mass * stiffness) * 0.98`，以量化值作为 `BoundedLruCache(capacity = 2)` 缓存键，在 `240Hz` 网格上执行前向积分与 `reverseSpringPass` 反向消滞后积分。

3. **点击时刻前后 `0.18s` C2 连续五次多项式锚点修正**（依据 `PointerTrack.swift:78-79` 与 `PointerTrack.swift:549-744`）：
   - 将所有 `leftClick` / `rightClick` 精确时间戳单趟归并入 `240Hz` 网格，在 `[click.time - 0.18, click.time + 0.18]`（并以相邻点击时间中点截断）支撑域内采用五次 SmootherStep $S_5(u) = u^3(6u^2 - 15u + 10)$ 分配残差修正量，点击帧处直接赋值为 `click.location`，确保点击落点残差严格为 `0.0px` 且速度连续无跳变。

4. **速度倾角、按压缩放、`0.003` 静止淡入淡出与跨切口 `±90ms` 平滑桥接**：
   - **速度倾角与按下缩放**：基于历史 `0.08s / 0.16s` 窗口速度叉积计算绕热点的柔和倾角（最大 `9°`）；利用采集期保留的 `leftClick..leftUp` 区间实现真实的按下微缩（压至 `0.86`）与松开回弹（`1.0`），并在点击后 `0.42s` 内输出 `clickPhase` 涟漪进度。
   - **位移死区静止判定与 `cursor.opacity` 淡入淡出**：开启 `autoHideIdle` 时，若过去 `2.0s` 窗口内光标累计归一化位移 `< 0.003` 且无任何按键按下/抬起事件，则判定进入静止态：透明度 `opacity` 在 `200ms` 内从 `1.0` 平滑淡出至 `0.0`；一旦指针重新产生 `>= 0.003` 位移或点击，在 `120ms` 内从当前值平滑淡入回 `1.0`。即使 `style === 'hidden'` 或 `opacity === 0`，`evaluation` 依然返回有效的平滑物理位置 `position` 供 `'auto'` 运镜焦点使用。
   - **跨剪辑切口 `±90ms` 位置桥接与片段内涟漪隔离**：当时间线发生波纹删除导致相邻两段 `TimelineClip`（设切口输出时间为 $t_{\text{cut}}$）在源时间上不连续时，在 $[t_{\text{cut}} - 0.09\text{s}, t_{\text{cut}} + 0.09\text{s}]$ 共 `180ms` 过渡窗口内，分别取前一段在切口处的末尾光标坐标 $P_{\text{prev}}$ 与后一段在切口处的起始光标坐标 $P_{\text{next}}$，按 $u = (t_{\text{out}} - (t_{\text{cut}} - 0.09)) / 0.18$ 使用 $S_5(u)$ 进行平滑位置混合，消除切口处光标瞬移闪跳；同时将点击涟漪与按下缩放的回溯查找严格限制在当前播放片段自身的 `[sourceStart, sourceEnd]` 区间内，防止被裁掉片段的点击涟漪越过切口泄漏。

### 7.3 时间线非破坏性操作与显式事务历史栈（`timelineOps.ts` & `historyStack.ts`）

1. **时间轴双向映射 `TimelineMap`**：
   - 给定 `clips: TimelineClip[]`，第 $i$ 段 `outputDuration = clip.sourceEnd - clip.sourceStart`，顺序累加得到每段 `[outputStart, outputEnd]`，提供 $O(\log N)$ 的 `outputToSource(outputTime)` 与 `sourceToOutput(clipId, sourceTime)` 双向映射。
2. **切割片段 `splitClipAt(project, clipId, outputSplitTime)`**：
   - 校验切口距当前片段左右两端均 `>= 0.60s`（对齐 `prototype/index.html:1708`），在 `sourceMid = seg.sourceStart + (outputSplitTime - seg.outputStart)` 处拆分为左右两段连续 `TimelineClip`。
3. **波纹删除 `rippleDeleteClip(project, clipId)`**：
   - 主轨道至少保留 1 个片段（`prototype/index.html:1742`）。设被删片段输出区间为 `[delStart, delEnd]`，跨度 `delta = delEnd - delStart`。
   - 移除落在 `(delStart, delEnd)` 内的 `Marker`，并将 `time >= delEnd` 的 `Marker` 左移 `-delta`。
   - **缩放块 `0.60s` 统一裁剪保留规则**：完全位于 `[delStart, delEnd]` 内的 `ZoomClip` 移除；完全在 `delEnd` 之后的左移 `-delta`；与被删区间部分重叠的 `ZoomClip` 扣除重叠跨度后，若剩余时长 `endTime - startTime >= 0.60s` 则保留，若 `< 0.60s` 则一并移除。手动点击「+ 缩放」新增块默认跨度为 `2.80s`（受时间线总长边界裁剪且不小于 `0.60s`）。
4. **边缘磁吸 `Alt` 绕过与时间轴缩放锚点保持**：
   - `snapTimelineTime(candidateSec, anchors, pxPerSec, snapEnabled, bypassSnap)`：当 `snapEnabled && !bypassSnap`（用户未按住 `Alt` 键）且与最近锚点（`0`、`totalDuration`、`currentTime`、片段切口、`Marker`、`ZoomClip` 起止边）像素距离 `<= 8px` 时吸附至锚点；按住 `Alt` 键拖拽时设置 `bypassSnap = true` 实现任意微调。
   - **时间轴缩放锚点保持公式**：调节时间线缩放倍率从 `oldPxPerSec` 变为 `newPxPerSec` 时，以鼠标指针在轨道视口内的水平偏移 `anchorOffsetX`（工具栏滑杆缩放时取播放头在视口内的偏移，若播放头不在视口内则取视口中心 `viewportWidth / 2`）对应的时间点 `anchorTime = (scrollLeft + anchorOffsetX) / oldPxPerSec` 为不动点，同步计算新滚动位置：
     `nextScrollLeft = Math.max(0, Math.round(anchorTime * newPxPerSec - anchorOffsetX))`。
5. **显式指针事务历史栈 `HistoryStack`**：
   - 维护 `past`（上限 50 步）与 `future` 栈，仅快照 `ProjectSchema` 业务数据。
   - 采用确定性的 **`beginTransaction` + `commitTransaction`** 显式事务机制：
     - 单步离散操作（切割、删除、打点、切换预设/开关）直接调用 `pushStep(prevSnapshot)`。
     - 连续拖拽操作（检查器滑杆拖动、时间线缩放块边缘拉伸或移动）在 `onPointerDown` 时调用 `beginTransaction(currentSnapshot)` 锁定拖拽前基准快照；`onPointerMove` / `onInput` 期间实时更新 Zustand Store 驱动 60 FPS 画布预览，不向历史栈写入中间态；在 `onPointerUp` / `onPointerCancel`（含 `window` 级兜底监听防丢事件）时调用 `commitTransaction(finalSnapshot)`，若前后快照发生实质变化则将锁定的基准快照一次性压入 `past` 并清空 `future`。

---

## 8. 同源 60 FPS 预览与离线 FFmpeg 硬件编码导出管线

### 8.1 渲染隔离、Seeking 合并、同源 WebAudio 混音与 `renderCompositeFrame`

1. **React 渲染隔离、`<video>` Seeking Coalescing 与 `220ms` 画布比例过渡**：
   - `PlaybackController` 独立驱动 `requestAnimationFrame` 循环更新 `<canvas id="previewCanvas">` 并通过 DOM `ref` 直接平移时间线播放头，仅以 `15Hz` 节流更新文本时间码，60 FPS 播放期间 React 零重渲染。
   - **Seeking Coalescing（寻帧合并）**：用户在时间标尺上快速刮擦拖动播放头时，若 `<video>.seeking === true`，控制器仅覆盖记录最新的 `pendingSeekTime` 而不重复赋值 `video.currentTime`；待 `<video>` 触发 `seeked` 事件绘制完当前帧后，立即检查并消费最新的 `pendingSeekTime`，彻底消除高频 seek 引起的解码器阻塞卡顿。
   - **画布比例切换 `220ms` 连续宽高插值**：当用户在 `16:9`、`9:16`、`1:1`、`4:3` 之间切换画布比例时，预览态在 `220ms` 内按三次缓动对画布逻辑宽高 `(W, H)` 做连续插值过渡（离线导出态直接使用目标比例精确终值分辨率）。

2. **预览期双流式 `<audio>` + WebAudio 同源 Ducking 混音图**：
   - 为避免使用 `AudioContext.decodeAudioData` 全量解码数十分钟 WAV 导致数百 MB 内存暴涨，预览期创建两个隐藏流式 `<audio>` 元素分别指向 `asset://` 授权的 `audio_sys.wav` 与 `audio_mic.wav`，通过 `createMediaElementSource` 接入 WebAudio 图，并在每次播放、暂停及跨片段切口跳转时与主时钟同步。
   - **与导出 FFmpeg 完全同源的侧链拓扑**：`micSource` 在进入 `micGainNode`（对应 `micVolume / 100`）**之前**先分出原始信号进入包络检测支路（`AnalyserNode` / `AudioWorklet` 计算瞬时电平），当原始人声超过 `-35 dBFS`（幅值 `0.0178`）时，按 `attack = 60ms`、`release = 350ms`、`ratio = 4:1`（最大压低约 `-12 dB`）动态平滑拉低系统音支路的 `duckingGainNode.gain`；两路信号经各自音量增益节点汇入总线后，末端串联 `DynamicsCompressorNode`（配置为 `-1.0 dBTP` 真峰值硬限幅）输出，确保预览听感与导出成片高度一致。

3. **单一渲染真源 `renderCompositeFrame`（含最小可视边长保护）**：
   预览主线程 Canvas 与导出 Worker `OffscreenCanvas` 严格调用同一份 `src/renderer/compositeRenderer.ts` 中的 `renderCompositeFrame(ctx, frameImageSource, scene)`，按固定 6 层顺序绘制（尺寸参数按 `scaleFactor = Math.min(W, H) / 720` 等比缩放）：
   - **第 1 层（背景层）**：按 `backgroundId` 对应的预设三色标绘制对角线性渐变铺满 `W × H`。
   - **第 2 层（最小可视边长保护 + 运镜与 3D 透视矩阵）**：根据 `padding` 计算安全区时，强制钳制有效内边距使得录屏卡片最小可视边长满足 **`Math.min(cardW, cardH) >= 0.20 * Math.min(W, H)`**，防止竖屏或小尺寸下大留白将画面挤压至不可见。随后平移至 `(W/2, H/2)` -> 按需施加确定性 `tilt3D` 斜切矩阵 -> 缩放 `(scale, scale)` -> 反向平移视口夹紧后的焦点 `(-anchorX, -anchorY)`。
   - **第 3 层（圆角阴影底座与裁剪区）**：按 `shadowIntensity` 绘制投影底座并建立 `cornerRadius` 圆角 `ctx.clip()`。
   - **第 4 层（样机装饰外框层）**：按 `frameStyle` 绘制 `win11` 现代标题栏、`browser` 极简顶栏或 `none` 无外框。
   - **第 5 层（源视频帧画面层）**：使用 `imageSmoothingQuality = 'high'` 将源帧绘制到内容矩形。
   - **第 6 层（矢量化光标、透明度淡入淡出与点击涟漪层）**：绘制当前片段区间内的扩散点击涟漪；若 `cursor !== null && cursor.opacity > 0.001`，设置 `ctx.globalAlpha = cursor.opacity`，绕热点 `(cx, cy)` 旋转 `rotationRadians` 并缩放 `cursorScale * pressScale`，按 6 类 `CursorKind` 或 `'dot'` 绘制高清 `Path2D` 矢量光标。

#### 8.1.4 真 3D 透视双端同源渲染管线（WebGL2 预览翘曲 + wgpu 导出着色器）

1. **后端原生 wgpu 离线导出（`src-tauri/src/media/composite.wgsl` & `gpu_compositor.rs`）**：
   - 将 `SceneUniforms` 中原有的 2x2 逆相机矩阵替换为完整的 3x3 逆单应性矩阵（`inv_h0: vec4<f32>`、`inv_h1: vec4<f32>`、`inv_h2: vec4<f32>`）。
   - 片元着色器中对每个输出像素 `pos_px` 计算 `hw = dot(u.inv_h2.xyz, vec3(pos_px, 1.0))`；若 `hw <= 1e-4` 直接输出背景色，否则透视除法得到精确的卡片空间坐标 `p = vec2(dot(u.inv_h0.xyz, ...), dot(u.inv_h1.xyz, ...)) / hw`。
   - 利用 WGSL 屏幕空间偏导 `fwidth(p)` 动态计算局部抗锯齿宽度 `aa`，保证近端放大边与远端收缩边的圆角 SDF、样机标题栏、内边框和矢量光标均无锯齿。
2. **前端编辑器实时预览（`src/renderer/perspectiveRenderer.ts` + `compositeRenderer.ts`）**：
   - 当当前帧处于 2D 模式（`isPerspective === false`）时，保持现有零开销 Canvas2D 直绘路径。
   - 当当前帧处于 3D 透视模式（`isPerspective === true`）时：先将未做相机变换的卡片合成层（第 3–6 层：阴影、圆角卡片、标题栏、视频帧、内边框、矢量光标与点击特效）绘制到复用离屏 Canvas，再经单例 WebGL2 透视翘曲器（单 pass 全屏四边形，片元着色器输入与 wgpu 完全一致的 3x3 逆单应性矩阵 `invH` + 双线性纹理采样）投射到预览画布背景层之上。
   - 该方案无需改动 `<canvas ref={canvasRef}>` 的 2D 上下文，全部 9 种光标样式、6 种点击特效和样机边框自动获得真 3D 透视，单帧 GPU 翘曲耗时 `< 0.5ms`，并在无 WebGL2 的单元测试环境下自动安全降级至 2D 仿射。

### 8.2 专用 Worker 离线同源合成、流式帧供给与 4 组合音频压制

```mermaid
sequenceDiagram
    participant UI as EditorMain 主线程
    participant Worker as exportWorker.ts<br/>(专用 Web Worker + OffscreenCanvas)
    participant Rust as Rust export_pipeline.rs<br/>(127.0.0.1 一次性令牌流)
    participant FFmpeg as FFmpeg 9.0.2 子进程群<br/>(CREATE_NO_WINDOW + Job Object)

    UI->>Rust: invoke("start_export_session", req) (预检 OutputFileLocked)
    Rust->>FFmpeg: 启动编码混音子进程 (含前5帧硬编失败自动降级保护 -> .part.mp4)
    Rust-->>UI: { exportId, frameStreamPort, authToken, selectedEncoder }
    UI->>Worker: postMessage({ cmd: "START", project, port, authToken })
    Worker->>Rust: 连接 127.0.0.1:port 并校验一次性 authToken

    loop k = 0 .. totalFrames - 1 (在途帧背压 maxInFlight = 2)
        Rust->>FFmpeg: 按 TimelineClip 区间流式解码供给源 RGBA/VideoFrame (零整片读内存)
        Worker->>Worker: renderCompositeFrame(offscreenCtx, srcFrame, evaluateScene(t_out))
        Worker->>Worker: try/finally 立即释放帧句柄 (videoFrame.close())
        Worker->>Rust: 二进制流直接写入紧凑 RGBA 帧字节 (W * H * 4)
        Rust->>FFmpeg: stdin.write_all(&rgba) + 返回帧确认 ACK + 10Hz export://progress
    end

    Worker-->>UI: postMessage({ cmd: "FRAMES_DONE" })
    UI->>Rust: invoke("finish_export_session", { exportId })
    Rust->>FFmpeg: 关闭 stdin 等待 exit_code == 0, rename(.part.mp4 -> 目标文件)
    Rust-->>UI: { outputPath, fileSizeBytes }
```

1. **专用 Web Worker 隔离与流式源帧解码（彻底杜绝主线程卡死与 4GB OOM）**：
   - 离线导出计算与 `OffscreenCanvas` 光栅化全部运行在 `src/renderer/exportWorker.ts` 中，`editor-main` 主界面线程在 4K 导出全过程中保持 `60 FPS` 流畅交互，点击「取消」可瞬时响应。
   - **严禁整片读入 `ArrayBuffer`**：长时录制的 `raw_screen.mp4` 体积可达数 GB，整片读入前端内存会直接触发 WebView2 4GB 内存上限崩溃。源帧供给支持两种流式零堆积路径：
     - **主路径（Rust 流式解码管道）**：Rust `export_pipeline.rs` 按 `TimelineClip` 的 `[sourceStart, sourceEnd]` 顺序拉起解码辅助流（`ffmpeg -hwaccel auto -ss {s} -to {e} -i raw_screen.mp4 -f rawvideo -pix_fmt rgba pipe:1`），通过本地回环连接按需向 `exportWorker.ts` 推送当前待合成源帧并在 Worker 内构造 `ImageData` / `VideoFrame` 绘制。
     - **备选路径（`4MB` 分块 `mp4box` + WebCodecs `VideoDecoder`）**：按 `4MB` 文件切片流式喂入 `mp4box`，从 `trak.mdia.minf.stbl.stsd` 提取精确的 `avcC`（H.264）或 `hvcC`（HEVC）`description` 字节配置 `VideoDecoder`；每帧渲染必须包裹在 `try { renderCompositeFrame(...); } finally { videoFrame.close(); }` 中立即释放底层 GPU 纹理句柄，取消或异常退出时必须先排空待处理队列再执行 `if (decoder.state !== 'closed') decoder.close()`。
   - **回环二进制流与有界背压**：`exportWorker.ts` 连接 `127.0.0.1:{frameStreamPort}` 后首包发送 32 字节一次性 `authToken`（校验失败或二次连接立即断开），随后在 `inFlightFrames < 2` 条件下发送紧凑 RGBA 帧字节，收到 Rust 写盘 ACK 后递减 `inFlightFrames`，将导出全链路内存峰值稳定限制在 `150 MB` 以内。

2. **4 种音频存在性组合动态滤镜图与校准级 Ducking 参数**：
   - Rust `export_pipeline.rs` 根据 `(sourceMedia.hasSystemAudio, sourceMedia.hasMicAudio)` 的 4 种实际组合动态构造 FFmpeg 音频参数：
     - **组合 A（系统音 + 麦克风双轨均存在）**：分别按 `TimelineClip` 列表执行 `atrim=start={s_i}:end={e_i},asetpts=PTS-STARTPTS` 并 `concat=n={K}:v=0:a=1` 得到未缩放的 `[sys_cat]` 与 `[mic_cat]`。
       - 当 `duckingEnabled == true` 时，**从乘 `micVolume` 之前的原始拼接人声 `[mic_cat]` 分出侧链检测流**（保证人声检测阈值不受麦克风输出音量滑杆影响）：
         `[mic_cat]asplit=2[mic_sc][mic_pre];[mic_pre]volume={micVol/100}[mic_main];[sys_cat]volume={sysVol/100}[sys_vol];[sys_vol][mic_sc]sidechaincompress=threshold=0.0178:ratio=4:attack=60:release=350:level_sc=1[sys_ducked];[sys_ducked][mic_main]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.891:attack=5:release=50[aout]`
         （其中 `threshold=0.0178` 对应 `-35 dBFS`，正常讲话时产生约 `-12 dB` 平滑系统音压低，`alimiter=limit=0.891` 对应 `-1.0 dBTP` 防削波保护）。
       - 当 `duckingEnabled == false` 时：`[sys_cat]volume={sysVol/100}[sys_vol];[mic_cat]volume={micVol/100}[mic_main];[sys_vol][mic_main]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.891[aout]`。
     - **组合 B（仅有系统音）**：`[sys_cat]volume={sysVol/100},alimiter=limit=0.891[aout]`。
     - **组合 C（仅有麦克风）**：`[mic_cat]volume={micVol/100},alimiter=limit=0.891[aout]`。
     - **组合 D（双轨均无，纯静音画面）**：MP4 导出不挂载音频滤镜与 `-c:a` 参数，直接输出纯视频轨 MP4；前端在组合 D 下自动置灰禁用「仅音频 M4A」导出选项。
   - **音频编码规格**：MP4 视频成片伴音采用 `-c:a aac -b:a 192k -ar 48000`；选择「仅音频 M4A」导出时采用高码率 **`-vn -c:a aac -b:a 256k -ar 48000 -movflags +faststart`**。

### 8.3 `256×256` 硬件编码探测、全编码器参数表、运行时回退与 Windows Job Object

1. **`256×256` 实测探测（避开 NVENC 最小分辨率下限）**：
   - NVIDIA NVENC 硬件编码器要求的最小输入尺寸约为 `146×146`，使用 `64×64` 测试帧会导致可用独显误报失败。`hw_probe.rs` 统一采用 **`256×256`** 测试源执行单帧实测（超时 `1500ms`）：
     `ffmpeg -hide_banner -loglevel error -f lavfi -i color=c=black:s=256x256:r=30:d=0.04 -frames:v 1 -c:v {candidate} -pix_fmt yuv420p -f null -`

2. **全编码器优先级回退链与标准参数表**：

| 格式档位 | 优先级顺序 | 编码器名称 | 导出期标准质量与兼容性参数（均强制附加 `-pix_fmt yuv420p -movflags +faststart`） |
| :--- | :--- | :--- | :--- |
| MP4 · H.264 | 1（首选） | `h264_nvenc` | `-preset p4 -tune hq -rc vbr -cq 20 -b:v 0 -profile:v high` |
| MP4 · H.264 | 2 | `h264_qsv` | `-preset medium -global_quality 20 -look_ahead 0 -profile:v high` |
| MP4 · H.264 | 3 | `h264_amf` | `-quality quality -rc cqp -qp_i 20 -qp_p 20 -profile:v high` |
| MP4 · H.264 | 4（保底） | `libx264` | `-preset medium -crf 20 -profile:v high` |
| MP4 · HEVC | 1（首选） | `hevc_nvenc` | `-preset p4 -tune hq -rc vbr -cq 22 -b:v 0 -tag:v hvc1` |
| MP4 · HEVC | 2 | `hevc_qsv` | `-preset medium -global_quality 22 -tag:v hvc1` |
| MP4 · HEVC | 3 | `hevc_amf` | `-quality quality -rc cqp -qp_i 22 -qp_p 22 -tag:v hvc1` |
| MP4 · HEVC | 4（保底） | `libx265` | `-preset medium -crf 22 -tag:v hvc1` |

   - **所有 HEVC 编码器（含 NVENC / QSV / AMF / libx265）一律强制携带 `-tag:v hvc1`**，避免默认的 `hev1` 标签在 Windows 媒体播放器、浏览器及 Apple 生态下无法解码。
   - **运行时前 5 帧失败自动降级闭环**：若首选硬件编码器在 4K 高分导出或并发会话上限时于子进程启动或写入前 5 帧内报错退出，`export_pipeline.rs` 缓存已收到的前 5 帧内存副本，自动切换至回退链下一编码器重启 FFmpeg 子进程并重放已缓存帧（直至保底 `libx264` / `libx265`），对用户透明完成导出并通过 `export://progress` 的 `activeEncoder` 字段如实反馈。

3. **`CREATE_NO_WINDOW` 与 Windows Job Object 内核级防僵尸进程（`ffmpeg_cmd.rs`）**：
   - 应用启动时在 `lib.rs` 调用 Win32 `CreateJobObjectW(None, None)` 创建全局单例作业对象句柄，通过 `SetInformationJobObject` 设置 `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`，显式开启 **`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`**（`0x00002000`）。
   - 所有 `ffmpeg` 与 `ffprobe` 子进程统一经 `spawn_media_command` 启动：一方面设置 `.creation_flags(0x08000000)`（`CREATE_NO_WINDOW`）彻底消除黑框闪烁；另一方面在 `Command::spawn()` 成功后立即取 `child.as_raw_handle()` 调用 `AssignProcessToJobObject(GLOBAL_JOB_HANDLE, proc_handle)`。当主进程正常退出、被任务管理器强制结束或意外崩溃时，Windows 内核会在主进程句柄关闭的同一毫秒内强制终结所有关联 `ffmpeg` 子进程，杜绝后台僵尸进程占满显卡或锁死磁盘文件。

---

## 9. 分阶段实施计划与自动化质检方案

### 9.1 分阶段并行实施路线

1. **里程碑 M1（工程脚手架、权限配置与共享契约冻结）**：初始化 Tauri 2 + React 19 + TypeScript + Bun 工程，配置 `capabilities/{recorder,editor}.json`、Job Object 与隐身回读校验启动壳，落地精简版 `src/core/types.ts`、`src-tauri/src/project/schema.rs` 与 `commands/error.rs`，通过 `cargo check` 与 `bun run typecheck`。
2. **里程碑 M2（原生引擎与纯算法双线并行）**：
   - `windows-capture-engineer` 实现磁盘预检、两阶段零残留倒计时、WGC 首帧锚定 `RecordingClock`、无光标无边框 WGC 采集、单显示器 `GetDpiForWindow` 换算、按需 `WH_MOUSE_LL` + `120Hz` UIPI 补采与作用域热键。
   - `audio-media-engineer` 实现 WASAPI Loopback 静音保活流 + 动态缓冲补零、设备热插拔 `500ms` 重连、`256×256` 硬编探测与前 5 帧回退、4 组合离线混音导出及 `save_raw_recording` 免重编直存。
   - `canvas-motion-engineer` 实现 `autoZoomPlanner.ts`、`pointerTrack.ts`（含 `±90ms` 跨切口桥接与淡入淡出）、`compositeRenderer.ts`、`playbackController.ts`（含 Seeking 合并与同源 WebAudio Ducking）及 `exportWorker.ts`。
   - `timeline-workbench-engineer` 严格对齐 `UI-DESIGN-SPEC.md` 与 `prototype/index.html` 实现 `tokens.css`、`RecorderIslandWindow`、`RecordDoneCard`、双标签 `LeftSidebar`、`TimelinePanel`、`timelineOps.ts` 与显式事务 `HistoryStack`。
3. **里程碑 M3（端到端联调）**：打通「悬浮岛开录 -> 停止弹出 `RecordDoneCard`（验证直存原片与进入编辑器两条分支） -> 60 FPS 同源预览剪辑 -> Worker 离线同源导出 MP4/M4A」完整闭环。
4. **里程碑 M4（量化质检与纯净环境安装包交付）**：执行全量单元测试、视听打板同步实测、高 DPI 像素靶标校验、Sidecar 封装与无 PATH 纯净环境回归测试。

#### 9.1.1 V1.1 2D / 3D 运镜专项分阶段实施计划

| 阶段 | 核心交付内容 | 涉及文件 | 验证门禁 |
| :--- | :--- | :--- | :--- |
| **Phase 1：数据模型与同源 3D 数学层** | 扩展 TS/Rust `ZoomClip` 3D 字段（`#[serde(default)]` 向后兼容）；在 `zoomInterpolator.ts` 与 `scene_eval.rs` 实现完全一致的 3D 角度求值与 3x3 逆单应性矩阵 `H⁻¹` | `src/core/types.ts`、`src/core/zoomInterpolator.ts`、`src-tauri/src/project/schema.rs`、`src-tauri/src/media/scene_eval.rs` | 新增 TS/Rust 双端单元测试断言 2D 退化等价性、4 角点透视投影往返误差 `< 1e-6` 及旧 `.xsc` 兼容反序列化 |
| **Phase 2：wgpu 离线导出真 3D 着色器** | 升级 `SceneUniforms` 与 `composite.wgsl` 接入 3x3 逆单应性矩阵与透视除法 + `fwidth(p)` 抗锯齿 | `src-tauri/src/media/composite.wgsl`、`src-tauri/src/media/gpu_compositor.rs` | `cargo test --lib` 全量通过；验证 2D 导出零回归、3D 片段透视边缘无锯齿撕裂 |
| **Phase 3：WebGL2 实时预览翘曲器** | 新增 `perspectiveRenderer.ts` 单例离屏 WebGL2 3D 翘曲器并在 `compositeRenderer.ts` 中按 `isPerspective` 自动分流，保留无 GPU 单测降级路径 | `src/renderer/perspectiveRenderer.ts`、`src/renderer/compositeRenderer.ts`、`src/windows/EditorMainWindow.tsx` | `bun test` 与 `bun run typecheck` 通过；预览拖拽 3D 滑杆稳定 60 FPS，与导出帧角点偏差 `< 1.5px` |
| **Phase 4：FocuSee 风格 2D/3D 交互面板与时间轴** | 移除冗余全局 `tilt3D` 开关；时间轴缩放块展示 `2D / 3D` 徽标与区分配色；右侧检查器实现 `2D/3D` 切换、倍率 `1.0x-4.0x`、4 档过渡速度、3 档 3D 强度、6 种倾角预设、手动 X/Y 偏移与三轴滑杆，以及全片默认风格与批量切换 | `src/components/InspectorPanel.tsx`、`src/components/TimelinePanel.tsx`、`src/core/autoZoomPlanner.ts`、`src/core/timelineOps.ts`、`src/windows/EditorMainWindow.tsx`、`src/styles/app.css` | 全量 `bun run typecheck` + `bun test` + `cargo test --lib` 通过，并人工核验 2D/3D 预览与导出实拍成片 |

### 9.2 自动化单元测试清单

| 测试目标模块 | 测试框架 | 必测核心断言项 |
| :--- | :--- | :--- |
| `src-tauri/src/clock.rs` | `cargo test` | 1. 未调用 `anchor_first_frame` 前 `sample_pts_ns` 恒返回 `None`；2. 录制不足 `0.1s` 请求暂停返回拒绝；3. 多次暂停恢复后 `effective_pts` 误差 `< 1ms`。 |
| `src-tauri/src/capture/dpi.rs` | `cargo test` | 1. 验证 `100% (96)`、`125% (120)`、`150% (144)`、`175% (168)`、`200% (192)` 单屏逻辑转物理坐标零舍入漂移；2. 跑通 **12 组奇偶与极小边界宽高表**（`(63,47)->(160,120)`、`(159,119)->(160,120)`、`(160,120)->(160,120)`、`(161,121)->(160,120)`、`(333,255)->(332,254)`、`(853,481)->(852,480)`、`(1279,719)->(1278,718)`、`(1365,767)->(1364,766)`、`(1919,1079)->(1918,1078)`、`(1920,1080)->(1920,1080)`、`(2561,1441)->(2560,1440)`、`(3839,2159)->(3838,2158)`），断言输出 100% 为偶数且 `>= 160×120`。 |
| `src-tauri/src/audio/silence_filler.rs` | `cargo test` | 1. 模拟蓝牙大缓冲（`48ms` 周期）正常包到达不误触发补零；2. 模拟 `2.5s` 彻底断流后补零总帧数与 `RecordingClock` 误差 `<= ±48` 帧（`1ms`）。 |
| `src/core/autoZoomPlanner.test.ts` | `bun test` | 1. `inBounds === false` 框外点击不触发运镜；2. `stopTrigger === 'islandButton'` 剔除末次点击，而 `stopTrigger === 'hotkey'` 保留末次业务点击；3. 输出 `[startTime, endTime]` 为完整起止区间且所有块时长 `>= 0.60s`；4. 跨 `TimelineClip` 切口严格独立钳制。 |
| `src/core/pointerTrack.test.ts` | `bun test` | 1. `> 120ms` 静止防偷跑与慢速微移豁免；2. 点击时刻位置残差严格等于 `0.0`；3. `2.0s` 内位移 `< 0.003` 触发 `200ms` 淡出至 `opacity = 0`，恢复移动 `120ms` 淡入；4. 波纹删除切口 `±90ms` 窗口位置连续无阶跃且被删区间点击涟漪零泄漏。 |
| `src/core/timelineOps.test.ts` | `bun test` | 1. `< 0.60s` 切割拒绝与波纹删除缩放块 `< 0.60s` 自动清理；2. `bypassSnap = true`（`Alt` 键）绕过 `8px` 磁吸；3. 时间轴缩放前后 `anchorTime` 屏幕像素位置保持不变；4. `beginTransaction` -> 连续 50 次更新 -> `commitTransaction` 仅产生 1 条历史栈记录。 |

### 9.3 `ffprobe 9.0.2` 成片自动化与视听打板真值质检标准

每次集成验收对导出的 `.mp4`（H.264 与 HEVC）、`.m4a` 及 `save_raw_recording` 直存原片执行自动化脚本核验，全部满足以下指标方可准出：

1. **容器结构、编码标签与流兼容性**：
   - `pix_fmt` 严格等于 `yuv420p`；分辨率严格匹配目标档位（`1920×1080` / `2560×1440` / `3840×2160`）；`avg_frame_rate` 相对偏差 `< 1%`。
   - **HEVC `hvc1` 标签断言**：所有 HEVC 导出成片的 `streams[0].codec_tag_string` 必须严格等于 `"hvc1"`。
   - **MP4 `+faststart` 原子顺序断言**：二进制扫描成片顶层 ISO BMFF Box，断言 `moov` Box 起始字节偏移严格小于 `mdat` Box 起始字节偏移（`moov_offset < mdat_offset`）。
   - **仅音频 M4A 断言**：`codec_name == "aac"`、`sample_rate == "48000"`、平均码率在 `240 kbps ~ 272 kbps` 区间内。
2. **视听打板（Clapboard）`< 40ms` 真值音画同步测量**：
   - 运行内置测试打板页面：每 `2.0s` 在屏幕中心触发持续 `1` 帧的纯黑转纯白闪光（`#000000 -> #FFFFFF`），并在同一 WebAudio 时间戳输出持续 `50ms` 的 `1000 Hz` 正弦波脉冲音。
   - 录制 12 秒（第 4~7 秒保持完全静音，第 8 秒执行一次暂停 2 秒后恢复），在编辑器内做一次波纹删除后导出 MP4。
   - 使用 FFmpeg 提取白帧出现的视频帧 `pts_time` 与音频 `1000 Hz` 脉冲包络上升沿 `pts_time`，断言全片所有打板点的端到端音画时间差 **`|pts_video_flash - pts_audio_beep| < 0.040` 秒（`40ms`）**，且 `|video_duration - audio_duration| <= 0.050` 秒。
3. **Sidechain Ducking 电平衰减 `astats` 量化断言**：
   - 输入持续恒定 `-18 dBFS` 的 `440 Hz` 系统背景音，并在 `t = 2.0s..5.0s` 注入 `-12 dBFS` 麦克风人声片段开启 Ducking 导出。使用 `ffmpeg -af astats=metadata=1:reset=1` 分段测量：断言 `t = 2.5s..4.5s` 稳态区间内 `440 Hz` 背景音能量相比 `t = 0.5s..1.5s` 纯背景段下降 **`9.0 dB ~ 14.0 dB`**，且全片混音真峰值 `Max level <= -0.9 dBTP` 零削波。
4. **同源像素一致性抽检**：对比同一时间戳下编辑器预览 Canvas 帧与导出 MP4 解码帧（含渐变背景、圆角阴影、Windows 11 标题栏、`1.60x` 缩放与矢量光标），断言全画幅 `PSNR >= 38 dB`。

### 9.4 多显示器高 DPI 像素级靶标与防隐身色差验收

1. **`125%` / `150%` / `200%` DPI 洋红/纯绿/纯红靶标零偏移断言**：
   - 在副屏与主屏分别设置 `125%`、`150%`、`200%` 三档系统缩放，全屏显示校准靶标图：靶标外围为 `1px` 宽的洋红警戒框（`#FF00FF`），紧贴洋红框内侧为 `1px` 宽的纯绿有效框（`#00FF00`），几何中心为 `2×2` 物理像素的纯红靶心（`#FF0000`）。
   - 将 `region-selector` 选区对齐纯绿框区域录制并点击纯红靶心：
     - 解码 `raw_screen.mp4` 首帧扫描四条边缘像素：断言四边均检出纯绿边框像素，且全画幅**洋红警戒色像素计数严格为 `0`**（证明单屏 `GetDpiForWindow` 物理裁剪零外溢）。
     - 在编辑器放大至 `2.00x` 检查点击帧：断言系统硬件光标零重影，且重绘矢量光标尖端热点与 `#FF0000` 靶心几何中心欧氏距离 **`<= 1.5` 物理像素**。
2. **防录制隐身逐像素最大色差断言**：
   - 在桌面铺满单一已知纯色背景 `#1E3A5F`（`R=30, G=58, B=95`），将高对比度浅色主题 `recorder-island`（展开配置气泡并连续触发打点 Toast）与 `region-selector` 白色虚线框置于屏幕正中央全屏录制 2 秒。
   - 抽取 `raw_screen.mp4` 中间帧逐像素与基准背景色比对，断言全画面所有像素的最大通道绝对差值 **`max(|R-R0|, |G-G0|, |B-B0|) <= 2`**（仅含 BT.709 YUV420 整数转换舍入误差，悬浮岛、气泡、Toast 与选区虚线框完全隐身无任何半透明残影）。

### 9.5 FFmpeg Sidecar 打包规范、体积基线与纯净环境发布验收

1. **Tauri Sidecar 外部二进制集成**：
   - 生产发布包将裁剪后的静态二进制置于 `src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe` 与 `src-tauri/binaries/ffprobe-x86_64-pc-windows-msvc.exe`（保留 `rawvideo`、`lavfi`、`h264_nvenc/qsv/amf`、`hevc_nvenc/qsv/amf`、`libx264`、`libx265`、`aac`、`pcm_s16le`、`atrim`、`concat`、`volume`、`amix`、`sidechaincompress`、`alimiter`、`mov/mp4` 复用解复用器），并在 `src-tauri/tauri.conf.json` 中配置 `"bundle": { "externalBin": ["binaries/ffmpeg", "binaries/ffprobe"] }`。
   - `ffmpeg_cmd.rs` 路径解析优先级：优先定位当前可执行文件同目录下的 Sidecar 二进制；开发调试期若 `binaries/` 目录尚未放置 Sidecar，自动回退查找本机 `PATH` 中的 `ffmpeg 9.0.2` / `ffprobe 9.0.2`。
2. **Cargo Release 编译优化与体积基线**：
   - `src-tauri/Cargo.toml` 显式配置 `[profile.release]`：`lto = "thin"`、`codegen-units = 1`、`opt-level = 3`、`strip = "symbols"`、`panic = "abort"`，确保 `xstudio.exe` 主程序本体体积控制在 **`<= 15 MB`**，NSIS / MSI 安装包整体体积控制在精简合理区间。
3. **无系统 PATH 纯净环境准出测试**：
   - 在临时清空进程与系统 `PATH` 中所有外部 `ffmpeg` 路径（并模拟普通标准非管理员 Windows 用户账号、关闭开发工具链）的纯净环境中安装 XStudio 安装包，完整跑通「区域与窗口录制 -> 暂停恢复与热键打点 -> 仅保存有声原片 -> 进入编辑器自动运镜剪辑 -> 导出 H.264 / HEVC / M4A -> 强杀主进程验证无残留 `ffmpeg.exe` 僵尸进程」全套准出用例。
