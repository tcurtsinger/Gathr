//! Gathr's own copy of agy, from the feed Google's own install script reads: one manifest per platform,
//! `{"version", "url", "sha512"}`. Storage and switching are shared with Claude Code's and Codex's.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha512};

use crate::claude::copies::{Copies, Current, Updated};
use crate::data::DataDir;
use crate::fetch::{self, Failure, Redirects, failed};

pub const FEED_ENV: &str = "GATHR_ANTIGRAVITY_RELEASES";
const FEED: &str = "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app";
/// agy 1.5.23 for Windows was 251 MB.
const MAX_FILE: u64 = 1024 * 1024 * 1024;

/// Google's feed, or the one `GATHR_ANTIGRAVITY_RELEASES` names; none in a debug build without it.
pub fn feed() -> Option<String> {
    std::env::var(FEED_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .or_else(|| (!cfg!(debug_assertions)).then(|| FEED.to_string()))
}

/// The feed's name for this computer (its install script's): Windows is one `.exe`; a Mac's is a `.tar.gz`.
fn platform() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "aarch64") => "windows_arm64",
        ("windows", "x86_64") => "windows_amd64",
        ("macos", "aarch64") => "darwin_arm64",
        ("macos", "x86_64") => "darwin_amd64",
        _ => return None,
    })
}

fn binary() -> &'static str {
    if cfg!(windows) { "agy.exe" } else { "agy" }
}

pub fn storage(data: &DataDir) -> Copies {
    Copies::for_engine(data, "antigravity", PathBuf::from(binary()))
}

/// Installs the feed's version when it's newer than the copy in use and passes every check. Blocks for the
/// download, which `stop` ends: call it off async threads.
pub fn update(data: &DataDir, feed: &str, stop: &AtomicBool) -> Result<Updated, Failure> {
    let storage = storage(data);
    let platform = platform()
        .ok_or_else(|| failed("platform")("Antigravity has no build for this computer".into()))?;
    let text = fetch::fetch(
        &format!("{feed}/manifests/{platform}.json"),
        Redirects::Refused,
        stop,
    )
    .map_err(failed("feed"))?;
    let manifest: Value = serde_json::from_str(&text)
        .map_err(|e| failed("manifest")(format!("the manifest isn't JSON: {e}")))?;
    let version = manifest["version"]
        .as_str()
        .filter(|v| fetch::parse_version(v).is_some());
    let version =
        version.ok_or_else(|| failed("manifest")("the feed gave no x.y.z version".into()))?;
    let current = storage
        .current()
        .filter(|c| storage.path(&c.version).is_file());
    if let Some(current) = &current
        && fetch::parse_version(&current.version) >= fetch::parse_version(version)
    {
        return Ok(Updated::UpToDate(current.version.clone()));
    }
    let url = manifest["url"].as_str().unwrap_or_default();
    if !url.starts_with("https://")
        && !(cfg!(debug_assertions) && url.starts_with("http://127.0.0.1:"))
    {
        return Err(failed("manifest")("the feed gave no HTTPS URL".into()));
    }
    let sha512 = manifest["sha512"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if sha512.len() != 128 || !sha512.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(failed("manifest")("the feed gave no SHA-512".into()));
    }
    install(
        &storage,
        version,
        url,
        &sha512,
        current.map(|c| c.version),
        stop,
    )
}

fn install(
    storage: &Copies,
    version: &str,
    url: &str,
    sha512: &str,
    previous: Option<String>,
    stop: &AtomicBool,
) -> Result<Updated, Failure> {
    let disk = |e: std::io::Error| failed("disk")(e.to_string());
    let staging = storage
        .root()
        .join(format!(".download-{}", crate::ids::span_id()));
    let unpacked = staging.join("unpacked");
    std::fs::create_dir_all(&unpacked).map_err(disk)?;
    let file = staging.join(
        url.rsplit('/')
            .next()
            .filter(|n| !n.is_empty())
            .unwrap_or("download"),
    );
    let folder = storage.root().join(version);
    let aside = staging.join("previous");
    let mut placed = false;
    let result = (|| {
        fetch::transfer(url, &file, MAX_FILE, Redirects::Refused, stop)
            .map_err(failed("download"))?;
        checked(&file, sha512)?;
        let sha256 = fetch::sha256_file(&file).map_err(disk)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(disk)?;
        runtime.block_on(async {
            let program = unpacked.join(binary());
            match file.extension().and_then(|e| e.to_str()) {
                Some("gz") => unpack(&file, &unpacked, &staging, &program).await?,
                _ => std::fs::rename(&file, &program).map_err(disk)?,
            }
            crate::platform::make_executable(&program).map_err(disk)?;
            if folder.exists() {
                std::fs::rename(&folder, &aside).map_err(disk)?;
            }
            crate::platform::move_folder(&unpacked, &folder).map_err(disk)?;
            placed = true;
            let client =
                super::client::Client::start(&storage.path(version), &staging.join("probe")).await;
            let mut client = client.map_err(failed("probe"))?;
            let said = client.version.clone();
            client.engine.close_input();
            // Signed out, asked nothing but its version: a stuck probe is safe to end.
            client.engine.close(Duration::from_secs(10)).await;
            match said == version {
                true => Ok(()),
                false => Err(failed("probe")(format!(
                    "Antigravity says it's {said}, not {version}"
                ))),
            }
        })?;
        storage.activate(Current {
            version: version.to_string(),
            sha256,
            previous: previous.clone(),
        })
    })();
    if result.is_err() {
        if placed {
            let _ = std::fs::remove_dir_all(&folder);
        }
        if aside.exists() {
            let _ = std::fs::rename(&aside, &folder);
        }
    }
    let _ = std::fs::remove_dir_all(&staging);
    result?;
    Ok(Updated::Installed {
        version: version.to_string(),
        from: previous,
    })
}

/// Refuses a file whose SHA-512 isn't the feed's: before anything is kept or run.
fn checked(file: &Path, sha512: &str) -> Result<(), Failure> {
    let read = |e: std::io::Error| failed("download")(e.to_string());
    let (mut sha, mut file) = (Sha512::new(), std::fs::File::open(file).map_err(read)?);
    let mut bytes = vec![0; 1 << 20];
    loop {
        let n = std::io::Read::read(&mut file, &mut bytes).map_err(read)?;
        if n == 0 {
            break;
        }
        sha.update(&bytes[..n]);
    }
    let got: String = sha.finalize().iter().map(|b| format!("{b:02x}")).collect();
    match got == sha512 {
        true => Ok(()),
        false => Err(failed("checksum")(format!(
            "its SHA-512 is {got}; the feed says {sha512}"
        ))),
    }
}

/// A Mac's archive, unpacked, and agy in it, wherever it is: what the archive holds is not seen.
async fn unpack(
    archive: &Path,
    into: &Path,
    staging: &Path,
    program: &Path,
) -> Result<(), Failure> {
    let out = staging.join("archive");
    std::fs::create_dir_all(&out).map_err(|e| failed("disk")(e.to_string()))?;
    let (archive, to) = (archive.display().to_string(), out.display().to_string());
    let env = std::env::vars_os().collect();
    let tar = crate::run::run(
        &crate::platform::tar(),
        &["-xzf", &archive, "-C", &to],
        staging,
        &env,
        Duration::from_secs(120),
    )
    .await
    .map_err(failed("unpack"))?;
    if tar.code != Some(0) {
        return Err(failed("unpack")(tar.reason().to_string()));
    }
    let found =
        program_in(&out).ok_or_else(|| failed("unpack")("the archive holds no agy".into()))?;
    std::fs::create_dir_all(into).map_err(|e| failed("disk")(e.to_string()))?;
    std::fs::rename(found, program).map_err(|e| failed("disk")(e.to_string()))
}

/// Google's Mac archive holds the program as `antigravity`, which its install script copies to `agy`
/// (`tar -xzf … antigravity`); an `agy` is taken too, should the archive ever hold that name.
fn program_in(folder: &Path) -> Option<PathBuf> {
    named(folder, "antigravity").or_else(|| named(folder, "agy"))
}

fn named(folder: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(folder).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = named(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The guard before a downloaded copy is kept or run: a file that isn't the one the feed names is refused.
    #[test]
    fn a_copy_whose_sha512_isnt_the_feeds_is_refused() {
        let file = std::env::temp_dir().join(format!("gathr-agy-sha-{}", crate::ids::span_id()));
        std::fs::write(&file, b"made-up program").unwrap();
        let mut sha = Sha512::new();
        sha.update(b"made-up program");
        let right: String = sha.finalize().iter().map(|b| format!("{b:02x}")).collect();
        assert!(checked(&file, &right).is_ok());
        let wrong = "0".repeat(128);
        let refused = checked(&file, &wrong).unwrap_err();
        assert_eq!(refused.kind, "checksum");
        let _ = std::fs::remove_file(&file);
    }

    /// Google's Mac archive names the program `antigravity`, not `agy`: "the archive holds no agy" was that.
    #[test]
    fn the_mac_archives_program_is_found_by_either_name() {
        let root =
            std::env::temp_dir().join(format!("gathr-agy-unpacked-{}", crate::ids::span_id()));
        std::fs::create_dir_all(root.join("inner")).unwrap();
        assert_eq!(program_in(&root), None);
        std::fs::write(root.join("inner").join("agy"), b"").unwrap();
        assert_eq!(program_in(&root), Some(root.join("inner").join("agy")));
        std::fs::write(root.join("antigravity"), b"").unwrap();
        assert_eq!(program_in(&root), Some(root.join("antigravity")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
