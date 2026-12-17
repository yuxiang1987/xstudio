# XStudio 项目研发台账（Project Ledger）

最后更新时间 2026-12-17T12:55:00+08:00
唯一数据源 `docs/project-ledger.json`（请通过 `.agents/skills/project-ledger-tracker/scripts/ledger.mjs` 更新，勿手工改表导致不同步）

## 1. 总体进度与当前位置

- 总体任务进度 `[░░░░░░░░░░░░░░░░░░░░]` 0%（已验收 0 / 共 30 项，进行中 0 项）
- 当前所处阶段 `P0 契约冻结与底层预研期`（已完成 0 / 5 项，状态为进行中）
- 下一推荐任务 `P0-T1` 初始化 Tauri 2 + React 19 + TypeScript + Bun 三窗口工程脚手架与 Capabilities 最小权限配置（执行角色 `desktop-build-engineer`，收口总监 `technical-director`）

## 2. 八大阶段验收状态总览

| 阶段编号 | 阶段名称 | 阶段类型 | 计划周期 | 任务完成数 | 阶段状态 | 收口负责人 | 验收时间 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `P0` | 契约冻结与底层预研期 (当前阶段) | PM 护航阶段 | 第 1 周 (D1 - D3) | 0 / 5 | 进行中 | `technical-director`, `frontend-editor-director` | 待验收 |
| `P1` | MVP 核心闭环期 | 指定核心阶段 | 第 1-2 周 (D4 - D10) | 0 / 4 | 待启动 | `technical-director`, `frontend-editor-director` | 待验收 |
| `P2` | Demo 演示与手感校准期 | 指定核心阶段 | 第 3 周初 (D11 - D12) | 0 / 3 | 待启动 | `product-design-director` | 待验收 |
| `P3` | 增量功能补齐期 | 指定核心阶段 | 第 3-4 周 (D13 - D20) | 0 / 4 | 待启动 | `product-design-director`, `technical-director`, `frontend-editor-director` | 待验收 |
| `P4` | 性能与体验优化期 | 指定核心阶段 | 第 5 周 (D21 - D25) | 0 / 4 | 待启动 | `frontend-editor-director`, `technical-director` | 待验收 |
| `P5` | 异常容错与高分屏加固期 | PM 护航阶段 | 第 6 周前半 (D26 - D28) | 0 / 3 | 待启动 | `technical-director`, `qa-release-director` | 待验收 |
| `P6` | 量化质检与准出验收期 | 指定核心阶段 | 第 6 周后半 - 第 7 周初 (D29 - D32) | 0 / 4 | 待启动 | `qa-release-director` | 待验收 |
| `P7` | Sidecar 打包与纯净发布期 | PM 护航阶段 | 第 7 周后半 (D33 - D35) | 0 / 3 | 待启动 | `qa-release-director` | 待验收 |

## 3. 全量任务追踪明细表

| 任务 ID | 所属阶段 | 任务名称 | 前置依赖 | 关键路径 | 执行角色 | 收口总监 | 状态 | 验收证据摘要 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `P0-T1` | `P0` | 初始化 Tauri 2 + React 19 + TypeScript + Bun 三窗口工程脚手架与 Capabilities 最小权限配置 | 无 | 是 | `desktop-build-engineer` | `technical-director` | 待启动 | 待提交 |
| `P0-T2` | `P0` | 冻结共享数据模型（types.ts / schema.rs）、15 类错误码与 21 项 IPC 命令空桩签名 | `P0-T1` | 是 | `timeline-workbench-engineer` | `technical-director` | 待启动 | 待提交 |
| `P0-T3` | `P0` | 实装并验证透明悬浮窗 WDA_EXCLUDEFROMCAPTURE 回读校验与鼠标穿透共存机制 | `P0-T1` | 是 | `windows-capture-engineer` | `technical-director` | 待启动 | 待提交 |
| `P0-T4` | `P0` | 实装全局 Windows Job Object 防僵尸进程守护与 256x256 硬件编码器探测 | `P0-T1`, `P0-T2` | 是 | `audio-media-engineer` | `technical-director` | 待启动 | 待提交 |
| `P0-T5` | `P0` | 落地 DogSC 1:1 浅深色视觉令牌 tokens.css 与阿里巴巴普惠体 3.0 本地字体资源 | `P0-T1` | 否 | `timeline-workbench-engineer` | `product-design-director` | 待启动 | 待提交 |
| `P1-T1` | `P1` | 实现两阶段零残留倒计时、WGC 首帧锚定 RecordingClock、全屏/单窗口无光标采集与按需鼠标钩子 | `P0-T2`, `P0-T3` | 是 | `windows-capture-engineer` | `technical-director` | 待启动 | 待提交 |
| `P1-T2` | `P1` | 实现麦克风 25Hz 电平、WASAPI Loopback 静音保活双 WAV 写盘、CFR 实时编码与基础 1080p 导出 | `P0-T2`, `P0-T4`, `P1-T1` | 是 | `audio-media-engineer` | `technical-director` | 待启动 | 待提交 |
| `P1-T3` | `P1` | 移植纯算法核心 autoZoomPlanner.ts、pointerTrack.ts 与基础 6 层同源 compositeRenderer.ts | `P0-T2` | 是 | `canvas-motion-engineer` | `frontend-editor-director` | 待启动 | 待提交 |
| `P1-T4` | `P1` | 开发悬浮录制岛、录制完成卡、基础编辑器时间线切割/波纹删除与显式事务撤销栈并打通端到端联调 | `P0-T5`, `P1-T1`, `P1-T2`, `P1-T3` | 是 | `timeline-workbench-engineer` | `frontend-editor-director` | 待启动 | 待提交 |
| `P2-T1` | `P2` | 构建内部真机可运行 Demo 测试包并录制三类基准演示样片 | `P1-T4` | 是 | `desktop-build-engineer` | `qa-release-director` | 待启动 | 待提交 |
| `P2-T2` | `P2` | 组织产品设计总监与主人真机试用评审，检验运镜节奏与录制盲操体验 | `P2-T1` | 是 | `desktop-pm` | `product-design-director` | 待启动 | 待提交 |
| `P2-T3` | `P2` | 校准弹簧刚度阻尼映射曲线、安全内边距与静置顺延参数并冻结手感基线 | `P2-T2` | 是 | `canvas-motion-engineer` | `product-design-director` | 待启动 | 待提交 |
| `P3-T1` | `P3` | 实现绑定单显示器的自定义区域框选（CaptureViewfinder 八手柄）、UIPI 120Hz 穿透补采与全局热键 | `P2-T3` | 是 | `windows-capture-engineer` | `technical-director` | 待启动 | 待提交 |
| `P3-T2` | `P3` | 补齐 8 款背景、4 档比例 220ms 变形、Win11/浏览器样机框、3D 透视、6 类矢量光标与静止淡出 | `P2-T3` | 是 | `canvas-motion-engineer` | `frontend-editor-director` | 待启动 | 待提交 |
| `P3-T3` | `P3` | 补齐独立标记轨、100Hz 波形切换、缩放轨拖拽、磁吸与滚轮锚点缩放、钻取检查器与 14 项快捷键 | `P2-T3` | 否 | `timeline-workbench-engineer` | `product-design-director` | 待启动 | 待提交 |
| `P3-T4` | `P3` | 实装 save_raw_recording 免重编直存原片、4 组合侧链 Ducking 混音及 2K/4K/HEVC hvc1/M4A 导出 | `P2-T3` | 是 | `audio-media-engineer` | `technical-director` | 待启动 | 待提交 |
| `P4-T1` | `P4` | 升级离线导出为专用 exportWorker.ts + 流式源帧供给 + 127.0.0.1 一次性令牌回环二进制流 | `P3-T2`, `P3-T4` | 是 | `canvas-motion-engineer` | `technical-director` | 待启动 | 待提交 |
| `P4-T2` | `P4` | 实装 60 FPS 播放零 React 重渲染隔离、<video> Seeking 合并、流式 WebAudio 同源 Ducking 与双槽缓存 | `P3-T2`, `P3-T3` | 否 | `canvas-motion-engineer` | `frontend-editor-director` | 待启动 | 待提交 |
| `P4-T3` | `P4` | 实装波纹删除切口 ±90ms 光标五次多项式平滑桥接与片段内涟漪严格隔离 | `P3-T2`, `P3-T3` | 否 | `canvas-motion-engineer` | `frontend-editor-director` | 待启动 | 待提交 |
| `P4-T4` | `P4` | 校准 840x600 最小窗口与 1080p@150% DPI 响应式防裁切规则、5 类禁动画红线及减少动态效果降级 | `P3-T3` | 否 | `timeline-workbench-engineer` | `product-design-director` | 待启动 | 待提交 |
| `P5-T1` | `P5` | 实装并故障测试磁盘 <500MB 开录拦截、<200MB 自动停录封包、导出文件锁预检与残余临时文件清理 | `P4-T1` | 是 | `windows-capture-engineer` | `qa-release-director` | 待启动 | 待提交 |
| `P5-T2` | `P5` | 实装并故障测试被录窗口最小化/关闭自愈、音频外设热拔插 500ms 重连、硬编前 5 帧降级回退与托盘兜底 | `P3-T1`, `P4-T1` | 是 | `audio-media-engineer` | `technical-director` | 待启动 | 待提交 |
| `P5-T3` | `P5` | 在主屏与负坐标副屏组合 100%/125%/150%/200% 异构 DPI 环境下联调校准选区与光标精度 | `P3-T1`, `P4-T4` | 否 | `windows-capture-engineer` | `technical-director` | 待启动 | 待提交 |
| `P6-T1` | `P6` | 编写并全绿跑通 Rust 与 TypeScript 6 套核心自动化单元测试套件 | `P5-T1`, `P5-T2`, `P5-T3` | 是 | `test-media-qa-engineer` | `qa-release-director` | 待启动 | 待提交 |
| `P6-T2` | `P6` | 执行视听打板 <40ms 音画同步真值测量与 ffprobe 容器/编码/Ducking 自动化断言 | `P6-T1` | 是 | `test-media-qa-engineer` | `qa-release-director` | 待启动 | 待提交 |
| `P6-T3` | `P6` | 执行 125%/150%/200% DPI 洋红/纯绿/纯红像素靶标零越界与纯色背景防隐身色差断言 | `P6-T1` | 否 | `test-media-qa-engineer` | `qa-release-director` | 待启动 | 待提交 |
| `P6-T4` | `P6` | 逐条实测核销 PRD 全部 21 条 Given/When/Then 验收标准并签发 V1.0 代码准出报告 | `P6-T2`, `P6-T3` | 是 | `test-media-qa-engineer` | `qa-release-director` | 待启动 | 待提交 |
| `P7-T1` | `P7` | 捆绑经 SHA-256 校验的精简版 FFmpeg/FFprobe Sidecar 并复核生产态权限安全边界 | `P6-T4` | 是 | `desktop-build-engineer` | `qa-release-director` | 待启动 | 待提交 |
| `P7-T2` | `P7` | 启用 Cargo Release thin-LTO/strip 编译体积优化（xstudio.exe <= 15MB）并构建 NSIS 安装包 | `P7-T1` | 是 | `desktop-build-engineer` | `qa-release-director` | 待启动 | 待提交 |
| `P7-T3` | `P7` | 在清空全局 PATH 的非管理员纯净 Windows 沙盒完成全链路安装终验并发布 V1.0 基线 | `P7-T2` | 是 | `test-media-qa-engineer` | `qa-release-director` | 待启动 | 待提交 |
