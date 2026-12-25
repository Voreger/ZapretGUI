#![allow(non_snake_case)]

use crate::platform::to_wide;
use crate::AppWindow;
use slint::ComponentHandle;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, TranslateMessage,
    MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSW, WS_POPUP,
};

const WM_TRAYICON: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;

/// Имя зарегистрированного сообщения: второй экземпляр приложения просит
/// первый показать окно.
pub const SHOW_WINDOW_MESSAGE: &str = "ZapretGUIShowWindow";

const IDM_SHOW: usize = 1001;
const IDM_START: usize = 1002;
const IDM_STOP: usize = 1003;
const IDM_EXIT: usize = 1004;
const IDM_CLEAR_DISCORD: usize = 1005;

/// Пункты подменю пресетов идут подряд начиная с этого ID.
const IDM_PRESET_BASE: usize = 2000;

type AppWeak = slint::Weak<AppWindow>;

static UI: Mutex<Option<AppWeak>> = Mutex::new(None);
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static SHOW_MSG: AtomicU32 = AtomicU32::new(0);
static NOTIFIED: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
static SERVICE_RUNNING: AtomicBool = AtomicBool::new(false);
static PRESETS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static ACTIVE_PRESET: AtomicIsize = AtomicIsize::new(-1);

/// Запускает поток с иконкой в системном трее. Вызывать из главного потока.
pub fn spawn(ui: AppWeak) {
    *UI.lock().unwrap() = Some(ui);

    std::thread::spawn(|| unsafe {
        let class_name = to_wide("ZapretGUITrayWindow");
        let window_name = to_wide("ZapretGUITrayWindow");
        let show_message = to_wide(SHOW_WINDOW_MESSAGE);
        SHOW_MSG.store(
            RegisterWindowMessageW(show_message.as_ptr()),
            Ordering::SeqCst,
        );
        let hinstance = GetModuleHandleW(std::ptr::null());

        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        // Обычное скрытое окно (а не message-only): только такое можно
        // сделать foreground-окном, чтобы контекстное меню трея корректно
        // закрывалось по клику мимо.
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_name.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }

        TRAY_HWND.store(hwnd as isize, Ordering::SeqCst);
        add_icon(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

/// Обновляет доступность пунктов меню и подсказку иконки. Вызывается из
/// главного потока при изменении состояния.
pub fn set_state(running: bool, service_running: bool) {
    RUNNING.store(running, Ordering::SeqCst);
    SERVICE_RUNNING.store(service_running, Ordering::SeqCst);
    update_tip(running, service_running);
}

/// Обновляет список пресетов в подменю трея. `active` — индекс пресета,
/// совпадающего с текущей конфигурацией, либо -1.
pub fn set_presets(names: Vec<String>, active: i32) {
    *PRESETS.lock().unwrap() = names;
    ACTIVE_PRESET.store(active as isize, Ordering::SeqCst);
}

/// Показывает всплывающее уведомление (например, о применении пресета).
pub fn notify(text: &str) {
    let raw = TRAY_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let hwnd = raw as HWND;

    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ID;
        nid.uFlags = NIF_INFO;
        nid.Anonymous.uTimeout = 4000;
        nid.dwInfoFlags = NIIF_INFO;

        let title = to_wide("Zapret GUI");
        let title_len = title.len().min(nid.szInfoTitle.len());
        nid.szInfoTitle[..title_len].copy_from_slice(&title[..title_len]);

        let body = to_wide(text);
        let body_len = body.len().min(nid.szInfo.len());
        nid.szInfo[..body_len].copy_from_slice(&body[..body_len]);

        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn update_tip(running: bool, service_running: bool) {
    let raw = TRAY_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let hwnd = raw as HWND;
    let text = if service_running {
        "Zapret GUI — служба активна"
    } else if running {
        "Zapret GUI — запущено"
    } else {
        "Zapret GUI — остановлено"
    };

    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ID;
        nid.uFlags = NIF_TIP;
        let tip = to_wide(text);
        let len = tip.len().min(nid.szTip.len());
        nid.szTip[..len].copy_from_slice(&tip[..len]);
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Убирает иконку и завершает поток трея. Безопасно вызывать один раз.
pub fn shutdown() {
    let raw = TRAY_HWND.swap(0, Ordering::SeqCst);
    if raw != 0 {
        let hwnd = raw as HWND;
        unsafe {
            remove_icon(hwnd);
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

unsafe fn add_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ID;
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAYICON;
    // ID ресурса иконки из app.rc; если ресурс не найден, Windows подставит
    // иконку приложения.
    let hinstance = GetModuleHandleW(std::ptr::null());
    nid.hIcon = LoadIconW(hinstance, 1usize as *const u16);

    let tip = to_wide("Zapret GUI");
    let len = tip.len().min(nid.szTip.len());
    nid.szTip[..len].copy_from_slice(&tip[..len]);

    Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn remove_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ID;
    Shell_NotifyIconW(NIM_DELETE, &nid);
}

/// Показывает одно всплывающее уведомление «свёрнуто в трей» за сессию.
pub fn notify_hidden_once() {
    if NOTIFIED.swap(true, Ordering::SeqCst) {
        return;
    }
    let raw = TRAY_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let hwnd = raw as HWND;

    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ID;
        nid.uFlags = NIF_INFO;
        nid.Anonymous.uTimeout = 5000;
        nid.dwInfoFlags = NIIF_INFO;

        let title = to_wide("Zapret GUI");
        let title_len = title.len().min(nid.szInfoTitle.len());
        nid.szInfoTitle[..title_len].copy_from_slice(&title[..title_len]);

        let text = to_wide("Свёрнуто в трей. Выход — через меню иконки.");
        let text_len = text.len().min(nid.szInfo.len());
        nid.szInfo[..text_len].copy_from_slice(&text[..text_len]);

        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn with_ui(f: impl FnOnce(&AppWindow) + Send + 'static) {
    let weak = UI.lock().unwrap().clone();
    let Some(weak) = weak else { return };
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            f(&ui);
        }
    });
}

fn show_window() {
    with_ui(|ui| {
        let _ = ui.show();
        ui.window().set_minimized(false);
        let _ = ui.window().request_redraw();
        crate::platform::window::apply_frame(ui);
    });
}

fn quit() {
    let weak = UI.lock().unwrap().clone();
    if let Some(weak) = weak {
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                let _ = ui.hide();
            }
            let _ = slint::quit_event_loop();
        });
    }
}

unsafe fn show_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }

    let open = to_wide("Открыть");
    let start = to_wide("Запустить стратегию");
    let stop = to_wide("Остановить стратегию");
    let clear_discord = to_wide("Очистить кэш Discord");
    let exit = to_wide("Выход");

    let running = RUNNING.load(Ordering::SeqCst);
    let service_running = SERVICE_RUNNING.load(Ordering::SeqCst);
    let start_flags = if running || service_running {
        MF_STRING | MF_GRAYED
    } else {
        MF_STRING
    };
    let stop_flags = if running && !service_running {
        MF_STRING
    } else {
        MF_STRING | MF_GRAYED
    };

    AppendMenuW(menu, MF_STRING, IDM_SHOW, open.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, start_flags, IDM_START, start.as_ptr());
    AppendMenuW(menu, stop_flags, IDM_STOP, stop.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

    // Подменю пресетов.
    let presets_label = to_wide("Пресеты");
    let (presets, active) = {
        let presets = PRESETS.lock().unwrap().clone();
        (presets, ACTIVE_PRESET.load(Ordering::SeqCst))
    };
    let submenu = CreatePopupMenu();
    if !submenu.is_null() {
        if presets.is_empty() {
            let empty = to_wide("Нет сохранённых пресетов");
            AppendMenuW(submenu, MF_STRING | MF_GRAYED, 0, empty.as_ptr());
        } else {
            for (i, name) in presets.iter().enumerate() {
                let label = to_wide(name);
                let flags = if i as isize == active {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                };
                AppendMenuW(submenu, flags, IDM_PRESET_BASE + i, label.as_ptr());
            }
        }
        // DestroyMenu для главного меню освободит и вложенное.
        AppendMenuW(
            menu,
            MF_POPUP | MF_STRING,
            submenu as usize,
            presets_label.as_ptr(),
        );
    }

    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, IDM_CLEAR_DISCORD, clear_discord.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, IDM_EXIT, exit.as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);

    SetForegroundWindow(hwnd);
    let command = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        std::ptr::null(),
    );
    DestroyMenu(menu);
    // Нужно, чтобы меню корректно закрывалось при клике мимо.
    PostMessageW(hwnd, WM_NULL, 0, 0);

    match command as usize {
        IDM_SHOW => show_window(),
        IDM_START => with_ui(|ui| ui.invoke_launch()),
        IDM_STOP => with_ui(|ui| ui.invoke_stop()),
        IDM_CLEAR_DISCORD => with_ui(|ui| ui.invoke_clear_discord_cache()),
        IDM_EXIT => quit(),
        command if command >= IDM_PRESET_BASE => {
            with_ui(move |ui| ui.invoke_apply_preset((command - IDM_PRESET_BASE) as i32))
        }
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let show_message = SHOW_MSG.load(Ordering::SeqCst);
    if show_message != 0 && msg == show_message {
        show_window();
        return 0;
    }

    match msg {
        WM_TRAYICON => {
            let event = lparam as u32;
            match event {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => show_window(),
                WM_RBUTTONUP => show_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            let command = (wparam & 0xFFFF) as usize;
            match command {
                IDM_SHOW => show_window(),
                IDM_START => with_ui(|ui| ui.invoke_launch()),
                IDM_STOP => with_ui(|ui| ui.invoke_stop()),
                IDM_CLEAR_DISCORD => with_ui(|ui| ui.invoke_clear_discord_cache()),
                IDM_EXIT => quit(),
                command if command >= IDM_PRESET_BASE => {
                    with_ui(move |ui| ui.invoke_apply_preset((command - IDM_PRESET_BASE) as i32))
                }
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            remove_icon(hwnd);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
