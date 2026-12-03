//! `code_changes`: what agents changed in their checkouts against each one's main line, as
//! `crate::changes` lists it, told by symbol. A changed file's version at the merge-base is found in
//! the store by its blob, most often there already because some checkout holds it unchanged; else
//! it is read from that checkout's git and stored as any content is.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};

use super::answer::{MOST, cut, relative, under};
use super::{LARGEST, indexed, store};
use crate::changes::{Change, File, Kind, MOST_FILES};
use crate::platform::env::Vars;

const LIMIT: Duration = Duration::from_secs(30);

/// The most characters of paths or hashes one git call is given: Windows takes a command line of
/// 32,767.
const ARGS: usize = 20_000;

/// The most checkouts of one agent compared in one call, besides its Gathr worktree: its newest.
pub const CHECKOUTS: usize = 5;

/// An agent's checkout: the name the answer gives it ("You" for the caller's), its folder, and
/// whether the answer names the folder: one that isn't the agent's Gathr worktree.
pub struct Tree {
    pub name: String,
    pub dir: PathBuf,
    pub named: bool,
}

/// A checkout's change, and what tells it by symbol.
struct Read {
    name: String,
    dir: PathBuf,
    named: bool,
    change: Result<Change, String>,
    /// Its changed files of an indexed language as they are now: path and blob hash.
    now: BTreeMap<String, String>,
    /// The blob and size at the base of each changed file it compares, by its path there.
    base: HashMap<String, (String, u64)>,
    /// git's environment in its folder.
    env: Vars,
}

/// What the checkouts `trees` changed, in their order, with the symbols new, changed or gone in
/// each file, from the store at `store`; only files `within` (a file or folder, from `home` or a
/// full path in it). A checkout whose repository has no main line of its own is counted from the
/// project at `project` (`changes::list`), or with none from its own HEAD. With one tree, a file's
/// signatures too.
pub async fn changes(
    store: &Path,
    project: Option<&Path>,
    trees: Vec<Tree>,
    within: Option<&str>,
    home: &Path,
) -> Result<String, String> {
    let within = within.map(|w| relative(home, w)).transpose()?;
    let one = trees.len() == 1;
    Ok(fitted(
        compared(store, project, trees, within, one).await?,
        one,
    ))
}

/// What the checkouts `trees` of one agent changed, as `changes` tells them but without signatures
/// or the first line of one not `named` (its Gathr worktree), in about `room` characters: in full,
/// else with a count of symbols per file, cut with how many files were left out; and how many files
/// they changed. Empty when they changed none. A named checkout whose change wasn't read is left
/// out; the Gathr worktree's fails the call.
pub async fn yours(
    store: &Path,
    project: Option<&Path>,
    trees: Vec<Tree>,
    room: usize,
) -> Result<(String, usize), String> {
    let mut parts = Vec::new();
    for told in compared(store, project, trees, None, false).await? {
        match (told.files, told.named) {
            (0, false) => return Err(told.full.concat()),
            (0, true) => {}
            _ => parts.push(told),
        }
    }
    let size = |lines: &[String]| lines.iter().map(|l| l.len() + 1).sum::<usize>();
    let lines = |t: &Told, short: bool| {
        let all = if short { &t.short } else { &t.full };
        all[usize::from(!t.named)..].to_vec()
    };
    let full: Vec<String> = parts.iter().flat_map(|t| lines(t, false)).collect();
    let files = parts.iter().map(|t| t.files).sum();
    if size(&full) <= room {
        return Ok((full.join("\n"), files));
    }
    let short: Vec<String> = parts.iter().flat_map(|t| lines(t, true)).collect();
    let mut out = Vec::new();
    for (i, line) in short.iter().enumerate() {
        // Room for the last line.
        if i > 0 && size(&out) + line.len() + 20 > room {
            out.push(format!("  … {} more files", short.len() - i));
            break;
        }
        out.push(line.clone());
    }
    Ok((out.join("\n"), files))
}

/// Each checkout's part, `sigs`: with a file's signatures when it is the only one changed.
async fn compared(
    store: &Path,
    project: Option<&Path>,
    trees: Vec<Tree>,
    within: Option<String>,
    sigs: bool,
) -> Result<Vec<Told>, String> {
    let mut set = tokio::task::JoinSet::new();
    for (i, tree) in trees.into_iter().enumerate() {
        let (project, within) = (project.map(Path::to_path_buf), within.clone());
        set.spawn(async move { (i, read(project.as_deref(), tree, within.as_deref()).await) });
    }
    let mut reads = Vec::new();
    while let Some(done) = set.join_next().await {
        reads.push(done.map_err(|e| format!("a checkout wasn't read: {e}"))?);
    }
    reads.sort_by_key(|(i, _)| *i);
    let reads: Vec<Read> = reads.into_iter().map(|(_, r)| r).collect();
    let all: Vec<_> = reads
        .iter()
        .flat_map(|r| r.base.values().cloned())
        .collect();
    let path = store.to_path_buf();
    let missing = tokio::task::spawn_blocking(move || missing(&path, all))
        .await
        .map_err(|e| format!("the code index failed: {e}"))??;
    // Each blob from the first checkout whose base holds it: another repository has its own.
    let (mut asked, mut taken) = (tokio::task::JoinSet::new(), HashSet::new());
    for r in &reads {
        let wanted: Vec<(String, u64)> = (missing.iter())
            .filter(|b| r.base.values().any(|own| own == *b) && taken.insert(b.0.clone()))
            .cloned()
            .collect();
        let (dir, env) = (r.dir.clone(), r.env.clone());
        asked.spawn(async move { blobs(&dir, &env, &wanted).await });
    }
    let mut blobs = HashMap::new();
    while let Some(got) = asked.join_next().await {
        blobs.extend(got.map_err(|e| format!("a checkout wasn't read: {e}"))?);
    }
    let store = store.to_path_buf();
    tokio::task::spawn_blocking(move || told(&store, reads, &missing, blobs, sigs))
        .await
        .map_err(|e| format!("the code index failed: {e}"))?
}

/// A checkout's change, of files `within` only, and the blobs that tell it by symbol: none when it
/// changed nothing there. git's environment is worked out once for all its calls.
async fn read(project: Option<&Path>, tree: Tree, within: Option<&str>) -> Read {
    let mut read = Read {
        name: tree.name,
        dir: tree.dir,
        named: tree.named,
        change: Err(String::new()),
        now: BTreeMap::new(),
        base: HashMap::new(),
        env: Vars::new(),
    };
    let listed = match crate::files::git_env(&read.dir, std::env::vars_os().collect()).await {
        Ok(env) => {
            read.env = env;
            // With no project, the checkout is its own: from its origin/HEAD, else its HEAD.
            let project = project.unwrap_or(&read.dir);
            let listed = crate::changes::list_with(project, &read.dir, MOST_FILES, &read.env);
            listed.await.map_err(|e| e.to_string())
        }
        Err(e) => Err(e),
    };
    let mut change = match listed {
        Ok(change) => change,
        Err(e) => {
            read.change = Err(e);
            return read;
        }
    };
    change.files.retain(|f| {
        under(&f.path, within) || (f.from.as_deref()).is_some_and(|w| under(w, within))
    });
    let now: Vec<String> = (change.files.iter())
        .filter(|f| f.kind != Kind::Deleted && !f.binary && indexed(&f.path))
        .map(|f| f.path.clone())
        .collect();
    let (mut was, mut chars) = (Vec::new(), 0);
    for f in &change.files {
        let path = f.from.as_deref().unwrap_or(&f.path);
        let compared = matches!(f.kind, Kind::Changed | Kind::Renamed) && !f.binary;
        if compared && indexed(path) && chars + path.len() < ARGS {
            chars += path.len() + 1;
            was.push(path.to_string());
        }
    }
    let (hashed, listed) = tokio::join!(
        hashes(&read.dir, &read.env, &now),
        ls_tree(&read.dir, &read.env, &change.base, &was)
    );
    match (hashed, listed) {
        (Ok(hashed), Ok(listed)) => {
            read.now = hashed;
            read.base = listed;
            read.change = Ok(change);
        }
        (Err(e), _) | (_, Err(e)) => read.change = Err(e),
    }
    read
}

/// The blob each of `paths` has on the disk now, as git hashes it, by path.
async fn hashes(
    dir: &Path,
    env: &Vars,
    paths: &[String],
) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for paths in super::checkout::chunks(paths) {
        let mut args = vec!["hash-object", "--"];
        args.extend(paths.iter().map(String::as_str));
        let hashes = crate::worktree::git_printed(env, dir, &args, LIMIT).await?;
        for (path, hash) in paths.iter().zip(hashes.lines()) {
            out.insert(path.clone(), hash.trim().to_string());
        }
    }
    Ok(out)
}

/// The blob and size of each of `paths` at `base`, by path.
async fn ls_tree(
    dir: &Path,
    env: &Vars,
    base: &str,
    paths: &[String],
) -> Result<HashMap<String, (String, u64)>, String> {
    if paths.is_empty() {
        return Ok(HashMap::new());
    }
    let mut args = vec!["--literal-pathspecs", "ls-tree", "-l", "-z", base, "--"];
    args.extend(paths.iter().map(String::as_str));
    let listed = crate::worktree::git_printed(env, dir, &args, LIMIT).await?;
    let mut out = HashMap::new();
    for rec in listed.split('\0').filter(|r| !r.is_empty()) {
        let Some((meta, path)) = rec.split_once('\t') else {
            continue;
        };
        let m: Vec<&str> = meta.split_whitespace().collect();
        if let [_, "blob", hash, size] = m[..]
            && let Ok(size) = size.parse()
        {
            out.insert(path.to_string(), (hash.to_string(), size));
        }
    }
    Ok(out)
}

/// Of `blobs`, those the store has in no form, each once.
fn missing(store: &Path, blobs: Vec<(String, u64)>) -> Result<Vec<(String, u64)>, String> {
    let lock = store::lock(store);
    let _one_writer = lock.lock().unwrap_or_else(|e| e.into_inner());
    let c = store::open(store)?;
    let known = store::known(&c).map_err(|e| e.to_string())?;
    let known: HashSet<&String> = known.keys().map(|(hash, _)| hash).collect();
    let mut seen = HashSet::new();
    let blobs = blobs
        .into_iter()
        .filter(|(h, _)| !known.contains(h) && seen.insert(h.clone()));
    Ok(blobs.collect())
}

/// The content of `blobs` under `LARGEST`, read from the git of the checkout at `dir` in one call,
/// by hash; none when git fails or a blob isn't UTF-8 (git's output is read as text, so the sizes
/// no longer split it).
async fn blobs(dir: &Path, env: &Vars, blobs: &[(String, u64)]) -> HashMap<String, Vec<u8>> {
    let mut wanted: Vec<&(String, u64)> = blobs.iter().filter(|(_, s)| *s <= LARGEST).collect();
    wanted.truncate(ARGS / 41);
    if wanted.is_empty() {
        return HashMap::new();
    }
    let mut args = vec!["show", "--no-textconv"];
    args.extend(wanted.iter().map(|(h, _)| h.as_str()));
    let shown = crate::worktree::git_printed(env, dir, &args, LIMIT).await;
    let Ok(shown) = shown.map(String::into_bytes) else {
        return HashMap::new();
    };
    if shown.len() as u64 != wanted.iter().map(|(_, s)| s).sum::<u64>() {
        return HashMap::new();
    }
    let mut at = 0;
    let mut out = HashMap::new();
    for (hash, size) in wanted {
        let end = at + *size as usize;
        out.insert(hash.clone(), shown[at..end].to_vec());
        at = end;
    }
    out
}

/// A symbol of one version of a file.
#[derive(Clone)]
pub(super) struct Sym {
    pub id: i64,
    pub parent: Option<i64>,
    pub kind: String,
    pub name_path: String,
    pub lines: (i64, i64),
    pub signature: String,
    pub own: i64,
}

#[derive(Debug, PartialEq)]
pub(super) enum What {
    New,
    Changed,
    Gone,
}

/// A symbol new, changed or gone: as it is now (as it was, for a gone one), and before, for a
/// changed one.
pub(super) struct Diff {
    pub what: What,
    pub sym: Sym,
    pub before: Option<Sym>,
}

/// What differs between `base` and `now`, two versions of a file's symbols. Symbols of one name path
/// and kind are compared as a group: those whose own text is in both versions are the same; of the
/// rest, in the file's order, the first before and the first now are one symbol changed, and so on,
/// and what is left over is new or gone. A new symbol inside a new one, or a gone one inside a gone
/// one, goes with it. Changed and new come in the order of the file now, then the gone.
pub(super) fn compare(base: &[Sym], now: &[Sym]) -> Vec<Diff> {
    let mut groups: BTreeMap<_, (Vec<&Sym>, Vec<&Sym>)> = BTreeMap::new();
    for s in base {
        groups.entry((&s.name_path, &s.kind)).or_default().0.push(s);
    }
    for s in now {
        groups.entry((&s.name_path, &s.kind)).or_default().1.push(s);
    }
    let mut out = Vec::new();
    for (mut was, mut is) in groups.into_values() {
        is.retain(|n| match was.iter().position(|b| b.own == n.own) {
            Some(i) => {
                was.remove(i);
                false
            }
            None => true,
        });
        let paired = was.len().min(is.len());
        for (b, n) in was.drain(..paired).zip(is.drain(..paired)) {
            let (sym, before) = (n.clone(), Some(b.clone()));
            out.push(Diff {
                what: What::Changed,
                sym,
                before,
            });
        }
        let new = is.into_iter().map(|s| (What::New, s));
        for (what, s) in new.chain(was.into_iter().map(|s| (What::Gone, s))) {
            let sym = s.clone();
            out.push(Diff {
                what,
                sym,
                before: None,
            });
        }
    }
    let ids = |what: What| -> HashSet<i64> {
        (out.iter().filter(|d| d.what == what))
            .map(|d| d.sym.id)
            .collect()
    };
    let (new, gone) = (ids(What::New), ids(What::Gone));
    out.retain(|d| match (&d.what, d.sym.parent) {
        (What::New, Some(p)) => !new.contains(&p),
        (What::Gone, Some(p)) => !gone.contains(&p),
        _ => true,
    });
    out.sort_by_key(|d| (d.what == What::Gone, d.sym.lines.0));
    out
}

/// A file's symbols in the store, in order.
fn syms(c: &Connection, fid: i64) -> rusqlite::Result<Vec<Sym>> {
    let mut st = c.prepare_cached(
        "SELECT id, parent, kind, name_path, start_line, end_line, signature, own FROM symbols
         WHERE fid = ?1 ORDER BY id",
    )?;
    let rows = st.query_map([fid], |r| {
        Ok(Sym {
            id: r.get(0)?,
            parent: r.get(1)?,
            kind: r.get(2)?,
            name_path: r.get(3)?,
            lines: (r.get(4)?, r.get(5)?),
            signature: r.get(6)?,
            own: r.get(7)?,
        })
    })?;
    rows.collect()
}

/// A stored file's id, when its symbols were read: not one skipped as large, minified or slow.
fn read_fid(c: &Connection, sql: &str, key: &str) -> rusqlite::Result<Option<i64>> {
    let found: Option<(i64, String)> = c
        .query_row(sql, [key], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(found
        .filter(|(_, status)| matches!(status.as_str(), "ok" | "errors"))
        .map(|(f, _)| f))
}

/// The answer, from the store brought up to date with the blobs read and each worktree's files.
fn told(
    store: &Path,
    reads: Vec<Read>,
    missing: &[(String, u64)],
    blobs: HashMap<String, Vec<u8>>,
    sigs: bool,
) -> Result<Vec<Told>, String> {
    let lock = store::lock(store);
    let _one_writer = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut c = store::open(store)?;
    let db = |e: rusqlite::Error| e.to_string();
    // A blob read from git is keyed as a checkout with LF endings keys it, its bytes being the
    // same: its hash and git's size. A CRLF form is other bytes, keyed by its own size, and both
    // forms' symbols compare the same (`extract::own`).
    let mut paths: HashMap<&String, &str> = HashMap::new();
    for r in &reads {
        for (path, blob) in &r.base {
            paths.insert(&blob.0, path);
        }
    }
    let batch: Vec<store::NewFile> = (missing.iter())
        .filter_map(|(hash, size)| {
            let src = blobs.get(hash);
            if src.is_none() && *size <= LARGEST {
                return None;
            }
            let src = src.map_or(&[][..], Vec::as_slice);
            super::parsed(paths.get(hash)?, hash, src, *size)
        })
        .collect();
    store::write(&mut c, &batch).map_err(db)?;
    let by_blob = "SELECT fid, status FROM files WHERE hash = ?1 ORDER BY fid LIMIT 1";
    let in_co = "SELECT f.fid, f.status FROM co JOIN files f ON f.fid = co.fid WHERE co.path = ?1";
    let mut agents = Vec::new();
    for r in reads {
        let change = match r.change {
            Ok(change) => change,
            Err(e) => {
                agents.push(Told::failed(r.name, r.named.then_some(&r.dir), e));
                continue;
            }
        };
        let files: Vec<File> = change.files;
        if files.is_empty() {
            continue;
        }
        super::update(&mut c, &r.dir, r.now)
            .map_err(|e| format!("the code index wasn't updated: {e}"))?;
        let at = r.named.then_some(&r.dir);
        let mut told = Told::new(r.name, at, change.branch, files.len(), change.more);
        let sigs = sigs && files.len() == 1;
        for f in files {
            let mut diffs = None;
            if f.kind != Kind::Deleted && !f.binary && indexed(&f.path) {
                let now = read_fid(&c, in_co, &f.path).map_err(db)?;
                let was = match f.kind {
                    Kind::New => Some(None),
                    _ => {
                        let blob = r.base.get(f.from.as_ref().unwrap_or(&f.path));
                        let fid = blob
                            .map(|(hash, _)| read_fid(&c, by_blob, hash))
                            .transpose()
                            .map_err(db)?;
                        fid.flatten().map(Some)
                    }
                };
                if let (Some(now), Some(was)) = (now, was) {
                    let base = match was {
                        Some(fid) => syms(&c, fid).map_err(db)?,
                        None => Vec::new(),
                    };
                    diffs = Some(compare(&base, &syms(&c, now).map_err(db)?));
                }
            }
            told.file(&f, diffs, sigs);
        }
        agents.push(told);
    }
    Ok(agents)
}

/// One checkout's part of the answer: in full, and with a count of symbols per file; how many files
/// it changed, none when they weren't read; and whether it names the checkout's folder.
struct Told {
    full: Vec<String>,
    short: Vec<String>,
    files: usize,
    named: bool,
}

impl Told {
    fn new(name: String, at: Option<&PathBuf>, branch: String, files: usize, more: bool) -> Self {
        let count = match (files, more) {
            (_, true) => format!("over {files} files"),
            (1, _) => "1 file".into(),
            _ => format!("{files} files"),
        };
        let head = format!("{}, on {branch}, {count}:", who(name, at));
        Told {
            full: vec![head.clone()],
            short: vec![head],
            files,
            named: at.is_some(),
        }
    }

    fn failed(name: String, at: Option<&PathBuf>, why: String) -> Self {
        let line = format!("{}: its changes weren't read: {why}", who(name, at));
        Told {
            full: vec![line.clone()],
            short: vec![line],
            files: 0,
            named: at.is_some(),
        }
    }

    fn file(&mut self, f: &File, diffs: Option<Vec<Diff>>, sigs: bool) {
        let mut head = format!("  {}", f.path);
        match (f.kind, f.binary) {
            (Kind::Deleted, _) => head.push_str(" deleted"),
            (_, true) => head.push_str(" binary"),
            (kind, false) => {
                head.push_str(&format!(" +{} -{}", f.added, f.removed));
                if kind == Kind::New {
                    head.push_str(" new");
                }
            }
        }
        if let Some(from) = &f.from {
            head.push_str(&format!(" from {from}"));
        }
        let Some(diffs) = diffs else {
            self.full.push(head.clone());
            self.short.push(head);
            return;
        };
        if diffs.is_empty() {
            head.push_str(", only outside symbols");
            self.full.push(head.clone());
            self.short.push(head);
            return;
        }
        let n = diffs.len();
        self.short.push(format!(
            "{head}: {n} symbol{}",
            if n == 1 { "" } else { "s" }
        ));
        self.full.push(head);
        for d in diffs {
            let (s, lines) = (&d.sym, |s: &Sym| s.lines.1 - s.lines.0 + 1);
            let line = match (&d.what, &d.before) {
                (What::Changed, Some(b)) => {
                    format!(
                        "    changed {} {} {} -> {} lines",
                        s.kind,
                        s.name_path,
                        lines(b),
                        lines(s)
                    )
                }
                (What::New, _) => format!("    new {} {} {} lines", s.kind, s.name_path, lines(s)),
                _ => format!("    gone {} {}", s.kind, s.name_path),
            };
            self.full.push(line);
            if let Some(b) = d.before.filter(|b| sigs && b.signature != s.signature) {
                self.full.push(format!("      was {}", b.signature));
                self.full.push(format!("      now {}", s.signature));
            }
        }
    }
}

/// The agent's name, and the checkout's folder when it is named.
fn who(name: String, at: Option<&PathBuf>) -> String {
    match (name.is_empty(), at) {
        (_, None) => name,
        (true, Some(at)) => format!("In {}", at.display()),
        (false, Some(at)) => format!("{name}, in {}", at.display()),
    }
}

/// The agents' parts, in full when they fit in about `MOST` characters. Else, with one agent, cut;
/// with several, each with its files and a count of symbols per file, in equal shares when even
/// that doesn't fit, so none is left out.
fn fitted(agents: Vec<Told>, one: bool) -> String {
    if agents.is_empty() {
        return "No changes against the main line.".into();
    }
    let size = |lines: &[String]| lines.iter().map(|l| l.len() + 1).sum::<usize>();
    let full: Vec<String> = agents.iter().flat_map(|a| a.full.clone()).collect();
    if size(&full) <= MOST || one {
        return cut(full, "ask again with in: a folder or file");
    }
    let tail =
        "Too long to list each symbol: ask again with of: a name, or in: a folder.".to_string();
    let short: Vec<String> = agents.iter().flat_map(|a| a.short.clone()).collect();
    if size(&short) + tail.len() <= MOST {
        return [short, vec![tail]].concat().join("\n");
    }
    let share = (MOST - tail.len()) / agents.len();
    let mut out = Vec::new();
    for a in agents {
        let mut used = 0;
        for (i, line) in a.short.iter().enumerate() {
            if i > 0 && used + line.len() > share {
                out.push(format!("  … {} more files", a.short.len() - i));
                break;
            }
            used += line.len() + 1;
            out.push(line.clone());
        }
    }
    out.push(tail);
    out.join("\n")
}
