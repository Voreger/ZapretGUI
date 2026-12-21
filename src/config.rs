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

/// Конфиг стараемся держать рядом с exe (portable). Если папка только для
/// чтения — уходим в %APPDATA%.
pub fn config_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let config = dir.join("ZapretGUI.config.json");
            if config.exists() {
                return config;
            }
            let probe = dir.join(".zapretgui-write-test");
            if std::fs::write(&probe, b"").is_ok() {
                let _ = std::fs::remove_file(&probe);
                return config;
            }
        }
    }

    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("ZapretGUI").join("config.json")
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
}
