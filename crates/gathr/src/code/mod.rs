//! The code index: each project's symbols and uses (a chat with no project has its own), read from
//! its files with tree-sitter, for the agents' `code_outline`, `code_find`, `code_uses`,
//! `code_edit` and `code_changes`. The store is keyed by file content and holds no worktree: at
//! each call git says what the caller's checkout holds, content not seen before is parsed then, and
//! the answer is for that checkout as it is on disk.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::Connection;

mod answer;
mod checkout;
mod compare;
mod edit;
#[cfg(test)]
mod edit_tests;
mod extract;
mod lang;
mod store;
#[cfg(test)]
mod tests;

pub use answer::Ask;
pub use checkout::view;
pub use compare::{CHECKOUTS, Tree, changes, yours};
pub use edit::{Edit, Edited, How};

/// Whether a file's name is of a language the index reads.
pub fn indexed(path: &str) -> bool {
    lang::for_path(path).is_some()
}

/// Where a store is kept in the data folder: a project's, or the chat's own when it has none.
pub fn place(data: &Path, id: &str) -> PathBuf {
    data.join("code").join(format!("{id}.db"))
}

/// A deleted project's or chat's store goes with it: it holds nothing but what its code said.
pub fn forget(data: &Path, id: &str) {
    store::remove(&place(data, id));
}

/// Files over this many bytes aren't read.
const LARGEST: u64 = 4_000_000;

/// Answers `ask` for the checkout at `dir`, whose files `view` gave, from the store at `store`
/// brought up to date first. Blocks: call it from a blocking thread.
pub fn answer(
    store: &Path,
    dir: &Path,
    files: BTreeMap<String, String>,
    ask: &Ask,
) -> Result<String, String> {
    updated(store, dir, files, |c| answer::answer(c, dir, ask))
}

/// Makes `edit` in the checkout at `dir`, as `answer` answers, and never in `data`, Gathr's data
/// folder; not when `asks` says the person is asked first about writing the file. One edit at a
/// time per store. Blocks: call it from a blocking thread.
pub fn edit(
    store: &Path,
    dir: &Path,
    files: BTreeMap<String, String>,
    data: &Path,
    edit: &Edit,
    asks: impl Fn(&Path) -> bool,
) -> Result<Edited, String> {
    updated(store, dir, files, |c| edit::edit(c, dir, data, edit, asks))
}

/// `then` on the store at `store` brought up to date for the checkout, as its one writer.
fn updated<T>(
    store: &Path,
    dir: &Path,
    files: BTreeMap<String, String>,
    then: impl FnOnce(&Connection) -> Result<T, String>,
) -> Result<T, String> {
    let lock = store::lock(store);
    let _one_writer = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut c = store::open(store)?;
    update(&mut c, dir, files).map_err(|e| format!("the code index wasn't updated: {e}"))?;
    then(&c)
}

struct Job {
    path: String,
    hash: String,
    size: u64,
}

/// Reads and parses the checkout's content the store doesn't have, writes it in one transaction,
/// and sets the checkout as the table the queries join.
fn update(c: &mut Connection, dir: &Path, files: BTreeMap<String, String>) -> Result<(), String> {
    let sized: Vec<(String, String, u64)> = files
        .into_iter()
        .filter_map(|(path, hash)| {
            let size = std::fs::metadata(dir.join(&path)).ok()?.len();
            Some((path, hash, size))
        })
        .collect();
    let mut fids = store::known(c).map_err(|e| e.to_string())?;
    let mut queued = HashSet::new();
    let jobs: Vec<Job> = sized
        .iter()
        .filter(|(_, h, s)| !fids.contains_key(&(h.clone(), *s)) && queued.insert((h, *s)))
        .map(|(path, hash, size)| Job {
            path: path.clone(),
            hash: hash.clone(),
            size: *size,
        })
        .collect();
    let batch: Vec<store::NewFile> = read_all(dir, &jobs).into_iter().flatten().collect();
    let written = store::write(c, &batch).map_err(|e| e.to_string())?;
    for (nf, fid) in batch.iter().zip(written) {
        fids.insert((nf.hash.clone(), nf.size), fid);
    }
    let rows: Vec<(String, i64)> = sized
        .into_iter()
        .filter_map(|(path, hash, size)| Some((path, *fids.get(&(hash, size))?)))
        .collect();
    store::set_checkout(c, &rows).map_err(|e| e.to_string())
}

/// Each job read and parsed, on up to 8 threads taking the next job as they finish one. None for
/// a file that couldn't be read.
fn read_all(dir: &Path, jobs: &[Job]) -> Vec<Option<store::NewFile>> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads = cores.min(8).min(jobs.len());
    if threads <= 1 {
        return jobs.iter().map(|j| read(dir, j)).collect();
    }
    let next = AtomicUsize::new(0);
    let mut done: HashMap<usize, Option<store::NewFile>> = HashMap::new();
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut got = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(job) = jobs.get(i) else {
                            return got;
                        };
                        got.push((i, read(dir, job)));
                    }
                })
            })
            .collect();
        for w in workers {
            // A worker that panicked leaves its files out: the next call tries them again.
            done.extend(w.join().unwrap_or_default());
        }
    });
    (0..jobs.len()).map(|i| done.remove(&i).flatten()).collect()
}

/// A file read and parsed, or skipped: too large, minified, or too slow to parse.
fn read(dir: &Path, job: &Job) -> Option<store::NewFile> {
    lang::for_path(&job.path)?;
    if job.size > LARGEST {
        return parsed(&job.path, &job.hash, &[], job.size);
    }
    let src = std::fs::read(dir.join(&job.path)).ok()?;
    // Read between git's look and now, the file may have changed: it is parsed at its next call.
    if src.len() as u64 != job.size {
        return None;
    }
    parsed(&job.path, &job.hash, &src, job.size)
}

/// The content `src` of a file at `path`, of `size` bytes, parsed for the store; only marked large
/// when it is over `LARGEST`.
fn parsed(path: &str, hash: &str, src: &[u8], size: u64) -> Option<store::NewFile> {
    let spec = lang::for_path(path)?;
    let mut nf = store::NewFile {
        hash: hash.to_string(),
        size,
        language: spec.name,
        status: "large",
        data: None,
    };
    if size > LARGEST {
        return Some(nf);
    }
    let lines = src.iter().filter(|b| **b == b'\n').count() + 1;
    if src.len() > 20_000 && src.len() / lines > 300 {
        nf.status = "minified";
        return Some(nf);
    }
    let Some(tree) = extract::parse(spec, src) else {
        nf.status = "slow";
        return Some(nf);
    };
    let x = extract::extract(spec, src, &tree);
    nf.status = if x.has_error { "errors" } else { "ok" };
    nf.data = Some(x);
    Some(nf)
}
