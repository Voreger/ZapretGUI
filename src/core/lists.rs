use crate::core::discovery::VersionInfo;
use std::path::PathBuf;

const IPSET_URL: &str =
    "https://raw.githubusercontent.com/Flowseal/zapret-discord-youtube/refs/heads/main/.service/ipset-service.txt";
const IPSET_STUB: &str = "203.0.113.113/32\r\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpsetState {
    /// Файл пустой — фильтр не используется вообще.
    Any,
    /// В файле заглушка — фильтр выключен.
    None,
    /// Список загружен.
    Loaded,
}

impl IpsetState {
    pub fn is_loaded(self) -> bool {
        matches!(self, IpsetState::Loaded)
    }
}

fn list_path(version: &VersionInfo) -> PathBuf {
    version.path.join("lists").join("ipset-all.txt")
}

fn backup_path(version: &VersionInfo) -> PathBuf {
    let mut p = list_path(version);
    let name = format!(
        "{}.backup",
        p.file_name().unwrap_or_default().to_string_lossy()
    );
    p.set_file_name(name);
    p
}

/// Сколько адресов/подсетей в текущем списке (без комментариев и пустых строк).
pub fn count(version: &VersionInfo) -> usize {
    std::fs::read_to_string(list_path(version))
        .map(|text| {
            text.lines()
                .filter(|line| {
                    let line = line.trim();
                    !line.is_empty() && !line.starts_with('#')
                })
                .count()
        })
        .unwrap_or(0)
}

pub fn ipset_state(version: &VersionInfo) -> IpsetState {
    let Ok(text) = std::fs::read_to_string(list_path(version)) else {
        return IpsetState::Any;
    };
    if text.trim().is_empty() {
        IpsetState::Any
    } else if text.contains("203.0.113.113/32") {
        IpsetState::None
    } else {
        IpsetState::Loaded
    }
}

/// Включает фильтр: восстанавливает список из .backup.
pub fn enable_ipset(version: &VersionInfo) -> Result<(), String> {
    if ipset_state(version).is_loaded() {
        return Ok(());
    }

    let list = list_path(version);
    let backup = backup_path(version);
    if !backup.is_file() {
        return Err("нет резервной копии ipset-all.txt — сначала обнови список".into());
    }

    if list.exists() {
        std::fs::remove_file(&list).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&backup, &list).map_err(|e| e.to_string())
}

/// Выключает фильтр: текущий список уходит в .backup, вместо него заглушка.
pub fn disable_ipset(version: &VersionInfo) -> Result<(), String> {
    if !ipset_state(version).is_loaded() {
        return Ok(());
    }

    let list = list_path(version);
    let backup = backup_path(version);

    if backup.exists() {
        std::fs::remove_file(&backup).map_err(|e| e.to_string())?;
    }
    if list.exists() {
        std::fs::rename(&list, &backup).map_err(|e| e.to_string())?;
    }
    std::fs::write(&list, IPSET_STUB).map_err(|e| e.to_string())
}

pub fn update_ipset(version: &VersionInfo) -> Result<String, String> {
    let list = list_path(version);
    if let Some(dir) = list.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }

    // Скачиваем во временный файл: при ошибке текущий список остаётся целым.
    let download = list.with_file_name("ipset-all.txt.download");
    let _ = std::fs::remove_file(&download);

    if !download_curl(IPSET_URL, &download) {
        let _ = std::fs::remove_file(&download);
        return Err("не удалось скачать ipset-список".into());
    }

    let size = std::fs::metadata(&download).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        let _ = std::fs::remove_file(&download);
        return Err("скачанный ipset-список пустой".into());
    }

    // Сохраняем текущий список, чтобы не потерять его.
    if ipset_state(version).is_loaded() {
        let _ = std::fs::copy(&list, backup_path(version));
    }

    if list.exists() {
        std::fs::remove_file(&list).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&download, &list).map_err(|e| e.to_string())?;

    Ok(format!(
        "ipset-all.txt обновлён ({:.0} КБ), резервная копия: ipset-all.txt.backup",
        size as f64 / 1024.0
    ))
}

pub(crate) fn download_curl(url: &str, out: &std::path::Path) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let status = std::process::Command::new("curl.exe")
        .args(["--ssl-no-revoke", "-L", "-f", "--retry", "2", "-o"])
        .arg(out)
        .arg(url)
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    if let Ok(status) = status {
        if status.success() {
            return true;
        }
    }

    // Запасной вариант — PowerShell.
    let script = format!(
        "$ProgressPreference='SilentlyContinue'; try {{ Invoke-WebRequest -Uri '{}' -OutFile '{}' -UseBasicParsing -TimeoutSec 30; exit 0 }} catch {{ exit 1 }}",
        url,
        out.display().to_string().replace('\'', "''")
    );
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    matches!(status, Ok(s) if s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_version() -> VersionInfo {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);

        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("zapretgui-lists-{}-{}", std::process::id(), id));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lists")).unwrap();

        VersionInfo {
            name: "test".into(),
            path: dir.clone(),
            binary: dir.join("bin").join("winws2.exe"),
            has_youtube_ws: false,
        }
    }

    #[test]
    fn ipset_roundtrip() {
        let version = temp_version();
        let list = list_path(&version);
        let content = "1.2.3.4/32\r\n5.6.7.8/32\r\n";

        assert_eq!(ipset_state(&version), IpsetState::Any);
        assert!(enable_ipset(&version).is_err());

        std::fs::write(&list, content).unwrap();
        assert_eq!(ipset_state(&version), IpsetState::Loaded);

        disable_ipset(&version).unwrap();
        assert_eq!(ipset_state(&version), IpsetState::None);
        assert_eq!(
            std::fs::read_to_string(backup_path(&version)).unwrap(),
            content
        );
        assert_eq!(std::fs::read_to_string(&list).unwrap(), IPSET_STUB);

        enable_ipset(&version).unwrap();
        assert_eq!(ipset_state(&version), IpsetState::Loaded);
        assert_eq!(std::fs::read_to_string(&list).unwrap(), content);
        assert!(!backup_path(&version).exists());

        std::fs::remove_file(&list).unwrap();
        assert_eq!(ipset_state(&version), IpsetState::Any);

        let _ = std::fs::remove_dir_all(&version.path);
    }
}
