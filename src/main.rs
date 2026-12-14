#![cfg_attr(not(test), windows_subsystem = "windows")]

slint::include_modules!();

mod config;
mod core;
mod platform;

use config::{Config, Preset};
use core::discovery::{find_strategies, find_versions, VersionInfo};
use core::runner::Runner;
use core::service::{self, ServiceStatus};
use core::{lists, strategy};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_LOG_LEN: usize = 200_000;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

struct AppState {
    config: Config,
    versions: Vec<VersionInfo>,
    strategies: Vec<String>,
    runner: Arc<Runner>,
    service: ServiceStatus,
    /// Процесс winws, запущенный не этим экземпляром приложения
    /// (например, вручную батником).
    external_running: bool,
}

fn push_log(ui: &AppWindow, line: impl AsRef<str>) {
    let mut text = ui.get_log_text().to_string();
    if text.len() > MAX_LOG_LEN {
        text.clear();
        text.push_str("[Zapret GUI] Журнал очищен (достигнут лимит).\n");
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line.as_ref());
    ui.set_log_text(text.into());
}

fn strategy_name(state: &AppState, index: i32) -> Option<String> {
    state.strategies.get(index.max(0) as usize).cloned()
}

fn version_at(state: &AppState, index: i32) -> Option<VersionInfo> {
    state.versions.get(index.max(0) as usize).cloned()
}

fn selected_strategy(state: &AppState) -> Option<String> {
    state
        .config
        .selected_strategy
        .clone()
        .or_else(|| state.strategies.first().cloned())
}

fn set_strategies_model(ui: &AppWindow, state: &AppState) {
    let names: Vec<slint::SharedString> = state
        .strategies
        .iter()
        .map(|s| slint::SharedString::from(s.clone()))
        .collect();
    ui.set_strategies(ModelRc::new(VecModel::from(names)));
}

fn set_versions_model(ui: &AppWindow, state: &AppState) {
    let labels: Vec<slint::SharedString> = state
        .versions
        .iter()
        .map(|v| slint::SharedString::from(v.label()))
        .collect();
    ui.set_versions(ModelRc::new(VecModel::from(labels)));
}

fn set_busy(ui: &AppWindow, busy: bool, text: &str) {
    ui.set_busy(busy);
    ui.set_busy_text(text.into());
}

fn theme_index(name: &str) -> i32 {
    match name {
        "light" => 0,
        "dark" => 1,
        _ => 2,
    }
}

fn theme_name(index: i32) -> &'static str {
    match index {
        0 => "light",
        1 => "dark",
        _ => "system",
    }
}

fn theme_label(name: &str) -> &'static str {
    match name {
        "light" => "светлая",
        "dark" => "тёмная",
        _ => "системная",
    }
}

/// Применяет тему к интерфейсу, заголовку окна и стандартным виджетам.
fn apply_theme(ui: &AppWindow, mode: &str) {
    let dark = match mode {
        "light" => false,
        "dark" => true,
        _ => platform::window::system_is_dark(),
    };
    ui.global::<Theme>().set_dark(dark);
    ui.set_theme_mode(theme_index(mode));
    platform::window::apply_frame(ui);
}

fn preset_game_label(preset: &Preset) -> String {
    match preset.game_mode.as_str() {
        "all" => format!("Game: TCP {} / UDP {}", preset.game_tcp, preset.game_udp),
        "tcp" => format!("Game: TCP {}", preset.game_tcp),
        "udp" => format!("Game: UDP {}", preset.game_udp),
        _ => "Game: выкл".into(),
    }
}

fn preset_summary(state: &AppState, preset: &Preset) -> String {
    let version = state
        .versions
        .iter()
        .find(|v| v.name == preset.version)
        .map(|v| v.label())
        .unwrap_or_else(|| format!("{} (не найдена)", preset.version));
    format!(
        "{} · {} · {} · IPSet: {}",
        version,
        preset.strategy,
        preset_game_label(preset),
        if preset.ipset { "вкл" } else { "выкл" }
    )
}

/// Индекс пресета, который совпадает с текущей конфигурацией, либо -1.
fn current_preset_index(state: &AppState, ui: &AppWindow) -> i32 {
    let Some(version) = version_at(state, ui.get_selected_version()) else {
        return -1;
    };
    let Some(strategy_name) = strategy_name(state, ui.get_selected_strategy()) else {
        return -1;
    };
    let game = strategy::read_game_filter(&version);
    let ipset = lists::ipset_state(&version).is_loaded();

    state
        .config
        .presets
        .iter()
        .position(|p| {
            let game_matches = p.game_mode == game.mode.as_str()
                && (game.mode == strategy::GameFilterMode::Disabled
                    || (p.game_tcp == game.tcp && p.game_udp == game.udp));
            p.version == version.name
                && p.strategy == strategy_name
                && game_matches
                && p.ipset == ipset
        })
        .map(|i| i as i32)
        .unwrap_or(-1)
}

fn set_presets_model(ui: &AppWindow, state: &AppState) {
    let active = current_preset_index(state, ui);
    let items: Vec<PresetItem> = state
        .config
        .presets
        .iter()
        .enumerate()
        .map(|(i, p)| PresetItem {
            name: p.name.clone().into(),
            summary: preset_summary(state, p).into(),
            active: i as i32 == active,
        })
        .collect();

    ui.set_presets(ModelRc::new(VecModel::from(items)));
    platform::tray::set_presets(
        state
            .config
            .presets
            .iter()
            .map(|p| p.name.clone())
            .collect(),
        active,
    );
}

fn preset_from_current(state: &AppState, ui: &AppWindow, name: String) -> Result<Preset, String> {
    let version = version_at(state, ui.get_selected_version())
        .ok_or_else(|| "Сначала выбери версию zapret.".to_string())?;
    let strategy = strategy_name(state, ui.get_selected_strategy())
        .ok_or_else(|| "Сначала выбери стратегию.".to_string())?;
    let game = strategy::read_game_filter(&version);
    let ipset = lists::ipset_state(&version).is_loaded();

    Ok(Preset {
        name,
        version: version.name,
        strategy,
        game_mode: game.mode.as_str().into(),
        game_tcp: game.tcp,
        game_udp: game.udp,
        ipset,
    })
}

fn reinstall_service_after_preset(
    ui: &AppWindow,
    state: &Arc<Mutex<AppState>>,
    version: VersionInfo,
    strategy_name: String,
) {
    push_log(
        ui,
        format!("Переустановка службы под пресет: {strategy_name}…"),
    );
    set_busy(ui, true, "Переустановка службы…");
    let ui_weak = ui.as_weak();
    let state = state.clone();
    std::thread::spawn(move || {
        let result = service::install(&version, &strategy_name);
        let svc = service::status();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                set_busy(&ui, false, "");
                match result {
                    Ok(log) => push_log(&ui, log),
                    Err(err) => push_log(&ui, format!("Ошибка переустановки службы: {err}")),
                }
                apply_service_status(&ui, &mut state.lock().unwrap(), svc);
            }
        });
    });
}

fn apply_preset(ui: &AppWindow, state: &Arc<Mutex<AppState>>, index: i32) {
    if index < 0 {
        return;
    }
    if ui.get_busy() {
        push_log(ui, "Дождись завершения текущей операции.");
        return;
    }

    let Some(preset) = state
        .lock()
        .unwrap()
        .config
        .presets
        .get(index as usize)
        .cloned()
    else {
        return;
    };

    // Версию ищем по имени; если список устарел — один раз пересканируем папку.
    let mut version = state
        .lock()
        .unwrap()
        .versions
        .iter()
        .find(|v| v.name == preset.version)
        .cloned();
    if version.is_none() {
        let mut st = state.lock().unwrap();
        if st.config.root.is_some() {
            reload_versions(ui, &mut st, false);
        }
        version = st
            .versions
            .iter()
            .find(|v| v.name == preset.version)
            .cloned();
    }
    let Some(version) = version else {
        push_log(
            ui,
            format!(
                "Пресет «{}»: версия {} не найдена.",
                preset.name, preset.version
            ),
        );
        return;
    };

    if !find_strategies(&version)
        .iter()
        .any(|s| s == &preset.strategy)
    {
        push_log(
            ui,
            format!(
                "Пресет «{}»: стратегия {} не найдена в {}.",
                preset.name,
                preset.strategy,
                version.label()
            ),
        );
        return;
    }

    let (was_manual, was_service) = {
        let st = state.lock().unwrap();
        (
            st.runner.is_running() || st.external_running,
            st.service.running,
        )
    };

    // Останавливаем ручной запуск до смены конфигурации.
    if was_manual {
        let mut st = state.lock().unwrap();
        if st.runner.is_running() {
            if let Err(err) = st.runner.stop() {
                push_log(ui, format!("Не удалось остановить стратегию: {err}"));
                return;
            }
        }
        if st.external_running {
            if let Err(err) = service::kill_winws() {
                push_log(ui, format!("Не удалось остановить внешний winws: {err}"));
                return;
            }
            st.external_running = false;
        }
        update_status_summary(ui, &st);
        push_log(ui, "Текущая стратегия остановлена для применения пресета.");
    }

    {
        let mut st = state.lock().unwrap();
        let version_index = st
            .versions
            .iter()
            .position(|v| v.name == preset.version)
            .unwrap_or(0) as i32;
        select_version(ui, &mut st, version_index);

        if let Some(strategy_index) = st.strategies.iter().position(|s| s == &preset.strategy) {
            let strategy_index = strategy_index as i32;
            ui.set_selected_strategy(strategy_index);
            ui.set_selected_strategy_name(preset.strategy.clone().into());
            st.config.selected_strategy = Some(preset.strategy.clone());
        }

        let filter = strategy::GameFilter {
            mode: strategy::GameFilterMode::from_str(&preset.game_mode),
            tcp: preset.game_tcp.clone(),
            udp: preset.game_udp.clone(),
        };
        if let Err(err) = strategy::write_game_filter(&version, &filter) {
            push_log(ui, format!("Game Filter: {err}"));
        }

        let loaded = lists::ipset_state(&version).is_loaded();
        if preset.ipset != loaded {
            let result = if preset.ipset {
                lists::enable_ipset(&version)
            } else {
                lists::disable_ipset(&version)
            };
            if let Err(err) = result {
                push_log(ui, format!("IPSet Filter: {err}"));
            }
        }

        apply_filters(ui, &st, &version);
        st.config.save();
        set_presets_model(ui, &st);
        update_status_summary(ui, &st);

        push_log(
            ui,
            format!(
                "Пресет «{}» применён: {} — {}",
                preset.name,
                version.label(),
                preset.strategy
            ),
        );
        platform::tray::notify(&format!("Пресет «{}» применён", preset.name));

        if !was_manual && !was_service && st.service.installed {
            push_log(
                ui,
                "Служба установлена со старой стратегией — переустанови её на странице «Служба».",
            );
        }
    }

    if was_service {
        reinstall_service_after_preset(ui, state, version, preset.strategy);
    } else if was_manual {
        std::thread::sleep(Duration::from_millis(300));
        let mut st = state.lock().unwrap();
        if let Err(err) = start_selected(ui, &mut st) {
            push_log(ui, format!("Не удалось запустить стратегию пресета: {err}"));
            update_status_summary(ui, &st);
        }
    }
}

fn filter_note(state: &AppState) -> String {
    if state.runner.is_running() || state.external_running {
        "Изменения применятся сразу: стратегия будет перезапущена.".into()
    } else if state.service.running {
        "Служба хранит аргументы с момента установки: переустанови службу, чтобы применить изменения.".into()
    } else {
        "Изменения применятся при следующем запуске стратегии.".into()
    }
}

fn update_status_summary(ui: &AppWindow, state: &AppState) {
    let manual = state.runner.is_running();
    let external = state.external_running;

    if manual || external {
        ui.set_running(true);
        ui.set_status_text("Запущено".into());
        ui.set_status_detail(
            if external && !manual {
                "Внешний процесс winws".to_string()
            } else {
                match selected_strategy(state) {
                    Some(name) => format!("Стратегия: {name}"),
                    None => "Стратегия запущена".to_string(),
                }
            }
            .into(),
        );
    } else if state.service.running {
        ui.set_running(false);
        ui.set_status_text("Служба активна".into());
        ui.set_status_detail(
            format!(
                "Стратегия службы: {}",
                state.service.strategy.as_deref().unwrap_or("—")
            )
            .into(),
        );
    } else {
        ui.set_running(false);
        ui.set_status_text("Остановлено".into());
        ui.set_status_detail(
            match selected_strategy(state) {
                Some(name) => format!("Выбрана: {name}"),
                None => "Стратегия не выбрана".to_string(),
            }
            .into(),
        );
    }

    platform::tray::set_state(ui.get_running(), state.service.running);
}

fn apply_service_status(ui: &AppWindow, state: &mut AppState, svc: ServiceStatus) {
    ui.set_service_installed(svc.installed);
    ui.set_service_running(svc.running);
    ui.set_service_status(
        if svc.installed {
            if svc.running {
                "Служба запущена"
            } else {
                "Служба остановлена"
            }
        } else {
            "Не установлена"
        }
        .into(),
    );
    ui.set_service_strategy(svc.strategy.clone().unwrap_or_else(|| "—".into()).into());

    let manual = state.runner.is_running();
    state.external_running = svc.process_running && !svc.running && !manual;
    state.service = svc;

    update_status_summary(ui, state);
}

fn apply_filters(ui: &AppWindow, state: &AppState, version: &VersionInfo) {
    let game = strategy::read_game_filter(version);
    ui.set_game_filter(game.mode != strategy::GameFilterMode::Disabled);
    ui.set_game_filter_detail(
        if game.mode == strategy::GameFilterMode::Disabled {
            "Выключен — игровые порты не добавляются".to_string()
        } else {
            format!("TCP: {} · UDP: {}", game.tcp, game.udp)
        }
        .into(),
    );

    let ipset = lists::ipset_state(version);
    ui.set_ipset_filter(ipset.is_loaded());
    ui.set_ipset_filter_detail(
        match ipset {
            lists::IpsetState::Loaded => {
                format!("Загружено адресов: {}", lists::count(version))
            }
            lists::IpsetState::None => "Отключён — в файле заглушка".to_string(),
            lists::IpsetState::Any => "Файл списка пуст или отсутствует".to_string(),
        }
        .into(),
    );
    ui.set_filter_note(filter_note(state).into());
    set_presets_model(ui, state);
}

/// Перестраивает список версий из выбранной папки и выбирает актуальную версию.
fn reload_versions(ui: &AppWindow, state: &mut AppState, announce: bool) {
    let Some(root) = state.config.root.clone() else {
        state.versions.clear();
        state.strategies.clear();
        set_versions_model(ui, state);
        set_strategies_model(ui, state);
        return;
    };

    let found = find_versions(&root);
    let count = found.len();
    state.versions = found;
    set_versions_model(ui, state);

    if state.versions.is_empty() {
        state.strategies.clear();
        set_strategies_model(ui, state);
        push_log(
            ui,
            format!(
                "В {} не найдено ни одной версии zapret (bin\\winws.exe)",
                root.display()
            ),
        );
        return;
    }

    let index = state
        .config
        .selected_version
        .as_ref()
        .and_then(|name| state.versions.iter().position(|v| &v.name == name))
        .unwrap_or(0);

    select_version(ui, state, index as i32);

    if announce {
        push_log(ui, format!("Найдено версий zapret: {count}"));
    }
}

fn select_version(ui: &AppWindow, state: &mut AppState, index: i32) {
    let Some(version) = version_at(state, index) else {
        return;
    };

    state.config.selected_version = Some(version.name.clone());
    state.strategies = find_strategies(&version);
    set_strategies_model(ui, state);
    ui.set_selected_version(index);

    let chosen = state
        .config
        .selected_strategy
        .clone()
        .filter(|s| state.strategies.iter().any(|x| x == s))
        .or_else(|| state.strategies.first().cloned())
        .unwrap_or_default();

    let strategy_index = state
        .strategies
        .iter()
        .position(|s| s == &chosen)
        .unwrap_or(0);
    ui.set_selected_strategy(strategy_index as i32);
    ui.set_selected_strategy_name(chosen.clone().into());
    state.config.selected_strategy = Some(chosen.clone());

    apply_filters(ui, state, &version);
    state.config.save();

    push_log(
        ui,
        format!(
            "Версия {} — {} стратегий, бинарник {}",
            version.label(),
            state.strategies.len(),
            version.binary_name()
        ),
    );

    update_status_summary(ui, state);
    set_presets_model(ui, state);
}

/// Запускает выбранную версию и стратегию. Не проверяет службу — это делает
/// вызывающая сторона.
fn start_selected(ui: &AppWindow, state: &mut AppState) -> Result<(), String> {
    let version = version_at(state, ui.get_selected_version())
        .ok_or_else(|| "Сначала выбери версию zapret.".to_string())?;
    let name = strategy_name(state, ui.get_selected_strategy())
        .ok_or_else(|| "Сначала выбери стратегию.".to_string())?;

    let spec = strategy::build_launch_spec(&version, &name)?;

    let ui_for_lines = ui.as_weak();
    let on_line = move |line: String| {
        let ui_for_lines = ui_for_lines.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_for_lines.upgrade() {
                push_log(&ui, line);
            }
        });
    };

    state.runner.start(&spec, on_line)?;
    state.external_running = false;
    state.config.selected_version = Some(version.name.clone());
    state.config.selected_strategy = Some(name.clone());
    state.config.save();

    ui.set_running(true);
    ui.set_status_text("Запущено".into());
    ui.set_status_detail(format!("Стратегия: {name}").into());
    ui.set_selected_strategy_name(name.clone().into());
    platform::tray::set_state(true, state.service.running);

    push_log(ui, format!("Запуск: {} — {}", version.binary_name(), name));
    Ok(())
}

fn stop_selected(ui: &AppWindow, state: &mut AppState) -> Result<(), String> {
    state.runner.stop()?;
    if state.external_running {
        service::kill_winws()?;
        state.external_running = false;
    }
    update_status_summary(ui, state);
    Ok(())
}

/// Перезапускает стратегию, если она запущена вручную, чтобы применить фильтр.
fn restart_after_filter(ui: &AppWindow, state: &mut AppState) {
    if !state.runner.is_running() {
        return;
    }
    push_log(ui, "Перезапуск стратегии, чтобы применить фильтр…");
    if let Err(err) = state.runner.stop() {
        push_log(ui, format!("Не удалось остановить стратегию: {err}"));
        return;
    }
    std::thread::sleep(Duration::from_millis(300));
    match start_selected(ui, state) {
        Ok(()) => push_log(ui, "Стратегия перезапущена."),
        Err(err) => {
            push_log(ui, format!("Ошибка перезапуска: {err}"));
            update_status_summary(ui, state);
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let no_elevate = std::env::var_os("ZAPRETGUI_NO_ELEVATE").is_some();
    if !no_elevate && !platform::elevation::is_admin() {
        if platform::elevation::relaunch_elevated() {
            return Ok(());
        }
        platform::elevation::show_error(
            "Zapret GUI требует права администратора.\nЗапуск отменён.",
        );
        return Ok(());
    }

    if !platform::single_instance::acquire() {
        platform::single_instance::focus_existing();
        return Ok(());
    }

    let config = Config::load();
    let ui = AppWindow::new()?;
    apply_theme(&ui, config.theme_mode());

    let mut state = AppState {
        versions: Vec::new(),
        strategies: Vec::new(),
        config,
        runner: Runner::new(),
        service: ServiceStatus::default(),
        external_running: false,
    };

    ui.set_app_version(APP_VERSION.into());
    ui.set_zapret_root(
        state
            .config
            .root
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Папка не выбрана".into())
            .into(),
    );
    ui.set_start_minimized(state.config.start_minimized);
    ui.set_log_text("[Zapret GUI] Готов к работе.".into());
    ui.set_service_note("Служба и ручной запуск несовместимы: сначала останови службу.".into());

    if state.config.root.is_some() {
        reload_versions(&ui, &mut state, false);
    } else {
        push_log(&ui, "Выбери папку с zapret, чтобы начать.");
    }
    set_presets_model(&ui, &state);

    // Начальный статус службы читаем синхронно — это быстрый вызов (sc + reg + tasklist).
    let initial_service = service::status();
    apply_service_status(&ui, &mut state, initial_service);
    ui.set_autostart(platform::autostart::is_enabled());

    if state.external_running {
        push_log(
            &ui,
            "Обнаружен уже запущенный процесс winws. Его можно остановить кнопкой «Остановить».",
        );
    }

    let state = Arc::new(Mutex::new(state));

    // ---- навигация ----
    {
        let ui_weak = ui.as_weak();
        ui.on_navigate(move |page| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_page(page);
            }
        });
    }

    // ---- выбор папки ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_pick_folder(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            {
                let st = state.lock().unwrap();
                if st.runner.is_running() || st.external_running {
                    push_log(&ui, "Останови стратегию, чтобы сменить папку zapret.");
                    return;
                }
            }

            let current = state.lock().unwrap().config.root.clone();
            let mut dialog = rfd::FileDialog::new().set_title("Выбери папку с zapret");
            if let Some(current) = current {
                dialog = dialog.set_directory(current);
            }
            let Some(folder) = dialog.pick_folder() else {
                return;
            };

            let mut state = state.lock().unwrap();
            state.config.root = Some(folder.clone());
            state.config.selected_version = None;
            state.config.selected_strategy = None;
            ui.set_zapret_root(folder.display().to_string().into());
            push_log(&ui, format!("Папка: {}", folder.display()));
            reload_versions(&ui, &mut state, true);
            state.config.save();
        });
    }

    // ---- открыть папку в проводнике ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_open_folder(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let root = state.lock().unwrap().config.root.clone();
            let Some(root) = root else {
                push_log(&ui, "Папка zapret ещё не выбрана.");
                return;
            };
            let _ = Command::new("explorer.exe").arg(root).spawn();
        });
    }

    // ---- повторное сканирование версий ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_refresh(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if state.lock().unwrap().config.root.is_none() {
                push_log(&ui, "Сначала выбери папку с zapret.");
                return;
            }
            set_busy(&ui, true, "Сканирование папки zapret…");
            let mut state = state.lock().unwrap();
            reload_versions(&ui, &mut state, true);
            set_busy(&ui, false, "");
        });
    }

    // ---- выбор версии ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_select_version(move |index| {
            let Some(ui) = ui_weak.upgrade() else { return };
            {
                let st = state.lock().unwrap();
                if st.runner.is_running() || st.external_running {
                    push_log(&ui, "Останови стратегию, чтобы сменить версию zapret.");
                    return;
                }
            }
            select_version(&ui, &mut state.lock().unwrap(), index);
        });
    }

    // ---- выбор стратегии ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_select_strategy(move |index| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut state = state.lock().unwrap();
            if state.runner.is_running() || state.external_running {
                push_log(&ui, "Останови стратегию, чтобы выбрать другую.");
                return;
            }
            let Some(name) = strategy_name(&state, index) else {
                return;
            };
            ui.set_selected_strategy(index);
            ui.set_selected_strategy_name(name.clone().into());
            state.config.selected_strategy = Some(name.clone());
            state.config.save();
            ui.set_filter_note(filter_note(&state).into());
            update_status_summary(&ui, &state);
            set_presets_model(&ui, &state);
            push_log(&ui, format!("Выбрана стратегия: {name}"));
        });
    }

    // ---- запуск ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_launch(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut state = state.lock().unwrap();

            let svc = service::status();
            apply_service_status(&ui, &mut state, svc);

            if state.service.running {
                push_log(
                    &ui,
                    "Служба zapret запущена — сначала останови или удали её.",
                );
                return;
            }
            if state.external_running {
                push_log(
                    &ui,
                    "Уже запущен процесс winws — сначала нажми «Остановить».",
                );
                return;
            }
            if state.runner.is_running() {
                push_log(&ui, "Стратегия уже запущена.");
                return;
            }

            if let Err(err) = start_selected(&ui, &mut state) {
                push_log(&ui, format!("Не удалось запустить: {err}"));
                update_status_summary(&ui, &state);
            }
        });
    }

    // ---- остановка ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_stop(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut state = state.lock().unwrap();
            match stop_selected(&ui, &mut state) {
                Ok(()) => push_log(&ui, "Стратегия остановлена."),
                Err(err) => push_log(&ui, format!("Ошибка остановки: {err}")),
            }
        });
    }

    // ---- проверка статуса ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_check_status(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut state = state.lock().unwrap();
            let svc = service::status();
            apply_service_status(&ui, &mut state, svc);
            ui.set_service_note("Статус обновлён.".into());

            let running = state.runner.is_running() || state.external_running;
            push_log(
                &ui,
                format!(
                    "Статус: служба {}, процесс {}, стратегия {}",
                    if state.service.installed {
                        if state.service.running {
                            "запущена"
                        } else {
                            "остановлена"
                        }
                    } else {
                        "не установлена"
                    },
                    if running {
                        "winws работает"
                    } else {
                        "winws не запущен"
                    },
                    state.service.strategy.as_deref().unwrap_or("—")
                ),
            );
        });
    }

    // ---- Game Filter ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_set_game_filter(move |enabled| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut state = state.lock().unwrap();
            let Some(version) = version_at(&state, ui.get_selected_version()) else {
                push_log(&ui, "Сначала выбери версию zapret.");
                return;
            };

            let mut filter = strategy::read_game_filter(&version);
            filter.mode = if enabled {
                strategy::GameFilterMode::All
            } else {
                strategy::GameFilterMode::Disabled
            };

            match strategy::write_game_filter(&version, &filter) {
                Ok(()) => {
                    apply_filters(&ui, &state, &version);
                    push_log(
                        &ui,
                        format!(
                            "Game Filter: {}.",
                            if enabled {
                                "включён"
                            } else {
                                "выключен"
                            }
                        ),
                    );
                    restart_after_filter(&ui, &mut state);
                }
                Err(err) => {
                    push_log(
                        &ui,
                        format!("Не удалось записать game_filter.enabled: {err}"),
                    );
                    ui.set_game_filter(!enabled);
                }
            }
        });
    }

    // ---- IPSet Filter ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_set_ipset_filter(move |enabled| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut state = state.lock().unwrap();
            let Some(version) = version_at(&state, ui.get_selected_version()) else {
                push_log(&ui, "Сначала выбери версию zapret.");
                return;
            };

            let result = if enabled {
                lists::enable_ipset(&version)
            } else {
                lists::disable_ipset(&version)
            };

            match result {
                Ok(()) => {
                    apply_filters(&ui, &state, &version);
                    push_log(
                        &ui,
                        format!(
                            "IPSet Filter: {}",
                            if enabled {
                                "список загружен"
                            } else {
                                "список отключён (заглушка)"
                            }
                        ),
                    );
                    restart_after_filter(&ui, &mut state);
                }
                Err(err) => {
                    push_log(&ui, format!("IPSet: {err}"));
                    ui.set_ipset_filter(!enabled);
                }
            }
        });
    }

    // ---- установка службы ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_install_service(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let (version, strategy_name) = {
                let state = state.lock().unwrap();
                if state.runner.is_running() || state.external_running {
                    push_log(
                        &ui,
                        "Сначала останови запущенную стратегию — служба и winws конфликтуют.",
                    );
                    return;
                }
                let version = version_at(&state, ui.get_selected_version());
                let strategy_name = strategy_name(&state, ui.get_selected_strategy());
                match (version, strategy_name) {
                    (Some(v), Some(s)) => (v, s),
                    _ => {
                        push_log(&ui, "Сначала выбери версию и стратегию.");
                        return;
                    }
                }
            };

            push_log(&ui, format!("Установка службы: {strategy_name}"));
            set_busy(&ui, true, "Установка и запуск службы…");
            let ui_weak = ui.as_weak();
            let state = state.clone();
            std::thread::spawn(move || {
                let result = service::install(&version, &strategy_name);
                let svc = service::status();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        match result {
                            Ok(log) => {
                                push_log(&ui, log);
                                ui.set_service_note(
                                    "Служба установлена и запущена. Ручной запуск недоступен, пока она работает."
                                        .into(),
                                );
                            }
                            Err(err) => {
                                push_log(&ui, format!("Ошибка установки службы: {err}"));
                                ui.set_service_note(format!("Ошибка установки: {err}").into());
                            }
                        }
                        apply_service_status(&ui, &mut state.lock().unwrap(), svc);
                    }
                });
            });
        });
    }

    // ---- удаление службы ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_remove_service(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            push_log(&ui, "Удаление службы zapret…");
            set_busy(&ui, true, "Удаление службы…");
            let ui_weak = ui.as_weak();
            let state = state.clone();
            std::thread::spawn(move || {
                let result = service::remove();
                let svc = service::status();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        match result {
                            Ok(log) => {
                                push_log(&ui, log);
                                ui.set_service_note("Служба удалена.".into());
                            }
                            Err(err) => {
                                push_log(&ui, format!("Ошибка удаления службы: {err}"));
                                ui.set_service_note(format!("Ошибка удаления: {err}").into());
                            }
                        }
                        apply_service_status(&ui, &mut state.lock().unwrap(), svc);
                    }
                });
            });
        });
    }

    // ---- запуск службы ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_start_service(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            set_busy(&ui, true, "Запуск службы…");
            let ui_weak = ui.as_weak();
            let state = state.clone();
            std::thread::spawn(move || {
                let result = service::start();
                let svc = service::status();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        match result {
                            Ok(log) => {
                                push_log(&ui, log);
                                ui.set_service_note("Служба запущена.".into());
                            }
                            Err(err) => {
                                push_log(&ui, format!("Ошибка запуска службы: {err}"));
                                ui.set_service_note(format!("Ошибка запуска: {err}").into());
                            }
                        }
                        apply_service_status(&ui, &mut state.lock().unwrap(), svc);
                    }
                });
            });
        });
    }

    // ---- остановка службы ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_stop_service(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            set_busy(&ui, true, "Остановка службы…");
            let ui_weak = ui.as_weak();
            let state = state.clone();
            std::thread::spawn(move || {
                let result = service::stop();
                let svc = service::status();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        match result {
                            Ok(log) => {
                                push_log(&ui, log);
                                ui.set_service_note("Служба остановлена.".into());
                            }
                            Err(err) => {
                                push_log(&ui, format!("Ошибка остановки службы: {err}"));
                                ui.set_service_note(format!("Ошибка остановки: {err}").into());
                            }
                        }
                        apply_service_status(&ui, &mut state.lock().unwrap(), svc);
                    }
                });
            });
        });
    }

    // ---- обновление ipset ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_update_ipset(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let version = {
                let state = state.lock().unwrap();
                version_at(&state, ui.get_selected_version())
            };
            let Some(version) = version else {
                push_log(&ui, "Сначала выбери версию zapret.");
                return;
            };

            push_log(&ui, "Скачивание ipset-списка…");
            ui.set_update_status("Скачивание ipset-all.txt с GitHub…".into());
            set_busy(&ui, true, "Скачивание ipset-списка…");
            let ui_weak = ui.as_weak();
            let state = state.clone();
            std::thread::spawn(move || {
                let result = lists::update_ipset(&version);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        match result {
                            Ok(msg) => {
                                push_log(&ui, msg.clone());
                                ui.set_update_status(msg.into());
                            }
                            Err(err) => {
                                let msg = format!("Ошибка обновления ipset: {err}");
                                push_log(&ui, msg.clone());
                                ui.set_update_status(msg.into());
                            }
                        }
                        let mut state = state.lock().unwrap();
                        if let Some(version) = version_at(&state, ui.get_selected_version()) {
                            apply_filters(&ui, &state, &version);
                            restart_after_filter(&ui, &mut state);
                        }
                    }
                });
            });
        });
    }

    // ---- тесты ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_run_tests(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let version = {
                let state = state.lock().unwrap();
                version_at(&state, ui.get_selected_version())
            };
            let Some(version) = version else {
                push_log(&ui, "Сначала выбери версию zapret.");
                return;
            };

            let script = version.path.join("utils").join("test zapret.ps1");
            if !script.is_file() {
                push_log(&ui, format!("Не найден {}", script.display()));
                return;
            }

            push_log(&ui, format!("Запуск тестов: {}", script.display()));
            set_busy(&ui, true, "Выполняются тесты zapret…");
            let ui_weak = ui.as_weak();
            std::thread::spawn(move || {
                let script_path = script.display().to_string();
                let output = Command::new("powershell.exe")
                    .args([
                        "-NoProfile",
                        "-ExecutionPolicy",
                        "Bypass",
                        "-File",
                        script_path.as_str(),
                    ])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();

                let lines: Vec<String> = match output {
                    Ok(out) => {
                        let text = String::from_utf8_lossy(&out.stdout);
                        let err = String::from_utf8_lossy(&out.stderr);
                        let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
                        lines.extend(err.lines().map(|l| format!("[stderr] {l}")));
                        if lines.is_empty() {
                            lines.push("[тесты] пустой вывод".into());
                        }
                        lines
                    }
                    Err(e) => vec![format!("[тесты] ошибка запуска: {e}")],
                };

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        for line in lines {
                            push_log(&ui, line);
                        }
                        push_log(&ui, "[тесты] завершены.");
                    }
                });
            });
        });
    }

    // ---- диагностика ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_run_diagnostics(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let path = {
                let state = state.lock().unwrap();
                version_at(&state, ui.get_selected_version()).map(|v| v.path.clone())
            };

            push_log(&ui, "=== Диагностика ===");
            set_busy(&ui, true, "Выполняется диагностика…");
            let ui_weak = ui.as_weak();
            std::thread::spawn(move || {
                let mut lines = Vec::new();

                lines.push(format!(
                    "[{}] права администратора",
                    if platform::elevation::is_admin() {
                        "OK"
                    } else {
                        "!!"
                    }
                ));

                match service::run_tool("sc.exe", &["query", "BFE"]) {
                    Ok(out) if out.to_uppercase().contains("RUNNING") => {
                        lines.push("[OK] Base Filtering Engine запущен".into())
                    }
                    _ => lines.push("[!!] Base Filtering Engine не запущен".into()),
                }

                match service::run_tool(
                    "reg.exe",
                    &[
                        "query",
                        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                        "/v",
                        "ProxyEnable",
                    ],
                ) {
                    Ok(out) if out.contains("0x1") => {
                        lines.push("[!] включён системный прокси — проверь, что он рабочий".into())
                    }
                    _ => lines.push("[OK] системный прокси выключен".into()),
                }

                match service::run_tool("netsh.exe", &["interface", "tcp", "show", "global"]) {
                    Ok(out) => {
                        // netsh локализован, поэтому ищем и английские, и русские
                        // варианты строки про метки времени.
                        let mut timestamps = None;
                        for line in out.lines() {
                            let line = line.to_lowercase();
                            if line.contains("timestamps") || line.contains("метки времени")
                            {
                                timestamps = Some(line);
                                break;
                            }
                        }
                        match timestamps {
                            Some(line) if line.contains("enabled") || line.contains("включен") => {
                                lines.push("[OK] TCP timestamps включены".into())
                            }
                            Some(_) => lines.push("[!] TCP timestamps выключены".into()),
                            None => lines.push("[?] TCP timestamps: не удалось определить".into()),
                        }
                    }
                    Err(_) => lines.push("[?] не удалось прочитать настройки TCP".into()),
                }

                let svc = service::status();
                lines.push(format!(
                    "[{}] служба zapret: {}",
                    if svc.running { "OK" } else { "i" },
                    if svc.installed {
                        if svc.running {
                            "запущена"
                        } else {
                            "остановлена"
                        }
                    } else {
                        "не установлена"
                    }
                ));
                lines.push(format!(
                    "[{}] процесс winws: {}",
                    if svc.process_running { "OK" } else { "i" },
                    if svc.process_running {
                        "работает"
                    } else {
                        "не запущен"
                    }
                ));

                if let Ok(out) = service::run_tool("sc.exe", &["query", "WinDivert"]) {
                    lines.push(format!(
                        "[i] WinDivert: {}",
                        if out.to_uppercase().contains("RUNNING") {
                            "запущен"
                        } else {
                            "не запущен"
                        }
                    ));
                }

                if let Some(path) = path {
                    let display = path.display().to_string();
                    if !display.is_ascii() {
                        lines.push("[!] в пути к zapret есть не-ASCII символы (кириллица)".into());
                    } else {
                        lines.push("[OK] путь к zapret без кириллицы".into());
                    }
                    if display.to_lowercase().contains("onedrive") {
                        lines.push(
                            "[!] zapret лежит в OneDrive — возможны проблемы с правами".into(),
                        );
                    }
                }

                lines.push("=== Диагностика завершена ===".into());

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        for line in lines {
                            push_log(&ui, line);
                        }
                    }
                });
            });
        });
    }

    // ---- очистка журнала ----
    {
        let ui_weak = ui.as_weak();
        ui.on_clear_log(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_log_text("".into());
            }
        });
    }

    // ---- автозапуск ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_set_autostart(move |enabled| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let result = if enabled {
                platform::autostart::enable()
            } else {
                platform::autostart::disable()
            };
            match result {
                Ok(()) => {
                    ui.set_autostart(enabled);
                    let mut state = state.lock().unwrap();
                    state.config.autostart = enabled;
                    state.config.save();
                    push_log(
                        &ui,
                        format!(
                            "Автозапуск с Windows: {}",
                            if enabled {
                                "включён"
                            } else {
                                "выключен"
                            }
                        ),
                    );
                }
                Err(err) => {
                    ui.set_autostart(!enabled);
                    push_log(&ui, format!("Автозапуск: {err}"));
                }
            }
        });
    }

    // ---- старт свёрнутым ----
    {
        let state = state.clone();
        let ui_weak = ui.as_weak();
        ui.on_set_start_minimized(move |enabled| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_start_minimized(enabled);
            }
            let mut state = state.lock().unwrap();
            state.config.start_minimized = enabled;
            state.config.save();
        });
    }

    // ---- тема ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_set_theme(move |mode| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let name = theme_name(mode);
            apply_theme(&ui, name);
            let mut state = state.lock().unwrap();
            state.config.theme = name.to_string();
            state.config.save();
            push_log(&ui, format!("Тема: {}.", theme_label(name)));
        });
    }

    // ---- пресеты: сохранить текущую конфигурацию ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_preset(move |name| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let name = name.trim().to_string();
            if name.is_empty() {
                push_log(&ui, "Введи название пресета.");
                return;
            }
            let mut state = state.lock().unwrap();
            let preset = match preset_from_current(&state, &ui, name.clone()) {
                Ok(preset) => preset,
                Err(err) => {
                    push_log(&ui, err);
                    return;
                }
            };

            if let Some(existing) = state
                .config
                .presets
                .iter_mut()
                .find(|p| p.name.to_lowercase() == name.to_lowercase())
            {
                *existing = preset;
                push_log(&ui, format!("Пресет «{name}» обновлён."));
            } else {
                state.config.presets.push(preset);
                push_log(&ui, format!("Пресет «{name}» сохранён."));
            }

            ui.set_preset_name("".into());
            state.config.save();
            set_presets_model(&ui, &state);
        });
    }

    // ---- пресеты: применить ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_apply_preset(move |index| {
            if let Some(ui) = ui_weak.upgrade() {
                apply_preset(&ui, &state, index);
            }
        });
    }

    // ---- пресеты: обновить из текущей конфигурации ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_update_preset(move |index| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut state = state.lock().unwrap();
            let Some(name) = state
                .config
                .presets
                .get(index.max(0) as usize)
                .map(|p| p.name.clone())
            else {
                return;
            };
            let preset = match preset_from_current(&state, &ui, name.clone()) {
                Ok(preset) => preset,
                Err(err) => {
                    push_log(&ui, err);
                    return;
                }
            };
            state.config.presets[index as usize] = preset;
            state.config.save();
            set_presets_model(&ui, &state);
            push_log(
                &ui,
                format!("Пресет «{name}» обновлён по текущей конфигурации."),
            );
        });
    }

    // ---- пресеты: удалить ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_delete_preset(move |index| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut state = state.lock().unwrap();
            if (index as usize) < state.config.presets.len() {
                let preset = state.config.presets.remove(index as usize);
                state.config.save();
                set_presets_model(&ui, &state);
                push_log(&ui, format!("Пресет «{}» удалён.", preset.name));
            }
        });
    }

    // ---- выход ----
    {
        let ui_weak = ui.as_weak();
        ui.on_exit_app(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let _ = ui.hide();
            }
            let _ = slint::quit_event_loop();
        });
    }

    // ---- таймер состояния процесса ----
    let status_timer = slint::Timer::default();
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        status_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(1200),
            move || {
                let Some(ui) = ui_weak.upgrade() else { return };
                let state = state.lock().unwrap();
                let running = state.runner.is_running() || state.external_running;
                let changed = ui.get_running() != running;
                if changed {
                    update_status_summary(&ui, &state);
                    push_log(
                        &ui,
                        if running {
                            "Процесс winws запущен."
                        } else {
                            "Процесс winws завершился."
                        },
                    );
                }
            },
        );
    }

    // ---- периодическое обновление статуса службы ----
    let service_timer = slint::Timer::default();
    {
        let refreshing = Arc::new(AtomicBool::new(false));
        let ui_weak = ui.as_weak();
        let state = state.clone();
        service_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(5),
            move || {
                if refreshing.swap(true, Ordering::SeqCst) {
                    return;
                }
                let follow_system = state.lock().unwrap().config.theme_mode() == "system";
                let refreshing = refreshing.clone();
                let ui_weak = ui_weak.clone();
                let state = state.clone();
                std::thread::spawn(move || {
                    let svc = service::status();
                    let system_dark = if follow_system {
                        Some(platform::window::system_is_dark())
                    } else {
                        None
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_weak.upgrade() {
                            if let Some(dark) = system_dark {
                                let follow = state.lock().unwrap().config.theme_mode() == "system";
                                if follow && ui.global::<Theme>().get_dark() != dark {
                                    ui.global::<Theme>().set_dark(dark);
                                    platform::window::apply_frame(&ui);
                                    push_log(&ui, "Тема: системная (изменение в Windows).");
                                }
                            }
                            let mut state = state.lock().unwrap();
                            let was_running = state.service.running;
                            apply_service_status(&ui, &mut state, svc);
                            if was_running != state.service.running {
                                push_log(
                                    &ui,
                                    if state.service.running {
                                        "Служба zapret запущена."
                                    } else {
                                        "Служба zapret остановлена."
                                    },
                                );
                            }
                        }
                        refreshing.store(false, Ordering::SeqCst);
                    });
                });
            },
        );
    }

    // ---- трей ----
    platform::tray::spawn(ui.as_weak());

    let ui_for_close = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(ui) = ui_for_close.upgrade() {
            push_log(&ui, "Свёрнуто в трей. Выход — через меню иконки в трее.");
            let _ = ui.hide();
            platform::tray::notify_hidden_once();
        }
        slint::CloseRequestResponse::KeepWindowShown
    });

    let from_autostart = std::env::args().any(|arg| arg == "--minimized");
    if from_autostart {
        ui.invoke_launch();
    }

    let start_hidden = from_autostart || ui.get_start_minimized();

    // Светлый заголовок и скруглённые углы.
    if !start_hidden {
        ui.show()?;
    } else {
        platform::tray::notify_hidden_once();
    }

    // DWM-атрибуты применяем после создания окна (до show дескриптор ещё недоступен).
    platform::window::apply_frame(&ui);

    slint::run_event_loop_until_quit()?;

    platform::tray::shutdown();
    {
        let state = state.lock().unwrap();
        let _ = state.runner.stop();
        state.config.save();
    }
    Ok(())
}
