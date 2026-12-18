//! Checked upstream llama.cpp releases, using the same storage and activation as other engines.
use crate::claude::copies::{Copies, Current, Updated};
use crate::data::DataDir;
use crate::fetch::{self, Failure, Redirects, failed};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub static FETCHING: AtomicBool = AtomicBool::new(false);
pub const FEED_ENV: &str = "GATHR_LLAMA_RELEASES";
const FEED: &str = "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=3";

pub fn feed() -> Option<String> {
    std::env::var(FEED_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (!cfg!(debug_assertions)).then(|| FEED.into()))
}
pub fn binary() -> &'static str {
    if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}
pub fn storage(data: &DataDir) -> Copies {
    Copies::for_engine(data, "llama", binary().into())
}

fn manifest(feed: &str, stop: &AtomicBool) -> Result<Value, Failure> {
    let text = fetch::fetch(feed, Redirects::Refused, stop).map_err(failed("feed"))?;
    let releases: Value =
        serde_json::from_str(&text).map_err(|e| failed("manifest")(e.to_string()))?;
    let release = releases
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["draft"] != true && build(r["tag_name"].as_str().unwrap_or_default()).is_some())
        .ok_or_else(|| failed("manifest")("No llama.cpp binary release found".into()))?;
    Ok(release.clone())
}

/// Only metadata and driver readings: no archive download and no model load.
#[derive(Clone)]
pub struct Plan {
    pub preview: Value,
    tag: String,
    asset: Value,
    assets: Vec<Value>,
}

pub fn prepare(
    data: &DataDir,
    feed: &str,
    cpu_only: bool,
    stop: &AtomicBool,
) -> Result<Plan, Failure> {
    let release = manifest(feed, stop)?;
    let tag = release["tag_name"].as_str().expect("checked tag");
    let assets = release["assets"]
        .as_array()
        .ok_or_else(|| failed("manifest")("No release files".into()))?;
    let hardware = super::runtime_hardware::detect_for(data);
    let selected = candidates(
        assets,
        tag,
        hardware.os,
        hardware.architecture,
        hardware.gpus.iter().any(|d| d.backend == "cuda"),
        hardware.gpus.iter().any(|d| d.backend == "vulkan"),
    );
    let asset = selected
        .into_iter()
        .find(|asset| {
            !cpu_only
                || asset["name"].as_str().is_some_and(|name| {
                    name.contains("-cpu-")
                        || name.contains("-bin-ubuntu-x64.")
                        || name.contains("-bin-ubuntu-arm64.")
                })
        })
        .ok_or_else(|| failed("platform")("llama.cpp has no build for this computer".into()))?;
    let name = asset["name"].as_str().expect("selected name");
    let flavor = name
        .strip_prefix(&format!("llama-{tag}-bin-"))
        .expect("selected prefix")
        .trim_end_matches(".zip")
        .trim_end_matches(".tar.gz");
    let mut bytes = file(asset)?.size;
    if flavor.contains("cuda-") {
        bytes += file(companion(assets, flavor)?)?.size;
    }
    let backend = if flavor.contains("cuda-") {
        "CUDA"
    } else if flavor.contains("vulkan-") {
        "Vulkan"
    } else if flavor == "macos-arm64" {
        "Metal"
    } else {
        "CPU"
    };
    let mut preview = serde_json::json!({"release":tag,"build":backend,"bytes":bytes,"source":"GitHub",
        "destination":storage(data).root().join(format!("{tag}-{flavor}")).display().to_string()});
    let mut approved = vec![file(asset)?];
    if flavor.contains("cuda-") {
        approved.push(file(companion(assets, flavor)?)?);
    }
    let identity: Vec<_> = approved
        .iter()
        .map(|f| (&f.url, &f.sha256, f.size))
        .collect();
    preview["selection"] =
        fetch::sha256(&serde_json::to_vec(&identity).expect("file identity")).into();
    Ok(Plan {
        preview,
        tag: tag.into(),
        asset: asset.clone(),
        assets: assets.clone(),
    })
}

fn companion<'a>(assets: &'a [Value], flavor: &str) -> Result<&'a Value, Failure> {
    assets
        .iter()
        .find(|a| {
            let n = a["name"].as_str().unwrap_or_default();
            n.starts_with("cudart-")
                && n.ends_with(&format!(
                    "bin-{flavor}.{}",
                    if cfg!(windows) { "zip" } else { "tar.gz" }
                ))
        })
        .ok_or_else(|| failed("manifest")("The CUDA runtime archive is missing".into()))
}

/// Blocks for metadata, download and probing; the service's update worker owns cancellation.
pub fn update(data: &DataDir, feed: &str, stop: &AtomicBool) -> Result<Updated, Failure> {
    let cpu_only = storage(data)
        .current()
        .is_some_and(|c| c.version.contains("-cpu-"));
    let plan = prepare(data, feed, cpu_only, stop)?;
    install_plan(data, &plan, stop)
}

pub fn install_plan(data: &DataDir, plan: &Plan, stop: &AtomicBool) -> Result<Updated, Failure> {
    let storage = storage(data);
    let current = storage
        .current()
        .filter(|c| storage.path(&c.version).is_file());
    if let Some(current) = &current
        && storage.path(&current.version).parent()
            == Some(Path::new(
                plan.preview["destination"].as_str().expect("destination"),
            ))
    {
        return Ok(Updated::UpToDate(current.version.clone()));
    }
    install(
        &storage,
        &plan.tag,
        &plan.asset,
        &plan.assets,
        current.map(|c| c.version),
        stop,
    )
}

fn build(tag: &str) -> Option<u64> {
    tag.strip_prefix('b')?.parse().ok()
}

fn candidates<'a>(
    assets: &'a [Value],
    tag: &str,
    os: &str,
    arch: &str,
    nvidia: bool,
    vulkan: bool,
) -> Vec<&'a Value> {
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return Vec::new(),
    };
    let platform = match os {
        "windows" => "win",
        "linux" => "ubuntu",
        "macos" => "macos",
        _ => return Vec::new(),
    };
    let extension = if os == "windows" { "zip" } else { "tar.gz" };
    let prefix = format!("llama-{tag}-bin-{platform}-");
    let suffix = format!("-{arch}.{extension}");
    let mut selected: Vec<_> = assets
        .iter()
        .filter(|a| {
            let name = a["name"].as_str().unwrap_or_default();
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
                && name.starts_with(&prefix)
                && (name.ends_with(&suffix) || name == format!("{prefix}{arch}.{extension}"))
        })
        .filter_map(|a| {
            let name = a["name"].as_str()?;
            let flavor = name
                .strip_prefix(&prefix)?
                .strip_suffix(&format!(".{extension}"))?;
            let rank = if nvidia && flavor.starts_with("cuda-") {
                0
            } else if vulkan && flavor.starts_with("vulkan-") {
                1
            } else if flavor == format!("cpu-{arch}") || flavor == arch {
                2
            } else {
                return None;
            };
            Some((rank, a))
        })
        .collect();
    // Prefer the newest CUDA candidate; compatibility is checked before activation.
    selected.sort_by(|(ar, a), (br, b)| {
        ar.cmp(br)
            .then_with(|| b["name"].as_str().cmp(&a["name"].as_str()))
    });
    selected.into_iter().map(|(_, a)| a).collect()
}

fn file(asset: &Value) -> Result<fetch::File, Failure> {
    let url = asset["browser_download_url"].as_str().unwrap_or_default();
    let sha = asset["digest"]
        .as_str()
        .unwrap_or_default()
        .strip_prefix("sha256:")
        .unwrap_or_default();
    let size = asset["size"].as_u64().unwrap_or(0);
    if !fetch::is_sha256(sha) || size == 0 || size > 2 * 1024 * 1024 * 1024 {
        return Err(failed("manifest")(
            "The runtime file has no valid size or SHA-256".into(),
        ));
    }
    if !url.starts_with("https://github.com/ggml-org/llama.cpp/releases/download/")
        && !(cfg!(debug_assertions) && url.starts_with("http://127.0.0.1:"))
    {
        return Err(failed("manifest")(
            "The runtime file is not from llama.cpp's release host".into(),
        ));
    }
    Ok(fetch::File {
        url: url.into(),
        sha256: sha.to_ascii_lowercase(),
        size,
    })
}

fn install(
    storage: &Copies,
    tag: &str,
    asset: &Value,
    assets: &[Value],
    previous: Option<String>,
    stop: &AtomicBool,
) -> Result<Updated, Failure> {
    let name = asset["name"].as_str().unwrap_or_default();
    let flavor = name
        .strip_prefix(&format!("llama-{tag}-bin-"))
        .expect("selected name")
        .trim_end_matches(".zip")
        .trim_end_matches(".tar.gz");
    let version = format!("{tag}-{flavor}");
    let staging = storage
        .root()
        .join(format!(".download-{}", crate::ids::span_id()));
    let unpacked = staging.join("unpacked");
    let folder = storage.root().join(&version);
    let disk = |e: std::io::Error| failed("disk")(e.to_string());
    std::fs::create_dir_all(&unpacked).map_err(disk)?;
    let mut placed = false;
    let result = (|| {
        let main = file(asset)?;
        let archive = staging.join("runtime.archive");
        fetch::download(&main, &archive, Redirects::Followed, stop)
            .map_err(|(kind, why)| Failure { kind, why })?;
        unpack(&archive, &unpacked)?;
        let program = named(&unpacked, binary())
            .ok_or_else(|| failed("unpack")("No llama-server in the release".into()))?;
        let into = program.parent().expect("binary parent");
        if flavor.contains("cuda-") {
            let companion = companion(assets, flavor)?;
            let companion = file(companion)?;
            let archive = staging.join("cuda.archive");
            fetch::download(&companion, &archive, Redirects::Followed, stop)
                .map_err(|(kind, why)| Failure { kind, why })?;
            unpack(&archive, into)?;
        }
        crate::platform::make_executable(&program).map_err(disk)?;
        probe(&program, tag, flavor)?;
        if stop.load(Ordering::Relaxed) {
            return Err(failed("cancelled")("The service stopped".into()));
        }
        if folder.exists() {
            std::fs::remove_dir_all(&folder).map_err(disk)?;
        }
        crate::platform::move_folder(into, &folder).map_err(disk)?;
        placed = true;
        storage.activate(Current {
            version: version.clone(),
            sha256: main.sha256,
            previous: previous.clone(),
        })
    })();
    if result.is_err() && placed {
        let _ = std::fs::remove_dir_all(&folder);
    }
    let _ = std::fs::remove_dir_all(staging);
    result?;
    Ok(Updated::Installed {
        version,
        from: previous,
    })
}

fn unpack(archive: &Path, into: &Path) -> Result<(), Failure> {
    let env = crate::platform::env::fresh(std::env::vars_os().collect()).vars;
    let result = crate::run::blocking(
        &crate::platform::tar(),
        &[
            "-xf",
            &archive.display().to_string(),
            "-C",
            &into.display().to_string(),
        ],
        into,
        &env,
        Duration::from_secs(120),
    )
    .map_err(failed("unpack"))?;
    if result.code != Some(0) {
        return Err(failed("unpack")(result.reason().into()));
    }
    Ok(())
}

fn named(folder: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(folder).ok()?.flatten() {
        let path = entry.path();
        if entry.file_type().ok()?.is_dir() {
            if let Some(found) = named(&path, name) {
                return Some(found);
            }
        } else if entry.file_name() == name {
            return Some(path);
        }
    }
    None
}

fn probe(program: &Path, tag: &str, flavor: &str) -> Result<(), Failure> {
    let env = crate::platform::env::fresh(std::env::vars_os().collect()).vars;
    let ran = crate::run::blocking(
        program,
        &["--version"],
        program.parent().expect("binary parent"),
        &env,
        Duration::from_secs(15),
    )
    .map_err(failed("probe"))?;
    let output = format!("{}\n{}", ran.out, ran.err);
    let number = build(tag).expect("checked release tag").to_string();
    if ran.code != Some(0)
        || !output
            .split(|c: char| !c.is_ascii_digit())
            .any(|s| s == number)
    {
        return Err(failed("probe")(
            "llama-server did not report the expected build".into(),
        ));
    }
    let backend = if flavor.contains("cuda-") {
        Some("cuda")
    } else if flavor.contains("vulkan-") {
        Some("vulkan")
    } else if flavor.starts_with("macos-arm64") {
        Some("metal")
    } else {
        None
    };
    if let Some(backend) = backend
        && !super::runtime_hardware::devices(program)
            .iter()
            .any(|d| d.backend == backend)
    {
        return Err(failed("probe")(format!(
            "The {backend} runtime found no compatible GPU"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn unknown_acceleration_selects_cpu_instead_of_vulkan() {
        let assets = vec![
            serde_json::json!({"name":"llama-b2-bin-win-vulkan-x64.zip"}),
            serde_json::json!({"name":"llama-b2-bin-win-cpu-x64.zip"}),
        ];
        let selected = candidates(&assets, "b2", "windows", "x86_64", false, false);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0]["name"], assets[1]["name"]);
    }

    #[test]
    fn a_bad_archive_keeps_the_working_runtime_and_leaves_no_partial_install() {
        let root = std::env::temp_dir().join(format!("llama-install-{}", crate::ids::span_id()));
        let data = DataDir::new(&root);
        let storage = storage(&data);
        std::fs::create_dir_all(storage.root().join("b1-cpu")).unwrap();
        std::fs::write(storage.path("b1-cpu"), b"known working copy").unwrap();
        storage
            .activate(Current {
                version: "b1-cpu".into(),
                sha256: "a".repeat(64),
                previous: None,
            })
            .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let responder = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() != 0 {
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nchanged",
                )
                .unwrap();
        });
        let asset = serde_json::json!({"name":"llama-b2-bin-win-cpu-x64.zip", "size":7,
            "digest":format!("sha256:{}", "0".repeat(64)), "browser_download_url":format!("http://{address}/runtime.zip")});
        let result = install(
            &storage,
            "b2",
            &asset,
            &[],
            Some("b1-cpu".into()),
            &AtomicBool::new(false),
        );
        responder.join().unwrap();
        assert_eq!(result.unwrap_err().kind, "checksum");
        assert_eq!(storage.current().unwrap().version, "b1-cpu");
        assert_eq!(
            std::fs::read(storage.program().unwrap()).unwrap(),
            b"known working copy"
        );
        assert_eq!(std::fs::read_dir(storage.root()).unwrap().count(), 2);
        std::fs::remove_dir_all(root).unwrap();
    }
}
