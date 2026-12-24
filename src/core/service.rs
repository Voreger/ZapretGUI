use crate::core::discovery::VersionInfo;
use crate::core::strategy;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default)]
pub struct ServiceStatus {
    pub installed: bool,
    pub running: bool,
    pub strategy: Option<String>,
    pub process_running: bool,
}

pub fn status() -> ServiceStatus {
    let (installed, query_out) = match run_tool("sc.exe", &["query", "zapret"]) {
        Ok(out) => (true, out),
        Err(out) => (false, out),
    };

    let mut result = ServiceStatus {
        installed,
        ..Default::default()
    };

    if installed {
        let upper = query_out.to_uppercase();
        result.running = upper.contains("RUNNING");
    }

    if installed {
        if let Ok(out) = run_tool(
            "reg.exe",
            &[
                "query",
                r"HKLM\System\CurrentControlSet\Services\zapret",
                "/v",
                "zapret-discord-youtube",
            ],
        ) {
            for line in out.lines() {
                if let Some((_, value)) = line.split_once("REG_SZ") {
                    let value = value.trim();
                    if !value.is_empty() {
                        result.strategy = Some(value.to_string());
                    }
                }
            }
        }
    }

    result.process_running = winws_running();
    result
}

/// Один вызов tasklist вместо нескольких: проверяет оба имени winws.
pub fn winws_running() -> bool {
    match run_tool("tasklist.exe", &["/NH"]) {
        Ok(out) => {
            let lower = out.to_lowercase();
            lower.contains("winws.exe") || lower.contains("winws2.exe")
        }
        Err(_) => false,
    }
}

pub fn process_exists(image: &str) -> bool {
    match run_tool(
        "tasklist.exe",
        &["/FI", &format!("IMAGENAME eq {image}"), "/NH"],
    ) {
        Ok(out) => out.to_lowercase().contains(&image.to_lowercase()),
        Err(_) => false,
    }
}

/// Завершает любые процессы winws (например, запущенные вручную батником).
pub fn kill_winws() -> Result<(), String> {
    for image in ["winws2.exe", "winws.exe"] {
        if process_exists(image) {
            run_tool("taskkill.exe", &["/IM", image, "/F"])?;
        }
    }
    Ok(())
}

fn stop_service_and_wait() {
    let _ = run_tool("sc.exe", &["stop", "zapret"]);
    for _ in 0..20 {
        match run_tool("sc.exe", &["query", "zapret"]) {
            Ok(out) if out.to_uppercase().contains("STOPPED") => break,
            Ok(_) => std::thread::sleep(std::time::Duration::from_millis(250)),
            Err(_) => break,
        }
    }
}

fn wait_service_deleted() {
    for _ in 0..25 {
        if run_tool("sc.exe", &["query", "zapret"]).is_err() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

pub fn install(version: &VersionInfo, strategy_name: &str) -> Result<String, String> {
    install_with_start(version, strategy_name, true)
}

/// Создаёт службу и при необходимости сразу запускает её.
pub fn install_with_start(
    version: &VersionInfo,
    strategy_name: &str,
    start: bool,
) -> Result<String, String> {
    let spec = strategy::build_launch_spec(version, strategy_name)?;
    ensure_tcp_timestamps();

    let mut log = Vec::new();

    // Останавливаем и удаляем предыдущую службу, если есть.
    stop_service_and_wait();
    let _ = run_tool("sc.exe", &["delete", "zapret"]);
    wait_service_deleted();

    let bin_path = format!("\"{}\" {}", spec.binary.display(), spec.args);
    let create = run_tool(
        "sc.exe",
        &[
            "create",
            "zapret",
            "binPath=",
            &bin_path,
            "DisplayName=",
            "zapret",
            "start=",
            "auto",
        ],
    )?;
    log.push(create);

    let _ = run_tool(
        "sc.exe",
        &["description", "zapret", "Zapret DPI bypass software"],
    );

    if start {
        log.push(run_tool("sc.exe", &["start", "zapret"])?);
    }

    let stem = std::path::Path::new(strategy_name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| strategy_name.to_string());

    log.push(run_tool(
        "reg.exe",
        &[
            "add",
            r"HKLM\System\CurrentControlSet\Services\zapret",
            "/v",
            "zapret-discord-youtube",
            "/t",
            "REG_SZ",
            "/d",
            &stem,
            "/f",
        ],
    )?);

    Ok(log.join("\n"))
}

pub fn start() -> Result<String, String> {
    run_tool("sc.exe", &["start", "zapret"])
}

pub fn stop() -> Result<String, String> {
    run_tool("sc.exe", &["stop", "zapret"])
}

/// Останавливает и удаляет службу `zapret`, не трогая процессы winws.
pub fn stop_and_delete_service() -> String {
    let mut log = Vec::new();

    stop_service_and_wait();
    if let Ok(out) = run_tool("sc.exe", &["delete", "zapret"]) {
        if !out.trim().is_empty() {
            log.push(out);
        }
    }
    wait_service_deleted();
    log.join("\n")
}

/// Путь к бинарнику, из которого установлена служба `zapret`.
pub fn installed_binary_path() -> Option<PathBuf> {
    let out = run_tool(
        "reg.exe",
        &[
            "query",
            r"HKLM\System\CurrentControlSet\Services\zapret",
            "/v",
            "ImagePath",
        ],
    )
    .ok()?;
    parse_installed_binary(&out)
}

fn parse_installed_binary(output: &str) -> Option<PathBuf> {
    for line in output.lines() {
        if !line.to_lowercase().contains("imagepath") {
            continue;
        }
        let type_pos = line.find("REG_")?;
        let rest = &line[type_pos..];
        let (_, value) = rest.split_once(|c: char| c.is_whitespace())?;
        let value = value.trim();
        let exe = if let Some(quoted) = value.strip_prefix('"') {
            quoted.split('"').next().unwrap_or("")
        } else {
            value.split_whitespace().next().unwrap_or("")
        };
        if !exe.is_empty() {
            return Some(PathBuf::from(exe));
        }
    }
    None
}

/// Сравнивает пути Windows без учёта регистра (включая `\\?\`-префикс).
pub fn path_is_within(path: &Path, dir: &Path) -> bool {
    fn normalize(path: &Path) -> String {
        let raw = path.to_string_lossy().replace('/', "\\");
        let raw = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        raw.trim_end_matches('\\').to_lowercase()
    }
    let child = normalize(path);
    let parent = normalize(dir);
    child == parent || child.starts_with(&format!("{parent}\\"))
}

fn process_image_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 || len == 0 {
            return None;
        }
        Some(PathBuf::from(String::from_utf16_lossy(
            &buf[..len as usize],
        )))
    }
}

/// Процессы (PID, имя), исполняемые из указанной папки.
pub fn processes_in_dir(dir: &Path) -> Vec<(u32, String)> {
    let mut result = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            return result;
        }

        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snapshot, &mut entry);
        while ok != 0 {
            let pid = entry.th32ProcessID;
            if pid != 0 {
                if let Some(path) = process_image_path(pid) {
                    if path_is_within(&path, dir) {
                        let len = entry
                            .szExeFile
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(entry.szExeFile.len());
                        let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                        result.push((pid, name));
                    }
                }
            }
            ok = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    result
}

/// Завершает процессы, запущенные из папки версии (winws, батники и т.п.).
pub fn terminate_processes_in_dir(dir: &Path) -> Vec<String> {
    let mut log = Vec::new();
    let processes = processes_in_dir(dir);
    if processes.is_empty() {
        return log;
    }

    for (pid, name) in &processes {
        let pid_arg = pid.to_string();
        match run_tool("taskkill.exe", &["/PID", &pid_arg, "/F"]) {
            Ok(_) => log.push(format!("Остановлен процесс {name} (PID {pid}).")),
            Err(err) => log.push(format!("Не удалось остановить {name} (PID {pid}): {err}")),
        }
    }

    // Ждём, пока процессы действительно завершатся и отпустят файлы.
    for _ in 0..30 {
        let remaining = processes_in_dir(dir);
        if !remaining
            .iter()
            .any(|(pid, _)| processes.iter().any(|(old, _)| old == pid))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    log
}

pub fn remove() -> Result<String, String> {
    let mut log = Vec::new();

    let service_log = stop_and_delete_service();
    if !service_log.trim().is_empty() {
        log.push(service_log);
    }

    for image in ["winws2.exe", "winws.exe"] {
        if process_exists(image) {
            if let Ok(out) = run_tool("taskkill.exe", &["/IM", image, "/F"]) {
                log.push(out);
            }
        }
    }

    for service in ["WinDivert", "WinDivert14"] {
        let _ = run_tool("sc.exe", &["stop", service]);
        let _ = run_tool("sc.exe", &["delete", service]);
    }
    log.push("Служба zapret удалена".into());
    Ok(log.join("\n"))
}

pub fn ensure_tcp_timestamps() {
    let _ = run_tool(
        "netsh.exe",
        &["interface", "tcp", "set", "global", "timestamps=enabled"],
    );
}

pub fn run_tool(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let combined = format!("{}\n{}", stdout.trim(), stderr.trim())
        .trim()
        .to_string();

    if output.status.success() {
        Ok(combined)
    } else {
        Err(if combined.is_empty() {
            format!("{program} завершился с кодом {:?}", output.status.code())
        } else {
            combined
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_service_image_path() {
        let out = "HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\zapret\r\n    ImagePath    REG_EXPAND_SZ    \"C:\\Zapret\\zapret-discord-youtube-2.0.0\\bin\\winws2.exe\" --wf-tcp=80\r\n";
        assert_eq!(
            parse_installed_binary(out).unwrap(),
            PathBuf::from(r"C:\Zapret\zapret-discord-youtube-2.0.0\bin\winws2.exe")
        );

        let out = "    ImagePath    REG_SZ    C:\\Zapret\\v1\\bin\\winws.exe --wf-tcp=80";
        assert_eq!(
            parse_installed_binary(out).unwrap(),
            PathBuf::from(r"C:\Zapret\v1\bin\winws.exe")
        );
    }

    #[test]
    fn checks_path_within_directory() {
        let dir = Path::new(r"C:\Zapret\zapret-discord-youtube-2.0.0");
        assert!(path_is_within(
            Path::new(r"c:\zapret\ZAPRET-DISCORD-YOUTUBE-2.0.0\bin\winws2.exe"),
            dir
        ));
        assert!(path_is_within(dir, dir));
        assert!(!path_is_within(
            Path::new(r"C:\Zapret\zapret-discord-youtube-2.0.0-alt\bin\winws2.exe"),
            dir
        ));
        assert!(!path_is_within(
            Path::new(r"C:\Zapret\zapret-discord-youtube-2.0.1\bin\winws2.exe"),
            dir
        ));
    }
}
