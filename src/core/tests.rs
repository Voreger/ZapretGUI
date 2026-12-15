use crate::core::discovery::VersionInfo;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Итог последнего сохранённого отчёта официального скрипта тестов.
#[derive(Debug, Clone, Default)]
pub struct TestSummary {
    pub file: PathBuf,
    /// Рейтинг 0..5 по имени файла стратегии (`general.bat`).
    pub ratings: HashMap<String, f32>,
    pub best: Option<String>,
}

impl TestSummary {
    pub fn rating(&self, strategy: &str) -> Option<f32> {
        self.ratings.get(strategy).copied()
    }

    pub fn file_name(&self) -> String {
        self.file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    }
}

/// Папка с отчётами официального скрипта: `<версия>\utils\test results`.
pub fn results_dir(version: &VersionInfo) -> PathBuf {
    version.path.join("utils").join("test results")
}

/// Самый свежий отчёт по времени изменения файла.
pub fn latest_report(version: &VersionInfo) -> Option<PathBuf> {
    let dir = results_dir(version);
    let entries = std::fs::read_dir(dir).ok()?;

    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .map(|name| {
                        let name = name.to_string_lossy().to_lowercase();
                        name.starts_with("test_results_") && name.ends_with(".txt")
                    })
                    .unwrap_or(false)
        })
        .max_by_key(|path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        })
}

/// Читает самый свежий отчёт версии. Если отчётов нет — `None`.
pub fn load_latest(version: &VersionInfo) -> Option<TestSummary> {
    let path = latest_report(version)?;
    parse_report(&path).ok()
}

/// Разбирает отчёт и считает рейтинги из блока `=== ANALYTICS ===`.
///
/// Стандартные тесты: `HTTP OK / ERR / UNSUP / Ping OK / Fail`.
/// DPI-тесты: `OK / FAIL / UNSUP / BLOCKED`.
/// Рейтинг = 5 × (успешные проверки) / (все проверки).
pub fn parse_report(path: &Path) -> Result<TestSummary, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("не удалось прочитать {}: {e}", path.display()))?;

    let mut ratings = HashMap::new();
    let mut best = None;
    let mut in_analytics = false;

    for line in text.lines() {
        let trimmed = line.trim();

        if trimmed == "=== ANALYTICS ===" {
            in_analytics = true;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Best strategy:") {
            let name = rest.trim();
            if !name.is_empty() {
                best = Some(name.to_string());
            }
            in_analytics = false;
            continue;
        }
        if !in_analytics || trimmed.is_empty() {
            continue;
        }

        if let Some((strategy, rating)) = parse_analytics_line(trimmed) {
            ratings.insert(strategy, rating);
        }
    }

    if ratings.is_empty() {
        return Err("в отчёте не найден блок аналитики".into());
    }

    Ok(TestSummary {
        file: path.to_path_buf(),
        ratings,
        best,
    })
}

fn parse_analytics_line(line: &str) -> Option<(String, f32)> {
    // Имя стратегии отделено от метрик строкой " : ".
    let (strategy, metrics) = line.split_once(" : ")?;
    let strategy = strategy.trim();
    if strategy.is_empty() {
        return None;
    }

    let standard = metrics.contains("HTTP OK");
    let mut numbers = Vec::new();
    for part in metrics.split(',') {
        let value = part.rsplit(':').next()?.trim();
        numbers.push(value.parse::<f32>().ok()?);
    }
    if numbers.len() < 4 {
        return None;
    }

    let (success, total) = if standard {
        // HTTP OK, ERR, UNSUP, Ping OK, Fail.
        if numbers.len() < 5 {
            return None;
        }
        let ok = numbers[0];
        let err = numbers[1];
        let unsup = numbers[2];
        let ping_ok = numbers[3];
        let ping_fail = numbers[4];
        (ok + ping_ok, ok + err + unsup + ping_ok + ping_fail)
    } else {
        // OK, FAIL, UNSUP, BLOCKED.
        let ok = numbers[0];
        let fail = numbers[1];
        let unsup = numbers[2];
        let blocked = numbers[3];
        (ok, ok + fail + unsup + blocked)
    };

    if total <= 0.0 {
        return None;
    }

    let rating = (5.0 * success / total * 10.0).round() / 10.0;
    Some((strategy.to_string(), rating.clamp(0.0, 5.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "zapretgui-tests-{}-{}-{}",
            std::process::id(),
            tag,
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_standard_analytics() {
        let dir = temp_dir("standard");
        let path = dir.join("test_results_2026-01-01_10-00-00.txt");
        std::fs::write(
            &path,
            "=== ANALYTICS ===\r\n\
             general.bat                    : HTTP OK:  12, ERR:   0, UNSUP:   1, Ping OK:   4, Fail:   0\r\n\
             general (ALT).bat              : HTTP OK:   0, ERR:   5, UNSUP:   0, Ping OK:   1, Fail:   3\r\n\
             Best strategy: general.bat\r\n",
        )
        .unwrap();

        let summary = parse_report(&path).unwrap();
        assert_eq!(summary.best.as_deref(), Some("general.bat"));
        assert!((summary.rating("general.bat").unwrap() - 4.7).abs() < 0.01);
        assert!((summary.rating("general (ALT).bat").unwrap() - 0.6).abs() < 0.01);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_dpi_analytics() {
        let dir = temp_dir("dpi");
        let path = dir.join("test_results_2026-01-01_10-00-00.txt");
        std::fs::write(
            &path,
            "=== ANALYTICS ===\n\
             general.bat : OK:   3, FAIL:   1, UNSUP:   1, BLOCKED:   0\n\
             Best strategy: general.bat\n",
        )
        .unwrap();

        let summary = parse_report(&path).unwrap();
        assert!((summary.rating("general.bat").unwrap() - 3.0).abs() < 0.01);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ignores_report_without_analytics() {
        let dir = temp_dir("empty");
        let path = dir.join("test_results_2026-01-01_10-00-00.txt");
        std::fs::write(&path, "Config: general.bat\n").unwrap();
        assert!(parse_report(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
