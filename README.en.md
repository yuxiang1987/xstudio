<div align="center">

<img src="./assets/readme/hero-en.svg" alt="KinoCap Native Windows Auto-Zoom Screen Studio" width="100%" />

<p>
  <a href="./README.md">简体中文</a> · <strong>English</strong>
</p>

<p>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-1C1C1B?style=flat-square" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Stack-Tauri%202%20%2B%20Rust%20%2B%20React%2019-C4633F?style=flat-square" alt="Tauri 2 + Rust + React 19" />
  <img src="https://img.shields.io/badge/Release-v1.1.0-4F8A5C?style=flat-square" alt="v1.1.0" />
  <img src="https://img.shields.io/badge/Offline-100%25%20Local%20Sidecar-2D2D2B?style=flat-square" alt="100% Local" />
</p>

</div>

**KinoCap** is a native Windows 10/11 screen recording and lightweight editing studio built with Tauri 2, Rust, Windows Graphics Capture (WGC), and React 19. It combines cursorless screen capture, click-driven auto-zoom camera motion, 240Hz spring cursor smoothing, customizable canvas framing, and streaming offline export—running 100% locally with zero external PATH dependencies.

---

## Key Features

### 1. Native Capture & Stealth Floating Recorder
- **Three Capture Modes**: Full display, single window (auto-enumerating visible windows `>= 160×120`), and freehand drag-to-draw region capture. Both full-display and single-window idle modes display a crisp `1.5px` passthrough guide border across primary and negative-coordinate multi-DPI monitors (`100% / 125% / 150% / 200%`).
- **Self-Capture Stealth**: Applies Win32 `WDA_EXCLUDEFROMCAPTURE` with readback verification before showing floating windows so the recorder island never appears in captured footage, with automatic system tray fallback if unsupported.
- **Dual-Track A/V Sync**: Captures WASAPI system loopback audio (with silent keepalive stream to prevent silence gaps) and microphone audio independently, anchored to a monotonic WGC first-frame clock (measured clapboard A/V sync delta `4.00ms`).
- **Resilient Process & Disk Guards**: Every FFmpeg sidecar process is bound to a Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) for zero zombie processes on crash. Includes disk space guards (`< 500MB` start block, `< 200MB` safe auto-stop) and 500ms audio hot-plug reconnection.

### 2. Auto-Zoom & Single-Source 6-Layer Compositor
- **Automatic Zoom Planning**: Clusters in-bounds mouse clicks into smooth camera zoom envelopes (`1.60x` default scale, `0.70s` ease) while filtering out the trailing stop-button click.
- **240Hz Zero-Phase Spring Cursor**: Includes 8 vector cursor styles (Classic Dark, Classic Light, Terracotta, Gradient, Spotlight Ring, Pencil, Hand, Neon Glitch) and 6 deterministic click effects (Press, Single Ring, Double Ring, Soft Halo, Starburst, Sparks), plus velocity tilt, press rebound, 2s idle fade, and `±90ms` cut-boundary cursor bridging.
- **Canvas Framing & Personal Presets**: 8 gradient presets, background toggle, adjustable padding (automatically switches to frameless mode at `0px`), 5 aspect ratios (`Auto / 16:9 / 9:16 / 1:1 / 4:3`), corner radius, customizable inner border (`0–24px` with color picker), Win11/Browser mockups, and 3D tilt. Save multiple named **My Presets** and mark one as default for new recordings.
- **Synchronized Light/Dark Themes**: Warm paper light mode and charcoal dark mode sync in real time across the editor, recorder island, export modal, and native Windows title bars.

### 3. Non-Destructive Timeline & Streaming Export
- **Three-Track Editor**: Marker track, main video track (video / audio waveform view), and zoom track with `0.60s`-guarded razor split (`B`), ripple delete (`Delete`), snapping (`Alt` to bypass), anchor zoom (`Ctrl + Wheel`), and transactional undo/redo (`Ctrl+Z / Ctrl+Y`).
- **Offline Multi-Format Export**: Bundles SHA-256 verified static FFmpeg/FFprobe sidecars. Supports stream-copy raw save plus `MP4 (H.264)`, `MP4 (HEVC hvc1)`, and `M4A (256kbps)` export up to 4K 60 FPS with pre-fader vocal sidechain ducking (`11.95dB` measured attenuation) and `-1.0 dBTP` true-peak limiting.

---

## Architecture

<img src="./assets/readme/architecture-en.svg" alt="KinoCap Capture, Single-Source Compositing, and Streaming Export Architecture" width="100%" />

---

## Getting Started

### Option 1: Installer (Recommended)
Download `KinoCap_0.1.0_x64-setup.exe` from GitHub Releases. It installs per-user without administrator privileges and bundles static FFmpeg/FFprobe sidecars out of the box.

### Option 2: Build from Source

Prerequisites: Windows 10/11 (x64), [Bun](https://bun.sh/), [Rust toolchain](https://rustup.rs/) (MSVC), and WebView2 Runtime.

```powershell
# 1. Install frontend dependencies
bun install

# 2. Run desktop app in development mode
bun run tauri dev

# 3. Typecheck, unit tests, and frontend build
bun run typecheck
bun test
cargo test --manifest-path src-tauri/Cargo.toml --lib
bun run build

# 4. Build Windows NSIS installer (requires static ffmpeg/ffprobe in src-tauri/binaries/)
bun run tauri build --bundles nsis
```

> Large static FFmpeg/FFprobe binaries are excluded from Git via `.gitignore`; verified hashes are recorded in `src-tauri/binaries/SHA256SUMS.txt`.

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl + Alt + R` | Global start / stop recording |
| `Ctrl + Alt + M` | Add live marker during recording |
| `Space` | Play / pause preview |
| `B` | Toggle razor / select tool |
| `Delete` | Ripple delete selected clip, zoom, or marker |
| `M` | Add marker at playhead |
| `Ctrl + Z` / `Ctrl + Y` | Undo / redo |
| `Ctrl + E` | Open export modal |
| `Ctrl + Wheel` | Anchor-zoom timeline |
| `?` | Show full 14-shortcut reference |

---

## Project Layout

```text
.
├── assets/readme/          # Pure SVG README visual assets
├── public/                 # Subsetted local fonts and brand SVGs
├── src/
│   ├── core/               # Zero-DOM algorithms (auto-zoom, 240Hz spring, timeline, presets, theme)
│   ├── renderer/           # 6-layer compositor, export Worker, playback & WebAudio controllers
│   ├── components/         # Inspector panel, 3-track timeline, export modal, controls
│   ├── store/              # Editor store, transactional history stack, Tauri IPC client
│   └── windows/            # Recorder island, region selector overlay, editor main window
└── src-tauri/
    ├── src/capture/        # WGC capture, stealth readback, DPI crop, disk guard
    ├── src/audio/          # WASAPI loopback keepalive and microphone capture
    ├── src/input/          # On-demand WH_MOUSE_LL hook, UIPI probe, global hotkeys
    ├── src/media/          # Job Object wrapper, hardware probe, CFR encoder, streaming export
    └── src/project/        # Atomic project.xsc persistence and shared schema
```

## Verification Baseline

- Rust unit tests: `107 passed / 0 failed` (clock, multi-DPI crop, silence filler, disk guard, hot-plug recovery, legacy schema compatibility)
- TypeScript unit tests: `78 passed / 0 failed` (auto-zoom, spring cursor, timeline ripple ops, single-source compositor, export backpressure)
- Media & DPI QA: `bun run qa:media` and `bun run qa:dpi` passing (`4.00ms` A/V sync delta, `43.83dB` PSNR, zero out-of-bounds pixels across 125%/150%/200% DPI)
- Clean PATH sandbox verified: per-user NSIS install, 3-format export `ffprobe` checks, forced-kill zero zombie processes, and uninstall preserving user project files
