//! Models that run on this computer. An imported model stays where it lies (`owned` false):
//! removing it from Gathr never deletes the person's file.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Error, ids};

#[derive(Debug, Clone, Serialize)]
pub struct LocalModel {
    pub id: String,
    pub name: String,
    pub source: String,
    /// Where a downloaded model came from: its Hugging Face repo and commit.
    pub repo: Option<String>,
    pub revision: Option<String>,
    pub files: Value,
    pub bytes: u64,
    pub metadata: Value,
    pub state: String,
    pub owned: bool,
    /// The quantization its file names, as `Q4_K_M` or `UD-Q4_K_XL`.
    pub quant: Option<String>,
    /// How much it may think, as Codex names the levels: what its chat template takes.
    pub efforts: Vec<&'static str>,
}

impl LocalModel {
    /// Every file, the first part first: llama-server is given the first and finds the rest.
    pub fn paths(&self) -> Vec<PathBuf> {
        let files = self.files.as_array().into_iter().flatten();
        files
            .filter_map(|f| f["path"].as_str().map(PathBuf::from))
            .collect()
    }

    /// The model's trained context, from its header.
    pub fn trained_context(&self) -> Option<u64> {
        let arch = self.metadata["general.architecture"].as_str()?;
        self.metadata[format!("{arch}.context_length")].as_u64()
    }
}

const COLUMNS: &str = "SELECT id, name, source, files, bytes, metadata, state, owned, repo, revision FROM local_models";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<LocalModel> {
    let json = |i| -> rusqlite::Result<Value> {
        let text: String = r.get(i)?;
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    };
    Ok(LocalModel {
        id: r.get(0)?,
        name: r.get(1)?,
        source: r.get(2)?,
        files: json(3)?,
        bytes: r.get::<_, i64>(4)? as u64,
        metadata: json(5)?,
        state: r.get(6)?,
        owned: r.get(7)?,
        repo: r.get(8)?,
        revision: r.get(9)?,
        quant: None,
        efforts: Vec::new(),
    })
    .map(|mut m| {
        m.quant = quant(&m.paths()[..]);
        m.efforts = efforts(&m.metadata);
        m
    })
}

pub fn list(conn: &Connection) -> Result<Vec<LocalModel>, Error> {
    let mut stmt = conn.prepare(&format!("{COLUMNS} ORDER BY created_ts, id"))?;
    let rows = stmt.query_map([], row)?.collect::<Result<_, _>>()?;
    Ok(rows)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<LocalModel>, Error> {
    let found = conn
        .query_row(&format!("{COLUMNS} WHERE id = ?1"), [id], row)
        .optional()?;
    Ok(found)
}

/// Whether there was such a model. Its files stay: see [`super::downloads::delete_files`].
pub fn remove(conn: &Connection, id: &str) -> Result<bool, Error> {
    super::options::clear(conn, id)?;
    Ok(conn.execute("DELETE FROM local_models WHERE id = ?1", [id])? > 0)
}

const FOLDER: &str = "local_models_folder";

/// Where downloads go: the Models folder setting, else `models` in Gathr's data folder.
pub fn folder(conn: &Connection, data: &Path) -> Result<PathBuf, Error> {
    let saved: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [FOLDER], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(saved.map_or_else(|| data.join("models"), PathBuf::from))
}

/// `None` puts downloads back in the data folder. Models already downloaded stay where they are.
pub fn set_folder(conn: &Connection, folder: Option<&Path>) -> Result<(), Error> {
    match folder {
        Some(f) => conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![FOLDER, f.to_string_lossy()],
        )?,
        None => conn.execute("DELETE FROM settings WHERE key = ?1", [FOLDER])?,
    };
    Ok(())
}

/// A GGUF file as it is on disk, read before it's saved: blocking, so off the async threads.
pub struct Found {
    files: Vec<(PathBuf, u64)>,
    metadata: Value,
}

/// Reads the model at `path`: a split model's parts are all found from any one of them.
pub fn read(path: &Path) -> Result<Found, Error> {
    let parts = parts(path)?;
    let mut files = Vec::new();
    for part in parts {
        let size = std::fs::metadata(&part)
            .map_err(|e| Error::Refused(format!("{} can't be read: {e}", part.display())))?
            .len();
        files.push((part, size));
    }
    let metadata = super::gguf::metadata(&files[0].0)?;
    Ok(Found { files, metadata })
}

/// Saves what [`read`] found, named by its header or else its file.
pub fn import(conn: &Connection, found: Found) -> Result<LocalModel, Error> {
    let first = &found.files[0].0;
    let stem = first.file_stem().map(|s| s.to_string_lossy().into_owned());
    let named = found.metadata["general.name"].as_str().map(String::from);
    let name = named.or(stem).unwrap_or_else(|| "Model".into());
    let files: Vec<Value> = found
        .files
        .iter()
        .enumerate()
        .map(|(i, (path, size))| {
            let role = if i == 0 { "main" } else { "split" };
            json!({ "path": path, "size": size, "role": role })
        })
        .collect();
    let model = LocalModel {
        id: ids::span_id(),
        name,
        source: "file".into(),
        repo: None,
        revision: None,
        bytes: found.files.iter().map(|(_, size)| size).sum(),
        files: Value::Array(files),
        efforts: efforts(&found.metadata),
        metadata: found.metadata,
        state: "ready".into(),
        owned: false,
        quant: quant(
            &found
                .files
                .iter()
                .map(|(p, _)| p.clone())
                .collect::<Vec<_>>(),
        ),
    };
    conn.execute(
        "INSERT INTO local_models (id, name, source, files, bytes, metadata, state, owned, created_ts)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            model.id,
            model.name,
            model.source,
            model.files.to_string(),
            model.bytes as i64,
            model.metadata.to_string(),
            model.state,
            model.owned,
            ids::now_us()
        ],
    )?;
    Ok(model)
}

/// Codex's effort levels, in its order. It passes the agent's level on unchanged, and llama-server
/// gives the template `none` as thinking turned off (Codex 0.178.0, llama.cpp b13418).
const LEVELS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// The levels the chat template takes: the ones it checks `reasoning_effort` against (its `off`
/// is Codex's `none`), else only off when it has a thinking switch, else none. A template
/// refuses a level it doesn't list, so none is offered on a guess.
fn efforts(metadata: &Value) -> Vec<&'static str> {
    let Some(template) = metadata["tokenizer.chat_template"].as_str() else {
        return Vec::new();
    };
    let listed = template.lines().find_map(|line| {
        let (_, rest) = line.split_once("reasoning_effort not in (")?;
        let (inside, _) = rest.split_once(')')?;
        let words = inside
            .split(',')
            .map(|w| w.trim().trim_matches(['\'', '"']));
        Some(
            words
                .map(|w| if w == "off" { "none" } else { w })
                .collect::<Vec<_>>(),
        )
    });
    match listed {
        Some(words) => LEVELS.into_iter().filter(|l| words.contains(l)).collect(),
        None if template.contains("enable_thinking") => vec!["none"],
        None => Vec::new(),
    }
}

/// The quantization in the first file's name: the header's own number names no Unsloth `UD-` kind.
pub(super) fn quant(paths: &[PathBuf]) -> Option<String> {
    let name = paths.first()?.file_stem()?.to_string_lossy().into_owned();
    let parts: Vec<&str> = name.split(['-', '.', '_']).collect();
    let start = parts.iter().position(|p| {
        let p = p.to_ascii_uppercase();
        let digit = |rest: &str| rest.starts_with(|c: char| c.is_ascii_digit());
        p.strip_prefix('Q').is_some_and(digit)
            || p.strip_prefix("IQ").is_some_and(digit)
            || matches!(p.as_str(), "F16" | "BF16" | "F32" | "MXFP4")
    })?;
    // `Q4_K_M` was split at its underscores: its kind follows in these short parts.
    let tail = ["K", "S", "M", "L", "XL", "XS", "XXS", "NL", "0", "1"];
    let end = (start + 1..parts.len())
        .find(|&i| !tail.iter().any(|t| parts[i].eq_ignore_ascii_case(t)))
        .unwrap_or(parts.len());
    let ud = start > 0 && parts[start - 1].eq_ignore_ascii_case("UD");
    let quant = parts[start..end].join("_").to_ascii_uppercase();
    Some(if ud { format!("UD-{quant}") } else { quant })
}

/// `name-00002-of-00003.gguf` is one of three parts, all beside it; any other file is whole.
fn parts(path: &Path) -> Result<Vec<PathBuf>, Error> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let Some(name) = name.filter(|n| n.to_ascii_lowercase().ends_with(".gguf")) else {
        return Err(Error::Refused("choose a .gguf file".into()));
    };
    let stem = &name[..name.len() - ".gguf".len()];
    let split = stem.rsplit_once("-of-").and_then(|(head, total)| {
        let (base, _) = head.rsplit_once('-')?;
        let n: usize = total.parse().ok()?;
        (total.len() == 5 && n > 0).then_some((base.to_string(), n))
    });
    let Some((base, total)) = split else {
        return Ok(vec![path.to_path_buf()]);
    };
    let dir = path.parent().unwrap_or(Path::new("."));
    let all: Vec<PathBuf> = (1..=total)
        .map(|i| dir.join(format!("{base}-{i:05}-of-{total:05}.gguf")))
        .collect();
    match all.iter().find(|p| !p.is_file()) {
        Some(missing) => Err(Error::Refused(format!("{} is missing", missing.display()))),
        None => Ok(all),
    }
}
