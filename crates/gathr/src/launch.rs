//! How the window and `gathr open` reach the service (0004): the one already running on the data
//! folder, else a `gathrd` they start, which outlives them.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::app::Copies;
use crate::crash_log::CrashLog;
use crate::data::{DataDir, ServiceInfo};
use crate::{Error, http, platform};

/// The service, and whether this call started it.
pub struct Found {
    pub info: ServiceInfo,
    pub started: bool,
}

/// How long a started `gathrd` has to write `service.json`: a first start after an update may
/// migrate a large database.
const START_WAIT: Duration = Duration::from_secs(60);

/// Where a service started here gets its environment from.
#[derive(Clone, Copy)]
enum Env {
    /// The caller's, without dev variables: the window's and `gathr open`'s.
    Clean,
    /// The caller's as it is: a service handing over to its update runs as it ran.
    Kept,
}

/// The service on `data`, else the copy of `gathrd` its folder names, started (`installed` is
/// copied in first when the folder has none, or an older one: 0032).
pub fn find_or_start(data: &DataDir, installed: &Path) -> Result<Found, Error> {
    std::fs::create_dir_all(data.path())?;
    // Before finding a running service too: a window that updated itself, or moved, comes back to
    // the service it left running.
    Copies::new(data).note_installed(installed)?;
    match take_or_find(data)? {
        Holder::Free(lock) => drop(lock),
        Holder::Service(info) => {
            return Ok(Found {
                info,
                started: false,
            });
        }
    }
    Copies::new(data).adopt(installed).map_err(|e| {
        let into = Copies::new(data).root().display().to_string();
        Error::Other(format!(
            "copying {} into {into} failed: {e}",
            installed.display()
        ))
    })?;
    start_current(data, Env::Clean)
}

/// After an update, a stopped service starts the copy now current, which goes back to the one
/// before if it fails to start. Every start first goes back from a copy that died on trial.
pub fn hand_over(data: &DataDir) -> Result<Found, Error> {
    start_current(data, Env::Kept)
}

fn start_current(data: &DataDir, env: Env) -> Result<Found, Error> {
    let copies = Copies::new(data);
    let died = locked(data, || {
        if copies.died_on_trial() {
            copies.roll_back("exited on trial")
        } else {
            Ok(None)
        }
    })?;
    match died {
        Locked::Running(found) => return Ok(found),
        Locked::Done(Some(previous)) => return start(data, &previous, env),
        Locked::Done(None) => {}
    }
    let Some(program) = copies.program() else {
        let why = format!("{} names no copy of gathrd", copies.root().display());
        return Err(Error::Other(why));
    };
    let failed = match start(data, &program, env) {
        Ok(found) => return Ok(found),
        Err(e) => e,
    };
    match locked(data, || copies.roll_back(&failed.to_string()))? {
        Locked::Running(found) => Ok(found),
        Locked::Done(Some(previous)) => start(data, &previous, env),
        Locked::Done(None) => Err(failed),
    }
}

enum Locked<T> {
    Done(T),
    Running(Found),
}

/// Runs `change` holding the folder's lock, so a service another start just began (on trial and
/// running) is never taken for one that died; while one holds the lock, it's the one found.
fn locked<T>(data: &DataDir, change: impl FnOnce() -> io::Result<T>) -> Result<Locked<T>, Error> {
    let lock = match take_or_find(data)? {
        Holder::Free(lock) => lock,
        Holder::Service(info) => {
            return Ok(Locked::Running(Found {
                info,
                started: false,
            }));
        }
    };
    let done = change()?;
    drop(lock);
    Ok(Locked::Done(done))
}

fn start(data: &DataDir, gathrd: &Path, env: Env) -> Result<Found, Error> {
    let mut command = Command::new(gathrd);
    command.arg("--data").arg(data.path());
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Dev variables never reach a service started here, so an agent's shell can't point the
    // person's own Gathr at the replay engine (as SerenityOS's server-env.mjs strips its own).
    for (name, _) in std::env::vars_os() {
        let dev = name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GATHR_");
        if dev && matches!(env, Env::Clean) {
            command.env_remove(name);
        }
    }
    platform::no_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| Error::Other(format!("starting {} failed: {e}", gathrd.display())))?;
    let pid = child.id();
    let deadline = Instant::now() + START_WAIT;
    loop {
        if let Ok(info) = ServiceInfo::read(data)
            && info.pid == pid
        {
            // Reaped when it exits, so it never lingers as a zombie under a long-lived window.
            std::thread::spawn(move || child.wait());
            return Ok(Found {
                info,
                started: true,
            });
        }
        if let Some(status) = child.try_wait()? {
            // Another start may have taken the folder first: then its service answers.
            if let Ok(Holder::Service(info)) = take_or_find(data) {
                return Ok(Found {
                    info,
                    started: false,
                });
            }
            let lines = gathrd_lines(&CrashLog::new(data.crash_log()));
            return Err(Error::Other(format!(
                "gathrd exited ({status}){ITS_LOG}{lines}"
            )));
        }
        if Instant::now() > deadline {
            // Before `service.json` it has started no engine, so ending it loses nothing.
            let _ = child.kill();
            let _ = child.wait();
            // No pid: the window writes a failure down once while it repeats, and a pid differs on every try.
            return Err(Error::Other(format!(
                "gathrd didn't start within {} s",
                START_WAIT.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How the window's line in the crash log about a start that failed begins.
pub const RESTART_FAILED: &str = "the window starting gathrd again failed";

/// Between why a start failed and gathrd's last lines, in its error.
const ITS_LOG: &str = "; its log: ";

/// gathrd's last lines in the crash log. Never the window's, whose line carries the error before:
/// each try would carry all the ones before it, and the log would grow faster with every try.
fn gathrd_lines(log: &CrashLog) -> String {
    let mut own: Vec<String> = log
        .last_lines(usize::MAX)
        .into_iter()
        .filter(|l| !l.contains(RESTART_FAILED))
        .collect();
    own.drain(..own.len().saturating_sub(3));
    own.join("; ")
}

/// Why a start failed, without gathrd's lines, whose times and pid differ on every try.
pub fn reason(failed: &str) -> &str {
    failed
        .split_once(ITS_LOG)
        .map_or(failed, |(reason, _)| reason)
}

/// The data folder's lock, or the service holding it.
pub enum Holder {
    Free(std::fs::File),
    Service(ServiceInfo),
}

/// The folder's lock, else the service holding it once it answers `/health`. A lock held with no
/// service behind it is waited for, never taken for one: on macOS, a process another thread is
/// starting keeps a copy of the lock file open until its program runs (CI saw it, 2026-11-11).
pub fn take_or_find(data: &DataDir) -> Result<Holder, Error> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match data.take_lock() {
            Ok(lock) => return Ok(Holder::Free(lock)),
            Err(Error::AlreadyRunning) => {}
            Err(e) => return Err(e),
        }
        if let Ok(info) = ServiceInfo::read(data)
            && http::call(info.port, &info.token, "GET", "/health").is_ok_and(|r| r.status == 200)
        {
            return Ok(Holder::Service(info));
        }
        if Instant::now() > deadline {
            return Err(Error::Other(not_answering(data)));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Why the service holding the folder doesn't answer: stopped part way through an update, or not.
fn not_answering(data: &DataDir) -> String {
    let stuck = ServiceInfo::read(data)
        .ok()
        .and_then(|info| Copies::new(data).hand_over_by(info.pid));
    match stuck {
        Some(h) => format!(
            "Gathr {} stopped to update to {} but hasn't exited: process {} is stuck {} since {}. \
             End that process, then open Gathr again.",
            h.from,
            h.to,
            h.pid,
            h.step,
            crate::ids::utc(h.since_us)
        ),
        None => "the service holds the data folder but didn't answer within 15 s".into(),
    }
}

/// A link that signs a browser or the window in once (`/?once=<code>`).
pub fn one_time_link(info: &ServiceInfo) -> Result<String, Error> {
    let answer = http::call(info.port, &info.token, "POST", "/api/once")?;
    match answer.json()["code"].as_str() {
        Some(code) => Ok(format!("http://127.0.0.1:{}/?once={code}", info.port)),
        None => Err(Error::Other(format!(
            "The service returned no sign-in code ({}): {}",
            answer.status, answer.body
        ))),
    }
}

/// `gathrd`, or another of Gathr's programs, in the folder this program runs from.
pub fn beside_me(program: &str) -> Result<std::path::PathBuf, Error> {
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    Ok(std::env::current_exe()?.with_file_name(name))
}

/// The command line `gathr` an AI app outside Gathr runs to connect (`gathr connect`): the one installed beside the
/// window's `gathrd`, which stays where it is while the service runs from its copy, else the one beside this program
/// (a dev service's). None when neither is there.
pub fn command_line(data: &DataDir) -> Option<PathBuf> {
    let name = format!("gathr{}", std::env::consts::EXE_SUFFIX);
    let installed = Copies::new(data)
        .installed()
        .map(|p| p.with_file_name(&name));
    let beside = beside_me("gathr").ok();
    installed.into_iter().chain(beside).find(|p| p.is_file())
}

/// The key for a data folder other than the person's own (`None` for theirs): the window's
/// one-instance key, and the name of its entry at login, so a test folder never stands in for
/// theirs. Every caller runs the same build, so the hasher's output matches between them.
pub fn folder_key(data: &Path, default: &Path) -> Option<String> {
    let data = identity(data);
    if identity(default) == data {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    Some(format!(".data-{:016x}", hasher.finish()))
}

/// The Mac's webview store for a data folder: WKWebView takes a store's identifier, not a folder.
/// SHA-256 rather than `folder_key`'s hasher, whose output may change with Rust: a store whose
/// identifier changed with an update would be left behind, outside the folder. Marked as a UUID of
/// RFC 9562's version 8, made by the application.
pub fn webview_store(data: &Path) -> [u8; 16] {
    let hash = Sha256::digest(identity(data).as_bytes());
    let mut id = [0; 16];
    id.copy_from_slice(&hash[..16]);
    id[6] = (id[6] & 0x0f) | 0x80;
    id[8] = (id[8] & 0x3f) | 0x80;
    id
}

/// A folder as the file system knows it: links and `..` resolved, and case ignored, as Windows'
/// and macOS's file systems do by default. A folder that doesn't exist yet is only made absolute,
/// so the caller creates it first.
fn identity(path: &Path) -> String {
    let path = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf());
    let path: PathBuf = path.components().collect();
    path.to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::folder_key;
    use std::path::{Path, PathBuf};

    #[test]
    fn each_data_folder_gets_its_own_window_and_the_persons_own_keeps_the_plain_one() {
        let own = Path::new("/home/someone/Gathr");
        let a = folder_key(Path::new("/work/data/a"), own);
        assert_eq!(folder_key(own, own), None, "the person's own folder");
        assert!(a.is_some(), "a test folder has a key");
        assert_ne!(a, folder_key(Path::new("/work/data/b"), own), "two folders");
        assert_eq!(
            a,
            folder_key(Path::new("/work/data/a/"), own),
            "the same folder, spelt with a /"
        );
    }

    // Windows' and macOS's file systems ignore case by default, so `X:\CODE` is `X:\code`.
    #[test]
    fn one_folder_spelt_another_way_gets_the_same_window() {
        let root = std::env::temp_dir().join(format!("gathr-key-{}", std::process::id()));
        let folder = root.join("Data");
        std::fs::create_dir_all(&folder).unwrap();
        let own = Path::new("/home/someone/Gathr");
        let key = folder_key(&folder, own);
        let upper = PathBuf::from(folder.to_string_lossy().to_uppercase());
        let dotted = root.join("Data").join("..").join("Data");
        let (by_upper, by_dots) = (folder_key(&upper, own), folder_key(&dotted, own));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            key,
            by_upper,
            "{} and {}",
            folder.display(),
            upper.display()
        );
        assert_eq!(
            key,
            by_dots,
            "{} and {}",
            folder.display(),
            dotted.display()
        );
    }

    /// The Mac's webview store for a test folder: one per folder, and the same after an update, so
    /// an update never strands the folder's old store.
    #[test]
    fn each_data_folder_keeps_one_webview_store_across_builds() {
        let hex = |id: [u8; 16]| id.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let (folder, known) = match cfg!(windows) {
            true => (r"C:\Gathr-None\Data-A", "3f5cf840e1c48dadb3a96ee05824d3f2"),
            false => ("/Gathr-None/Data-A", "efe65a670cf885bca71349e5ab0afe0f"),
        };
        let a = super::webview_store(Path::new(folder));
        assert_eq!(hex(a), known, "{folder}'s store changed with the build");
        let b = super::webview_store(&Path::new(folder).with_file_name("Data-B"));
        assert_ne!(a, b, "two folders share a store");
    }

    /// A start that keeps failing: its error carries gathrd's last lines, never the window's line
    /// about the try before, so no line holds the ones before it.
    #[test]
    fn a_start_that_keeps_failing_never_carries_the_window_line_before_it() {
        use super::{ITS_LOG, RESTART_FAILED, gathrd_lines, reason};
        use crate::crash_log::CrashLog;
        let root = std::env::temp_dir().join(format!("gathr-retries-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let log = CrashLog::new(root.join("crash.log"));
        let mut errors = Vec::new();
        for i in 0..200 {
            log.append(&format!("gathrd 0.1.0 pid {i} on a made-up folder"));
            log.append("start failed: the database didn't open: made up");
            let error = format!(
                "gathrd exited (exit code: 1){ITS_LOG}{}",
                gathrd_lines(&log)
            );
            // On every try and with the whole error, as the window doesn't, to be sure.
            log.append(&format!("{RESTART_FAILED} after 5 ms: {error}"));
            errors.push(error);
        }
        let lines = log.last_lines(usize::MAX);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(lines.len(), 600);
        for line in &lines {
            assert!(line.matches(RESTART_FAILED).count() <= 1, "{line}");
            assert!(line.len() < 500, "{line}");
        }
        assert!(
            errors
                .iter()
                .all(|e| reason(e) == "gathrd exited (exit code: 1)")
        );
        assert!(
            errors[199].contains("pid 199 on") && !errors[199].contains("pid 198 on"),
            "{}",
            errors[199]
        );
    }

    /// The window names a service stuck in its hand-over, and only the one holding the folder.
    #[test]
    fn a_service_stuck_mid_update_is_named_as_one() {
        use crate::app::{Copies, HandOver};
        use crate::data::{DataDir, ServiceInfo};
        let root = std::env::temp_dir().join(format!("gathr-stuck-{}", std::process::id()));
        let data = DataDir::new(&root);
        let info = |pid| ServiceInfo {
            port: 1,
            token: "made-up".into(),
            pid,
        };
        let mut hand_over = HandOver::new("0.1.38", "0.1.39");
        Copies::new(&data)
            .hand_over_at(&mut hand_over, "ending background work")
            .unwrap();
        info(hand_over.pid + 1).write(&data).unwrap();
        let other = super::not_answering(&data);
        info(hand_over.pid).write(&data).unwrap();
        let stuck = super::not_answering(&data);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(other.contains("didn't answer"), "{other}");
        let named = format!("process {} is stuck ending background work", hand_over.pid);
        assert!(
            stuck.contains("0.1.38 stopped to update to 0.1.39"),
            "{stuck}"
        );
        assert!(stuck.contains(&named), "{stuck}");
    }
}
