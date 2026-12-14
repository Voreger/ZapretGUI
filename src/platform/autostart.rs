use std::os::windows::process::CommandExt;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TASK_NAME: &str = "ZapretGUI";

pub fn is_enabled() -> bool {
    Command::new("schtasks.exe")
        .args(["/Query", "/TN", TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn enable() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let command = format!("\"{}\" --minimized", exe.display());

    let output = Command::new("schtasks.exe")
        .args([
            "/Create", "/F", "/SC", "ONLOGON", "/TN", TASK_NAME, "/TR", &command, "/RL", "HIGHEST",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("schtasks: {e}"))?;

    if output.status.success() {
        Ok(())
    } else {
        Err(command_output(&output))
    }
}

pub fn disable() -> Result<(), String> {
    let output = Command::new("schtasks.exe")
        .args(["/Delete", "/F", "/TN", TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("schtasks: {e}"))?;

    if output.status.success() {
        Ok(())
    } else {
        Err(command_output(&output))
    }
}

fn command_output(output: &std::process::Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = format!("{}\n{}", stdout.trim(), stderr.trim())
        .trim()
        .to_string();
    if text.is_empty() {
        format!("код {:?}", output.status.code())
    } else {
        text
    }
}
