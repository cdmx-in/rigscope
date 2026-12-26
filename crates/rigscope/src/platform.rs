//! Administrator rights.

#[cfg(windows)]
pub fn is_elevated() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

#[cfg(unix)]
pub fn is_elevated() -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
}

/// Starts a second copy as administrator on `page`. False when the user said no.
#[cfg(windows)]
pub fn restart_elevated(page: &str) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let (verb, file, args) = (
        wide("runas".as_ref()),
        wide(exe.as_os_str()),
        wide(format!("--page {page}").as_ref()),
    );
    // SAFETY: all three strings are NUL terminated and live across the call.
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            args.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    code as isize > 32
}

/// A root window on Wayland is not something to encourage: Linux shows a command instead.
#[cfg(not(windows))]
pub fn restart_elevated(_page: &str) -> bool {
    false
}
