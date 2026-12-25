#![cfg_attr(not(test), windows_subsystem = "windows")]

slint::include_modules!();

mod config;
mod core;
mod platform;

use config::{Config, Preset};
use core::discovery::{self, find_strategies, find_versions, VersionInfo};
use core::runner::Runner;
use core::service::{self, ServiceStatus};
use core::tests::{self as test_reports, TestSummary};
use core::updates::{self, ReleaseInfo};
use core::{discord, lists, strategy};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_LOG_LEN: usize = 200_000;
const MAX_TEST_OUTPUT: usize = 500_000;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

struct AppState {
    config: Config,
    versions: Vec<VersionInfo>,
    strategies: Vec<String>,
    best_strategy: Option<String>,
    test_report: Option<TestSummary>,
    latest_release: Option<ReleaseInfo>,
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

fn set_versions_model(ui: &AppWindow, state: &AppState) {
    let labels: Vec<slint::SharedString> = state
        .versions
        .iter()
        .map(|v| slint::SharedString::from(v.label()))
        .collect();
    ui.set_versions(ModelRc::new(VecModel::from(labels)));
}

fn push_test_output(ui: &AppWindow, line: impl AsRef<str>) {
    let text = append_output(ui.get_test_output().to_string(), line.as_ref());
    ui.set_test_output(text.into());
}

fn push_diag_output(ui: &AppWindow, line: impl AsRef<str>) {
    let text = append_output(ui.get_diag_output().to_string(), line.as_ref());
    ui.set_diag_output(text.into());
}

fn append_output(mut text: String, line: &str) -> String {
    if text.len() > MAX_TEST_OUTPUT {
        text.clear();
        text.push_str("[Zapret GUI] Вывод очищен (достигнут лимит).\n");
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line);
    text
}

fn stars_for(rating: f32) -> String {
    let full = rating.round().clamp(0.0, 5.0) as usize;
    format!("{}{}", "★".repeat(full), "☆".repeat(5 - full))
}

fn ratings_note(state: &AppState) -> String {
    match &state.test_report {
        Some(report) => {
            let best = state.best_strategy.as_deref().unwrap_or("—");
            format!(
                "Рейтинг из отчёта {}. Лучшая стратегия: {}.",
                report.file_name(),
                best
            )
        }
        None => "Рейтинги появятся после тестов на странице «Диагностика».".into(),
    }
}

fn refresh_strategy_cards(ui: &AppWindow, state: &AppState) {
    let selected = ui.get_selected_strategy();
    let mut left = Vec::new();
    let mut right = Vec::new();

    for (index, name) in state.strategies.iter().enumerate() {
        let rating = state
            .test_report
            .as_ref()
            .and_then(|report| report.rating(name));
        let card = StrategyCardItem {
            index: index as i32,
            name: name.clone().into(),
            rating: rating.map(|r| format!("{r:.1}")).unwrap_or_default().into(),
            stars: rating.map(stars_for).unwrap_or_default().into(),
            selected: index as i32 == selected,
            best: state.best_strategy.as_deref() == Some(name.as_str()),
        };

        if index % 2 == 0 {
            left.push(card);
        } else {
            right.push(card);
        }
    }

    ui.set_strategy_column_a(ModelRc::new(VecModel::from(left)));
    ui.set_strategy_column_b(ModelRc::new(VecModel::from(right)));
    ui.set_strategy_count(state.strategies.len() as i32);
}

fn apply_ratings(ui: &AppWindow, state: &mut AppState, summary: Option<TestSummary>) {
    state.best_strategy = summary.as_ref().and_then(|report| report.best.clone());
    state.test_report = summary;

    ui.set_ratings_note(ratings_note(state).into());
    refresh_strategy_cards(ui, state);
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

fn youtube_ws_label(mode: strategy::YoutubeWsMode) -> String {
    match mode {
        strategy::YoutubeWsMode::Disabled => "Выключен".into(),
        other => format!("Включён ({})", other.as_str()),
    }
}

fn youtube_ws_detail(mode: strategy::YoutubeWsMode) -> &'static str {
    match mode {
        strategy::YoutubeWsMode::Disabled => {
            "Профиль GooglevideoWS не добавляется в аргументы запуска."
        }
        strategy::YoutubeWsMode::WsDisorder => "Базовый multidisorder. Режим по умолчанию.",
        strategy::YoutubeWsMode::WsDisorder2 => "Усиленный multidisorder по нескольким позициям.",
        strategy::YoutubeWsMode::WsFake => "Fake-пакет вместе с multidisorder.",
    }
}

fn preset_youtube_ws_label(value: &str) -> String {
    if value.is_empty() {
        return "—".into();
    }
    match strategy::YoutubeWsMode::parse(value) {
        Some(strategy::YoutubeWsMode::Disabled) => "выкл".into(),
        Some(mode) => mode.as_str().to_string(),
        None => value.to_string(),
    }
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
        "{} · {} · {} · IPSet: {} · YouTube WS: {}",
        version,
        preset.strategy,
        preset_game_label(preset),
        if preset.ipset { "вкл" } else { "выкл" },
        preset_youtube_ws_label(&preset.youtube_ws)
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
    let youtube_ws = version
        .has_youtube_ws
        .then(|| strategy::read_youtube_ws(&version).as_str());

    state
        .config
        .presets
        .iter()
        .position(|p| {
            let game_matches = p.game_mode == game.mode.as_str()
                && (game.mode == strategy::GameFilterMode::Disabled
                    || (p.game_tcp == game.tcp && p.game_udp == game.udp));
            let youtube_ws_matches =
                p.youtube_ws.is_empty() || youtube_ws == Some(p.youtube_ws.as_str());
            p.version == version.name
                && p.strategy == strategy_name
                && game_matches
                && p.ipset == ipset
                && youtube_ws_matches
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
    let youtube_ws = if version.has_youtube_ws {
        strategy::read_youtube_ws(&version).as_str().to_string()
    } else {
        String::new()
    };

    Ok(Preset {
        name,
        version: version.name,
        strategy,
        game_mode: game.mode.as_str().into(),
        game_tcp: game.tcp,
        game_udp: game.udp,
        ipset,
        youtube_ws,
    })
}

fn reinstall_service_after_preset(
    ui: &AppWindow,
    state: &Arc<Mutex<AppState>>,
    version: VersionInfo,
    strategy_name: String,
    start: bool,
    restart_manual: bool,
) {
    push_log(
        ui,
        format!(
            "Переустановка службы под новую конфигурацию: {strategy_name}{}…",
            if start {
                ""
            } else {
                " (без запуска)"
            }
        ),
    );
    set_busy(ui, true, "Переустановка службы…");
    let ui_weak = ui.as_weak();
    let state = state.clone();
    std::thread::spawn(move || {
        let result = service::install_with_start(&version, &strategy_name, start);
        let svc = service::status();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                set_busy(&ui, false, "");
                match result {
                    Ok(log) => push_log(&ui, log),
                    Err(err) => push_log(&ui, format!("Ошибка переустановки службы: {err}")),
                }
                apply_service_status(&ui, &mut state.lock().unwrap(), svc);
                if restart_manual {
                    let mut st = state.lock().unwrap();
                    if let Err(err) = start_selected(&ui, &mut st) {
                        push_log(
                            &ui,
                            format!("Не удалось запустить стратегию после смены службы: {err}"),
                        );
                        update_status_summary(&ui, &st);
                    }
                }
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

    let (was_manual, was_service, service_installed) = {
        let st = state.lock().unwrap();
        (
            st.runner.is_running() || st.external_running,
            st.service.running,
            st.service.installed,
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

        if version.has_youtube_ws {
            if let Some(mode) = strategy::YoutubeWsMode::parse(&preset.youtube_ws) {
                if let Err(err) = strategy::write_youtube_ws(&version, mode) {
                    push_log(ui, format!("YouTube WS: {err}"));
                }
            }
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
    }

    if service_installed {
        reinstall_service_after_preset(
            ui,
            state,
            version,
            preset.strategy,
            was_service,
            was_manual,
        );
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
    refresh_strategy_cards(ui, state);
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

    if version.has_youtube_ws {
        let mode = strategy::read_youtube_ws(version);
        ui.set_youtube_ws_available(true);
        ui.set_youtube_ws_mode(mode.index());
        ui.set_youtube_ws_status(youtube_ws_label(mode).into());
        ui.set_youtube_ws_detail(youtube_ws_detail(mode).into());
    } else {
        ui.set_youtube_ws_available(false);
        ui.set_youtube_ws_mode(0);
        ui.set_youtube_ws_status("Недоступно".into());
        ui.set_youtube_ws_detail("".into());
    }

    ui.set_filter_note(filter_note(state).into());
    set_presets_model(ui, state);
}

/// Перестраивает список версий из выбранной папки и выбирает актуальную версию.
fn reload_versions(ui: &AppWindow, state: &mut AppState, announce: bool) {
    let Some(root) = state.config.root.clone() else {
        state.versions.clear();
        state.strategies.clear();
        set_versions_model(ui, state);
        ui.set_selected_version(0);
        ui.set_selected_version_name("—".into());
        ui.set_selected_strategy(0);
        ui.set_selected_strategy_name("—".into());
        ui.set_game_filter(false);
        ui.set_ipset_filter(false);
        ui.set_game_filter_detail("Версия zapret не выбрана".into());
        ui.set_ipset_filter_detail("Версия zapret не выбрана".into());
        ui.set_youtube_ws_available(false);
        ui.set_youtube_ws_mode(0);
        ui.set_youtube_ws_status("Недоступно".into());
        ui.set_youtube_ws_detail("".into());
        ui.set_filter_note("".into());
        apply_ratings(ui, state, None);
        set_presets_model(ui, state);
        return;
    };

    let found = find_versions(&root);
    let count = found.len();
    state.versions = found;
    set_versions_model(ui, state);

    if state.versions.is_empty() {
        state.strategies.clear();
        ui.set_selected_version(0);
        ui.set_selected_version_name("—".into());
        ui.set_selected_strategy_name("—".into());
        ui.set_game_filter(false);
        ui.set_ipset_filter(false);
        ui.set_game_filter_detail("Версия zapret не выбрана".into());
        ui.set_ipset_filter_detail("Версия zapret не выбрана".into());
        ui.set_youtube_ws_available(false);
        ui.set_youtube_ws_mode(0);
        ui.set_youtube_ws_status("Недоступно".into());
        ui.set_youtube_ws_detail("".into());
        ui.set_filter_note("".into());
        apply_ratings(ui, state, None);
        set_presets_model(ui, state);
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
    let ratings = test_reports::load_latest(&version);
    ui.set_selected_version(index);
    ui.set_selected_version_name(version.label().into());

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
    apply_ratings(ui, state, ratings);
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
    refresh_strategy_cards(ui, state);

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

/// Останавливает текущий запуск, применяет изменение и возвращает всё обратно.
fn switch_selection(
    ui: &AppWindow,
    state: &Arc<Mutex<AppState>>,
    change: impl FnOnce(&mut AppState),
) {
    let mut st = state.lock().unwrap();
    let was_manual = st.runner.is_running() || st.external_running;

    if was_manual {
        if let Err(err) = stop_selected(ui, &mut st) {
            push_log(ui, format!("Не удалось остановить стратегию: {err}"));
            return;
        }
        push_log(ui, "Стратегия остановлена перед сменой конфигурации.");
    }

    change(&mut st);

    // Служба хранит аргументы запуска, поэтому её нужно переустановить под
    // новую версию/стратегию, иначе останется старое подключение.
    let (service, service_running) = if st.service.installed {
        (
            version_at(&st, ui.get_selected_version())
                .zip(strategy_name(&st, ui.get_selected_strategy())),
            st.service.running,
        )
    } else {
        (None, false)
    };
    drop(st);

    if let Some((version, strategy)) = service {
        reinstall_service_after_preset(ui, state, version, strategy, service_running, was_manual);
    } else if was_manual {
        std::thread::sleep(Duration::from_millis(300));
        let mut st = state.lock().unwrap();
        if let Err(err) = start_selected(ui, &mut st) {
            push_log(
                ui,
                format!("Не удалось запустить стратегию после смены: {err}"),
            );
            update_status_summary(ui, &mut st);
        }
    }
}

/// Запускает официальный `utils\test zapret.ps1` без интерактива и
/// транслирует его вывод в панель тестов.
fn run_test_script(version: &VersionInfo, ui_weak: &slint::Weak<AppWindow>) -> Result<(), String> {
    let script = version.path.join("utils").join("test zapret.ps1");
    if !script.is_file() {
        return Err(format!("не найден {}", script.display()));
    }

    let mut child = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("не удалось запустить скрипт тестов: {e}"))?;

    // Отвечаем на первые два вопроса: standard tests и все конфиги.
    let mut stdin = child.stdin.take();
    if let Some(stdin) = stdin.as_mut() {
        let _ = stdin.write_all(b"1\n1\n");
        let _ = stdin.flush();
    }

    if let Some(stderr) = child.stderr.take() {
        let ui_weak = ui_weak.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) => break,
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&buf)
                            .trim_end_matches(['\r', '\n'])
                            .to_string();
                        if line.is_empty() {
                            continue;
                        }
                        let ui_weak = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak.upgrade() {
                                push_test_output(&ui, format!("[stderr] {line}"));
                            }
                        });
                    }
                    Err(_) => break,
                }
            }
        });
    }

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "не удалось читать вывод тестов".to_string())?;
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::new();
    let mut saved = false;

    loop {
        buf.clear();
        let read = match reader.read_until(b'\n', &mut buf) {
            Ok(read) => read,
            Err(_) => break,
        };
        if read == 0 {
            break;
        }

        let line = String::from_utf8_lossy(&buf)
            .trim_end_matches(['\r', '\n'])
            .to_string();
        if line.is_empty() {
            continue;
        }

        let progress = parse_test_progress(&line);
        let ui_weak = ui_weak.clone();
        let text = line.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                push_test_output(&ui, &text);
                if let Some((current, total, name)) = progress {
                    ui.set_test_progress(if total > 0.0 {
                        (current / total).clamp(0.0, 1.0)
                    } else {
                        0.0
                    });
                    ui.set_test_progress_text(
                        format!("Стратегия {current:.0} из {total:.0}: {name}").into(),
                    );
                }
            }
        });

        let lower = line.to_lowercase();
        if lower.contains("results saved to") {
            saved = true;
        }
        if lower.contains("press any key") {
            break;
        }
    }

    let _ = child.kill();
    let _ = child.wait();
    drop(stdin);

    if saved {
        Ok(())
    } else {
        Err("скрипт завершился без сохранённого отчёта".into())
    }
}

/// Разбирает строку прогресса вида `[3/17] general.bat`.
fn parse_test_progress(line: &str) -> Option<(f32, f32, String)> {
    let rest = line.trim().strip_prefix('[')?;
    let (current, after) = rest.split_once('/')?;
    let total = after.split(']').next()?;
    let name = after
        .split_once(']')
        .map(|(_, name)| name.trim().to_string())
        .unwrap_or_default();

    Some((
        current.trim().parse().ok()?,
        total.trim().parse().ok()?,
        name,
    ))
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
        best_strategy: None,
        test_report: None,
        latest_release: None,
        config,
        runner: Runner::new(),
        service: ServiceStatus::default(),
        external_running: false,
    };

    ui.set_app_version(APP_VERSION.into());
    ui.set_selected_version_name("—".into());
    ui.set_test_progress_text("".into());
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
        apply_ratings(&ui, &mut state, None);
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
            if ui.get_busy() {
                push_log(&ui, "Дождись завершения текущей операции.");
                return;
            }
            if ui.get_selected_version() == index {
                return;
            }
            switch_selection(&ui, &state, |st| select_version(&ui, st, index));
        });
    }

    // ---- удаление версии zapret ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_delete_version(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_busy() || ui.get_test_running() {
                push_log(&ui, "Дождись завершения текущей операции.");
                return;
            }

            let version = {
                let st = state.lock().unwrap();
                match version_at(&st, ui.get_selected_version()) {
                    Some(version) => version,
                    None => {
                        push_log(&ui, "Сначала выбери версию zapret.");
                        return;
                    }
                }
            };

            // Ручной запуск именно этой версии останавливаем до удаления файлов.
            {
                let st = state.lock().unwrap();
                if st.runner.running_in_dir(&version.path) {
                    if let Err(err) = st.runner.stop() {
                        push_log(&ui, format!("Не удалось остановить стратегию: {err}"));
                        return;
                    }
                    update_status_summary(&ui, &st);
                    push_log(
                        &ui,
                        format!("Запущенная стратегия версии {} остановлена.", version.name),
                    );
                }
            }

            ui.set_version_delete_confirm(false);
            push_log(
                &ui,
                format!(
                    "Удаление версии {} ({})…",
                    version.name,
                    version.path.display()
                ),
            );
            set_busy(&ui, true, "Удаление версии zapret…");
            let ui_weak = ui.as_weak();
            let state = state.clone();
            std::thread::spawn(move || {
                let mut notes = Vec::new();

                // Если служба запущена из удаляемой версии — останавливаем и удаляем её.
                if service::status().installed {
                    if let Some(binary) = service::installed_binary_path() {
                        if service::path_is_within(&binary, &version.path) {
                            notes.push(
                                "Служба zapret использовала удаляемую версию — остановка и удаление службы."
                                    .to_string(),
                            );
                            let log = service::stop_and_delete_service();
                            if !log.trim().is_empty() {
                                notes.push(log);
                            }
                        }
                    }
                }

                notes.extend(service::terminate_processes_in_dir(&version.path));

                let result = discovery::remove_version(&version);
                let svc = service::status();

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        for note in notes {
                            push_log(&ui, note);
                        }
                        match result {
                            Ok(()) => {
                                push_log(&ui, format!("Версия {} удалена.", version.name));
                                let mut st = state.lock().unwrap();
                                if st.config.selected_version.as_deref()
                                    == Some(version.name.as_str())
                                {
                                    st.config.selected_version = None;
                                    st.config.selected_strategy = None;
                                }
                                if st
                                    .config
                                    .root
                                    .as_ref()
                                    .map(|root| !root.exists())
                                    .unwrap_or(false)
                                {
                                    st.config.root = None;
                                    ui.set_zapret_root("Папка не выбрана".into());
                                }
                                let affected_presets = st
                                    .config
                                    .presets
                                    .iter()
                                    .filter(|preset| preset.version == version.name)
                                    .count();
                                if affected_presets > 0 {
                                    push_log(
                                        &ui,
                                        format!(
                                            "Пресеты с этой версией ({affected_presets}) сохранены — верни версию или обнови их."
                                        ),
                                    );
                                }
                                reload_versions(&ui, &mut st, false);
                                st.config.save();
                                apply_service_status(&ui, &mut st, svc);
                            }
                            Err(err) => {
                                push_log(
                                    &ui,
                                    format!("Не удалось удалить версию {}: {err}", version.name),
                                );
                                let mut st = state.lock().unwrap();
                                if st.config.root.is_some() {
                                    reload_versions(&ui, &mut st, false);
                                }
                                apply_service_status(&ui, &mut st, svc);
                            }
                        }
                    }
                });
            });
        });
    }

    // ---- выбор стратегии ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_select_strategy(move |index| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_busy() {
                push_log(&ui, "Дождись завершения текущей операции.");
                return;
            }

            // Повторный щелчок по уже выбранной карточке не должен
            // перезапускать стратегию (важно для двойного щелчка).
            {
                let st = state.lock().unwrap();
                if ui.get_selected_strategy() == index
                    && strategy_name(&st, index).as_deref()
                        == st.config.selected_strategy.as_deref()
                {
                    return;
                }
            }

            switch_selection(&ui, &state, |state| {
                let Some(name) = strategy_name(state, index) else {
                    return;
                };
                ui.set_selected_strategy(index);
                ui.set_selected_strategy_name(name.clone().into());
                state.config.selected_strategy = Some(name.clone());
                state.config.save();
                ui.set_filter_note(filter_note(state).into());
                update_status_summary(&ui, state);
                set_presets_model(&ui, state);
                push_log(&ui, format!("Выбрана стратегия: {name}"));
            });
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

    // ---- YouTube WS ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_set_youtube_ws(move |index| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_busy() {
                push_log(&ui, "Дождись завершения текущей операции.");
                return;
            }
            let mut state = state.lock().unwrap();
            let Some(version) = version_at(&state, ui.get_selected_version()) else {
                push_log(&ui, "Сначала выбери версию zapret.");
                return;
            };
            if !version.has_youtube_ws {
                push_log(
                    &ui,
                    "YouTube WS доступен только в zapret v2 (нужны winws2.exe и lua\\wssize-retry.lua).",
                );
                apply_filters(&ui, &state, &version);
                return;
            }

            let mode = strategy::YoutubeWsMode::from_index(index);
            match strategy::write_youtube_ws(&version, mode) {
                Ok(()) => {
                    apply_filters(&ui, &state, &version);
                    let label = match mode {
                        strategy::YoutubeWsMode::Disabled => "выключен",
                        other => other.as_str(),
                    };
                    push_log(&ui, format!("YouTube WS: {label}."));
                    restart_after_filter(&ui, &mut state);
                }
                Err(err) => {
                    push_log(
                        &ui,
                        format!("Не удалось записать youtube_ws.enabled: {err}"),
                    );
                    apply_filters(&ui, &state, &version);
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
            if ui.get_test_running() || ui.get_busy() {
                push_log(&ui, "Дождись завершения текущей операции.");
                return;
            }

            let (version, was_manual, service_installed) = {
                let st = state.lock().unwrap();
                (
                    version_at(&st, ui.get_selected_version()),
                    st.runner.is_running() || st.external_running,
                    st.service.installed,
                )
            };
            let Some(version) = version else {
                push_log(&ui, "Сначала выбери версию zapret.");
                return;
            };

            if service_installed {
                let msg = "Тесты не запустятся: установлена служба zapret. Удали её на главной странице — официальный скрипт не работает при службе.";
                push_log(&ui, msg);
                ui.set_test_output(msg.into());
                ui.set_test_progress_text("Служба установлена — тесты недоступны.".into());
                return;
            }

            let script = version.path.join("utils").join("test zapret.ps1");
            if !script.is_file() {
                push_log(&ui, format!("Не найден {}", script.display()));
                return;
            }

            if was_manual {
                let mut st = state.lock().unwrap();
                if let Err(err) = stop_selected(&ui, &mut st) {
                    push_log(&ui, format!("Не удалось остановить стратегию: {err}"));
                    return;
                }
                push_log(&ui, "Стратегия остановлена на время тестов.");
            }

            ui.set_test_output("".into());
            ui.set_test_progress(0.0);
            ui.set_test_running(true);
            ui.set_test_progress_text("Запуск официального скрипта тестов…".into());
            set_busy(&ui, true, "Тестирование стратегий…");
            push_log(&ui, "Запущены тесты стратегий (официальный скрипт).");

            let ui_weak = ui.as_weak();
            let state = state.clone();
            std::thread::spawn(move || {
                let outcome = run_test_script(&version, &ui_weak);
                let summary = if outcome.is_ok() {
                    test_reports::load_latest(&version)
                } else {
                    None
                };
                let report_name = summary
                    .as_ref()
                    .map(|report| report.file_name())
                    .unwrap_or_default();

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        ui.set_test_running(false);

                        match (&outcome, &summary) {
                            (Ok(()), Some(_)) => {
                                ui.set_test_progress(1.0);
                                ui.set_test_progress_text(
                                    format!("Готово. Отчёт: {report_name}").into(),
                                );
                                push_log(&ui, "Тесты завершены. Рейтинги обновлены.");
                            }
                            (Ok(()), None) => {
                                ui.set_test_progress(1.0);
                                ui.set_test_progress_text(
                                    "Готово, но отчёт не найден или не разобран.".into(),
                                );
                                push_log(
                                    &ui,
                                    "Тесты завершены, но отчёт не найден или не разобран.",
                                );
                            }
                            (Err(err), _) => {
                                ui.set_test_progress_text(format!("Ошибка: {err}").into());
                                push_test_output(&ui, format!("[ошибка] {err}"));
                                push_log(&ui, format!("Тесты: {err}"));
                            }
                        }

                        if let Some(summary) = summary {
                            let mut st = state.lock().unwrap();
                            apply_ratings(&ui, &mut st, Some(summary));
                        }

                        if was_manual {
                            std::thread::sleep(Duration::from_millis(300));
                            let mut st = state.lock().unwrap();
                            if let Err(err) = start_selected(&ui, &mut st) {
                                push_log(
                                    &ui,
                                    format!("Не удалось вернуть стратегию после тестов: {err}"),
                                );
                                update_status_summary(&ui, &st);
                            }
                        }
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

            push_diag_output(&ui, "=== Диагностика ===");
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
                            push_diag_output(&ui, line);
                        }
                    }
                });
            });
        });
    }

    // ---- очистка кэша Discord ----
    {
        let ui_weak = ui.as_weak();
        ui.on_clear_discord_cache(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_busy() {
                push_log(&ui, "Дождись завершения текущей операции.");
                platform::tray::notify("Дождись завершения текущей операции.");
                return;
            }
            ui.set_discord_cache_status("Очистка кэша Discord…".into());
            set_busy(&ui, true, "Очистка кэша Discord…");
            let ui_weak = ui.as_weak();
            std::thread::spawn(move || {
                let result = discord::clear_cache();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        match result {
                            Ok(report) => {
                                for line in &report.lines {
                                    push_log(&ui, line);
                                }
                                let summary = if report.errors == 0 {
                                    format!("Готово: удалено папок кэша — {}.", report.cleared)
                                } else {
                                    format!(
                                        "Завершено с ошибками: удалено {}, ошибок {}.",
                                        report.cleared, report.errors
                                    )
                                };
                                ui.set_discord_cache_status(summary.clone().into());
                                push_log(&ui, format!("Кэш Discord: {summary}"));
                                platform::tray::notify(&format!("Кэш Discord: {summary}"));
                            }
                            Err(err) => {
                                let msg = format!("Кэш Discord: {err}");
                                ui.set_discord_cache_status(msg.clone().into());
                                push_log(&ui, &msg);
                                platform::tray::notify(&msg);
                            }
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

    // ---- очистка вывода тестов и диагностики ----
    {
        let ui_weak = ui.as_weak();
        ui.on_clear_test_output(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_test_output("".into());
                ui.set_test_progress(0.0);
                ui.set_test_progress_text("".into());
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_clear_diag_output(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_diag_output("".into());
            }
        });
    }

    // ---- проверка новой версии zapret ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_check_zapret_update(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_busy() {
                push_log(&ui, "Дождись завершения текущей операции.");
                return;
            }

            {
                let st = state.lock().unwrap();
                if st.config.root.is_none() {
                    push_log(&ui, "Сначала выбери папку с zapret в настройках.");
                    ui.set_zapret_update_status("Сначала выбери папку zapret.".into());
                    return;
                }
            }

            ui.set_zapret_update_status("Проверка последнего релиза на GitHub…".into());
            set_busy(&ui, true, "Проверка обновлений zapret…");
            let ui_weak = ui.as_weak();
            let state = state.clone();
            std::thread::spawn(move || {
                let result = updates::latest_release();
                let installed: Vec<String> = state
                    .lock()
                    .unwrap()
                    .versions
                    .iter()
                    .map(|version| version.name.clone())
                    .collect();

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        match result {
                            Ok(release) => {
                                let available = !updates::is_installed(&installed, &release.tag);
                                let status = if available {
                                    format!(
                                        "Доступна версия {} ({}).",
                                        release.tag,
                                        release.size_label()
                                    )
                                } else {
                                    format!("Установлена последняя версия {}.", release.tag)
                                };
                                ui.set_zapret_update_status(status.clone().into());
                                ui.set_zapret_update_available(available);
                                ui.set_zapret_update_tag(release.tag.clone().into());
                                push_log(&ui, format!("GitHub: {status}"));
                                state.lock().unwrap().latest_release = Some(release);
                            }
                            Err(err) => {
                                let msg = format!("Не удалось проверить обновления: {err}");
                                ui.set_zapret_update_status(msg.clone().into());
                                ui.set_zapret_update_available(false);
                                push_log(&ui, msg);
                                state.lock().unwrap().latest_release = None;
                            }
                        }
                    }
                });
            });
        });
    }

    // ---- скачивание новой версии zapret ----
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_download_zapret_update(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_busy() {
                push_log(&ui, "Дождись завершения текущей операции.");
                return;
            }

            let (root, release) = {
                let st = state.lock().unwrap();
                (st.config.root.clone(), st.latest_release.clone())
            };
            let Some(root) = root else {
                push_log(&ui, "Сначала выбери папку с zapret в настройках.");
                return;
            };
            let Some(release) = release else {
                push_log(&ui, "Сначала нажми «Проверить» — нужна информация о релизе.");
                return;
            };
            if !ui.get_zapret_update_available() {
                push_log(&ui, "Новая версия не найдена — скачивать нечего.");
                return;
            }

            let answer = rfd::MessageDialog::new()
                .set_title("Скачать новую версию zapret?")
                .set_description(format!(
                    "Будет скачана версия {} ({}).\n\nАрхив распакуется в:\n{}\n\nСуществующие версии не удаляются. Скачивание выполняется на свой страх и риск.",
                    release.tag,
                    release.size_label(),
                    root.display()
                ))
                .set_level(rfd::MessageLevel::Warning)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();

            if !matches!(answer, rfd::MessageDialogResult::Yes) {
                push_log(&ui, "Скачивание новой версии отменено.");
                return;
            }

            // Перед установкой новой версии останавливаем ручной запуск,
            // чтобы не осталось второго подключения на старом бинарнике.
            {
                let mut st = state.lock().unwrap();
                if st.runner.is_running() || st.external_running {
                    if let Err(err) = stop_selected(&ui, &mut st) {
                        push_log(&ui, format!("Не удалось остановить стратегию: {err}"));
                        return;
                    }
                    push_log(&ui, "Стратегия остановлена перед установкой новой версии.");
                }
            }

            ui.set_zapret_update_status(
                format!("Скачивание версии {}…", release.tag).into(),
            );
            set_busy(&ui, true, "Скачивание и распаковка zapret…");
            let ui_weak = ui.as_weak();
            let state = state.clone();
            let release_for_thread = release.clone();
            std::thread::spawn(move || {
                let result = updates::download_and_extract(&release_for_thread, &root);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_busy(&ui, false, "");
                        match result {
                            Ok(msg) => {
                                push_log(&ui, msg.clone());
                                let mut st = state.lock().unwrap();
                                reload_versions(&ui, &mut st, false);
                                let new_index = st
                                    .versions
                                    .iter()
                                    .position(|version| {
                                        updates::is_installed(
                                            std::slice::from_ref(&version.name),
                                            &release.tag,
                                        )
                                    })
                                    .map(|index| index as i32);
                                if let Some(index) = new_index {
                                    select_version(&ui, &mut st, index);
                                } else {
                                    push_log(
                                        &ui,
                                        format!(
                                            "Архив распакован, но версия {} не найдена при сканировании.",
                                            release.tag
                                        ),
                                    );
                                }
                                st.latest_release = None;
                                st.config.save();
                                ui.set_zapret_update_available(false);
                                ui.set_zapret_update_status(
                                    format!("Версия {} распакована.", release.tag).into(),
                                );
                            }
                            Err(err) => {
                                let msg = format!("Не удалось скачать версию: {err}");
                                push_log(&ui, msg.clone());
                                ui.set_zapret_update_status(msg.into());
                            }
                        }
                    }
                });
            });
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
