use crate::core::discovery::VersionInfo;
use crate::core::strategy;
use std::os::windows::process::CommandExt;
use std::process::Command;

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
        Ok(out) => out.to_lowercase().contains(image),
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

pub fn remove() -> Result<String, String> {
    let mut log = Vec::new();

    stop_service_and_wait();
    if let Ok(out) = run_tool("sc.exe", &["delete", "zapret"]) {
        log.push(out);
    }
    wait_service_deleted();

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
