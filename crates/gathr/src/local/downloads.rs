//! Models downloaded from Hugging Face: a public repo's GGUF files, pinned to the revision they
//! were listed at, resumed after a drop and checked against the SHA-256 the repo names (`lfs.oid`).
//! Blocking (curl), so off the async threads.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::models::{self, LocalModel};
use crate::fetch::{self, Redirects};
use crate::{Error, ids};

const HUB: &str = "https://huggingface.co";

/// A repo's models, as the download confirm shows them.
#[derive(Debug, Serialize)]
pub struct Listed {
    pub repo: String,
    /// The commit every file is downloaded from.
    pub revision: String,
    /// Where its files go.
    pub folder: PathBuf,
    pub files: Vec<Choice>,
}

/// One model: a file, or a split model's parts, first part first.
#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    /// The first part's path in the repo: what a download names.
    pub file: String,
    pub parts: Vec<Part>,
    pub bytes: u64,
    pub quant: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Part {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
struct Info {
    sha: String,
    #[serde(default)]
    gated: Value,
    #[serde(default)]
    private: bool,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    #[serde(default)]
    size: u64,
    lfs: Option<Lfs>,
}

#[derive(Deserialize)]
struct Lfs {
    oid: String,
}

/// `owner/name` from what the person pasted: the repo's name or its page's address.
pub fn repo_name(pasted: &str) -> Result<String, Error> {
    let text = pasted.trim().trim_end_matches('/');
    let text = ["https://", "http://"]
        .iter()
        .find_map(|p| text.strip_prefix(p))
        .unwrap_or(text);
    let text = text.strip_prefix("huggingface.co/").unwrap_or(text);
    let mut parts = text.split('/');
    let (Some(owner), Some(name)) = (parts.next(), parts.next()) else {
        return Err(Error::Refused("Enter a repo as owner/name".into()));
    };
    if !safe(owner) || !safe(name) {
        return Err(Error::Refused(format!("Not a repo: {owner}/{name}")));
    }
    Ok(format!("{owner}/{name}"))
}

/// A name curl and every file system take as it is: no encoding, no `..`.
fn safe(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('.')
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// The repo's GGUF models at `revision`, or at its latest commit when none. A gated or private
/// repo is refused: Gathr downloads without a Hugging Face login.
pub fn list(
    repo: &str,
    revision: Option<&str>,
    models_folder: &Path,
    stop: &AtomicBool,
) -> Result<Listed, Error> {
    let at = revision
        .map(|r| format!("/revision/{r}"))
        .unwrap_or_default();
    let info: Info = get(&format!("{HUB}/api/models/{repo}{at}"), repo, stop)?;
    if info.private || !matches!(info.gated, Value::Bool(false) | Value::Null) {
        return Err(Error::Refused(format!("Gated or private repo: {repo}")));
    }
    if info.sha.len() != 40 || !info.sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Other(format!("No commit for {repo}")));
    }
    let tree = format!("{HUB}/api/models/{repo}/tree/{}?recursive=true", info.sha);
    let entries: Vec<Entry> = get(&tree, repo, stop)?;
    Ok(Listed {
        repo: repo.to_string(),
        folder: folder(models_folder, repo),
        files: choices(entries),
        revision: info.sha,
    })
}

fn get<T: serde::de::DeserializeOwned>(
    url: &str,
    repo: &str,
    stop: &AtomicBool,
) -> Result<T, Error> {
    let text = fetch::fetch(url, Redirects::Followed, stop).map_err(|why| {
        // curl's `--fail` exit: Hugging Face answers 401 for a repo that isn't there or is private.
        if why.contains("returned error") {
            Error::Refused(format!("Not found on Hugging Face: {repo}"))
        } else {
            Error::Other(format!("Hugging Face unreachable: {why}"))
        }
    })?;
    serde_json::from_str(&text)
        .map_err(|e| Error::Other(format!("Hugging Face's answer wasn't read: {e}")))
}

/// Where a repo's files go: `<models folder>/<owner>/<name>`, its own folders kept below.
pub fn folder(models_folder: &Path, repo: &str) -> PathBuf {
    repo.split('/')
        .fold(models_folder.to_path_buf(), |p, part| p.join(part))
}

/// GGUF files, a split model's parts as one. Vision projectors (`mmproj`) and draft heads (an
/// `MTP` folder, `mtp-` and `dflash-` files) don't run alone, and Gathr runs no draft.
fn choices(entries: Vec<Entry>) -> Vec<Choice> {
    let alone = |path: &str| {
        let path = path.to_ascii_lowercase();
        let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
        !["mmproj", "mtp-", "dflash-"]
            .iter()
            .any(|p| name.starts_with(p))
            && !folders.split('/').any(|f| f == "mtp")
    };
    let mut files: Vec<Part> = entries
        .into_iter()
        .filter(|e| e.kind == "file" && e.path.to_ascii_lowercase().ends_with(".gguf"))
        .filter(|e| alone(&e.path) && e.path.split('/').all(safe))
        .filter_map(|e| {
            let sha256 = e.lfs?.oid;
            fetch::is_sha256(&sha256).then_some(Part {
                path: e.path,
                size: e.size,
                sha256,
            })
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut out: Vec<Choice> = Vec::new();
    for part in files {
        let split = split_of(&part.path);
        let joined = split.as_ref().and_then(|(base, n)| {
            let last = out.last_mut()?;
            let same = split_of(&last.file).is_some_and(|(b, total)| &b == base && total == *n);
            same.then_some(last)
        });
        match joined {
            Some(choice) => {
                choice.bytes += part.size;
                choice.parts.push(part);
            }
            None => out.push(Choice {
                file: part.path.clone(),
                bytes: part.size,
                quant: models::quant(&[PathBuf::from(&part.path)]),
                parts: vec![part],
            }),
        }
    }
    // A split model with a part missing from the repo can't load.
    out.retain(|c| split_of(&c.file).is_none_or(|(_, n)| c.parts.len() == n));
    out
}

/// `dir/name-00001-of-00003.gguf` as (`dir/name`, 3).
fn split_of(path: &str) -> Option<(String, usize)> {
    let stem = path.get(..path.len() - ".gguf".len())?;
    let (head, total) = stem.rsplit_once("-of-")?;
    let (base, _) = head.rsplit_once('-')?;
    let n: usize = total.parse().ok()?;
    (total.len() == 5 && n > 0).then(|| (base.to_string(), n))
}

/// Saves the model as downloading, its files where they will be once checked. A model already
/// here from the same repo and file is refused.
pub fn begin(conn: &Connection, listed: &Listed, choice: &Choice) -> Result<LocalModel, Error> {
    let here: Option<String> = conn
        .query_row(
            "SELECT name FROM local_models WHERE repo = ?1
               AND json_extract(files, '$[0].name') = ?2",
            params![listed.repo, choice.file],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(name) = here {
        return Err(Error::Refused(format!("Already downloaded: {name}")));
    }
    let target = |p: &Part| {
        p.path
            .split('/')
            .fold(listed.folder.clone(), |d, part| d.join(part))
    };
    // A file already there, or a part of one, isn't Gathr's to check or to delete with the model.
    let there = choice
        .parts
        .iter()
        .map(target)
        .find(|p| p.exists() || partial(p).exists());
    if let Some(there) = there {
        return Err(Error::Refused(format!("File exists: {}", there.display())));
    }
    let files: Vec<Value> = choice
        .parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let path = target(p);
            let role = if i == 0 { "main" } else { "split" };
            json!({ "path": path, "name": p.path, "size": p.size, "sha256": p.sha256, "role": role })
        })
        .collect();
    let name = split_of(&choice.file)
        .map(|(base, _)| base)
        .unwrap_or_else(|| choice.file.trim_end_matches(".gguf").to_string());
    let name = name.rsplit('/').next().unwrap_or_default().to_string();
    let id = ids::span_id();
    conn.execute(
        "INSERT INTO local_models (id, name, source, repo, revision, files, bytes, metadata, state, owned, created_ts)
         VALUES (?1, ?2, 'hf', ?3, ?4, ?5, ?6, '{}', 'downloading', 1, ?7)",
        params![
            id,
            name,
            listed.repo,
            listed.revision,
            Value::Array(files).to_string(),
            choice.bytes as i64,
            ids::now_us()
        ],
    )?;
    models::get(conn, &id)?.ok_or_else(|| Error::Other("the model wasn't saved".into()))
}

/// Downloads each file the model is missing to `<file>.part`, carrying on from what's there,
/// then checks its size and SHA-256 and renames it. A file that fails its check is deleted, so
/// the next try starts it over.
pub fn download(model: &LocalModel, stop: &AtomicBool) -> Result<(), String> {
    let (Some(repo), Some(revision)) = (&model.repo, &model.revision) else {
        return Err("it wasn't downloaded from Hugging Face".into());
    };
    for file in model.files.as_array().into_iter().flatten() {
        let (Some(path), Some(name), Some(size), Some(sha)) = (
            file["path"].as_str().map(PathBuf::from),
            file["name"].as_str(),
            file["size"].as_u64(),
            file["sha256"].as_str(),
        ) else {
            return Err("its file list is incomplete".into());
        };
        if path.is_file() {
            continue;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("{} can't be made: {e}", dir.display()))?;
        }
        let part = partial(&path);
        let had = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if had > size {
            let _ = std::fs::remove_file(&part);
        }
        if had != size {
            fetch::resumed(
                &format!("{HUB}/{repo}/resolve/{revision}/{name}"),
                &part,
                size,
                stop,
            )?;
        }
        let got = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let read =
            fetch::sha256_file(&part).map_err(|e| format!("{name} wasn't read back: {e}"))?;
        if got != size || read != sha {
            let _ = std::fs::remove_file(&part);
            return Err(format!("Checksum mismatch: {name}"));
        }
        std::fs::rename(&part, &path)
            .map_err(|e| format!("{name} wasn't moved into place: {e}"))?;
    }
    Ok(())
}

fn partial(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// The bytes on disk so far, finished files and parts alike.
pub fn done(model: &LocalModel) -> u64 {
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    model
        .paths()
        .iter()
        .map(|p| {
            if p.is_file() {
                size(p)
            } else {
                size(&partial(p))
            }
        })
        .sum()
}

/// The downloaded model ready, named and described by its header as an imported one is.
pub fn finish(conn: &Connection, id: &str, metadata: &Value) -> Result<bool, Error> {
    let named = metadata["general.name"].as_str();
    let changed = conn.execute(
        "UPDATE local_models SET state = 'ready', metadata = ?2, name = COALESCE(?3, name)
         WHERE id = ?1 AND state = 'downloading'",
        params![id, metadata.to_string(), named],
    )?;
    Ok(changed > 0)
}

pub fn set_state(conn: &Connection, id: &str, state: &str) -> Result<bool, Error> {
    Ok(conn.execute(
        "UPDATE local_models SET state = ?2 WHERE id = ?1",
        params![id, state],
    )? > 0)
}

/// Deletes the files Gathr downloaded, parts too, and the folders they leave empty up to the
/// repo owner's. An imported model's files are never touched.
pub fn delete_files(model: &LocalModel) {
    if !model.owned {
        return;
    }
    for file in model.files.as_array().into_iter().flatten() {
        let Some(path) = file["path"].as_str().map(PathBuf::from) else {
            continue;
        };
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(partial(&path));
        // `owner/name/` and the repo's own folders: removed only while empty.
        let depth = file["name"].as_str().map_or(0, |n| n.split('/').count()) + 1;
        let mut dir = path.parent();
        for _ in 0..depth {
            let Some(d) = dir else { break };
            if std::fs::remove_dir(d).is_err() {
                break;
            }
            dir = d.parent();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, Lfs, choices};

    fn file(path: &str, size: u64) -> Entry {
        Entry {
            kind: "file".into(),
            path: path.into(),
            size,
            lfs: Some(Lfs {
                oid: "a".repeat(64),
            }),
        }
    }

    #[test]
    fn split_parts_are_one_model_and_a_partial_split_is_left_out() {
        let listed = choices(vec![
            file("Q4/m-Q4_K_M-00002-of-00002.gguf", 5),
            file("Q4/m-Q4_K_M-00001-of-00002.gguf", 7),
            file("Q8/m-Q8_0-00001-of-00002.gguf", 9),
            file("m-Q2_K.gguf", 3),
            file("mmproj-F16.gguf", 1),
            file("MTP/mtp-m-Q4_K.gguf", 1),
            file("README.md", 1),
        ]);
        let files: Vec<_> = listed
            .iter()
            .map(|c| (c.file.as_str(), c.bytes, c.parts.len()))
            .collect();
        assert_eq!(
            files,
            [
                ("Q4/m-Q4_K_M-00001-of-00002.gguf", 12, 2),
                ("m-Q2_K.gguf", 3, 1)
            ]
        );
        assert_eq!(listed[0].quant.as_deref(), Some("Q4_K_M"));
    }
}
