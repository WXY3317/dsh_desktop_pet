use super::*;

/// 判断本次启动是否需要自动向系统申请管理员权限（以便开启代理 TUN 虚拟网卡模式）。
pub fn should_auto_elevate(args: &[String], no_elevate_env: bool) -> bool {
    if no_elevate_env {
        return false;
    }
    !args.iter().any(|a| {
        matches!(
            a.as_str(),
            "--no-elevate" | "--collect-diagnostics" | "--sdk-profile-island" | "--sdk-spike"
        )
    })
}

/// 按 Windows CreateProcess/ShellExecute 命令行规则转义单个参数。
pub fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '"')) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// 检测当前进程是否已具备管理员（Elevated）令牌。
#[cfg(windows)]
pub fn is_process_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

#[cfg(not(windows))]
pub fn is_process_elevated() -> bool {
    false
}

/// 通过 Windows UAC（ShellExecuteW `"runas"`）以管理员权限重新拉起当前可执行文件。
/// 返回 `true` 表示管理员新进程已成功启动，调用方应立刻退出当前普通进程；
/// 返回 `false` 表示用户取消授权或拉起失败，调用方可继续以普通权限运行。
#[cfg(windows)]
pub fn try_relaunch_as_admin(args: &[String]) -> bool {
    use std::os::windows::ffi::OsStrExt;
    type Hwnd = *mut std::ffi::c_void;
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: Hwnd,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> Hwnd;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let cwd = std::env::current_dir()
        .ok()
        .or_else(|| exe.parent().map(|p| p.to_path_buf()));
    let wide = |s: &std::ffi::OsStr| -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    };
    let verb = wide(std::ffi::OsStr::new("runas"));
    let file = wide(exe.as_os_str());
    let joined_args = args
        .iter()
        .map(|a| quote_windows_arg(a))
        .collect::<Vec<_>>()
        .join(" ");
    let params = wide(std::ffi::OsStr::new(&joined_args));
    let dir_w = cwd.as_ref().map(|d| wide(d.as_os_str()));
    let dir_ptr = dir_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
    let params_ptr = if joined_args.is_empty() {
        std::ptr::null()
    } else {
        params.as_ptr()
    };
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params_ptr,
            dir_ptr,
            1, // SW_SHOWNORMAL
        )
    };
    result as usize > 32
}

#[cfg(not(windows))]
pub fn try_relaunch_as_admin(_args: &[String]) -> bool {
    false
}

#[cfg(windows)]
pub(super) fn launch_elevated_mihomo(exe: &Path, data_dir: &Path, cfg: &Path, cwd: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    type Hwnd = *mut std::ffi::c_void;
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(hwnd: Hwnd, operation: *const u16, file: *const u16,
            parameters: *const u16, directory: *const u16, show: i32) -> Hwnd;
    }
    let wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() };
    let verb = wide(std::ffi::OsStr::new("runas"));
    let file = wide(exe.as_os_str());
    let args = wide(std::ffi::OsStr::new(&format!("-d \"{}\" -f \"{}\"", data_dir.display(), cfg.display())));
    let directory = wide(cwd.as_os_str());
    let result = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), args.as_ptr(), directory.as_ptr(), 0) };
    if result as usize <= 32 { return Err("启动管理员内核失败或 UAC 授权被取消".into()); }
    Ok(())
}
