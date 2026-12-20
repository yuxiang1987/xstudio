<div align="center">

<img src="./assets/readme/hero-zh.svg" alt="KinoCap Windows 原生自动运镜录屏与轻量剪辑工作室" width="100%" />

<p>
  <strong>简体中文</strong> · <a href="./README.en.md">English</a>
</p>

<p>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-1C1C1B?style=flat-square" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Stack-Tauri%202%20%2B%20Rust%20%2B%20React%2019-C4633F?style=flat-square" alt="Tauri 2 + Rust + React 19" />
  <img src="https://img.shields.io/badge/Release-v1.1.0-4F8A5C?style=flat-square" alt="v1.1.0" />
  <img src="https://img.shields.io/badge/Offline-100%25%20Local%20Sidecar-2D2D2B?style=flat-square" alt="100% Local" />
</p>

</div>

**KinoCap** 是一款面向 Windows 10/11 的原生桌面端自动运镜录屏与轻量剪辑软件。它基于 Tauri 2、Rust、Windows Graphics Capture (WGC) 与 React 19 构建，集成了无光标屏幕采集、点击自动缩放聚焦、240Hz 弹簧光标平滑、画面美化包装与离线流式导出，全部处理均在本地完成，不依赖云端与外部环境变量。

---

## 核心特性

### 1. 原生屏幕采集与隐身悬浮录制岛
- **三模式自由采集**：支持全屏、单窗口（自动枚举满足 `>= 160×120` 的可见窗口）以及鼠标十字准星自由拖拽区域录制。全屏与窗口待机态均提供 `1.5px` 穿透式直角细线框预览，支持主屏与负坐标多屏异构 DPI（`100% / 125% / 150% / 200%`）。
- **防自录隐身保护**：悬浮录制岛与选区遮罩窗口在显示前启用 Win32 `WDA_EXCLUDEFROMCAPTURE` 并回读校验，录屏成片中完全不可见；若系统环境不支持则自动收起至系统托盘兜底。
- **双轨音画同步**：独立采集系统回环音（WASAPI Loopback 静音保活流防静音断帧）与麦克风音轨（25Hz 实时电平），配合 WGC 首帧锚定单调时钟，视听打板实测最大音画偏差 `4.00ms`（`< 40ms`）。
- **异常自愈与防僵尸进程**：所有 FFmpeg 子进程绑定 Windows Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`），主进程异常退出时毫秒级回收零残留；内置磁盘剩余空间守护（`< 500MB` 开录拦截、`< 200MB` 自动停录封包）与音频设备热拔插 500ms 自动重连。

### 2. 自动运镜与 6 层同源美化引擎
- **点击自动缩放规划**：停录进入编辑器后，自动基于鼠标点击时空聚类生成平滑推拉缩放块（默认 `1.60x`、`0.70s` 推拉），并智能剔除点击悬浮岛停止按钮产生的末次误触。
- **240Hz 零相位弹簧光标**：内置 8 款纯矢量光标（经典黑芯、经典白芯、品牌陶土、流光渐变、聚光圆环、演示铅笔、经典手套、霓虹叠影）与 6 款点击动效（纯按压、单环波纹、双环涟漪、柔和光晕、星芒火花、微粒飞溅），支持速度倾角、按压回弹、静止 2 秒自动淡出以及波纹删除切口 `±90ms` 光标平滑桥接。
- **灵活画布包装与个人预设**：支持 8 款渐变背景、一键关闭背景、背景边距调节（设为 `0px` 时自动切换无样机外框）、`原比例 / 16:9 / 9:16 / 1:1 / 4:3` 五档画布比例、窗口圆角、自定义颜色与粗细的画面内边框（`0–24px`）、Win11 / 浏览器样机框及 3D 透视。支持保存多套命名「我的预设」并指定新录制自动套用的默认预设。
- **浅深双色主题同步**：浅色暖白纸面与深色炭墨主题跨编辑器、悬浮录制岛、导出弹窗及 Windows 原生标题栏实时同步并持久化。

### 3. 三轨非破坏时间轴与离线导出
- **三轨联动剪辑**：提供标记轨、主视频轨（支持画面 / 音频波形切换）与缩放运镜轨；支持 `0.60s` 保护切割工具（`B`）、波纹删除（`Delete`）、缩放块边缘拖拽与固定/自动焦点模式、磁吸对齐（按住 `Alt` 临时绕过）、`Ctrl + 滚轮` 锚点缩放及显式事务撤销重做栈（`Ctrl+Z / Ctrl+Y`）。
- **多格式流式导出**：内置经 SHA-256 校验的静态 FFmpeg/FFprobe Sidecar，支持免重编秒级直存原片、以及 `MP4 (H.264)`、`MP4 (HEVC hvc1)` 和 `M4A (256kbps)` 离线导出，最高支持 4K 60 FPS，内置人声优先侧链压低（Ducking，实测衰减 `11.95dB`）与 `-1.0 dBTP` 真峰值限幅。

---

## 核心架构

<img src="./assets/readme/architecture-zh.svg" alt="KinoCap 核心采集、同源渲染与流式导出架构" width="100%" />

---

## 快速上手

### 方式一：直接安装使用（推荐）
从 GitHub Releases 下载 Windows 安装包 `KinoCap_0.1.0_x64-setup.exe`（当前用户免管理员安装，内置静态 FFmpeg Sidecar，无需安装任何外部环境）。

### 方式二：从源码本地开发与构建

环境要求：Windows 10/11 (x64)、[Bun](https://bun.sh/)、[Rust 工具链](https://rustup.rs/)（含 MSVC 构建工具）与 WebView2 运行时。

```powershell
# 1. 安装前端依赖
bun install

# 2. 启动桌面端开发模式
bun run tauri dev

# 3. 类型检查、前后端单元测试与前端构建
bun run typecheck
bun test
cargo test --manifest-path src-tauri/Cargo.toml --lib
bun run build

# 4. 打包 Windows NSIS 安装包（需先在 src-tauri/binaries/ 放置静态 ffmpeg/ffprobe）
bun run tauri build --bundles nsis
```

> 静态 Sidecar 二进制文件（`ffmpeg-x86_64-pc-windows-msvc.exe` 与 `ffprobe-x86_64-pc-windows-msvc.exe`）体积较大未提交至 Git 仓库，校验哈希记录在 `src-tauri/binaries/SHA256SUMS.txt`。

---

## 常用快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Ctrl + Alt + R` | 全局开始 / 停止录制 |
| `Ctrl + Alt + M` | 录制中快速打点标记 |
| `Space` | 编辑器播放 / 暂停 |
| `B` | 切换切割工具 / 选择工具 |
| `Delete` | 波纹删除选中片段、缩放块或标记 |
| `M` | 在当前播放头添加标记 |
| `Ctrl + Z` / `Ctrl + Y` | 撤销 / 重做 |
| `Ctrl + E` | 打开导出视频弹窗 |
| `Ctrl + 滚轮` | 以光标为锚点缩放时间轴 |
| `?` | 查看完整 14 项快捷键列表 |

---

## 工程目录概览

```text
.
├── assets/readme/          # README 矢量视觉资产
├── public/                 # 本地子集化字体与品牌矢量图标
├── src/
│   ├── core/               # 零 DOM 纯算法核心（自动缩放、240Hz 弹簧、时间轴、预设、主题同步）
│   ├── renderer/           # 6 层同源合成渲染器、导出 Worker、播放与 WebAudio 混音控制器
│   ├── components/         # 检查器面板、三轨时间轴、导出弹窗与基础控件
│   ├── store/              # 编辑器状态机、事务历史栈与 Tauri IPC 客户端
│   └── windows/            # 悬浮录制岛、选区绘制覆盖层与编辑器主窗口
└── src-tauri/
    ├── src/capture/        # WGC 采集、隐身回读、高 DPI 裁剪与磁盘空间守卫
    ├── src/audio/          # WASAPI Loopback 静音保活与麦克风采集
    ├── src/input/          # 按需 WH_MOUSE_LL 轨迹钩子、UIPI 补采与全局热键
    ├── src/media/          # Job Object 守护、硬编探测、CFR 实时编码与回环流式导出
    └── src/project/        # project.xsc 原子存取与共享 Schema 定义
```

## 质量基线与实测验证

- Rust 核心单元测试：`107 passed / 0 failed`（覆盖单调时钟、异构 DPI 裁剪、静音补零、磁盘守卫、音频热拔插与旧版工程反序列化兼容）
- TypeScript 核心单元测试：`78 passed / 0 failed`（覆盖自动缩放、弹簧轨迹、时间轴波纹操作、同源合成渲染与导出背压流控）
- 媒体质检脚本：`bun run qa:media` 与 `bun run qa:dpi` 全项通过（音画偏差 `4.00ms`、同源 PSNR `43.83dB`、三档高 DPI 零越界）
- 纯净无 PATH Windows 沙盒安装、录制、三格式导出、强杀零僵尸进程与卸载保留用户工程目录全链路验证通过
