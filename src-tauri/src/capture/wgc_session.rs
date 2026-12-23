use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, Receiver, Sender};
use parking_lot::Mutex;
use windows::core::{Interface, Ref};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

use crate::capture::dpi::align_even_min_dimensions;
use crate::capture::sources::{is_window_minimized, is_window_valid};
use crate::clock::RecordingClock;
use crate::commands::error::{AppError, AppErrorCode};

const READY_QUEUE_CAPACITY: usize = 3;
const FREE_POOL_CAPACITY: usize = 4;
const WGC_INIT_TIMEOUT: Duration = Duration::from_secs(5);
const WINDOW_STATE_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// 单窗口生命周期状态评估器（独立于 Win32 句柄，便于故障注入单元测试）：
/// - 若目标窗口失效（`is_valid == false`）立即返回 `Closed`；
/// - 若 `is_iconic` 发生翻转，原子更新 `minimized` 并返回 `Minimized` / `Restored`。
pub fn poll_window_lifecycle(
    is_valid: bool,
    is_iconic: bool,
    minimized: &AtomicBool,
) -> Option<WgcSessionEvent> {
    if !is_valid {
        return Some(WgcSessionEvent::Closed);
    }
    if is_iconic {
        if !minimized.swap(true, Ordering::AcqRel) {
            return Some(WgcSessionEvent::Minimized);
        }
    } else if minimized.swap(false, Ordering::AcqRel) {
        return Some(WgcSessionEvent::Restored);
    }
    None
}

/// 将采集宽高向下对齐到偶数，并钳制至不低于最小尺寸 `160x120`。
pub fn align_capture_dimensions(width: u32, height: u32) -> (u32, u32) {
    align_even_min_dimensions(width, height)
}

/// 剥离 D3D11 `RowPitch` 行尾填充字节，从 `(crop_x, crop_y)` 起裁剪 `width × height` 紧凑 BGRA 像素写入 `dst`。
pub fn copy_bgra_region_strip_pitch(
    src: &[u8],
    row_pitch: usize,
    crop_x: usize,
    crop_y: usize,
    width: usize,
    height: usize,
    dst: &mut Vec<u8>,
) {
    let row_bytes = width.saturating_mul(4);
    let x_offset_bytes = crop_x.saturating_mul(4);
    let total_bytes = row_bytes.saturating_mul(height);
    dst.clear();
    if row_bytes == 0 || height == 0 || x_offset_bytes.saturating_add(row_bytes) > row_pitch {
        return;
    }
    dst.reserve(total_bytes);
    for row in 0..height {
        let y = match crop_y.checked_add(row) {
            Some(v) => v,
            None => break,
        };
        let row_start = match y.checked_mul(row_pitch) {
            Some(v) => v,
            None => break,
        };
        let start = match row_start.checked_add(x_offset_bytes) {
            Some(v) => v,
            None => break,
        };
        let end = match start.checked_add(row_bytes) {
            Some(v) if v <= src.len() => v,
            _ => break,
        };
        dst.extend_from_slice(&src[start..end]);
    }
}

/// 剥离 D3D11 `RowPitch` 行尾填充字节，将紧凑 BGRA 像素写入 `dst`。
#[cfg(test)]
pub fn copy_bgra_strip_pitch(
    src: &[u8],
    row_pitch: usize,
    width: usize,
    height: usize,
    dst: &mut Vec<u8>,
) {
    copy_bgra_region_strip_pitch(src, row_pitch, 0, 0, width, height, dst);
}

#[derive(Debug)]
#[allow(dead_code)] // 字段供 P1-T2 实时编码线程消费
pub struct CapturedFrame {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub captured_at: Instant,
    pub pts_ns: u64,
}

/// 4 槽预分配循环复用缓冲池（3 就绪 + 4 空闲），背压时丢弃冗余帧以维持内存恒定。
pub struct FrameBufferPool {
    pub ready_tx: Sender<CapturedFrame>,
    pub ready_rx: Receiver<CapturedFrame>,
    pub free_tx: Sender<Vec<u8>>,
    pub free_rx: Receiver<Vec<u8>>,
}

impl FrameBufferPool {
    pub fn new(aligned_width: u32, aligned_height: u32) -> Self {
        let (ready_tx, ready_rx) = bounded(READY_QUEUE_CAPACITY);
        let (free_tx, free_rx) = bounded(FREE_POOL_CAPACITY);
        let slot_capacity = (aligned_width as usize)
            .saturating_mul(aligned_height as usize)
            .saturating_mul(4);
        for _ in 0..FREE_POOL_CAPACITY {
            let _ = free_tx.try_send(Vec::with_capacity(slot_capacity));
        }
        Self {
            ready_tx,
            ready_rx,
            free_tx,
            free_rx,
        }
    }

    pub fn try_acquire(&self) -> Option<Vec<u8>> {
        self.free_rx.try_recv().ok()
    }

    pub fn submit_or_recycle(&self, frame: CapturedFrame) -> bool {
        match self.ready_tx.try_send(frame) {
            Ok(()) => true,
            Err(err) => {
                let _ = self.free_tx.try_send(err.into_inner().data);
                false
            }
        }
    }

    pub fn recycle(&self, buf: Vec<u8>) {
        let _ = self.free_tx.try_send(buf);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WgcSessionEvent {
    Minimized,
    Restored,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WgcTarget {
    Monitor(isize),
    MonitorRegion { handle: isize, crop: CropRect },
    Window(u64),
}

pub struct WgcSessionHandle {
    pub frame_rx: Receiver<CapturedFrame>,
    pub recycle_tx: Sender<Vec<u8>>,
    pub event_rx: Receiver<WgcSessionEvent>,
    width: u32,
    height: u32,
    minimized: Arc<AtomicBool>,
    stop_tx: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl WgcSessionHandle {
    pub fn start(target: WgcTarget, clock: Arc<RecordingClock>) -> Result<Self, AppError> {
        let (init_tx, init_rx) = bounded::<Result<WgcInitReady, AppError>>(1);
        let (stop_tx, stop_rx) = bounded::<()>(1);
        let minimized = Arc::new(AtomicBool::new(false));
        let minimized_clone = minimized.clone();
        let stop_tx_for_thread = stop_tx.clone();

        let thread = thread::Builder::new()
            .name("xstudio-wgc".into())
            .spawn(move || {
                run_wgc_thread(
                    target,
                    clock,
                    minimized_clone,
                    init_tx,
                    stop_tx_for_thread,
                    stop_rx,
                );
            })
            .map_err(|err| wgc_error("无法启动 WGC 采集线程", Some(err.to_string())))?;

        match init_rx.recv_timeout(WGC_INIT_TIMEOUT) {
            Ok(Ok(ready)) => Ok(Self {
                frame_rx: ready.frame_rx,
                recycle_tx: ready.recycle_tx,
                event_rx: ready.event_rx,
                width: ready.width,
                height: ready.height,
                minimized,
                stop_tx: Some(stop_tx),
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = stop_tx.try_send(());
                let _ = thread.join();
                Err(err)
            }
            Err(err) => {
                let _ = stop_tx.try_send(());
                let _ = thread.join();
                Err(wgc_error("WGC 采集初始化超时", Some(err.to_string())))
            }
        }
    }

    #[allow(dead_code)] // 供 P1-T2 编码器初始化读取对齐宽度
    pub fn width(&self) -> u32 {
        self.width
    }

    #[allow(dead_code)] // 供 P1-T2 编码器初始化读取对齐高度
    pub fn height(&self) -> u32 {
        self.height
    }

    #[allow(dead_code)] // 供 P1-T2 CFR 补帧查询最小化状态
    pub fn is_minimized(&self) -> bool {
        self.minimized.load(Ordering::Acquire)
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.try_send(());
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WgcSessionHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

struct WgcInitReady {
    frame_rx: Receiver<CapturedFrame>,
    recycle_tx: Sender<Vec<u8>>,
    event_rx: Receiver<WgcSessionEvent>,
    width: u32,
    height: u32,
}

struct RoGuard {
    should_uninit: bool,
}

impl RoGuard {
    fn init_mta() -> Result<Self, AppError> {
        // SAFETY: 在专用采集线程启动时初始化 WinRT MTA，并在同一线程 Drop 时成对释放。
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => Ok(Self {
                should_uninit: true,
            }),
            Err(err) if err.code() == RPC_E_CHANGED_MODE => Ok(Self {
                should_uninit: false,
            }),
            Err(err) => Err(wgc_error("WinRT 初始化失败", Some(err.to_string()))),
        }
    }
}

impl Drop for RoGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: 仅在对应 RoInitialize 成功返回后调用一次。
            unsafe {
                RoUninitialize();
            }
        }
    }
}

/// 封装在 MTA 下创建的 `IDirect3DDevice` 以跨 `CreateFreeThreaded` 回调线程传递。
struct SendDirect3DDevice(IDirect3DDevice);

impl SendDirect3DDevice {
    fn get(&self) -> &IDirect3DDevice {
        &self.0
    }
}

// SAFETY: 本实例由 `CreateDirect3D11DeviceFromDXGIDevice` 在 MTA 中创建，
// Windows Graphics Capture `Direct3D11CaptureFramePool::CreateFreeThreaded` 与 `Recreate`
// 明确要求并在多线程间安全使用该敏捷 WinRT 设备包装。
unsafe impl Send for SendDirect3DDevice {}

struct StagingState {
    context: ID3D11DeviceContext,
    staging: Option<ID3D11Texture2D>,
    staging_width: u32,
    staging_height: u32,
    last_pool_size: SizeInt32,
}

fn wgc_error(message: impl Into<String>, detail: Option<String>) -> AppError {
    AppError {
        code: AppErrorCode::WgcInitFailed,
        message: message.into(),
        detail,
    }
}

fn create_d3d11_device() -> Result<(ID3D11Device, ID3D11DeviceContext), AppError> {
    let feature_levels = [D3D_FEATURE_LEVEL_11_0];
    let mut last_err = None;
    for driver_type in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: 传入有效指针与标准 D3D11 参数，输出接口由 windows-rs 托管引用计数。
        let res = unsafe {
            D3D11CreateDevice(
                None,
                driver_type,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        match (res, device, context) {
            (Ok(()), Some(dev), Some(ctx)) => return Ok((dev, ctx)),
            (Err(err), _, _) => last_err = Some(err.to_string()),
            _ => {}
        }
    }
    Err(wgc_error("创建 D3D11 设备失败", last_err))
}

fn create_capture_item(target: WgcTarget) -> Result<GraphicsCaptureItem, AppError> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(|err| wgc_error("获取 WGC Interop 工厂失败", Some(err.to_string())))?;
    // SAFETY: 传入调用方校验过的显示器或窗口句柄；若句柄无效 WinRT 返回错误而非崩溃。
    let item = unsafe {
        match target {
            WgcTarget::Monitor(handle) | WgcTarget::MonitorRegion { handle, .. } => {
                interop.CreateForMonitor(HMONITOR(handle as *mut c_void))
            }
            WgcTarget::Window(hwnd) => {
                interop.CreateForWindow(HWND(hwnd as usize as *mut c_void))
            }
        }
    }
    .map_err(|err| wgc_error("创建 WGC 采集目标失败", Some(err.to_string())))?;
    Ok(item)
}

fn ensure_staging_texture<'a>(
    device: &ID3D11Device,
    state: &'a mut StagingState,
    width: u32,
    height: u32,
) -> Option<&'a ID3D11Texture2D> {
    if state.staging.is_some() && state.staging_width == width && state.staging_height == height {
        return state.staging.as_ref();
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut texture: Option<ID3D11Texture2D> = None;
    // SAFETY: desc 有效且为 CPU 可读暂存纹理，无初始数据指针。
    let res = unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) };
    if res.is_ok() {
        state.staging = texture;
        state.staging_width = width;
        state.staging_height = height;
        state.staging.as_ref()
    } else {
        None
    }
}

fn run_wgc_thread(
    target: WgcTarget,
    clock: Arc<RecordingClock>,
    minimized: Arc<AtomicBool>,
    init_tx: Sender<Result<WgcInitReady, AppError>>,
    stop_tx: Sender<()>,
    stop_rx: Receiver<()>,
) {
    let _ro_guard = match RoGuard::init_mta() {
        Ok(guard) => guard,
        Err(err) => {
            let _ = init_tx.send(Err(err));
            return;
        }
    };

    let (d3d_device, d3d_context) = match create_d3d11_device() {
        Ok(pair) => pair,
        Err(err) => {
            let _ = init_tx.send(Err(err));
            return;
        }
    };

    let dxgi_device: IDXGIDevice = match d3d_device.cast() {
        Ok(dev) => dev,
        Err(err) => {
            let _ = init_tx.send(Err(wgc_error(
                "转换 IDXGIDevice 失败",
                Some(err.to_string()),
            )));
            return;
        }
    };
    // SAFETY: dxgi_device 为有效的 D3D11 DXGI 设备接口。
    let winrt_device: IDirect3DDevice = match unsafe {
        CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)
    }
    .and_then(|insp| insp.cast())
    {
        Ok(dev) => dev,
        Err(err) => {
            let _ = init_tx.send(Err(wgc_error(
                "创建 WinRT IDirect3DDevice 失败",
                Some(err.to_string()),
            )));
            return;
        }
    };

    let item = match create_capture_item(target) {
        Ok(item) => item,
        Err(err) => {
            let _ = init_tx.send(Err(err));
            return;
        }
    };

    let initial_size = match item.Size() {
        Ok(size) => size,
        Err(err) => {
            let _ = init_tx.send(Err(wgc_error("读取采集目标尺寸失败", Some(err.to_string()))));
            return;
        }
    };
    let (aligned_w, aligned_h) = match target {
        WgcTarget::MonitorRegion { crop, .. } => align_capture_dimensions(crop.width, crop.height),
        _ => align_capture_dimensions(
            initial_size.Width.max(0) as u32,
            initial_size.Height.max(0) as u32,
        ),
    };

    let pool = Arc::new(FrameBufferPool::new(aligned_w, aligned_h));
    let (event_tx, event_rx) = bounded::<WgcSessionEvent>(16);

    let closed_event_tx = event_tx.clone();
    let closed_stop_tx = stop_tx;
    let closed_token = match item.Closed(&TypedEventHandler::<GraphicsCaptureItem, _>::new(
        move |_, _| {
            let _ = closed_event_tx.try_send(WgcSessionEvent::Closed);
            let _ = closed_stop_tx.try_send(());
            Ok(())
        },
    )) {
        Ok(token) => token,
        Err(err) => {
            let _ = init_tx.send(Err(wgc_error(
                "绑定 WGC Closed 回调失败",
                Some(err.to_string()),
            )));
            return;
        }
    };

    let frame_pool = match Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        initial_size,
    ) {
        Ok(fp) => fp,
        Err(err) => {
            let _ = item.RemoveClosed(closed_token);
            let _ = init_tx.send(Err(wgc_error("创建 WGC 帧池失败", Some(err.to_string()))));
            return;
        }
    };

    let session: GraphicsCaptureSession = match frame_pool.CreateCaptureSession(&item) {
        Ok(s) => s,
        Err(err) => {
            let _ = frame_pool.Close();
            let _ = item.RemoveClosed(closed_token);
            let _ = init_tx.send(Err(wgc_error("创建 WGC 会话失败", Some(err.to_string()))));
            return;
        }
    };

    if let Err(err) = session.SetIsCursorCaptureEnabled(false) {
        let _ = session.Close();
        let _ = frame_pool.Close();
        let _ = item.RemoveClosed(closed_token);
        let _ = init_tx.send(Err(wgc_error("关闭 WGC 系统光标捕获失败", Some(err.to_string()))));
        return;
    }
    if let Err(err) = session.SetIsBorderRequired(false) {
        eprintln!("[wgc] SetIsBorderRequired(false) unsupported on current OS: {err}");
    }

    let staging_state = Arc::new(Mutex::new(StagingState {
        context: d3d_context,
        staging: None,
        staging_width: 0,
        staging_height: 0,
        last_pool_size: initial_size,
    }));
    let pool_for_cb = pool.clone();
    let device_for_cb = d3d_device.clone();
    let winrt_device_for_cb = SendDirect3DDevice(winrt_device.clone());
    let minimized_for_cb = minimized.clone();
    let event_tx_for_cb = event_tx.clone();

    let arrived_token = match frame_pool.FrameArrived(&TypedEventHandler::new(
        move |sender: Ref<'_, Direct3D11CaptureFramePool>, _| {
            let Ok(sender_pool) = sender.ok() else {
                return Ok(());
            };
            let Ok(frame) = sender_pool.TryGetNextFrame() else {
                return Ok(());
            };
            let frame_instant = Instant::now();

            if let WgcTarget::Window(hwnd) = target {
                if let Some(ev) = poll_window_lifecycle(
                    is_window_valid(hwnd),
                    is_window_minimized(hwnd),
                    &minimized_for_cb,
                ) {
                    let _ = event_tx_for_cb.try_send(ev);
                    if matches!(ev, WgcSessionEvent::Minimized | WgcSessionEvent::Closed) {
                        let _ = frame.Close();
                        return Ok(());
                    }
                } else if minimized_for_cb.load(Ordering::Acquire) {
                    let _ = frame.Close();
                    return Ok(());
                }
            }

            let Ok(content_size) = frame.ContentSize() else {
                let _ = frame.Close();
                return Ok(());
            };
            let mut needs_recreate = false;
            {
                let mut st = staging_state.lock();
                if content_size.Width > 0
                    && content_size.Height > 0
                    && (content_size.Width != st.last_pool_size.Width
                        || content_size.Height != st.last_pool_size.Height)
                {
                    st.last_pool_size = content_size;
                    needs_recreate = true;
                }
            }
            if needs_recreate {
                let _ = sender_pool.Recreate(
                    winrt_device_for_cb.get(),
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    2,
                    content_size,
                );
            }

            if content_size.Width <= 0 || content_size.Height <= 0 {
                let _ = frame.Close();
                return Ok(());
            }

            // 第 1 帧有效画面到达即锚定 RecordingClock
            let _ = clock.anchor_first_frame(frame_instant);
            let Some(pts_ns) = clock.sample_pts_ns(frame_instant) else {
                let _ = frame.Close();
                return Ok(());
            };

            if pool_for_cb.ready_tx.is_full() {
                let _ = frame.Close();
                return Ok(());
            }
            let Some(mut buf) = pool_for_cb.try_acquire() else {
                let _ = frame.Close();
                return Ok(());
            };

            let copied_dims = (|| -> Option<(u32, u32)> {
                let surface = frame.Surface().ok()?;
                let access: IDirect3DDxgiInterfaceAccess = surface.cast().ok()?;
                // SAFETY: WGC 帧表面底层由 D3D11 纹理支持。
                let src_tex: ID3D11Texture2D = unsafe { access.GetInterface().ok()? };
                let mut src_desc = D3D11_TEXTURE2D_DESC::default();
                // SAFETY: src_tex 为有效 COM 纹理指针。
                unsafe {
                    src_tex.GetDesc(&mut src_desc);
                }

                let avail_w = (content_size.Width as u32).min(src_desc.Width);
                let avail_h = (content_size.Height as u32).min(src_desc.Height);
                let (crop_x, crop_y, copy_w, copy_h) = match target {
                    WgcTarget::MonitorRegion { crop, .. } => {
                        let cw = crop.width & !1;
                        let ch = crop.height & !1;
                        if cw == 0
                            || ch == 0
                            || crop.x.checked_add(cw).is_none_or(|r| r > avail_w)
                            || crop.y.checked_add(ch).is_none_or(|b| b > avail_h)
                        {
                            return None;
                        }
                        (crop.x, crop.y, cw, ch)
                    }
                    _ => {
                        let cw = avail_w & !1;
                        let ch = avail_h & !1;
                        if cw == 0 || ch == 0 {
                            return None;
                        }
                        (0, 0, cw, ch)
                    }
                };

                let mut st = staging_state.lock();
                let staging_tex = ensure_staging_texture(
                    &device_for_cb,
                    &mut st,
                    src_desc.Width,
                    src_desc.Height,
                )?
                .clone();

                // SAFETY: staging_tex 与 src_tex 尺寸格式匹配，Map/Unmap 在同一 Mutex 保护下成对执行。
                unsafe {
                    st.context.CopyResource(&staging_tex, &src_tex);
                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    if st
                        .context
                        .Map(&staging_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                        .is_err()
                    {
                        return None;
                    }
                    let needed_rows = (crop_y as usize).saturating_add(copy_h as usize);
                    let slice_len = (mapped.RowPitch as usize).saturating_mul(needed_rows);
                    if !mapped.pData.is_null() && slice_len > 0 {
                        let slice =
                            std::slice::from_raw_parts(mapped.pData as *const u8, slice_len);
                        copy_bgra_region_strip_pitch(
                            slice,
                            mapped.RowPitch as usize,
                            crop_x as usize,
                            crop_y as usize,
                            copy_w as usize,
                            copy_h as usize,
                            &mut buf,
                        );
                    }
                    st.context.Unmap(&staging_tex, 0);
                }
                Some((copy_w, copy_h))
            })();

            let _ = frame.Close();

            if let Some((w, h)) = copied_dims {
                let _ = pool_for_cb.submit_or_recycle(CapturedFrame {
                    data: buf,
                    width: w,
                    height: h,
                    captured_at: frame_instant,
                    pts_ns,
                });
            } else {
                pool_for_cb.recycle(buf);
            }
            Ok(())
        },
    )) {
        Ok(token) => token,
        Err(err) => {
            let _ = session.Close();
            let _ = frame_pool.Close();
            let _ = item.RemoveClosed(closed_token);
            let _ = init_tx.send(Err(wgc_error(
                "绑定 WGC FrameArrived 回调失败",
                Some(err.to_string()),
            )));
            return;
        }
    };

    if let Err(err) = session.StartCapture() {
        let _ = frame_pool.RemoveFrameArrived(arrived_token);
        let _ = session.Close();
        let _ = frame_pool.Close();
        let _ = item.RemoveClosed(closed_token);
        let _ = init_tx.send(Err(wgc_error("启动 WGC 采集会话失败", Some(err.to_string()))));
        return;
    }

    let _ = init_tx.send(Ok(WgcInitReady {
        frame_rx: pool.ready_rx.clone(),
        recycle_tx: pool.free_tx.clone(),
        event_rx,
        width: aligned_w,
        height: aligned_h,
    }));

    // 阻塞等待外部 stop() 或目标窗口 Closed 信号；
    // 单窗口录制时每 50ms 轮询一次 IsWindow / IsIconic，防止最小化暂停 FrameArrived 时漏检状态切换或销毁。
    if let WgcTarget::Window(hwnd) = target {
        loop {
            match stop_rx.recv_timeout(WINDOW_STATE_POLL_INTERVAL) {
                Ok(()) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    if let Some(ev) = poll_window_lifecycle(
                        is_window_valid(hwnd),
                        is_window_minimized(hwnd),
                        &minimized,
                    ) {
                        let _ = event_tx.try_send(ev);
                        if ev == WgcSessionEvent::Closed {
                            break;
                        }
                    }
                }
            }
        }
    } else {
        let _ = stop_rx.recv();
    }

    let _ = frame_pool.RemoveFrameArrived(arrived_token);
    let _ = item.RemoveClosed(closed_token);
    let _ = session.Close();
    let _ = frame_pool.Close();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align_capture_dimensions_enforces_even_and_minimum() {
        assert_eq!(align_capture_dimensions(1921, 1081), (1920, 1080));
        assert_eq!(align_capture_dimensions(1920, 1080), (1920, 1080));
        assert_eq!(align_capture_dimensions(159, 119), (160, 120));
        assert_eq!(align_capture_dimensions(0, 0), (160, 120));
        assert_eq!(align_capture_dimensions(161, 121), (160, 120));
    }

    #[test]
    fn copy_bgra_strip_pitch_removes_row_padding() {
        // 2x2 BGRA（每行 8 字节），RowPitch = 12（含 4 字节填充）
        let src: Vec<u8> = vec![
            1, 2, 3, 4, 5, 6, 7, 8, 99, 99, 99, 99, // row 0
            9, 10, 11, 12, 13, 14, 15, 16, 88, 88, 88, 88, // row 1
        ];
        let mut dst = Vec::new();
        copy_bgra_strip_pitch(&src, 12, 2, 2, &mut dst);
        assert_eq!(
            dst,
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]
        );
    }

    #[test]
    fn copy_bgra_region_strip_pitch_crops_subrect_accurately() {
        // 4x3 BGRA（每行 16 字节），RowPitch = 20（含 4 字节填充）
        let mut src = Vec::new();
        for y in 0u8..3 {
            for x in 0u8..4 {
                src.extend_from_slice(&[x, y, x + y, 255]);
            }
            src.extend_from_slice(&[0xEE, 0xEE, 0xEE, 0xEE]);
        }
        let mut dst = Vec::new();
        // 裁剪 (1, 1, 2, 2)
        copy_bgra_region_strip_pitch(&src, 20, 1, 1, 2, 2, &mut dst);
        assert_eq!(
            dst,
            vec![
                1, 1, 2, 255, 2, 1, 3, 255, // y=1, x=1..2
                1, 2, 3, 255, 2, 2, 4, 255, // y=2, x=1..2
            ]
        );
    }

    #[test]
    fn frame_buffer_pool_bounds_slots_and_recycles_on_full_ready_queue() {
        let pool = FrameBufferPool::new(160, 120);
        let now = Instant::now();

        // 取出 4 块预分配槽位，第 5 次应返回 None
        let b1 = pool.try_acquire().unwrap();
        let b2 = pool.try_acquire().unwrap();
        let b3 = pool.try_acquire().unwrap();
        let b4 = pool.try_acquire().unwrap();
        assert!(pool.try_acquire().is_none());

        // 就绪队列容量为 3，前 3 帧入队成功，第 4 帧被丢弃并自动归还空闲池
        assert!(pool.submit_or_recycle(CapturedFrame {
            data: b1,
            width: 160,
            height: 120,
            captured_at: now,
            pts_ns: 1,
        }));
        assert!(pool.submit_or_recycle(CapturedFrame {
            data: b2,
            width: 160,
            height: 120,
            captured_at: now,
            pts_ns: 2,
        }));
        assert!(pool.submit_or_recycle(CapturedFrame {
            data: b3,
            width: 160,
            height: 120,
            captured_at: now,
            pts_ns: 3,
        }));
        assert!(!pool.submit_or_recycle(CapturedFrame {
            data: b4,
            width: 160,
            height: 120,
            captured_at: now,
            pts_ns: 4,
        }));

        // 第 4 帧的缓冲已归还，可再次取出
        assert!(pool.try_acquire().is_some());
    }

    #[test]
    fn window_lifecycle_emits_minimized_restored_and_closed_without_duplicates() {
        let minimized = AtomicBool::new(false);

        // 正常可见窗口不触发事件
        assert_eq!(poll_window_lifecycle(true, false, &minimized), None);
        assert!(!minimized.load(Ordering::Acquire));

        // 窗口最小化：首次触发 Minimized，持续最小化期间不再重复发射，保持静态补帧状态
        assert_eq!(
            poll_window_lifecycle(true, true, &minimized),
            Some(WgcSessionEvent::Minimized)
        );
        assert!(minimized.load(Ordering::Acquire));
        assert_eq!(poll_window_lifecycle(true, true, &minimized), None);

        // 窗口恢复：触发 Restored，恢复实时画面采集
        assert_eq!(
            poll_window_lifecycle(true, false, &minimized),
            Some(WgcSessionEvent::Restored)
        );
        assert!(!minimized.load(Ordering::Acquire));
        assert_eq!(poll_window_lifecycle(true, false, &minimized), None);

        // 目标窗口销毁（IsWindow == false）：立即触发 Closed 进入安全停录封包
        assert_eq!(
            poll_window_lifecycle(false, false, &minimized),
            Some(WgcSessionEvent::Closed)
        );
    }

    #[test]
    #[ignore]
    fn live_wgc_monitor_region_captures_non_black_frame() {
        let displays = crate::capture::sources::list_displays();
        let primary = displays
            .iter()
            .find(|d| d.is_primary)
            .or_else(|| displays.first())
            .expect("no display found");
        let (handle, rect) = crate::capture::sources::find_monitor_handle(&primary.monitor_id)
            .expect("monitor handle missing");
        let mon_w = (rect.right - rect.left) as u32;
        let mon_h = (rect.bottom - rect.top) as u32;
        let crop = CropRect {
            x: 100.min(mon_w.saturating_sub(320)),
            y: 100.min(mon_h.saturating_sub(240)),
            width: 1280.min(mon_w.saturating_sub(100)) & !1,
            height: 720.min(mon_h.saturating_sub(100)) & !1,
        };
        let clock = Arc::new(RecordingClock::default());
        clock.begin_recording().unwrap();
        let mut handle = WgcSessionHandle::start(
            WgcTarget::MonitorRegion { handle, crop },
            clock.clone(),
        )
        .expect("WgcSessionHandle::start failed");

        let frame = handle
            .frame_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("timed out waiting for WGC region frame");
        let non_zero_rgb = frame
            .data
            .chunks_exact(4)
            .filter(|px| px[0] != 0 || px[1] != 0 || px[2] != 0)
            .count();
        let total_px = (frame.width as usize) * (frame.height as usize);
        println!(
            "live WGC MonitorRegion frame: {}x{}, bytes={}, non_zero_rgb={}/{}",
            frame.width,
            frame.height,
            frame.data.len(),
            non_zero_rgb,
            total_px
        );
        handle.stop();
        assert!(non_zero_rgb > 0, "captured MonitorRegion frame is completely black");
    }
}
