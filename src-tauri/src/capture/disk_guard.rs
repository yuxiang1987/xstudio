use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use parking_lot::{Condvar, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

use crate::commands::error::{AppError, AppErrorCode};

/// 开录前目标分区最低可用空间：500 MB（524,288,000 字节）。
pub const MIN_START_FREE_BYTES: u64 = 524_288_000;
/// 录制/暂停期间目标分区最低可用空间：200 MB（209,715,200 字节）。
pub const MIN_RECORDING_FREE_BYTES: u64 = 209_715_200;
/// 录制/暂停期间磁盘可用空间轮询周期：3 秒。
pub const DISK_POLL_INTERVAL: Duration = Duration::from_secs(3);

/// 可注入磁盘剩余字节探针类型，便于单测精准注入 `< 500 MB` 与 `< 200 MB` 故障场景。
pub type DiskSpaceProbe = Arc<dyn Fn(&Path) -> Result<u64, AppError> + Send + Sync>;

/// 生产态默认探针：调用 Win32 `GetDiskFreeSpaceExW` 查询当前用户可用字节数。
pub fn default_disk_space_probe() -> DiskSpaceProbe {
    Arc::new(query_free_bytes_available)
}

/// 若目标目录尚不存在，向上解析最近一个已存在的父目录（若路径指向已存在文件则取其父目录）。
pub fn resolve_existing_ancestor(path: &Path) -> Result<PathBuf, AppError> {
    if path.as_os_str().is_empty() {
        return Err(AppError {
            code: AppErrorCode::ProjectIoError,
            message: "磁盘空间检查路径不能为空".into(),
            detail: None,
        });
    }

    let mut current: Option<&Path> = Some(path);
    while let Some(candidate) = current {
        if candidate.exists() {
            if candidate.is_dir() {
                return Ok(candidate.to_path_buf());
            }
            if let Some(parent) = candidate.parent().filter(|p| !p.as_os_str().is_empty()) {
                if parent.is_dir() {
                    return Ok(parent.to_path_buf());
                }
            }
        }
        current = candidate.parent().filter(|p| !p.as_os_str().is_empty());
    }

    Err(AppError {
        code: AppErrorCode::ProjectIoError,
        message: "无法解析目标分区的有效目录路径".into(),
        detail: Some(path.display().to_string()),
    })
}

/// 通过 Win32 `GetDiskFreeSpaceExW` 查询 `path` 所在分区的当前用户可用字节数（`lpFreeBytesAvailableToCaller`）。
pub fn query_free_bytes_available(path: &Path) -> Result<u64, AppError> {
    let existing_dir = resolve_existing_ancestor(path)?;
    let mut wide: Vec<u16> = existing_dir.as_os_str().encode_wide().collect();
    wide.push(0);

    let mut free_bytes_available: u64 = 0;
    // SAFETY: `wide` 是以 NUL 结尾的有效 UTF-16 路径指针，`free_bytes_available` 为有效可写 u64 指针。
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free_bytes_available),
            None,
            None,
        )
    }
    .map_err(|err| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "查询目标分区磁盘可用空间失败".into(),
        detail: Some(format!("{}: {err}", existing_dir.display())),
    })?;

    Ok(free_bytes_available)
}

/// 开录前预检：若目标目录所在分区可用空间 `< 500 MB`，返回 `AppErrorCode::InsufficientDiskSpace`。
pub fn check_start_disk_space_with_probe(
    target_dir: &Path,
    probe: &dyn Fn(&Path) -> Result<u64, AppError>,
) -> Result<u64, AppError> {
    let free_bytes = probe(target_dir)?;
    if free_bytes < MIN_START_FREE_BYTES {
        let free_mb = free_bytes as f64 / (1024.0 * 1024.0);
        return Err(AppError {
            code: AppErrorCode::InsufficientDiskSpace,
            message: format!(
                "目标磁盘可用空间不足（当前可用 {free_mb:.0} MB，至少需要 500 MB），请释放磁盘空间后再开始录制"
            ),
            detail: Some(format!(
                "path={}, freeBytes={}, minRequiredBytes={}",
                target_dir.display(),
                free_bytes,
                MIN_START_FREE_BYTES
            )),
        });
    }
    Ok(free_bytes)
}

/// 录制/暂停期磁盘可用空间后台守护句柄，通过 `Condvar` 支持停录时毫秒级唤醒退出。
pub struct DiskSpaceGuardHandle {
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    join_handle: Option<JoinHandle<()>>,
}

impl DiskSpaceGuardHandle {
    pub fn start(
        watch_dir: PathBuf,
        poll_interval: Duration,
        probe: DiskSpaceProbe,
        on_low_space: impl FnOnce(u64) + Send + 'static,
    ) -> Result<Self, AppError> {
        let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
        let signal_clone = stop_signal.clone();

        let join_handle = thread::Builder::new()
            .name("xstudio-disk-guard".into())
            .spawn(move || {
                let (lock, cvar) = &*signal_clone;
                let mut callback = Some(on_low_space);

                loop {
                    {
                        let mut stopped = lock.lock();
                        if *stopped {
                            break;
                        }
                        let _ = cvar.wait_for(&mut stopped, poll_interval);
                        if *stopped {
                            break;
                        }
                    }

                    match probe(&watch_dir) {
                        Ok(free_bytes) if free_bytes < MIN_RECORDING_FREE_BYTES => {
                            if let Some(cb) = callback.take() {
                                cb(free_bytes);
                            }
                            break;
                        }
                        Ok(_) => {}
                        Err(err) => {
                            eprintln!("[disk-guard] failed to query free disk space: {err:?}");
                        }
                    }
                }
            })
            .map_err(|err| AppError {
                code: AppErrorCode::InvalidStateTransition,
                message: "无法启动磁盘空间守护线程".into(),
                detail: Some(err.to_string()),
            })?;

        Ok(Self {
            stop_signal,
            join_handle: Some(join_handle),
        })
    }

    /// 立即发出停止信号唤醒守护线程（不等待 join，可在停录初期调用）。
    pub fn signal_stop(&self) {
        let (lock, cvar) = &*self.stop_signal;
        *lock.lock() = true;
        cvar.notify_all();
    }

    /// 唤醒并回收守护线程；若当前就在守护线程自身回调内则跳过 join 防止死锁。
    pub fn stop(&mut self) {
        self.signal_stop();
        if let Some(handle) = self.join_handle.take() {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for DiskSpaceGuardHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Instant;

    #[test]
    fn resolves_nonexistent_nested_dir_and_queries_real_disk_space() {
        let nested = std::env::temp_dir()
            .join("xstudio-nonexistent-disk-guard-parent")
            .join("nested-child");
        assert!(!nested.exists());

        let ancestor = resolve_existing_ancestor(&nested).unwrap();
        assert!(ancestor.is_dir());

        let free_bytes = query_free_bytes_available(&nested).unwrap();
        assert!(free_bytes > 0);
    }

    #[test]
    fn start_check_rejects_below_500mb_and_allows_at_or_above_500mb() {
        let target = Path::new("C:\\Videos\\XStudio Projects");

        let err = check_start_disk_space_with_probe(target, &|_| Ok(MIN_START_FREE_BYTES - 1))
            .unwrap_err();
        assert_eq!(err.code, AppErrorCode::InsufficientDiskSpace);

        let exact = check_start_disk_space_with_probe(target, &|_| Ok(MIN_START_FREE_BYTES))
            .unwrap();
        assert_eq!(exact, MIN_START_FREE_BYTES);

        let above =
            check_start_disk_space_with_probe(target, &|_| Ok(MIN_START_FREE_BYTES + 1024))
                .unwrap();
        assert_eq!(above, MIN_START_FREE_BYTES + 1024);
    }

    #[test]
    fn guard_triggers_callback_below_200mb_and_exits_cleanly() {
        let free_bytes = Arc::new(AtomicU64::new(MIN_RECORDING_FREE_BYTES + 4096));
        let probe_bytes = free_bytes.clone();
        let probe: DiskSpaceProbe = Arc::new(move |_| Ok(probe_bytes.load(Ordering::Acquire)));

        let triggered = Arc::new(AtomicBool::new(false));
        let triggered_val = Arc::new(AtomicU64::new(0));
        let t_flag = triggered.clone();
        let t_val = triggered_val.clone();

        let mut guard = DiskSpaceGuardHandle::start(
            std::env::temp_dir(),
            Duration::from_millis(15),
            probe,
            move |bytes| {
                t_val.store(bytes, Ordering::Release);
                t_flag.store(true, Ordering::Release);
            },
        )
        .unwrap();

        thread::sleep(Duration::from_millis(40));
        assert!(!triggered.load(Ordering::Acquire));

        // 注入跌破 200 MB
        free_bytes.store(MIN_RECORDING_FREE_BYTES - 1, Ordering::Release);

        let deadline = Instant::now() + Duration::from_secs(1);
        while !triggered.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }

        assert!(triggered.load(Ordering::Acquire));
        assert_eq!(
            triggered_val.load(Ordering::Acquire),
            MIN_RECORDING_FREE_BYTES - 1
        );
        guard.stop();
    }

    #[test]
    fn guard_stop_wakes_immediately_without_waiting_poll_interval() {
        let probe: DiskSpaceProbe = Arc::new(|_| Ok(MIN_START_FREE_BYTES * 4));
        let mut guard = DiskSpaceGuardHandle::start(
            std::env::temp_dir(),
            Duration::from_secs(30),
            probe,
            |_| panic!("low space callback should not fire"),
        )
        .unwrap();

        let started = Instant::now();
        guard.stop();
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "guard.stop() took too long: {:?}",
            started.elapsed()
        );
    }
}
