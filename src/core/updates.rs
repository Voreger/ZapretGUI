use crate::core::lists::download_curl;
use serde::Deserialize;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const API_LATEST: &str =
    "https://api.github.com/repos/Flowseal/zapret-discord-youtube/releases/latest";

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub tag: String,
    pub zip_name: String,
    pub zip_url: String,
    pub zip_size: u64,
}

impl ReleaseInfo {
    pub fn size_label(&self) -> String {
        format!("{:.1} МБ", self.zip_size as f64 / (1024.0 * 1024.0))
    }
}

/// Запрашивает последний релиз через GitHub API.
pub fn latest_release() -> Result<ReleaseInfo, String> {
    let text = fetch_json(API_LATEST)?;
    parse_release(&text)
}

fn parse_release(text: &str) -> Result<ReleaseInfo, String> {
    let release: Release = serde_json::from_str(text)
        .map_err(|e| format!("не удалось разобрать ответ GitHub: {e}"))?;

    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name.to_lowercase().ends_with(".zip"))
        .ok_or_else(|| "в последнем релизе нет zip-архива".to_string())?;

    if asset.browser_download_url.is_empty() {
        return Err("у zip-архива нет ссылки на скачивание".into());
    }

    Ok(ReleaseInfo {
        tag: release.tag_name,
        zip_name: asset.name.clone(),
        zip_url: asset.browser_download_url.clone(),
        zip_size: asset.size,
    })
}

fn fetch_json(url: &str) -> Result<String, String> {
    let output = Command::new("curl.exe")
        .args([
            "-sS",
            "--ssl-no-revoke",
            "-L",
            "-f",
            "-H",
            "User-Agent: ZapretGUI",
            "-H",
            "Accept: application/vnd.github+json",
            url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    if let Ok(output) = output {
        if output.status.success() {
            return String::from_utf8(output.stdout)
                .map_err(|e| format!("ответ GitHub не в UTF-8: {e}"));
        }
    }

    // Запасной вариант, если curl недоступен или GitHub отклонил запрос.
    let script = format!(
        "$ProgressPreference='SilentlyContinue'; try {{ Invoke-RestMethod -Uri '{}' -Headers @{{'User-Agent'='ZapretGUI'}} | ConvertTo-Json -Depth 8 -Compress }} catch {{ Write-Output $_.Exception.Message; exit 1 }}",
        url.replace('\'', "''")
    );
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("powershell.exe: {e}"))?;

    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let error = if error.is_empty() {
            "не удалось получить данные с GitHub".to_string()
        } else {
            error
        };
        return Err(error);
    }

    String::from_utf8(output.stdout).map_err(|e| format!("ответ GitHub не в UTF-8: {e}"))
}

/// Скачивает zip-архив релиза и распаковывает его в выбранную папку zapret.
pub fn download_and_extract(release: &ReleaseInfo, root: &Path) -> Result<String, String> {
    if !root.is_dir() {
        return Err(format!("папка {} недоступна", root.display()));
    }

    let temp_dir = std::env::temp_dir().join("ZapretGUI");
    std::fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;
    let archive: PathBuf = temp_dir.join(&release.zip_name);
    let _ = std::fs::remove_file(&archive);

    if !download_curl(&release.zip_url, &archive) {
        let _ = std::fs::remove_file(&archive);
        return Err("не удалось скачать архив с GitHub".into());
    }

    let size = std::fs::metadata(&archive).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        let _ = std::fs::remove_file(&archive);
        return Err("скачанный архив пустой".into());
    }

    let extracted = extract_zip(&archive, root);
    let _ = std::fs::remove_file(&archive);
    extracted?;

    Ok(format!(
        "Версия {} скачана и распакована ({:.1} МБ)",
        release.tag,
        size as f64 / (1024.0 * 1024.0)
    ))
}

fn extract_zip(archive: &Path, root: &Path) -> Result<(), String> {
    // tar.exe (bsdtar) есть в Windows 10 1803+ и умеет zip.
    let status = Command::new("tar.exe")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(root)
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    if matches!(status, Ok(status) if status.success()) {
        return Ok(());
    }

    // Запасной вариант — PowerShell Expand-Archive.
    let script = format!(
        "$ProgressPreference='SilentlyContinue'; try {{ Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force; exit 0 }} catch {{ Write-Output $_.Exception.Message; exit 1 }}",
        archive.display().to_string().replace('\'', "''"),
        root.display().to_string().replace('\'', "''")
    );
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("powershell.exe: {e}"))?;

    if output.status.success() {
        Ok(())
    } else {
        let error = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Err(if error.is_empty() {
            "не удалось распаковать архив".into()
        } else {
            format!("не удалось распаковать архив: {error}")
        })
    }
}

/// `true`, если среди установленных папок уже есть версия с этим тегом.
pub fn is_installed(installed: &[String], tag: &str) -> bool {
    let tag = tag.trim().trim_start_matches('v');
    installed
        .iter()
        .any(|name| normalized(name).eq_ignore_ascii_case(tag))
}

fn normalized(name: &str) -> &str {
    let mut name = name.trim();
    for prefix in ["zapret-discord-youtube-", "zapret-discord-", "zapret-"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            name = rest;
            break;
        }
    }
    name.trim_start_matches('v')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_release_json() {
        let text = r#"{
            "tag_name": "2.0.0",
            "name": "2.0.0",
            "assets": [
                {"name": "zapret-discord-youtube-2.0.0.rar", "browser_download_url": "https://example/rar", "size": 1},
                {"name": "zapret-discord-youtube-2.0.0.zip", "browser_download_url": "https://example/zip", "size": 123}
            ]
        }"#;

        let release = parse_release(text).unwrap();
        assert_eq!(release.tag, "2.0.0");
        assert_eq!(release.zip_name, "zapret-discord-youtube-2.0.0.zip");
        assert_eq!(release.zip_url, "https://example/zip");
        assert_eq!(release.zip_size, 123);
    }

    #[test]
    fn matches_installed_versions() {
        let installed = vec![
            "zapret-discord-youtube-1.10.3".to_string(),
            "zapret-2.0.0".to_string(),
        ];
        assert!(is_installed(&installed, "2.0.0"));
        assert!(is_installed(&installed, "v2.0.0"));
        assert!(is_installed(&installed, "1.10.3"));
        assert!(!is_installed(&installed, "2.1.0"));
    }
}
