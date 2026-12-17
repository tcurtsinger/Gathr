//! OS memory readings. Missing readings stay unknown rather than becoming zero.
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub backend: String,
    pub memory_total_bytes: Option<u64>,
    pub memory_available_bytes: Option<u64>,
    pub unified: bool,
}

#[derive(Serialize)]
pub struct Hardware {
    pub os: &'static str,
    pub architecture: &'static str,
    pub cpu_threads: Option<usize>,
    pub ram_total_bytes: Option<u64>,
    pub ram_available_bytes: Option<u64>,
    pub gpus: Vec<Device>,
    pub unified_memory: bool,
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
        gpus: nvidia(),
        unified_memory: cfg!(all(target_os = "macos", target_arch = "aarch64")),
    }
}
pub fn detect_for(data: &crate::data::DataDir) -> Hardware {
    let mut hardware = detect();
    let binary = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let runtime = std::env::var_os("GATHR_LLAMA_SERVER_PATH")
        .map(PathBuf::from)
        .or_else(|| {
            crate::claude::copies::Copies::for_engine(data, "llama", PathBuf::from(binary))
                .program()
        });
    if let Some(runtime) = runtime {
        for device in devices(&runtime) {
            if let Some(old) = hardware.gpus.iter_mut().find(|old| old.id == device.id) {
                *old = device;
            } else {
                hardware.gpus.push(device);
            }
        }
    }
    hardware
}

fn output(program: &Path, args: &[&str]) -> Option<String> {
    let env = crate::platform::env::fresh(std::env::vars_os().collect()).vars;
    let ran = crate::run::blocking(
        program,
        args,
        &std::env::temp_dir(),
        &env,
        Duration::from_secs(10),
    )
    .ok()?;
    (ran.code == Some(0)).then(|| format!("{}\n{}", ran.out, ran.err))
}

fn nvidia() -> Vec<Device> {
    let program = if cfg!(windows) {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
            .join("System32/nvidia-smi.exe")
    } else {
        PathBuf::from("/usr/bin/nvidia-smi")
    };
    let Some(text) = output(
        &program,
        &[
            "--query-gpu=index,name,memory.total,memory.free",
            "--format=csv,noheader,nounits",
        ],
    ) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let (index, rest) = line.split_once(',')?;
            let (rest, free) = rest.rsplit_once(',')?;
            let (name, total) = rest.rsplit_once(',')?;
            let mib = |value: &str| value.trim().parse::<u64>().ok()?.checked_mul(1024 * 1024);
            Some(Device {
                id: format!("CUDA{}", index.trim()),
                name: name.trim().into(),
                backend: "cuda".into(),
                memory_total_bytes: mib(total),
                memory_available_bytes: mib(free),
                unified: false,
            })
        })
        .collect()
}

/// The chosen binary's backend list prevents a CPU-only runtime counting unavailable VRAM.
pub fn devices(runtime: &Path) -> Vec<Device> {
    let Some(text) = output(runtime, &["--list-devices"]) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let (id, details) = line.trim().split_once(": ")?;
            if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            let (name, memory) = details.rsplit_once(" (")?;
            let (total, free) = memory.trim_end_matches(')').split_once(" MiB, ")?;
            let mib = |value: &str| value.trim().parse::<u64>().ok()?.checked_mul(1024 * 1024);
            Some(Device {
                id: id.into(),
                name: name.into(),
                backend: id
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect::<String>()
                    .to_lowercase(),
                memory_total_bytes: mib(total),
                memory_available_bytes: mib(free.trim_end_matches(" MiB free")),
                unified: cfg!(all(target_os = "macos", target_arch = "aarch64")),
            })
        })
        .collect()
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

#[cfg(target_os = "macos")]
fn memory() -> (Option<u64>, Option<u64>) {
    let total = output(Path::new("/usr/sbin/sysctl"), &["-n", "hw.memsize"])
        .and_then(|s| s.trim().parse::<u64>().ok());
    let available = output(Path::new("/usr/bin/vm_stat"), &[]).and_then(|text| {
        let page_size = text
            .lines()
            .next()?
            .split("page size of ")
            .nth(1)?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?;
        let free = text
            .lines()
            .find_map(|line| line.strip_prefix("Pages free:"))?
            .trim()
            .trim_end_matches('.')
            .parse::<u64>()
            .ok()?;
        free.checked_mul(page_size)
    });
    (total, available)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn memory() -> (Option<u64>, Option<u64>) {
    (None, None)
}
