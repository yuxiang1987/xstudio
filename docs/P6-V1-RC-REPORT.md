# XStudio V1.0 代码准出报告（P6-T4 / P6 阶段验收）

- **所属阶段**：`P6 量化质检与准出验收期`（任务 `P6-T4`）
- **规范基线**：
  - `docs/PRD.md:321-358`（AC-1.1 至 AC-4D.2 共 21 条 Given/When/Then 验收标准）
  - `docs/PRD.md:30-35`（6 项首版 Non-Goals 边界核查）
  - `docs/TDD.md:921-959`（6 套自动化单测、`ffprobe` 媒体质检与三档高 DPI/防隐身色差基线）
- **执行角色**：`test-media-qa-engineer`
- **独立复审总监**：`qa-release-director`
- **核验环境**：Windows（本机 `ffmpeg` / `ffprobe` + Rust Cargo + Bun + 无头 Edge Canvas 2D），临时媒体文件全部写入系统临时目录并在测试结束自动清理，工作区无 `.mp4` / `.m4a` / `.xstudio` / `.part.mp4` 残留，无僵尸 `ffmpeg.exe` 进程。

---

## 1. 全量自动化验证命令实测汇总

全部 7 条必跑验证命令在最终代码定稿后于本机实际运行，退出码均为 `0`：

| 序号 | 执行命令 | 退出码 | 实测结果摘要 |
| :---: | :--- | :---: | :--- |
| 1 | `cargo check --manifest-path src-tauri/Cargo.toml` | `0` | `Finished dev profile [unoptimized + debuginfo] target(s)` |
| 2 | `cargo test --manifest-path src-tauri/Cargo.toml --lib` | `0` | `test result: ok. 105 passed; 0 failed; 0 ignored`（耗时 `47.57s`） |
| 3 | `bun run typecheck` | `0` | `$ tsc --noEmit` 零类型错误 |
| 4 | `bun test` | `0` | `76 pass, 0 fail`（覆盖 12 个测试文件，耗时 `182.00ms`） |
| 5 | `bun run build` | `0` | `vite build` 成功（`built in 822ms`） |
| 6 | `bun run qa:media` | `0` | Rust 8 项媒体质检全绿（含 12s 打板同步、Sidechain Ducking、2K60 600 帧、硬件回退、`cancel_test.mp4` 取消清理）+ 同源预览与导出帧 `PSNR = 43.83 dB >= 38.00 dB` |
| 7 | `bun run qa:dpi` | `0` | Rust 2 项 DPI/隐身质检全绿（WDA 回读 `0x11`、`#1E3A5F` 色差 `2 <= 2`、125%/150%/200% 主副屏洋红 `0`）+ 2.00x 光标热点欧氏距离 `0.707 px <= 1.5 px` + `public/dpi-target.html` 三档缩放像素精确通过 |

---

## 2. PRD 21 条 Given/When/Then 验收标准逐条核销矩阵

> 状态说明：
> - **自动化实测通过**：核心逻辑与全部量化指标均已由确定性自动化测试 / 真实 FFmpeg 编解码 / 无头浏览器实测闭环验证。
> - **自动化已覆盖 + 真机边界已列明**：确定性编解码、状态机、坐标算法、像素色差与容错降级均已通过自动化实测；依赖宿主机物理外设变更或系统级设置切换的子操作已单列于第 5 节真机复核清单。

### 2.1 采集子系统（AC-1.1 至 AC-1.8）

| 验收编号 | 验收名称 | 核销用例与实测命令 | 实测指标 vs PRD `Then` 阈值 | 核销状态 |
| :--- | :--- | :--- | :--- | :--- |
| `AC-1.1` | 多源采集与偶数像素对齐 | `cargo test --lib` (`capture::dpi::tests::crop_clamps_even_flush_edges_and_rejects_overflow_or_too_small`、`tdd_twelve_even_and_min_boundary_dimension_table`、`capture::wgc_session::tests::align_capture_dimensions_enforces_even_and_minimum`)；`bun run qa:media` (`h264_1080p60.mp4`、`ac4d2_2k60_10s.mp4`) | 奇数 `1281x719` 严格对齐偶数 `1280x718`（12 组 TDD 边界表全绿）；真实 60 FPS 编码 `ffprobe` 实测 `avg_fps=60.000`（`>= 55 FPS`）、`pix_fmt=yuv420p` 正常解码无绿边 | 自动化已覆盖 + 真机边界已列明 |
| `AC-1.2` | 悬浮录制岛与框选遮罩防录制隐身 | `bun run qa:dpi` (`dpi_stealth_qa_solid_bg_max_channel_delta_and_wda_readback`、`HOTSPOT-2X`)；`cargo test --lib` (`window_affinity::tests::*`) | Win32 `SetWindowDisplayAffinity/GetWindowDisplayAffinity(0x00000011)` 回读为 `true`；`#1E3A5F` 中间帧逐像素最大单通道色差 `max_channel_delta=2 <= 2`（4% 残影反向证伪 `8 > 2`）；`base_white_ghost=0` 零硬件光标残影 | 自动化已覆盖 + 真机边界已列明 |
| `AC-1.3` | 开录 3 秒倒计时与中途取消 | `bun run qa:media` (`qa_ac13_countdown_cancel_latency_under_100ms_and_zero_files`)；`cargo test --lib` (`cancelling_countdown_leaves_zero_disk_residue_and_skips_phase_two`)；已修复 `RecorderIslandWindow.tsx` 与 `RegionSelectorWindow.tsx` 倒计时态 `Esc` 取消 | 倒计时停在 `2` 取消实测延迟 `0.207 ms`（`< 100 ms`），状态立即恢复 `Idle`，临时录制目录新增媒体文件数 `0` | 自动化实测通过（已修 1 项缺陷并回归通过） |
| `AC-1.4` | 录制暂停与继续的时钟连续性 | `bun run qa:media` (`qa_ac14_pause_resume_3s_4s_3s_clock_continuity`、`qa_clapboard_12s_av_sync_pause_silence_ripple_delete`)；`cargo test --lib` (`clock::tests::multiple_pause_resume_cycles_keep_effective_pts_error_under_1ms`) | `3.0s + pause(4.0s) + 3.0s` 有效时长 `6.0000s`（落入 `6.0 ± 0.3s`），暂停期 `sample_pts_ns=None`，时钟漂移 `0.0000 ms`；12s 打板含暂停/静音/波纹删除 `max_av_delta=4.00 ms < 40 ms`，`|dur_diff|=0.00 ms <= 50 ms` | 自动化实测通过 |
| `AC-1.5` | 双路音频采集与无麦克风降级 | `cargo test --lib` (`audio::tests::*`、`audio::level_meter::tests::*`、`audio::silence_filler::tests::*`、`audio::wav_writer::tests::*`、`audio_filter_plan_covers_4_combinations_and_pre_volume_ducking`) | 双路 PCM 独立封装 WAV、电平表 25Hz 节流峰值映射正常、断流补零与时钟误差 `<= ±48` 帧（`1 ms`）；仅系统音无麦克风组合（Combo B）无崩溃正常导出 | 自动化已覆盖 + 真机边界已列明 |
| `AC-1.6` | 目标窗口在录制中途被关闭 | `cargo test --lib` (`capture::wgc_session::tests::window_lifecycle_emits_minimized_restored_and_closed_without_duplicates`、`project::schema::tests::*`、`media::media_qa_tests::qa_export_containers_codecs_resolutions_m4a_and_save_raw`) | 窗口关闭事件单次触发 `targetClosed` 无重复，安全封包产出标准 `moov < mdat` 可被 `ffprobe` 完整解析的 MP4 | 自动化已覆盖 + 真机边界已列明 |
| `AC-1.7` | 待机录制岛与编辑器双向闭环 | `cargo test --lib` (`project::storage::tests::atomic_save_load_and_cleanup_stale_temps`、`project::schema::tests::serializes_project_schema_and_pointer_track_roundtrip`)；源码核查 `RecorderIslandWindow.tsx:731` 与 `EditorMainWindow.tsx:622` | `project.xsc` 原子持久化往返对背景色板、主轨切口、标记点与缩放块参数 100% 一致；两处原生文件打开对话均严格过滤 `extensions: ['xsc']` | 自动化已覆盖 + 真机边界已列明 |
| `AC-1.8` | 磁盘空间不足前置拦截与录制中安全封包 | `cargo test --lib` (`capture::disk_guard::tests::*`、`commands::capture_cmd::tests::start_disk_space_precheck_blocks_below_500mb_without_state_or_dir_pollution`、`low_disk_space_guard_auto_stops_recording_and_paused_with_summary`) | `< 500 MB`（含 `300 MB`）立即拦截开录且零状态/目录污染；录制中跌破 `200 MB` 立即触发安全停止回调并安全封包 | 自动化已覆盖 + 真机边界已列明 |

### 2.2 全局光标轨迹、点击反馈与打点（AC-3.1 至 AC-3.4）

| 验收编号 | 验收名称 | 核销用例与实测命令 | 实测指标 vs PRD `Then` 阈值 | 核销状态 |
| :--- | :--- | :--- | :--- | :--- |
| `AC-3.1` | 光标轨迹高采样与光标形态识别 | `cargo test --lib` (`input::cursor_probe::tests::*`，含 `move_thinning_keeps_4ms_or_1px_delta_and_buttons_always_kept`、`normalize_does_not_clamp_and_sets_in_bounds`、`system_cursor_handles_map_all_six_kinds`) | 4ms 节流（`<= 250 Hz`，远高于 `>= 60 Hz`）且点击事件 100% 保留；窗口内归一化坐标位于 `[0.0, 1.0]` 且 `inBounds=true`；6 类系统光标完整映射含 `arrow`、`ibeam`、`hand` | 自动化已覆盖 + 真机边界已列明 |
| `AC-3.2` | 全局热键录制与实时打点 | `cargo test --lib` (`input::hotkeys::tests::live_marker_routes_by_phase_and_editor_focus`、`toggle_rec_stops_when_recording_or_paused_unless_exporting`、`toggle_rec_starts_only_when_island_ready_and_not_blocked`) | `Ctrl+Alt+M` 在录制态实时写入当前时钟时间戳标记点，`Ctrl+Alt+R` 在录制/暂停态立即停止并携带 `hotkey` 触发源 | 自动化已覆盖 + 真机边界已列明 |
| `AC-3.3` | 矢量化光标重绘、倍率与静止自动隐藏 | `bun test` (`src/core/acVerification.test.ts` `AC-3.3`、`src/core/pointerTrack.test.ts`、`src/renderer/compositeRenderer.test.ts`) | `dot` 聚光圆点 `2.40x`、涟漪开启、静止 2s 隐藏开启：第 `0.5s` `opacity=1.000`；第 `3.5s` `opacity=0`；第 `4.6s` 恢复显示（`opacity > 0.5`）且 `clickPhase ∈ (0, 1)` 渲染扩散涟漪 | 自动化实测通过 |
| `AC-3.4` | 高 DPI 显示器缩放坐标零偏移校验 | `bun run qa:dpi`（`dpi_stealth_qa_target_crop_and_ffmpeg_zero_overflow`、`HOTSPOT-2X`、`HTML-TARGET`）；`cargo test --lib` (`five_dpi_tiers_have_zero_rounding_drift`、`negative_origin_secondary_monitors_preserve_signed_coords_and_cursor_hotspot`) | 125%/150%/200% 主副屏洋红警戒像素 `magenta_total=0`、四边纯绿完整检出；2.00x 点击帧矢量光标尖端与靶心欧氏距离 `0.707 px`（`<= 1.5 px <= 2 px`）；`dpi-target.html` 三档像素精确通过 | 自动化已覆盖 + 真机边界已列明 |

### 2.3 自动运镜、画面美化、多轨时间线与导出（AC-4A.1 至 AC-4D.2）

| 验收编号 | 验收名称 | 核销用例与实测命令 | 实测指标 vs PRD `Then` 阈值 | 核销状态 |
| :--- | :--- | :--- | :--- | :--- |
| `AC-4A.1` | 自动运镜生成与末尾停止点击守卫 | `bun test` (`src/core/acVerification.test.ts` `AC-4A.1`、`src/core/autoZoomPlanner.test.ts`) | 场景一 10s 录制精确生成 `2` 个缩放块（`scale=1.60x`、`enter=0.70s`、`hold=0.90s`、`exit=0.70s`、`easing='spring'`），剔除 `4.5s` 窗外点击与 `10.0s` 停止按钮点击；场景二 `9.2s` 演示点击 + `hotkey` 停止完整保留生成 `1` 个缩放块 | 自动化实测通过 |
| `AC-4A.2` | 焦点模式切换与 3D 透视渲染一致性 | `bun test` (`src/core/acVerification.test.ts` `AC-4A.2`、`src/renderer/compositeRenderer.test.ts`)；`bun run qa:media` (`PSNR`) | 第 `3.5s` 时 `auto` 模式焦点随光标移向 `(>0.4, >0.4)`，`fixed` 模式恒定锚定 `(0.2, 0.2)`；`tilt3D` 预览与导出共享 `renderCompositeFrame` 产生完全一致变换矩阵；同源预览与导出帧 `PSNR=43.83 dB >= 38.00 dB` | 自动化实测通过 |
| `AC-4B.1` | 画面美化参数、场景预设与主题切换 | `bun test` (`src/core/acVerification.test.ts` `AC-4B.1`、`src/core/editorWorkbench.test.ts`)；源码核查 `src/styles/tokens.css:222-226` 与 `EditorMainWindow.tsx:169` | 应用 `短视频竖屏 · 自动聚焦` 后：`9:16`、`violet`、留白 `28 px`、圆角 `14 px`、无外框 `none`；切换深色主题 `data-theme="dark"` 且 `--bg-deep: #1B1B1A`；按一次 `Ctrl+Z` 画布外观一步还原预设前状态 | 自动化实测通过 |
| `AC-4C.1` | 片段切割 0.6 秒最小长度保护 | `bun test` (`src/core/acVerification.test.ts` `AC-4C.1`、`src/core/timelineOps.test.ts`) | `0.35s` 切割被拒、片段数不变、Toast 精确为 `切口过近，片段最短保留 0.6 秒`；`2.00s` 成功拆分为 `2.00s` 与 `3.00s` 两段且 `tool` 自动复位为 `select` | 自动化实测通过 |
| `AC-4C.2` | 波纹删除多轨联动与最后一段画面保护 | `bun test` (`src/core/acVerification.test.ts` `AC-4C.2`、`src/core/timelineOps.test.ts`) | 删 B 后总时长 `8.0s`、C 起点前移至 `4.0s`、M1 移除、M2 前移至 `6.0s`、Z1 前移至 `5.0s..7.0s`；仅剩片段 A 时按 `Delete` 拦截并提示 `至少保留一段主轨道画面` | 自动化实测通过 |
| `AC-4C.3` | 连续滑杆操作的合并粒度撤销与重做 | `bun test` (`src/core/acVerification.test.ts` `AC-4C.3`、`src/core/historyStack.test.ts`、`src/core/timelineOps.test.ts`) | 留白 `54 px` 经 20 次中间值连续拖动至 `90 px` 后，`Ctrl+Z` 一步回 `54 px` 且历史栈空，`Ctrl+Y` 一步恢复 `90 px` | 自动化实测通过 |
| `AC-4C.4` | 时间轴连续缩放锚点保持与 Alt 临时绕过磁吸 | `bun test` (`src/core/acVerification.test.ts` `AC-4C.4`、`src/core/timelineOps.test.ts`) | `56 px/s -> 110 px/s` 缩放锚点屏幕位置误差 `<= 1 px`（舍入内零跳移）；距离标记点 `3 px` 时 `bypassSnap=false` 吸附到 `5.000s`，`bypassSnap=true`（`Alt`）精准停留在 `rawTime` | 自动化实测通过 |
| `AC-4D.1` | 双轨混音与人声压低（Ducking） | `bun run qa:media` (`qa_sidechain_ducking_astats_attenuation_and_true_peak`、`qa_export_containers_codecs_resolutions_m4a_and_save_raw`) | `export_audio.m4a`: `codec=aac`、`sample_rate=48000`、`bit_rate=253.3 kbps`；Ducking 衰减实测 `11.95 dB`（落入 `9.0..=14.0 dB` 且 `>= 9 dB`），全片真峰值 `-5.00 dBTP <= -0.9 dBTP` 零削波 | 自动化实测通过 |
| `AC-4D.2` | 成片导出规格准确性、硬件回退与中途取消清理 | `bun run qa:media` (`qa_ac4d2_2k60_10s_hw_fallback_and_cancel_cleanup`)；`cargo test --lib` (`export_early_fallback_replays_h264_and_hevc_cleans_part_file_and_releases_cache`、`session_http_auth_conflict_reorder_and_cancel_cleanup`) | 场景一 10s 2K60：`codec=h264`、`yuv420p`、`2560x1440`、`avg_fps=60.000`、`nb_frames=600`（`600 ± 5`）、`moov=32 < mdat=7730`；场景二模拟硬件失败自动回退 `libx264` 成功导出；场景三 `cancel_test.mp4` 30%（9/30 帧）取消耗时 `15.38 ms < 1000 ms`，残留文件数 `0` | 自动化实测通过 |

---

## 3. 首版 6 项排除项（Non-Goals）零越界核查

对照 `docs/PRD.md:30-35` 对全仓库 `src/`、`src-tauri/src/`、`package.json` 与 `src-tauri/tauri.conf.json` 执行关键词与架构边界核查：

| 排除项 | 排除范围 | 核查结论 |
| :--- | :--- | :--- |
| Non-Goal 1 摄像头子系统 | 不含摄像头画中画、美颜、蒙版、提词器 | **零越界**（`compositeRenderer.ts:488` 仅含镜头缩放注释 `camera zoom`，无任何摄像头采集代码） |
| Non-Goal 2 移动设备投屏 | 不含 iPhone/iPad 有线或无线直连投屏 | **零越界**（无相关依赖或采集源） |
| Non-Goal 3 字幕识别与翻译 | 不含离线语音转字幕、双语翻译、SRT 导入导出 | **零越界**（`InspectorPanel.tsx:648` 仅含 CSS 类名 `inspector-subtitle`，无任何字幕/ASR 功能） |
| Non-Goal 4 动效与外部素材库 | 不含 HTML 动效轨道、自由文字贴图、跨项目素材库 | **零越界**（时间线仅含标记轨、主视频轨、缩放轨） |
| Non-Goal 5 AI 助手与 MCP | 不含外部 AI 助手或 MCP 协议接口 | **零越界**（无相关客户端/服务端集成） |
| Non-Goal 6 变速与定格帧 | 不含视频倍速调节与定格帧插入 | **零越界**（`TimelineClip` 仅含起止裁剪，无倍速/定格字段） |

同时核查 P7 边界：`src-tauri/tauri.conf.json` 未提前开启 `bundle.active` 或修改 `bundle.externalBin`，`src-tauri/capabilities/*.json` 未放宽任何权限，未提前执行任何 P7 Sidecar 打包或发布操作。

---

## 4. 缺陷清零记录

| 缺陷编号 | 关联 AC | 发现现象与根因 | 外科手术式修复 | 回归验证 |
| :--- | :--- | :--- | :--- | :--- |
| `DEF-P6T4-01` | `AC-1.3` | 核销倒计时中途按 `Esc` 取消时发现 `src/windows/RecorderIslandWindow.tsx:424` 的 `keydown` 监听限定 `if (phase !== 'idle') return;`，且 `src/windows/RegionSelectorWindow.tsx:410` 仅在 `phaseRef.current === 'idle'` 时响应 `Escape`，导致 `countdown` 状态下按 `Esc` 无法取消倒计时 | 1. 在 `RecorderIslandWindow.tsx` 放行 `phase === 'countdown'` 时的 `Escape` 键，立即调用 `ipcClient.cancelCountdown()` 并复位 `idle`；<br>2. 在 `RegionSelectorWindow.tsx` 放行 `phaseRef.current === 'countdown'` 时的 `Escape` 键并调用 `ipcClient.cancelCountdown()` | 新增 `qa_ac13_countdown_cancel_latency_under_100ms_and_zero_files`（实测 `0.207 ms < 100 ms`，新增文件数 `0`）；`bun run typecheck`、`bun run build`、`cargo test --lib` 全绿 |

---

## 5. 宿主机真机人工复核边界与一键复核命令

本报告严格区分「自动化已实测」与「依赖宿主机物理系统/GUI 交互的真机人工复核」。以下子场景无法在不破坏宿主机系统配置的前提下由纯自动化脚本代替，已在自动化中覆盖全部编解码、状态机、像素算法与容错逻辑，交付真机一键复核入口如下：

1. **真实打板录屏导出端到端同步复核（`AC-1.1` / `AC-1.4`）**：打开 `public/clapboard.html` 实录 12s（含静音与暂停恢复）并导出 MP4 后运行：
   ```powershell
   node scripts/qa/verify-media-p6-t2.mjs --clapboard <exported_clapboard.mp4>
   ```
2. **宿主机全局切换 125% / 150% / 200% DPI 靶标实录复核（`AC-3.4`）**：在目标 DPI 屏幕打开 `public/dpi-target.html`，框选纯绿内框录制并点击纯红靶心后运行：
   ```powershell
   node scripts/qa/verify-dpi-stealth-p6-t3.mjs --target <raw_screen.mp4>
   ```
3. **宿主机桌面纯色 `#1E3A5F` 防录制隐身实录复核（`AC-1.2`）**：全屏铺满 `#1E3A5F` 背景并将录制岛与框选虚线框置于中心录制 2s 后运行：
   ```powershell
   node scripts/qa/verify-dpi-stealth-p6-t3.mjs --stealth <raw_screen.mp4>
   ```
4. **物理外设与系统设置人工抽检**：系统声音设置禁用全部麦克风开录（`AC-1.5` 场景二）、录制中途物理关闭记事本窗口（`AC-1.6`）、虚拟低空间分区写入（`AC-1.8`）、前台浏览器后台热键 `Ctrl+Alt+M` / `Ctrl+Alt+R` 实测（`AC-3.2`）及原生文件对话 `.xsc` 往返打开（`AC-1.7`）。

---

## 6. 质量与交付总监（`qa-release-director`）独立复审签字栏

- **复审角色**：`qa-release-director`（只读独立复审）
- **复审状态**：已签发（`2026-12-19`）
- **P6-T4 验收结论**：**通过（准予交付）**
- **P6 阶段 `exitGate` 准出结论**：**同意 P6 阶段准出**
- **总监签字评语**：经 `qa-release-director` 独立只读复审，PRD 全部 21 条 Given/When/Then 验收标准（AC-1.1 至 AC-4D.2）与 TDD 9.2-9.4 量化基线均已逐条实测核销，7 条全量验证命令退出码均为 0（Rust 105 passed、TS 76 pass、打板同步 max_av_delta=4.00ms < 40ms、Ducking 11.95dB/-5.00dBTP、2K60 600帧 moov<mdat、PSNR=43.83dB、WDA 0x11 回读 true、#1E3A5F 色差 2<=2、三档 DPI 洋红 0、光标热点误差 0.707px<=1.5px），DEF-P6T4-01 倒计时 Esc 取消缺陷已闭环修复，6 项 Non-Goals 与 P7 边界零越界，宿主机真机人工复核边界诚实列明。同意 P6-T4 准予交付，同意 P6 阶段 exitGate 准出，可正式进入 P7 Sidecar 打包与纯净发布期。
