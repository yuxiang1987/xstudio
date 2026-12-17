use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

use crate::commands::error::{AppError, AppErrorCode};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[allow(dead_code)] // 对齐 docs/TDD.md:903 常量契约并在单元测试中校验与 Win32 常量一致
pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE_RAW: u32 = 0x0000_2000;

struct GlobalJobHandle(HANDLE);

// SAFETY: Win32 Job Object 内核句柄在进程内可安全跨线程共享，
// 本模块仅将其作为只读句柄传入 AssignProcessToJobObject，并在进程存活期间保持打开。
unsafe impl Send for GlobalJobHandle {}
unsafe impl Sync for GlobalJobHandle {}

static GLOBAL_JOB: OnceLock<GlobalJobHandle> = OnceLock::new();

fn create_kill_on_close_job() -> Result<GlobalJobHandle, String> {
    // SAFETY: 传入 None 表示默认安全属性与匿名作业对象；调用成功时返回有效内核句柄。
    let job = unsafe { CreateJobObjectW(None, None) }
        .map_err(|err| format!("CreateJobObjectW 失败: {err}"))?;

    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

    // SAFETY: job 为上方创建的有效作业对象句柄；info 为栈上已零初始化并设置
    // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE 的结构体，指针与字节长度精确匹配。
    let set_result = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };

    if let Err(err) = set_result {
        // SAFETY: job 为本函数独占的有效句柄，设置失败后立即关闭以防内核句柄泄漏。
        unsafe {
            let _ = CloseHandle(job);
        }
        return Err(format!("SetInformationJobObject 失败: {err}"));
    }

    Ok(GlobalJobHandle(job))
}

fn get_or_init_global_job() -> Result<HANDLE, String> {
    if let Some(existing) = GLOBAL_JOB.get() {
        return Ok(existing.0);
    }

    let created = create_kill_on_close_job()?;
    let created_handle = created.0;
    if GLOBAL_JOB.set(created).is_err() {
        // SAFETY: 并发初始化时已有其他线程写入全局句柄，关闭本次多余创建的有效句柄。
        unsafe {
            let _ = CloseHandle(created_handle);
        }
    }

    GLOBAL_JOB
        .get()
        .map(|wrapper| wrapper.0)
        .ok_or_else(|| "全局 Job Object 句柄初始化后不可用".to_string())
}

/// 初始化全局 Windows Job Object 并开启 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`。
/// 函数幂等，可安全重复调用。
pub fn init_global_job_object() -> Result<(), String> {
    get_or_init_global_job().map(|_| ())
}

fn assign_child_to_global_job(child: &Child) -> Result<(), String> {
    let job = get_or_init_global_job()?;
    let proc_handle = HANDLE(child.as_raw_handle());

    // SAFETY: job 为全局有效作业对象句柄，proc_handle 来自当前存活 Child 进程且不转移所有权。
    unsafe { AssignProcessToJobObject(job, proc_handle) }
        .map_err(|err| format!("AssignProcessToJobObject 失败: {err}"))
}

/// 按 `docs/TDD.md:964` 优先级解析媒体工具路径：
/// 1. 当前可执行文件同目录下的 `{name}-x86_64-pc-windows-msvc.exe`
/// 2. 当前可执行文件同目录下的 `{name}.exe`
/// 3. 开发期回退查找系统 `PATH` 中的 `{name}.exe`
pub fn resolve_media_binary(name: &str) -> Result<PathBuf, AppError> {
    let sidecar_name = format!("{name}-x86_64-pc-windows-msvc.exe");
    let plain_name = format!("{name}.exe");

    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            for candidate_name in [&sidecar_name, &plain_name] {
                let candidate = exe_dir.join(candidate_name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(&plain_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    Err(AppError {
        code: AppErrorCode::FfmpegNotFound,
        message: format!("未找到内置或系统 {plain_name} 编码组件，请重新安装应用或配置 PATH"),
        detail: Some(format!(
            "已检查程序同目录的 {sidecar_name}、{plain_name} 及系统 PATH 中的 {plain_name}"
        )),
    })
}

/// 统一启动 `ffmpeg` / `ffprobe` 子进程：附加 `CREATE_NO_WINDOW` 标志并挂载至全局 Job Object。
/// 若挂载失败，立即终止并等待回收子进程，避免遗留孤儿进程。
pub fn spawn_media_command(
    binary: &Path,
    args: &[&str],
    stdin: Stdio,
    stdout: Stdio,
    stderr: Stdio,
) -> Result<Child, String> {
    let mut child = Command::new(binary)
        .args(args)
        .stdin(stdin)
        .stdout(stdout)
        .stderr(stderr)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|err| format!("failed to spawn {}: {err}", binary.display()))?;

    if let Err(err) = assign_child_to_global_job(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(err);
    }

    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_spec() {
        assert_eq!(CREATE_NO_WINDOW, 0x0800_0000);
        assert_eq!(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE_RAW, 0x0000_2000);
        assert_eq!(
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.0,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE_RAW
        );
    }

    #[test]
    fn resolve_missing_binary_returns_ffmpeg_not_found() {
        let err = resolve_media_binary("__xstudio_nonexistent_media_bin__")
            .expect_err("expected missing binary error");
        assert_eq!(err.code, AppErrorCode::FfmpegNotFound);
    }

    #[test]
    fn init_global_job_object_is_idempotent() {
        assert!(init_global_job_object().is_ok());
        assert!(init_global_job_object().is_ok());
    }

    #[test]
    fn spawn_media_command_runs_and_exits_cleanly() {
        let comspec = std::env::var_os("COMSPEC")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"));
        let mut child = spawn_media_command(
            &comspec,
            &["/C", "exit", "0"],
            Stdio::null(),
            Stdio::null(),
            Stdio::null(),
        )
        .expect("cmd.exe should spawn and attach to global job object");
        let status = child.wait().expect("cmd.exe should wait cleanly");
        assert!(status.success());
    }
}
