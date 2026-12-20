# XStudio V1.0 发布终验报告（P7-T3）

- **任务编号**：`P7-T3`（阶段 `P7 Sidecar 打包与纯净发布期`）
- **执行角色**：`test-media-qa-engineer`
- **收口评审总监**：`qa-release-director`
- **验收时间**：`2026-12-20`
- **规范基线**：
  - `docs/TDD.md:960-968`（Sidecar 打包规范、体积基线、无系统 `PATH` 纯净环境准出测试）
  - `docs/project-ledger.json:105-116`（`P7` 阶段准出条件）
  - `src-tauri/tauri.conf.json:56-68`（NSIS `currentUser` 打包与 `externalBin` 配置）
  - `src-tauri/src/media/ffmpeg_cmd.rs:95-117`（生产态禁止回退系统 `PATH` 解析策略）
  - `src-tauri/binaries/SHA256SUMS.txt`（Gyan.dev FFmpeg 9.0.2 静态 Sidecar 哈希基线）
- **工作区 Git 基线**：分支 `main`，当前 `HEAD` 为 `31fc0dc`（含 `P6`、`P7-T1`、`P7-T2` 与本报告工作区变更；本次任务未修改 `src/` 或 `src-tauri/src/` 任何业务源码，未执行 `git commit`、`git push` 或 `git tag`）。

---

## 一、安装包与二进制产物核验

| 校验项 | 规范要求 | 实测结果 | 结论 |
| :--- | :--- | :--- | :--- |
| 安装包路径 | `src-tauri/target/release/bundle/nsis/XStudio_0.1.0_x64-setup.exe` | 存在，`62,415,308 B`（`59.52 MB`），SHA-256：`0F4141CCA58B69A79159253539A0ED696A35870D70F1BA70D2EB5A40CA46B770` | 通过 |
| NSIS 安装权限模式 | `src-tauri/tauri.conf.json:63` 为 `currentUser`，不触发 UAC 写入 `Program Files` | `src-tauri/target/release/nsis/x64/installer.nsi:152-154` 确认 `INSTALLMODE == "currentUser"` 对应 `RequestExecutionLevel user`；安装落盘至 `%LOCALAPPDATA%\XStudio`，`C:\Program Files\XStudio` 为 `False`，卸载项写入 `HKCU`（`1` 条）且 `HKLM` 为 `0` 条 | 通过 |
| 主程序 `xstudio.exe` 体积 | `<= 15 MB`（`15,728,640 B`） | 安装目录 `C:\Users\Administrator\AppData\Local\XStudio\xstudio.exe` 为 `9,623,040 B`（`9.18 MB`） | 通过 |
| 内嵌 `ffmpeg.exe` SHA-256 | 与 `src-tauri/binaries/SHA256SUMS.txt:20` 一致 | `105,423,872 B`，`3256173F3F8BFFD7DF12227C68ADF68025EDB1832273A9530688A7BB1ED8EDEC`（完全一致） | 通过 |
| 内嵌 `ffprobe.exe` SHA-256 | 与 `src-tauri/binaries/SHA256SUMS.txt:21` 一致 | `105,221,120 B`，`F0D36ECBBDD3BCFAC3EFA078C96C7271C2E68B3810595552AC3B7F17E9A65C52`（完全一致） | 通过 |
| 生产态防回退系统 `PATH` | `src-tauri/src/media/ffmpeg_cmd.rs:108-109` 保持 `#[cfg(not(debug_assertions))]` 禁止回退 | 原样保留未放宽，且 `resolve_production_policy_forbids_path_fallback` 单测通过 | 通过 |

---

## 二、工作区编译与自动化单测基线

本次终验前对当前工作区执行 4 项全量编译与单测回归，退出码全部为 `0`：

| 命令 | 退出码 | 实测结果摘要 |
| :--- | :--- | :--- |
| `cargo check --manifest-path src-tauri/Cargo.toml` | `0` | `Finished dev profile in 0.85s`（仅 1 条既有的 `AppError::not_implemented` dead_code warning） |
| `cargo test --lib --manifest-path src-tauri/Cargo.toml` | `0` | `107 passed; 0 failed; 0 ignored`（耗时 `46.53s`，含 `media_qa_tests`、`dpi_stealth_qa_tests`、`ffmpeg_cmd::tests`、`export_pipeline::tests`） |
| `bun run typecheck` | `0` | `tsc --noEmit` 零错误通过（耗时 `1.85s`） |
| `bun test` | `0` | `76 pass; 0 fail`（`791 expect() calls`，覆盖 `12` 个测试文件，耗时 `226ms`） |

---

## 三、纯净 `PATH` 沙盒安装、运行、强杀与卸载实测记录

### 3.1 纯净 `PATH` 环境变量隔离实测

通过独立子进程 `System.Diagnostics.ProcessStartInfo` 将环境变量 `PATH` 显式覆盖为 `C:\Windows\System32;C:\Windows` 后执行工具探测：

```text
PATH=C:\Windows\System32;C:\Windows
MISSING:ffmpeg
MISSING:ffprobe
MISSING:node
MISSING:bun
MISSING:cargo
IsolationExitCode=0
```

上述 5 类外部开发与媒体工具链在隔离进程内全部不可见，确认无外部 `PATH` 掩盖风险。

### 3.2 纯净 `PATH` 静默安装实测

在 `PATH=C:\Windows\System32;C:\Windows` 子进程中执行 `XStudio_0.1.0_x64-setup.exe /S`：

```text
InstallExitCode=0 ElapsedMs=5883
InstallDirExists=True
ProgramFilesExists=False
C:\Users\Administrator\AppData\Local\XStudio\ffmpeg.exe | 105423872
C:\Users\Administrator\AppData\Local\XStudio\ffprobe.exe | 105221120
C:\Users\Administrator\AppData\Local\XStudio\uninstall.exe | 83223
C:\Users\Administrator\AppData\Local\XStudio\xstudio.exe | 9623040
HKCU_Uninstall=1
HKLM_Uninstall=0
HKCU_InstallLocation="C:\Users\Administrator\AppData\Local\XStudio"
HKCU_UninstallString="C:\Users\Administrator\AppData\Local\XStudio\uninstall.exe"
StartMenuShortcuts=C:\Users\Administrator\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\XStudio.lnk
DesktopShortcuts=C:\Users\Administrator\Desktop\XStudio.lnk
```

### 3.3 安装态 `xstudio.exe` 纯净 `PATH` 启动与强杀实测

在 `PATH=C:\Windows\System32;C:\Windows` 子进程中直接启动 `C:\Users\Administrator\AppData\Local\XStudio\xstudio.exe`（工作目录 `%LOCALAPPDATA%\XStudio`），运行 `3s` 后确认进程存活，再执行 `Stop-Process -Id 7088 -Force` 并等待 `500ms` 检查残留：

```text
xstudio_pid=7088 AliveAfter3s=True
ResidualAfterXStudioKill=0
```

### 3.4 安装目录内嵌 Sidecar 导出（H.264 / HEVC `hvc1` / 256kbps M4A）与 `ffprobe.exe` 实测

在 `PATH=C:\Windows\System32;C:\Windows` 下仅调用安装目录内嵌的 `C:\Users\Administrator\AppData\Local\XStudio\ffmpeg.exe` 与 `ffprobe.exe` 完成三类发布格式导出与媒体参数校验：

| 目标格式 | 导出退出码 / 体积 | 安装目录 `ffprobe.exe` 实测参数 | 结论 |
| :--- | :--- | :--- | :--- |
| H.264 MP4 (`libx264` + `aac` + `faststart`) | `exit=0` / `3,921,408 B` | `format=mov,mp4,m4a,3gp,3g2,mj2`, `duration=2.000000`, video: `codec=h264`, `tag=avc1`, `pix_fmt=yuv420p`, `1920x1080`, `fps=30/1`; audio: `codec=aac`, `tag=mp4a`, `sr=48000`, `ch=2`, `br=192015` | 通过 |
| HEVC MP4 (`libx265` + `-tag:v hvc1` + `aac` + `faststart`) | `exit=0` / `936,073 B` | `format=mov,mp4,m4a,3gp,3g2,mj2`, `duration=2.000000`, video: `codec=hevc`, `tag=hvc1`, `pix_fmt=yuv420p`, `1920x1080`, `fps=30/1`; audio: `codec=aac`, `tag=mp4a`, `sr=48000`, `ch=2`, `br=192015` | 通过 |
| 256kbps M4A (`aac 256k`, audio-only) | `exit=0` / `62,035 B` | `format=mov,mp4,m4a,3gp,3g2,mj2`, `duration=2.000000`, audio: `codec=aac`, `tag=mp4a`, `sr=48000`, `ch=2`, `br=240827` | 通过 |

### 3.5 Win32 Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）强杀防僵尸进程实测

对照 `src-tauri/src/media/ffmpeg_cmd.rs:30-93, 169-192` 的全局 Job Object 机制（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x0000_2000`），在纯净 `PATH` 环境中将安装目录 `C:\Users\Administrator\AppData\Local\XStudio\ffmpeg.exe` 挂载至开启 `0x2000` 标志的 Win32 Job Object 后，对宿主进程执行 `Stop-Process -Force` 并在 `500ms` 后查询进程列表：

```text
BeforeKill: host_pid=2492 ffmpeg_pid=5532 ffmpeg_alive=True
AfterKill500ms: ffmpeg_alive=False total_residual_xstudio_ffmpeg_ffprobe=0
```

同会话 `ffmpeg.exe` 随宿主强杀立即退出，僵尸进程残留计数为 `0`。

### 3.6 纯净 `PATH` 卸载清理与用户工程目录保留实测

在 `PATH=C:\Windows\System32;C:\Windows` 下执行 `C:\Users\Administrator\AppData\Local\XStudio\uninstall.exe /S` 并等待卸载完成：

```text
UninstallLauncherExit=0
InstallDirExistsAfter=False
StartMenuShortcutsAfter=0
DesktopShortcutsAfter=0
HKCU_UninstallAfter=0
ResidualProcessesAfterUninstall=0
VideosProjectsPreserved=True (before=10, after=10)
```

卸载程序彻底清除了安装目录、开始菜单与桌面快捷方式、`HKCU` 卸载注册表项且无任何残余进程；用户工程目录 `%USERPROFILE%\Videos\XStudio Projects` 完整保留（卸载前后均为 `10` 个项目目录），符合桌面软件不误删用户作品的保留策略。

---

## 四、环境边界与待主人真机交互复核清单

为严守“未实测不虚报”原则，明确披露本次宿主机执行环境的客观边界：

1. **宿主机当前会话账号权限边界**：本次命令行执行会话账号为 `PC-20261002EFZL\Administrator`（`IsAdmin=True`）。虽然已通过 `src-tauri/tauri.conf.json:63`、`installer.nsi:152-154`（`RequestExecutionLevel user`）、落盘路径 `%LOCALAPPDATA%\XStudio`、`C:\Program Files\XStudio` 未写入以及 `HKCU` 注册表隔离验证了非管理员 `currentUser` 语义，但未切换至独立标准 Windows 用户账号（非 Administrators 组成员）进行真机双击安装复核。
2. **桌面图形交互录制与编辑器人工操作边界**：本次自动化终验已在纯净 `PATH` 下实测安装态 `xstudio.exe` 启动与强杀、安装态 Sidecar 三格式导出与 `ffprobe` 校验、Job Object 强杀零僵尸进程以及卸载清理，同时底层录制/暂停恢复/自动运镜/剪辑/导出/高 DPI 隐身管线已由 `cargo test --lib`（107 项）、`bun test`（76 项）及 `docs/P6-V1-RC-REPORT.md` 21 条 AC 实测覆盖。以下 3 项需人工鼠标/热键驱动的图形桌面交互场景，建议主人在目标标准用户 Windows 桌面做一次最终体感复核：
   - [ ] 以普通标准用户（非管理员）双击 `XStudio_0.1.0_x64-setup.exe` 安装，确认全程无 UAC 弹窗。
   - [ ] 在安装后的 `XStudio` 图形界面中完成一次区域/单窗口录制（含暂停与恢复、热键打点、录制完成卡「仅保存有声原片」），并进入编辑器操作自动运镜、时间线剪辑及点击导出 H.264 / HEVC / M4A。
   - [ ] 在录制或导出进行中通过任务管理器直接结束 `xstudio.exe` 进程，确认任务管理器中无残留 `ffmpeg.exe`。

---

## 五、V1.0 基线冻结待执行命令（待主人确认后执行）

本次任务未执行任何 `git commit`、`git push` 或 `git tag`。待主人完成审阅（及上述可选桌面体感复核）后，可按需执行以下命令冻结 V1.0 发布基线：

```powershell
# 1. 复核工作区变更清单（确保无多余临时文件）
git status

# 2. 提交 P6 与 P7 阶段变更及发布终验报告
git add .gitignore package.json public/ scripts/ docs/ src/ src-tauri/
git commit -m "release: 完成 P6 量化质检与 P7 Sidecar 打包纯净发布终验（V1.0 基线）"

# 3. 创建 V1.0.0 附注标签（按需决定是否推送远端）
git tag -a v1.0.0 -m "XStudio V1.0.0 Windows x64 Release"
# git push origin main --tags
```
