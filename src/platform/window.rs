use crate::platform::to_wide;
use crate::{AppWindow, Theme};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::ComponentHandle;
use std::time::Duration;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

/// Тема приложений Windows: true = тёмная.
pub fn system_is_dark() -> bool {
    let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value_name = to_wide("AppsUseLightTheme");
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;

    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut value as *mut u32 as *mut std::ffi::c_void,
            &mut size,
        )
    };

    status == 0 && value == 0
}

/// Применяет к заголовку окна текущую тему (светлую или тёмную) и включает
/// скруглённые углы на Windows 11.
///
/// Окно Slint создаёт не мгновенно: сразу после `show()` дескриптора ещё нет,
/// поэтому несколько раз пробуем позже.
pub fn apply_frame(ui: &AppWindow) {
    if !apply_now(ui) {
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(120), move || {
            if let Some(ui) = weak.upgrade() {
                retry(&ui, 12);
            }
        });
    }
}

fn retry(ui: &AppWindow, attempts_left: u32) {
    if apply_now(ui) || attempts_left == 0 {
        return;
    }
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(120), move || {
        if let Some(ui) = weak.upgrade() {
            retry(&ui, attempts_left - 1);
        }
    });
}

fn apply_now(ui: &AppWindow) -> bool {
    let handle = ui.window().window_handle();
    let Ok(raw) = handle.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(win) = raw.as_raw() else {
        return false;
    };
    let hwnd = win.hwnd.get() as HWND;

    // 0 = светлая тема заголовка, 1 = тёмная, 2 = DWMWCP_ROUND.
    let dark: u32 = if ui.global::<Theme>().get_dark() {
        1
    } else {
        0
    };
    let round: u32 = 2;

    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &round as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
    true
}
