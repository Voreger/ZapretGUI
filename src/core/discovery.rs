use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct VersionInfo {
    pub name: String,
    pub path: PathBuf,
    pub binary: PathBuf,
    pub has_youtube_ws: bool,
}

impl VersionInfo {
    pub fn binary_name(&self) -> String {
        self.binary
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    pub fn label(&self) -> String {
        let short = self
            .name
            .strip_prefix("zapret-discord-youtube-")
            .unwrap_or(&self.name);
        format!("{} ({})", short, self.binary_name())
    }
}

/// Ищет папки версий zapret в выбранном корне: сам корень и подпапки
/// до глубины 3. Версией считается папка, где есть bin\winws.exe или bin\winws2.exe.
pub fn find_versions(root: &Path) -> Vec<VersionInfo> {
    let mut found = Vec::new();
    let mut queue: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];

    while let Some((dir, depth)) = queue.pop() {
        if let Some(info) = detect_version(&dir) {
            found.push(info);
            // внутрь версии не спускаемся
            continue;
        }
        if depth >= 3 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if matches!(
                name.as_str(),
                "bin" | "lists" | "lua" | "utils" | ".git" | "target"
            ) {
                continue;
            }
            queue.push((path, depth + 1));
        }
    }

    found.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    found
}

fn detect_version(dir: &Path) -> Option<VersionInfo> {
    let bin = dir.join("bin");
    let winws2 = bin.join("winws2.exe");
    let winws = bin.join("winws.exe");
    let (binary, is_v2) = if winws2.is_file() {
        (winws2, true)
    } else if winws.is_file() {
        (winws, false)
    } else {
        return None;
    };

    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| dir.display().to_string());

    Some(VersionInfo {
        name,
        path: dir.to_path_buf(),
        binary,
        has_youtube_ws: is_v2 && dir.join("lua").join("wssize-retry.lua").is_file(),
    })
}

/// Список стратегий: *.bat в корне версии, кроме служебных.
pub fn find_strategies(version: &VersionInfo) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(&version.path) else {
        return Vec::new();
    };

    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if !path.is_file() {
                return None;
            }
            if !path
                .extension()
                .map(|x| x.eq_ignore_ascii_case("bat"))
                .unwrap_or(false)
            {
                return None;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.to_lowercase().starts_with("service") {
                return None;
            }
            // Стратегия обязана содержать запуск winws.
            let text = std::fs::read(&path).ok()?;
            let text = String::from_utf8_lossy(&text).to_lowercase();
            if !text.contains("winws") {
                return None;
            }
            Some(name)
        })
        .collect();

    names.sort_by(|a, b| {
        let a_stem = a.trim_end_matches(".bat").trim_end_matches(".BAT");
        let b_stem = b.trim_end_matches(".bat").trim_end_matches(".BAT");
        natural_cmp(a_stem, b_stem)
    });
    names
}

/// Удаляет папку версии zapret. После остановки процессов может потребоваться
/// немного времени, пока Windows отпустит файлы, поэтому пробуем несколько раз.
pub fn remove_version(version: &VersionInfo) -> Result<(), String> {
    let path = &version.path;
    if !path.exists() {
        return Ok(());
    }
    if path.parent().is_none() {
        return Err(format!("отказ: {} — корень диска", path.display()));
    }

    let mut last_error = None;
    for attempt in 0..10 {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_error = Some(err);
                if attempt < 9 {
                    clear_readonly(path);
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
            }
        }
    }

    Err(match last_error {
        Some(err) => format!("не удалось удалить {}: {err}", path.display()),
        None => format!("не удалось удалить {}", path.display()),
    })
}

fn clear_readonly(path: &Path) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.is_dir() {
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries.flatten() {
                clear_readonly(&entry.path());
            }
        }
    } else {
        let mut permissions = meta.permissions();
        if permissions.readonly() {
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(path, permissions);
        }
    }
}

/// Натуральное сравнение: ALT2 идёт раньше ALT10.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();

    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(ac), Some(bc)) => {
                if ac.is_ascii_digit() && bc.is_ascii_digit() {
                    let mut an = String::new();
                    while let Some(c) = ai.peek().copied().filter(|c| c.is_ascii_digit()) {
                        an.push(c);
                        ai.next();
                    }
                    let mut bn = String::new();
                    while let Some(c) = bi.peek().copied().filter(|c| c.is_ascii_digit()) {
                        bn.push(c);
                        bi.next();
                    }
                    let av: u64 = an.parse().unwrap_or(0);
                    let bv: u64 = bn.parse().unwrap_or(0);
                    match av.cmp(&bv) {
                        std::cmp::Ordering::Equal => continue,
                        other => return other,
                    }
                } else {
                    let al = ac.to_lowercase().next().unwrap_or(ac);
                    let bl = bc.to_lowercase().next().unwrap_or(bc);
                    match al.cmp(&bl) {
                        std::cmp::Ordering::Equal => {
                            ai.next();
                            bi.next();
                        }
                        other => return other,
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_sort_numbers() {
        assert!(natural_cmp("general (ALT2).bat", "general (ALT10).bat").is_lt());
        assert!(natural_cmp("general", "general (ALT)").is_lt());
        assert!(natural_cmp("zapret-2.0.0", "zapret-10.0.0").is_lt());
        assert!(natural_cmp("ALT", "alt").is_eq());
    }

    #[test]
    fn detects_versions_at_any_depth() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);

        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("zapretgui-discovery-{}-{}", std::process::id(), id));
        let _ = std::fs::remove_dir_all(&root);

        let v1 = root.join("zapret-1.0");
        std::fs::create_dir_all(v1.join("bin")).unwrap();
        std::fs::write(v1.join("bin").join("winws.exe"), b"").unwrap();

        let v2 = root.join("nested").join("zapret-2.0");
        std::fs::create_dir_all(v2.join("bin")).unwrap();
        std::fs::create_dir_all(v2.join("lua")).unwrap();
        std::fs::write(v2.join("bin").join("winws2.exe"), b"").unwrap();
        std::fs::write(v2.join("lua").join("wssize-retry.lua"), b"").unwrap();

        let versions = find_versions(&root);
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].name, "zapret-1.0");
        assert_eq!(versions[1].name, "zapret-2.0");
        assert!(!versions[0].has_youtube_ws);
        assert!(versions[1].has_youtube_ws);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn removes_version_directory() {
        let dir =
            std::env::temp_dir().join(format!("zapretgui-discovery-remove-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let version_dir = dir.join("zapret-1.0");
        std::fs::create_dir_all(version_dir.join("bin")).unwrap();
        let binary = version_dir.join("bin").join("winws.exe");
        std::fs::write(&binary, b"").unwrap();
        let version = VersionInfo {
            name: "zapret-1.0".into(),
            path: version_dir.clone(),
            binary,
            has_youtube_ws: false,
        };

        remove_version(&version).unwrap();
        assert!(!version_dir.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_real_zapret_versions() {
        let root = Path::new(r"C:\Zapret");
        if !root.is_dir() {
            return;
        }
        let versions = find_versions(root);
        assert!(versions.len() >= 2, "{versions:?}");
        for version in versions {
            assert!(version.binary.is_file());
        }
    }
}
