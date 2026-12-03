//! A project's or a chat's store: one SQLite file apart from `gathr.db`, holding nothing that can't be made
//! again from the code. Rows are keyed by file content, git's blob hash and the size on disk (with
//! line endings converted, one blob can be two forms on disk), so every checkout holding the same
//! content shares them. A store of another version, or one that won't open, is made again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use rusqlite::{Connection, params};

use super::extract::Extracted;

/// Raised when the tables or what goes in them change: an older store is then made again.
const VERSION: i64 = 3;

/// Content no checkout has had for this many days is removed.
const KEPT_DAYS: i64 = 30;

const SCHEMA: &str = "
CREATE TABLE files (
    fid INTEGER PRIMARY KEY,
    hash TEXT NOT NULL,
    size INTEGER NOT NULL,
    language TEXT NOT NULL,
    status TEXT NOT NULL,
    seen INTEGER NOT NULL,
    UNIQUE (hash, size)
);
CREATE TABLE symbols (
    fid INTEGER NOT NULL,
    id INTEGER NOT NULL,
    parent INTEGER,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    name_path TEXT NOT NULL,
    start_byte INTEGER NOT NULL,
    end_byte INTEGER NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    signature TEXT NOT NULL,
    own INTEGER NOT NULL,
    PRIMARY KEY (fid, id)
) WITHOUT ROWID;
CREATE INDEX symbols_name ON symbols (name);
CREATE TABLE names (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
CREATE TABLE uses (
    name INTEGER NOT NULL,
    fid INTEGER NOT NULL,
    line INTEGER NOT NULL,
    in_symbol INTEGER,
    PRIMARY KEY (name, fid, line)
) WITHOUT ROWID;
";

/// One writer at a time per store: the lock for the store at `path`.
pub fn lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut all = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    all.entry(path.to_path_buf()).or_default().clone()
}

/// Today, in days since 1970.
fn today() -> i64 {
    crate::ids::now_us() / 86_400_000_000
}

/// The store at `path`, made if it isn't there, made again if it's of another version or broken,
/// with content no checkout has had for 30 days removed.
pub fn open(path: &Path) -> Result<Connection, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{} wasn't made: {e}", dir.display()))?;
    }
    let c = match ready(path) {
        Ok(c) => c,
        Err(_) => {
            remove(path);
            ready(path).map_err(|e| format!("the code index didn't open: {e}"))?
        }
    };
    let old = today() - KEPT_DAYS;
    let stale: bool = c
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM files WHERE seen < ?1)",
            [old],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if stale {
        c.execute_batch(&format!(
            "BEGIN;
             DELETE FROM symbols WHERE fid IN (SELECT fid FROM files WHERE seen < {old});
             DELETE FROM uses WHERE fid IN (SELECT fid FROM files WHERE seen < {old});
             DELETE FROM files WHERE seen < {old};
             COMMIT;"
        ))
        .map_err(|e| e.to_string())?;
    }
    Ok(c)
}

/// Removes the store at `path` and the files SQLite keeps beside it.
pub fn remove(path: &Path) {
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{end}", path.display()));
    }
}

/// Opened and of this version, made new when empty; an error for any other.
fn ready(path: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(path)?;
    c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
    let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == VERSION {
        return Ok(c);
    }
    let tables: i64 = c.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
    if version != 0 || tables != 0 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    c.execute_batch(&format!(
        "BEGIN; {SCHEMA} PRAGMA user_version = {VERSION}; COMMIT;"
    ))?;
    Ok(c)
}

/// The file id of each content stored, by hash and size.
pub fn known(c: &Connection) -> rusqlite::Result<HashMap<(String, u64), i64>> {
    let mut st = c.prepare("SELECT hash, size, fid FROM files")?;
    let rows = st.query_map([], |r| {
        Ok(((r.get(0)?, r.get::<_, i64>(1)? as u64), r.get(2)?))
    })?;
    rows.collect()
}

/// Content read for the store: what was found in it, or why it was skipped.
pub struct NewFile {
    pub hash: String,
    pub size: u64,
    pub language: &'static str,
    pub status: &'static str,
    pub data: Option<Extracted>,
}

/// Writes `batch` in one transaction: each one's file id, in order.
pub fn write(c: &mut Connection, batch: &[NewFile]) -> rusqlite::Result<Vec<i64>> {
    let tx = c.transaction()?;
    let mut fids = Vec::new();
    {
        let mut file = tx.prepare(
            "INSERT INTO files (hash, size, language, status, seen) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        let mut symbol = tx.prepare(
            "INSERT INTO symbols (fid, id, parent, kind, name, name_path, start_byte, end_byte,
             start_line, end_line, signature, own)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )?;
        let mut used =
            tx.prepare("INSERT INTO uses (name, fid, line, in_symbol) VALUES (?1, ?2, ?3, ?4)")?;
        let mut add_name = tx.prepare("INSERT OR IGNORE INTO names (name) VALUES (?1)")?;
        let mut name_id = tx.prepare("SELECT id FROM names WHERE name = ?1")?;
        let mut ids: HashMap<String, i64> = HashMap::new();
        let today = today();
        for nf in batch {
            let row = params![nf.hash, nf.size as i64, nf.language, nf.status, today];
            file.execute(row)?;
            let fid = tx.last_insert_rowid();
            fids.push(fid);
            let Some(x) = &nf.data else {
                continue;
            };
            for s in &x.symbols {
                symbol.execute(params![
                    fid,
                    s.id as i64,
                    s.parent.map(|p| p as i64),
                    s.kind,
                    s.name,
                    s.name_path,
                    s.start_byte as i64,
                    s.end_byte as i64,
                    s.start_line as i64,
                    s.end_line as i64,
                    s.signature,
                    s.own
                ])?;
            }
            for u in &x.uses {
                let id = match ids.get(&u.name) {
                    Some(id) => *id,
                    None => {
                        add_name.execute([&u.name])?;
                        let id: i64 = name_id.query_row([&u.name], |r| r.get(0))?;
                        ids.insert(u.name.clone(), id);
                        id
                    }
                };
                let at = u.in_symbol.map(|p| p as i64);
                used.execute(params![id, fid, u.line as i64, at])?;
            }
        }
    }
    tx.commit()?;
    Ok(fids)
}

/// The caller's checkout as the table `co(path, fid)` the queries join, and its content marked as
/// seen today (written once a day at most).
pub fn set_checkout(c: &Connection, rows: &[(String, i64)]) -> rusqlite::Result<()> {
    c.execute_batch(
        "DROP TABLE IF EXISTS temp.co;
         CREATE TEMP TABLE co (path TEXT PRIMARY KEY, fid INTEGER NOT NULL);
         BEGIN;",
    )?;
    {
        let mut st = c.prepare("INSERT INTO temp.co (path, fid) VALUES (?1, ?2)")?;
        for (path, fid) in rows {
            st.execute(params![path, fid])?;
        }
    }
    c.execute(
        "UPDATE files SET seen = ?1 WHERE seen < ?1 AND fid IN (SELECT fid FROM temp.co)",
        [today()],
    )?;
    c.execute_batch("COMMIT; CREATE INDEX temp.co_fid ON co (fid);")
}
