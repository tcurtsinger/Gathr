//! A checkout as it is on disk now: each file of an indexed language, tracked or new (not ignored),
//! with its git blob hash. Tracked files take the index's hash; files changed in the worktree and
//! new ones are hashed by `git hash-object`, which applies the filters (line endings) git would.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use crate::platform::env::Vars;

const LIMIT: Duration = Duration::from_secs(30);

/// A path is cut into a new `hash-object` past this many characters of paths: a Windows command
/// line holds at most 32,767.
const ARGS: usize = 20_000;

/// Each file in the checkout at `dir` for which `keep` is true, as its path from `dir` with `/`
/// between steps and its blob hash, by path. None when `dir` isn't the top of a git checkout.
pub async fn view(
    dir: &Path,
    keep: impl Fn(&str) -> bool,
) -> Result<Option<BTreeMap<String, String>>, String> {
    if !dir.join(".git").exists() {
        return Ok(None);
    }
    let env = crate::files::git_env(dir, std::env::vars_os().collect()).await?;
    let status = [
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--no-renames",
    ];
    let (listed, status) = tokio::join!(
        git(dir, &env, &["ls-files", "-s", "-z"]),
        git(dir, &env, &status)
    );
    let mut files = BTreeMap::new();
    for rec in listed?.split('\0').filter(|r| !r.is_empty()) {
        let Some((meta, path)) = rec.split_once('\t') else {
            continue;
        };
        let mut m = meta.split(' ');
        let (Some(mode), Some(hash)) = (m.next(), m.next()) else {
            continue;
        };
        // Submodules and links are not files to read.
        if mode != "160000" && mode != "120000" && keep(path) {
            files.insert(path.to_string(), hash.to_string());
        }
    }
    let mut changed = Vec::new();
    for rec in status?.split('\0').filter(|r| r.len() > 3) {
        let (xy, path) = rec.split_at(3);
        let (x, y) = (xy.as_bytes()[0], xy.as_bytes()[1]);
        if x == b'D' || y == b'D' {
            files.remove(path);
        } else if (xy.starts_with("??") || y != b' ') && keep(path) {
            changed.push(path.to_string());
        }
    }
    for paths in chunks(&changed) {
        let mut args = vec!["hash-object", "--"];
        args.extend(paths.iter().map(String::as_str));
        let hashes = git(dir, &env, &args).await?;
        for (path, hash) in paths.iter().zip(hashes.lines()) {
            files.insert(path.clone(), hash.trim().to_string());
        }
    }
    Ok(Some(files))
}

pub(super) fn chunks(paths: &[String]) -> Vec<&[String]> {
    let mut out = Vec::new();
    let (mut start, mut chars) = (0, 0);
    for (i, p) in paths.iter().enumerate() {
        if chars + p.len() > ARGS && i > start {
            out.push(&paths[start..i]);
            (start, chars) = (i, 0);
        }
        chars += p.len() + 1;
    }
    if start < paths.len() {
        out.push(&paths[start..]);
    }
    out
}

async fn git(dir: &Path, env: &Vars, args: &[&str]) -> Result<String, String> {
    crate::worktree::git_printed(env, dir, args, LIMIT).await
}
