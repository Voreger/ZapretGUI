use crate::core::service;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Папки кэша, которые удаляет официальный `service.bat` при очистке.
const CACHE_DIRS: [&str; 3] = ["Cache", "Code Cache", "GPUCache"];

struct DiscordProfile {
    name: &'static str,
    process: &'static str,
    folder: &'static str,
}

const PROFILES: [DiscordProfile; 4] = [
    DiscordProfile {
        name: "Discord",
        process: "Discord.exe",
        folder: "discord",
    },
    DiscordProfile {
        name: "Discord PTB",
        process: "DiscordPTB.exe",
        folder: "discordptb",
    },
    DiscordProfile {
        name: "Discord Canary",
        process: "DiscordCanary.exe",
        folder: "discordcanary",
    },
    DiscordProfile {
        name: "Discord Development",
        process: "DiscordDevelopment.exe",
        folder: "discorddevelopment",
    },
];

#[derive(Debug, Clone, Default)]
pub struct ClearReport {
    pub lines: Vec<String>,
    pub cleared: usize,
    pub errors: usize,
}

/// Очищает кэш всех найденных установок Discord в `%APPDATA%`.
/// Запущенный Discord предварительно закрывается.
pub fn clear_cache() -> Result<ClearReport, String> {
    let appdata = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "не удалось определить папку %APPDATA%".to_string())?;
    clear_cache_in(&appdata, &service::process_exists, &kill_process)
}

pub fn clear_cache_in(
    appdata: &Path,
    is_running: &dyn Fn(&str) -> bool,
    stop_process: &dyn Fn(&str) -> bool,
) -> Result<ClearReport, String> {
    let mut report = ClearReport::default();
    let mut found = 0;

    for profile in &PROFILES {
        let dir = appdata.join(profile.folder);
        if !dir.is_dir() {
            continue;
        }
        found += 1;
        report.lines.push(format!(
            "{}: найдена папка {}.",
            profile.name,
            dir.display()
        ));

        if is_running(profile.process) {
            report.lines.push(format!(
                "{}: процесс {} запущен, закрываем…",
                profile.name, profile.process
            ));
            if stop_process(profile.process) {
                report
                    .lines
                    .push(format!("{}: процесс закрыт.", profile.name));
            } else {
                report.errors += 1;
                report.lines.push(format!(
                    "{}: не удалось закрыть процесс {}.",
                    profile.name, profile.process
                ));
            }
        }

        let mut found_cache = false;
        for cache in CACHE_DIRS {
            let path = dir.join(cache);
            if !path.exists() {
                continue;
            }
            found_cache = true;
            match std::fs::remove_dir_all(&path) {
                Ok(()) => {
                    report.cleared += 1;
                    report
                        .lines
                        .push(format!("{}: удалено — {cache}.", profile.name));
                }
                Err(err) => {
                    report.errors += 1;
                    report.lines.push(format!(
                        "{}: не удалось удалить {cache}: {err}",
                        profile.name
                    ));
                }
            }
        }
        if !found_cache {
            report
                .lines
                .push(format!("{}: папки кэша не найдены.", profile.name));
        }
    }

    if found == 0 {
        return Err(
            "установки Discord не найдены (%APPDATA%\\discord, discordptb, discordcanary, discorddevelopment)"
                .into(),
        );
    }

    Ok(report)
}

fn kill_process(image: &str) -> bool {
    let _ = service::run_tool("taskkill.exe", &["/IM", image, "/F"]);
    // Даём процессу время освободить файлы кэша.
    for _ in 0..30 {
        if !service::process_exists(image) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "zapretgui-discord-{}-{}-{}",
            std::process::id(),
            tag,
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn clears_only_cache_dirs_and_closes_process() {
        let appdata = temp_dir("stable");
        let discord = appdata.join("discord");
        for sub in ["Cache", "Code Cache", "GPUCache", "Local Storage"] {
            std::fs::create_dir_all(discord.join(sub)).unwrap();
            std::fs::write(discord.join(sub).join("data.bin"), b"x").unwrap();
        }

        let stopped = std::cell::RefCell::new(None);
        let report = clear_cache_in(&appdata, &|process| process == "Discord.exe", &|process| {
            *stopped.borrow_mut() = Some(process.to_string());
            true
        })
        .unwrap();

        assert_eq!(stopped.borrow().as_deref(), Some("Discord.exe"));
        assert_eq!(report.errors, 0);
        assert_eq!(report.cleared, 3);
        for sub in ["Cache", "Code Cache", "GPUCache"] {
            assert!(!discord.join(sub).exists(), "{sub} must be removed");
        }
        assert!(discord.join("Local Storage").is_dir());

        let _ = std::fs::remove_dir_all(&appdata);
    }

    #[test]
    fn reports_missing_installation() {
        let appdata = temp_dir("none");
        let result = clear_cache_in(&appdata, &|_| false, &|_| true);
        assert!(result.is_err());
        let _ = std::fs::remove_dir_all(&appdata);
    }
}
