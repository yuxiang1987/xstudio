use std::ffi::OsStr;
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
/// 3. 仅在开发构建（`#[cfg(debug_assertions)]`）下回退查找系统 `PATH` 中的 `{name}.exe`；
///    生产构建（`#[cfg(not(debug_assertions))]`）严格禁止回退系统 `PATH`。
pub fn resolve_media_binary(name: &str) -> Result<PathBuf, AppError> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe_path| exe_path.parent().map(Path::to_path_buf));

    #[cfg(debug_assertions)]
    let (path_var, allow_path_fallback) = (std::env::var_os("PATH"), true);

    #[cfg(not(debug_assertions))]
    let (path_var, allow_path_fallback): (Option<std::ffi::OsString>, bool) = (None, false);

    resolve_media_binary_with_policy(
        name,
        exe_dir.as_deref(),
        path_var.as_deref(),
        allow_path_fallback,
    )
}

fn resolve_media_binary_with_policy(
    name: &str,
    exe_dir: Option<&Path>,
    path_var: Option<&OsStr>,
    allow_path_fallback: bool,
) -> Result<PathBuf, AppError> {
    let sidecar_name = format!("{name}-x86_64-pc-windows-msvc.exe");
    let plain_name = format!("{name}.exe");

    if let Some(dir) = exe_dir {
        for candidate_name in [&sidecar_name, &plain_name] {
            let candidate = dir.join(candidate_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    if allow_path_fallback {
        if let Some(raw_path) = path_var {
            for dir in std::env::split_paths(raw_path) {
                let candidate = dir.join(&plain_name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }

    if allow_path_fallback {
        Err(AppError {
            code: AppErrorCode::FfmpegNotFound,
            message: format!("未找到内置或系统 {plain_name} 编码组件，请重新安装应用或配置 PATH"),
            detail: Some(format!(
                "已检查程序同目录的 {sidecar_name}、{plain_name} 及系统 PATH 中的 {plain_name}"
            )),
        })
    } else {
        Err(AppError {
            code: AppErrorCode::FfmpegNotFound,
            message: format!("未找到应用内置的 {plain_name} 编码组件，请重新安装 KinoCap"),
            detail: Some(format!(
                "生产模式已禁用系统 PATH 回退，仅检查程序同目录的 {sidecar_name} 与 {plain_name}"
            )),
        })
    }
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
    fn resolve_prefers_triple_sidecar_over_plain_name_and_path() {
        let root = std::env::temp_dir().join(format!(
            "xstudio_sidecar_prio_{}",
            std::process::id()
        ));
        let exe_dir = root.join("exe");
        let path_dir = root.join("path");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&exe_dir).expect("create exe_dir");
        std::fs::create_dir_all(&path_dir).expect("create path_dir");

        let sidecar = exe_dir.join("ffmpeg-x86_64-pc-windows-msvc.exe");
        let plain = exe_dir.join("ffmpeg.exe");
        let path_bin = path_dir.join("ffmpeg.exe");
        std::fs::write(&sidecar, b"sidecar").expect("write sidecar");
        std::fs::write(&plain, b"plain").expect("write plain");
        std::fs::write(&path_bin, b"path").expect("write path bin");

        let resolved = resolve_media_binary_with_policy(
            "ffmpeg",
            Some(&exe_dir),
            Some(path_dir.as_os_str()),
            true,
        )
        .expect("should resolve triple sidecar first");
        assert_eq!(resolved, sidecar);

        std::fs::remove_file(&sidecar).expect("remove sidecar");
        let resolved_plain = resolve_media_binary_with_policy(
            "ffmpeg",
            Some(&exe_dir),
            Some(path_dir.as_os_str()),
            false,
        )
        .expect("should fallback to plain exe in exe_dir");
        assert_eq!(resolved_plain, plain);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_production_policy_forbids_path_fallback() {
        let root = std::env::temp_dir().join(format!(
            "xstudio_sidecar_prod_{}",
            std::process::id()
        ));
        let exe_dir = root.join("exe");
        let path_dir = root.join("path");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&exe_dir).expect("create exe_dir");
        std::fs::create_dir_all(&path_dir).expect("create path_dir");

        let path_bin = path_dir.join("ffmpeg.exe");
        std::fs::write(&path_bin, b"path").expect("write path bin");

        let prod_err = resolve_media_binary_with_policy(
            "ffmpeg",
            Some(&exe_dir),
            Some(path_dir.as_os_str()),
            false,
        )
        .expect_err("production policy must forbid PATH fallback");
        assert_eq!(prod_err.code, AppErrorCode::FfmpegNotFound);
        assert!(prod_err
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("已禁用系统 PATH 回退"));

        let dev_ok = resolve_media_binary_with_policy(
            "ffmpeg",
            Some(&exe_dir),
            Some(path_dir.as_os_str()),
            true,
        )
        .expect("debug policy should allow PATH fallback when exe_dir has no sidecar");
        assert_eq!(dev_ok, path_bin);

        let _ = std::fs::remove_dir_all(&root);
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
