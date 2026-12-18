use anyhow::{bail, Result};
use std::process::Command;

pub fn opencode_processes() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(o) = Command::new("tasklist").args(["/FO", "CSV", "/NH"]).output() {
        let text = String::from_utf8_lossy(&o.stdout);
        for line in text.lines() {
            let lower = line.to_lowercase();
            if lower.contains("opencode")
                && !lower.contains("opencode-migrator")
                && !lower.contains("opencode_migrator")
            {
                out.push(line.trim().to_string());
            }
        }
    }
    out
}

pub fn is_running() -> bool {
    !opencode_processes().is_empty()
}

pub fn stop_service() -> Result<()> {
    match Command::new("opencode").args(["service", "stop"]).output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => bail!(
            "opencode service stop 失败: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => bail!("无法执行 opencode CLI: {e}"),
    }
}

pub fn start_service() -> Result<()> {
    match Command::new("opencode").args(["service", "start"]).output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => bail!(
            "opencode service start 失败: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => bail!("无法执行 opencode CLI: {e}"),
    }
}

pub fn version() -> Option<String> {
    let out = Command::new("opencode").arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub fn restart_elevated() -> Result<()> {
    let exe = std::env::current_exe()?;
    let escaped = exe.display().to_string().replace('\'', "''");
    let script = format!("Start-Process -FilePath '{escaped}' -Verb RunAs");
    Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .spawn()?;
    Ok(())
}
