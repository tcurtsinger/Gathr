//! Saved local resource controls and reconciliation of independent app pause reasons.
use crate::{Error, pauses};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub local_pause_apps: Vec<String>,
    pub local_idle_seconds: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            local_pause_apps: Vec::new(),
            local_idle_seconds: 300,
        }
    }
}
pub fn read(conn: &Connection) -> Result<Settings, Error> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key='local_running'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    value
        .map(|text| serde_json::from_str(&text).map_err(|e| Error::Other(e.to_string())))
        .transpose()
        .map(|s| s.unwrap_or_default())
}
pub fn save(conn: &Connection, apps: Option<Vec<String>>, idle: Option<u32>) -> Result<(), Error> {
    let mut settings = read(conn)?;
    if let Some(apps) = apps {
        let mut seen = HashSet::new();
        settings.local_pause_apps = apps
            .into_iter()
            .map(|p| {
                p.trim()
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or_default()
                    .to_string()
            })
            .map(|p| {
                if p.is_empty() || p.chars().any(char::is_control) {
                    Err(Error::Refused("Program name is empty or invalid".into()))
                } else {
                    Ok(p)
                }
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|p| seen.insert(program_key(p)))
            .collect();
    }
    if let Some(idle) = idle {
        settings.local_idle_seconds = idle;
    }
    conn.execute("INSERT INTO settings(key,value) VALUES('local_running',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [serde_json::to_string(&settings).expect("local settings JSON")])?;
    Ok(())
}
fn program_key(program: &str) -> String {
    let name = program
        .trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default();
    if cfg!(windows) {
        let lower = name.to_lowercase();
        lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
    } else {
        name.to_string()
    }
}

pub struct Applied {
    pub changed: bool,
    pub started: Vec<String>,
}
pub fn reconcile(
    conn: &mut Connection,
    settings: &Settings,
    processes: &[String],
    trace: &str,
) -> Result<Applied, Error> {
    let running: HashSet<_> = processes.iter().map(|p| program_key(p)).collect();
    let wanted: HashSet<_> = settings
        .local_pause_apps
        .iter()
        .filter(|app| running.contains(&program_key(app)))
        .map(|app| format!("app:{app}"))
        .collect();
    let tx = conn.transaction()?;
    let existing = pauses::list(&tx)?;
    let mut applied = Applied {
        changed: false,
        started: Vec::new(),
    };
    for pause in existing.iter().filter(|p| {
        p.scope == "local" && p.target.starts_with("app:") && !wanted.contains(&p.target)
    }) {
        pauses::resume(&tx, "local", &pause.target, trace)?;
        applied.changed = true;
    }
    for reason in wanted {
        if !existing
            .iter()
            .any(|p| p.scope == "local" && p.target == reason && p.stopped)
        {
            pauses::pause(&tx, "local", &reason, true, trace)?;
            applied.started.push(reason);
            applied.changed = true;
        }
    }
    tx.commit()?;
    Ok(applied)
}

/// Reads executable names only. Failure is distinct from an empty list, so it cannot clear a pause.
pub async fn processes() -> Result<Vec<String>, Error> {
    #[cfg(target_os = "linux")]
    {
        return Ok(std::fs::read_dir("/proc")?
            .filter_map(Result::ok)
            .filter_map(|entry| std::fs::read_link(entry.path().join("exe")).ok())
            .filter_map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().to_string())
            })
            .collect());
    }
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(windows_processes)
            .await
            .map_err(|e| Error::Other(e.to_string()))?
    }
    #[cfg(target_os = "macos")]
    {
        use std::{path::Path, time::Duration};
        let env = std::env::vars_os().collect();
        let read = crate::run::run(
            Path::new("/bin/ps"),
            &["-axww", "-o", "comm="],
            Path::new("."),
            &env,
            Duration::from_secs(5),
        )
        .await
        .map_err(Error::Other)?;
        if read.code != Some(0) {
            return Err(Error::Other(format!(
                "Process list failed: {}",
                read.reason()
            )));
        }
        Ok(read
            .out
            .lines()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .collect())
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn windows_processes() -> Result<Vec<String>, Error> {
    use windows::Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };
    // SAFETY: the snapshot is owned here, each entry is initialized with the required
    // size, and its writable storage lives across each call. Close exactly once.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
            .map_err(|e| Error::Other(e.to_string()))?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut result = Process32FirstW(snapshot, &mut entry);
        let mut names = Vec::new();
        while result.is_ok() {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            names.push(String::from_utf16_lossy(&entry.szExeFile[..end]));
            result = Process32NextW(snapshot, &mut entry);
        }
        let closed = CloseHandle(snapshot);
        if let Err(error) = result
            && error.code() != ERROR_NO_MORE_FILES.to_hresult()
        {
            return Err(Error::Other(error.to_string()));
        }
        closed.map_err(|e| Error::Other(e.to_string()))?;
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn app_reasons_clear_independently_and_never_clear_manual_pause() {
        let folder = std::env::temp_dir().join(format!("local-running-{}", crate::ids::span_id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut conn = crate::db::open(&folder.join("gathr.db")).unwrap();
        save(
            &conn,
            Some(vec!["first.exe".into(), "second.exe".into()]),
            Some(0),
        )
        .unwrap();
        let settings = read(&conn).unwrap();
        assert_eq!(settings.local_idle_seconds, 0);
        pauses::pause(&conn, "local", "manual", false, "test").unwrap();
        assert_eq!(
            reconcile(&mut conn, &settings, &settings.local_pause_apps, "test")
                .unwrap()
                .started
                .len(),
            2
        );
        reconcile(&mut conn, &settings, &["second.exe".into()], "test").unwrap();
        let held = pauses::list(&conn).unwrap();
        assert!(held.iter().any(|p| p.target == "manual"));
        assert!(
            held.iter()
                .any(|p| p.target == "app:second.exe" && p.stopped)
        );
        assert!(!held.iter().any(|p| p.target == "app:first.exe"));
        reconcile(&mut conn, &settings, &[], "test").unwrap();
        assert_eq!(pauses::list(&conn).unwrap().len(), 1);
        drop(conn);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
