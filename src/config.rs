use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub version: String,
    pub strategy: String,
    #[serde(default = "default_game_mode")]
    pub game_mode: String,
    #[serde(default = "default_ports")]
    pub game_tcp: String,
    #[serde(default = "default_ports")]
    pub game_udp: String,
    #[serde(default)]
    pub ipset: bool,
    /// Режим YouTube WS для пресета; пустая строка — не задан (старые пресеты его не меняют).
    #[serde(default)]
    pub youtube_ws: String,
}

fn default_game_mode() -> String {
    "disabled".into()
}

fn default_ports() -> String {
    "1024-65535".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub root: Option<PathBuf>,
    #[serde(default)]
    pub selected_version: Option<String>,
    #[serde(default)]
    pub selected_strategy: Option<String>,
    #[serde(default)]
    pub start_minimized: bool,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub presets: Vec<Preset>,
}

fn default_theme() -> String {
    "system".into()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            root: None,
            selected_version: None,
            selected_strategy: None,
            start_minimized: false,
            autostart: false,
            theme: default_theme(),
            presets: Vec::new(),
        }
    }
}

/// Папка пользовательских конфигов: `%APPDATA%\ZapretGUI` (Roaming, следует
/// за профилем пользователя). Если переменная недоступна — `%LOCALAPPDATA%`,
/// затем временная папка.
pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir);
    base.join("ZapretGUI")
}

pub fn config_path() -> PathBuf {
    let target = config_dir().join("config.json");
    for legacy in legacy_config_paths() {
        migrate_legacy_config(&target, &legacy);
        if target.exists() {
            break;
        }
    }
    target
}

/// Старые места, где мог лежать конфиг: рядом с exe (portable-режим).
fn legacy_config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join("ZapretGUI.config.json"));
        }
    }
    paths
}

/// Переносит старый portable-конфиг в пользовательскую папку. Исходный файл
/// удаляем только после успешного копирования.
fn migrate_legacy_config(target: &std::path::Path, legacy: &std::path::Path) {
    if target.exists() || !legacy.is_file() {
        return;
    }
    if let Some(dir) = target.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::rename(legacy, target).is_ok() {
        return;
    }
    if std::fs::copy(legacy, target).is_ok() {
        let _ = std::fs::remove_file(legacy);
    }
}

impl Config {
    /// Нормализованное значение темы: light / dark / system.
    pub fn theme_mode(&self) -> &'static str {
        match self.theme.as_str() {
            "light" => "light",
            "dark" => "dark",
            _ => "system",
        }
    }

    pub fn load() -> Self {
        let path = config_path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = config_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_config_has_no_presets() {
        let config: Config = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert!(config.presets.is_empty());
        assert_eq!(config.theme_mode(), "dark");
    }

    #[test]
    fn preset_defaults_fill_missing_fields() {
        let preset: Preset =
            serde_json::from_str(r#"{"name":"Дом","version":"1.0","strategy":"general.bat"}"#)
                .unwrap();
        assert_eq!(preset.game_mode, "disabled");
        assert_eq!(preset.game_tcp, "1024-65535");
        assert_eq!(preset.game_udp, "1024-65535");
        assert!(!preset.ipset);
        assert_eq!(preset.youtube_ws, "");
    }

    #[test]
    fn legacy_config_is_migrated() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);

        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "zapretgui-config-migrate-{}-{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let legacy = dir.join("exe").join("ZapretGUI.config.json");
        let target = dir.join("AppData").join("ZapretGUI").join("config.json");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, r#"{"theme":"dark"}"#).unwrap();

        migrate_legacy_config(&target, &legacy);

        assert!(target.is_file());
        assert!(!legacy.exists());
        let config: Config =
            serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(config.theme_mode(), "dark");

        // Существующий новый конфиг не перезаписывается старым.
        let newer = dir.join("exe2").join("ZapretGUI.config.json");
        std::fs::create_dir_all(newer.parent().unwrap()).unwrap();
        std::fs::write(&newer, r#"{"theme":"light"}"#).unwrap();
        migrate_legacy_config(&target, &newer);
        assert_eq!(config.theme_mode(), "dark");
        assert!(newer.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
