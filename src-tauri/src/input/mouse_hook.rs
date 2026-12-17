use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, Receiver, Sender};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, WH_MOUSE_LL, WM_QUIT, WM_USER,
};

use crate::commands::error::{AppError, AppErrorCode};

const RAW_CHANNEL_CAPACITY: usize = 16384;
const HOOK_INSTALL_TIMEOUT: Duration = Duration::from_secs(2);
const HOOK_UNINSTALL_BUDGET: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy)]
pub struct RawMouseEvent {
    pub x: i32,
    pub y: i32,
    pub msg: u32,
    pub instant: Instant,
}

static RAW_MOUSE_CH: OnceLock<(Sender<RawMouseEvent>, Receiver<RawMouseEvent>)> = OnceLock::new();
static HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);

fn raw_channel() -> &'static (Sender<RawMouseEvent>, Receiver<RawMouseEvent>) {
    RAW_MOUSE_CH.get_or_init(|| bounded(RAW_CHANNEL_CAPACITY))
}

pub fn raw_receiver() -> &'static Receiver<RawMouseEvent> {
    &raw_channel().1
}

/// 排空静态通道中可能残留的旧事件，应在启动新一次光标消费线程前调用。
pub fn drain_raw_events() {
    let rx = raw_receiver();
    while rx.try_recv().is_ok() {}
}

unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let _ = std::panic::catch_unwind(|| {
        if code >= 0 && HOOK_ACTIVE.load(Ordering::Relaxed) && lparam.0 != 0 {
            // SAFETY: 当 code >= 0 且 lparam 非空时，Windows 保证其指向有效的只读 MSLLHOOKSTRUCT。
            let info = *(lparam.0 as *const MSLLHOOKSTRUCT);
            if let Some((tx, _)) = RAW_MOUSE_CH.get() {
                let _ = tx.try_send(RawMouseEvent {
                    x: info.pt.x,
                    y: info.pt.y,
                    msg: wparam.0 as u32,
                    instant: Instant::now(),
                });
            }
        }
    });
    CallNextHookEx(None, code, wparam, lparam)
}

/// 按需挂载的 `WH_MOUSE_LL` 低级鼠标钩子句柄，停录或 `Drop` 时在 100ms 预算内卸载。
pub struct MouseHookHandle {
    hook_tid: Option<u32>,
    done_rx: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl MouseHookHandle {
    pub fn install() -> Result<Self, AppError> {
        // 确保静态通道在钩子触发前已完成初始化，避免回调内首次初始化开销。
        let _ = raw_channel();
        let (init_tx, init_rx) = bounded::<Result<u32, AppError>>(0);
        let (done_tx, done_rx) = bounded::<()>(1);

        let thread = thread::Builder::new()
            .name("xstudio-mouse-hook".into())
            .spawn(move || {
                // SAFETY: 预创建当前线程消息队列，避免 PostThreadMessageW 早于 GetMessageW 丢失 WM_QUIT。
                unsafe {
                    let mut msg = MSG::default();
                    let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
                }

                // SAFETY: low_level_mouse_proc 具备 catch_unwind 保护且零阻塞。
                let hook = match unsafe {
                    SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), None, 0)
                } {
                    Ok(h) => h,
                    Err(err) => {
                        let _ = init_tx.send(Err(AppError {
                            code: AppErrorCode::MouseHookInstallFailed,
                            message: "安装全局低级鼠标钩子失败".into(),
                            detail: Some(err.to_string()),
                        }));
                        return;
                    }
                };

                // SAFETY: 获取当前钩子线程 ID。
                let tid = unsafe { GetCurrentThreadId() };
                HOOK_ACTIVE.store(true, Ordering::Release);
                if init_tx.send(Ok(tid)).is_err() {
                    HOOK_ACTIVE.store(false, Ordering::Release);
                    // SAFETY: 调用方已超时放弃，立即卸载钩子并返回，避免进入消息循环导致 join 死锁。
                    unsafe {
                        let _ = UnhookWindowsHookEx(hook);
                    }
                    return;
                }

                let mut msg = MSG::default();
                // SAFETY: 在独立消息循环线程中泵取消息直至收到 WM_QUIT 或错误。
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                    HOOK_ACTIVE.store(false, Ordering::Release);
                    let _ = UnhookWindowsHookEx(hook);
                }
                let _ = done_tx.try_send(());
            })
            .map_err(|err| AppError {
                code: AppErrorCode::MouseHookInstallFailed,
                message: "无法启动鼠标钩子线程".into(),
                detail: Some(err.to_string()),
            })?;

        match init_rx.recv_timeout(HOOK_INSTALL_TIMEOUT) {
            Ok(Ok(tid)) => Ok(Self {
                hook_tid: Some(tid),
                done_rx,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(err) => {
                HOOK_ACTIVE.store(false, Ordering::Release);
                drop(init_rx);
                let _ = thread.join();
                Err(AppError {
                    code: AppErrorCode::MouseHookInstallFailed,
                    message: "等待鼠标钩子挂载超时".into(),
                    detail: Some(err.to_string()),
                })
            }
        }
    }

    pub fn stop(&mut self) {
        let Some(tid) = self.hook_tid.take() else {
            return;
        };
        HOOK_ACTIVE.store(false, Ordering::Release);
        // SAFETY: tid 为仍在运行的钩子线程 ID，投递 WM_QUIT 通知其退出 GetMessageW。
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if self.done_rx.recv_timeout(HOOK_UNINSTALL_BUDGET).is_ok() {
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        } else {
            // 超出 100ms 预算时再次投递 WM_QUIT 并避免无限阻塞调用方。
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            self.thread = None;
        }
    }
}

impl Drop for MouseHookHandle {
    fn drop(&mut self) {
        self.stop();
    }
}
