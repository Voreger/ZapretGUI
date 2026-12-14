use crate::platform::to_wide;
use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_OK, SW_SHOWNORMAL,
};

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

/// Перезапускает текущий exe с повышением прав. Возвращает true, если запрос ушёл.
pub fn relaunch_elevated() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };

    let verb = to_wide("runas");
    let file = to_wide(exe.as_os_str());
    let args: Vec<String> = std::env::args().skip(1).collect();
    let params = if args.is_empty() {
        None
    } else {
        Some(to_wide(args.join(" ")))
    };

    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params
                .as_ref()
                .map(|p| p.as_ptr())
                .unwrap_or(std::ptr::null()),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };

    // ShellExecuteW возвращает значение > 32 при успехе.
    result as usize > 32
}

pub fn show_error(message: &str) {
    let text = to_wide(message);
    let caption = to_wide("Zapret GUI");
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
