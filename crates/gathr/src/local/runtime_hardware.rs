//! OS memory readings. Missing readings stay unknown rather than becoming zero.
use serde::Serialize;

#[derive(Serialize)]
pub struct Hardware {
    pub os: &'static str,
    pub architecture: &'static str,
    pub cpu_threads: Option<usize>,
    pub ram_total_bytes: Option<u64>,
    pub ram_available_bytes: Option<u64>,
}

/// Runs short OS probes; call from a blocking thread, as with engine discovery.
pub fn detect() -> Hardware {
    let (ram_total_bytes, ram_available_bytes) = memory();
    Hardware {
        os: std::env::consts::OS,
        architecture: std::env::consts::ARCH,
        cpu_threads: std::thread::available_parallelism().ok().map(usize::from),
        ram_total_bytes,
        ram_available_bytes,
    }
}

#[cfg(windows)]
fn memory() -> (Option<u64>, Option<u64>) {
    use std::{path::PathBuf, time::Duration};
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let shell = PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = concat!(
        "Get-CimInstance Win32_OperatingSystem -ErrorAction Stop | Select-Object ",
        "@{n='total';e={[uint64]$_.TotalVisibleMemorySize*1024}},",
        "@{n='available';e={[uint64]$_.FreePhysicalMemory*1024}} | ConvertTo-Json -Compress",
    );
    let env = crate::platform::env::fresh(std::env::vars_os().collect()).vars;
    let result = crate::run::blocking(
        &shell,
        &["-NoProfile", "-NonInteractive", "-Command", script],
        &std::env::temp_dir(),
        &env,
        Duration::from_secs(10),
    );
    let Ok(result) = result else {
        return (None, None);
    };
    if result.code != Some(0) {
        return (None, None);
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&result.out) else {
        return (None, None);
    };
    (value["total"].as_u64(), value["available"].as_u64())
}

#[cfg(target_os = "linux")]
fn memory() -> (Option<u64>, Option<u64>) {
    let Ok(info) = std::fs::read_to_string("/proc/meminfo") else {
        return (None, None);
    };
    let field = |key: &str| {
        info.lines().find_map(|line| {
            let value = line
                .strip_prefix(key)?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()?;
            value.checked_mul(1024)
        })
    };
    (field("MemTotal:"), field("MemAvailable:"))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn memory() -> (Option<u64>, Option<u64>) {
    (None, None)
}
