use crate::platform::to_wide;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, PostMessageW, RegisterWindowMessageW, SetForegroundWindow, ShowWindow, SW_RESTORE,
};

// Local\ работает и без повышенных прав (в отличие от Global\).
const MUTEX_NAME: &str = "Local\\ZapretGUI.SingleInstance";

/// Возвращает true, если это первый экземпляр приложения.
pub fn acquire() -> bool {
    let name = to_wide(MUTEX_NAME);
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    unsafe { GetLastError() != ERROR_ALREADY_EXISTS }
}

/// Пытается показать окно уже запущенного экземпляра. Если окно свёрнуто
/// в трей, посылаем скрытому окну трея сообщение — оно вызовет ui.show().
pub fn focus_existing() {
    unsafe {
        let class = to_wide("ZapretGUITrayWindow");
        let tray = FindWindowW(class.as_ptr(), std::ptr::null());
        if !tray.is_null() {
            let name = to_wide(super::tray::SHOW_WINDOW_MESSAGE);
            let message = RegisterWindowMessageW(name.as_ptr());
            if message != 0 && PostMessageW(tray, message, 0, 0) != 0 {
                return;
            }
        }

        // Запасной вариант: ищем окно по заголовку.
        let title = to_wide("Zapret GUI");
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if !hwnd.is_null() {
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
    }
}
