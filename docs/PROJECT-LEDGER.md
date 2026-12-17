# XStudio 项目研发台账（Project Ledger）

最后更新时间 2026-12-17T20:24:36+08:00
唯一数据源 `docs/project-ledger.json`（请通过 `.agents/skills/project-ledger-tracker/scripts/ledger.mjs` 更新，勿手工改表导致不同步）

## 1. 总体进度与当前位置

- 总体任务进度 `[█████░░░░░░░░░░░░░░░]` 23.3%（已验收 7 / 共 30 项，进行中 0 项）
- 当前所处阶段 `P1 MVP 核心闭环期`（已完成 2 / 4 项，状态为进行中）
- 下一推荐任务 `P1-T3` 移植纯算法核心 autoZoomPlanner.ts、pointerTrack.ts 与基础 6 层同源 compositeRenderer.ts（执行角色 `canvas-motion-engineer`，收口总监 `frontend-editor-director`）

## 2. 八大阶段验收状态总览

| 阶段编号 | 阶段名称 | 阶段类型 | 计划周期 | 任务完成数 | 阶段状态 | 收口负责人 | 验收时间 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `P0` | 契约冻结与底层预研期 | PM 护航阶段 | 第 1 周 (D1 - D3) | 5 / 5 | 已验收 | `technical-director`, `frontend-editor-director` | 2026-12-17T15:52:36+08:00 |
| `P1` | MVP 核心闭环期 (当前阶段) | 指定核心阶段 | 第 1-2 周 (D4 - D10) | 2 / 4 | 进行中 | `technical-director`, `frontend-editor-director` | 待验收 |
| `P2` | Demo 演示与手感校准期 | 指定核心阶段 | 第 3 周初 (D11 - D12) | 0 / 3 | 待启动 | `product-design-director` | 待验收 |
| `P3` | 增量功能补齐期 | 指定核心阶段 | 第 3-4 周 (D13 - D20) | 0 / 4 | 待启动 | `product-design-director`, `technical-director`, `frontend-editor-director` | 待验收 |
| `P4` | 性能与体验优化期 | 指定核心阶段 | 第 5 周 (D21 - D25) | 0 / 4 | 待启动 | `frontend-editor-director`, `technical-director` | 待验收 |
| `P5` | 异常容错与高分屏加固期 | PM 护航阶段 | 第 6 周前半 (D26 - D28) | 0 / 3 | 待启动 | `technical-director`, `qa-release-director` | 待验收 |
| `P6` | 量化质检与准出验收期 | 指定核心阶段 | 第 6 周后半 - 第 7 周初 (D29 - D32) | 0 / 4 | 待启动 | `qa-release-director` | 待验收 |
| `P7` | Sidecar 打包与纯净发布期 | PM 护航阶段 | 第 7 周后半 (D33 - D35) | 0 / 3 | 待启动 | `qa-release-director` | 待验收 |

## 3. 全量任务追踪明细表

| 任务 ID | 所属阶段 | 任务名称 | 前置依赖 | 关键路径 | 执行角色 | 收口总监 | 状态 | 验收证据摘要 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `P0-T1` | `P0` | 初始化 Tauri 2 + React 19 + TypeScript + Bun 三窗口工程脚手架与 Capabilities 最小权限配置 | 无 | 是 | `desktop-build-engineer` | `technical-director` | 已验收 | [technical-director 验收通过 @ 2026-12-17T14:18:27+08:00] bun install (exit 0, 73 packages installed in 7.35s); bun run typecheck / tsc --noEmit (exit 0); cargo check --manifest-path src-tauri/Cargo.toml (exit 0, Finished dev profile in 8.63s after adding 32x32 placeholder src-tauri/icons/icon.ico); technical-director read-only review passed. |
| `P0-T2` | `P0` | 冻结共享数据模型（types.ts / schema.rs）、15 类错误码与 21 项 IPC 命令空桩签名 | `P0-T1` | 是 | `timeline-workbench-engineer` | `technical-director` | 已验收 | [technical-director 验收通过 @ 2026-12-17T14:31:43+08:00] bun run typecheck (tsc --noEmit, exit 0, 898ms); cargo check --manifest-path src-tauri/Cargo.toml (exit 0, Finished dev profile in 4.27s); cargo test --manifest-path src-tauri/Cargo.toml (exit 0); cargo test --manifest-path src-tauri/Cargo.toml --lib (exit 0, 6 passed, 0 failed); technical-director read-only review: PASS (24 shared types, 15 AppErrorCode variants, 21 IPC stubs registered, 10 backend events aligned). |
| `P0-T3` | `P0` | 实装并验证透明悬浮窗 WDA_EXCLUDEFROMCAPTURE 回读校验与鼠标穿透共存机制 | `P0-T1` | 是 | `windows-capture-engineer` | `technical-director` | 已验收 | [technical-director 验收通过 @ 2026-12-17T14:42:32+08:00] cargo check --manifest-path src-tauri/Cargo.toml (exit 0, 0 errors/warnings, 8.44s); cargo test --manifest-path src-tauri/Cargo.toml --lib (exit 0, 9 passed, 0 failed, 3 new window_affinity unit tests); technical-director read-only review passed with 0 blockers; src/ untouched; GUI bun run tauri dev transparency and self-capture stealth visual check pending owner local verification. |
| `P0-T4` | `P0` | 实装全局 Windows Job Object 防僵尸进程守护与 256x256 硬件编码器探测 | `P0-T1`, `P0-T2` | 是 | `audio-media-engineer` | `technical-director` | 已验收 | [technical-director 验收通过 @ 2026-12-17T15:27:04+08:00] cargo check exit 0 (0 warnings); cargo test --lib exit 0 (17 passed, 0 failed); 本机 ffmpeg 9.0.2-essentials_build (C:\ProgramData\chocolatey\bin\ffmpeg.exe) 256x256 单帧 1500ms 实测: libx264/libx265 exit 0 (62ms/90ms), nvenc/qsv/amf 非零退出(61-93ms无超时); technical-director 独立只读审查通过(无阻塞项) |
| `P0-T5` | `P0` | 落地 DogSC 1:1 浅深色视觉令牌 tokens.css 与阿里巴巴普惠体 3.0 本地字体资源 | `P0-T1` | 否 | `timeline-workbench-engineer` | `product-design-director` | 已验收 | [product-design-director 验收通过 @ 2026-12-17T15:52:36+08:00] src/styles/tokens.css 浅深色变量块与 docs/UI-DESIGN-SPEC.md:141-394 逐行比对 254 行完全一致(TOKENS_EXACT_MATCH)；含 3 条 Alibaba PuHuiTi 3.0 @font-face(400/500/600-900, font-display:block)、--font-ui/--font-mono 与 --space-*/--radius-*/--h-* 令牌。src/styles/global.css 保留 html/body/#root 透明背景，声明 font-synthesis:none、.tabular-nums、.font-mono 及按总监审查意见修正 kbd 为 var(--font-mono)。src/main.tsx 在 global.css 前导入 tokens.css。官方渠道(alibabafonts.com -> fonts.alibabadesign.com)下载解压 3 个 .woff2 至 public/fonts/ 并核验 wOF2 魔数。实测 bun run typecheck exit 0；bun run build exit 0(Vite 6.4.6, index-DGQZEJlf.css 8.52 kB, index-C1VL81jn.js 244.94 kB, 无字体警告)；dist/fonts/ 产出 AlibabaPuHuiTi-3-55-Regular.woff2(5256740 bytes)、AlibabaPuHuiTi-3-65-Medium.woff2(5469328 bytes)、AlibabaPuHuiTi-3-75-SemiBold.woff2(5481108 bytes)。product-design-director 审查结论按清单修改后通过，已按要求修正 global.css:57 并复测通过。 |
| `P1-T1` | `P1` | 实现两阶段零残留倒计时、WGC 首帧锚定 RecordingClock、全屏/单窗口无光标采集与按需鼠标钩子 | `P0-T2`, `P0-T3` | 是 | `windows-capture-engineer` | `technical-director` | 已验收 | [technical-director 验收通过 @ 2026-12-17T20:01:40+08:00] cargo check --manifest-path src-tauri/Cargo.toml (exit 0, 0 warnings); cargo test --manifest-path src-tauri/Cargo.toml --lib (exit 0, 30 passed, 0 failed); cargo test --manifest-path src-tauri/Cargo.toml (exit 0, lib 30 passed / main 0 passed / doc-tests 0 passed). 新增 clock.rs、capture/sources.rs、capture/wgc_session.rs、input/{mod,mouse_hook,cursor_probe}.rs 并接入 capture_cmd.rs 与 lib.rs。经 technical-director 复审通过（已修复倒计时旧代状态重置竞态、Recording/Idle 事件乱序窗口、MouseHookHandle::install 超时 join 死锁）。备注：实机 WGC 画面捕获与 100ms 钩子卸载待本地真机核验。 |
| `P1-T2` | `P1` | 实现麦克风 25Hz 电平、WASAPI Loopback 静音保活双 WAV 写盘、CFR 实时编码与基础 1080p 导出 | `P0-T2`, `P0-T4`, `P1-T1` | 是 | `audio-media-engineer` | `technical-director` | 已验收 | [technical-director 验收通过 @ 2026-12-17T20:24:36+08:00] cargo check (exit 0, 0 warnings), cargo test --lib (exit 0, 49 passed, 0 failed), cargo test (exit 0, lib 49 + bin 0 + doc 0); technical-director read-only review passed after fixing B1-B3 & NB1-NB4/NB6. Real-device WASAPI mic/loopback, WGC capture, and live FFmpeg encode/export: pending local device verification (待本地真机核验). |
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
