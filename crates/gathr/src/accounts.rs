//! Named accounts (0002, 0026): each bound to one engine and signed in on its own login folder.

use std::path::PathBuf;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::data::DataDir;
use crate::{Error, ids};

/// The design's name field takes this many characters.
const NAME_MAX: usize = 80;

#[derive(Debug, Clone, Serialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub engine: String,
    /// How it signs in when not by its engine's own sign-in: [`BEDROCK`], [`GEMINI`], [`LOCAL`]. None for Antigravity is a
    /// Google sign-in, which agy does and keeps in the account's folder.
    pub kind: Option<String>,
}

/// A Codex account on an Amazon Bedrock API key, which Codex keeps in the account's folder.
pub const BEDROCK: &str = "bedrock";
/// An Antigravity account on a Gemini API key, which Gathr keeps sealed: Antigravity keeps none on disk.
pub const GEMINI: &str = "gemini";
/// A Codex account on models that run on this computer, through Gathr's relay: it has no sign-in.
pub const LOCAL: &str = "local";

/// The engines Gathr runs, as accounts name them.
pub const ENGINES: [&str; 3] = ["claude", "codex", "antigravity"];

impl Account {
    pub fn bedrock(&self) -> bool {
        self.kind.as_deref() == Some(BEDROCK)
    }

    pub fn gemini(&self) -> bool {
        self.kind.as_deref() == Some(GEMINI)
    }

    pub fn local(&self) -> bool {
        self.kind.as_deref() == Some(LOCAL)
    }

    /// The engine's own folder for this account: `CLAUDE_CONFIG_DIR` for Claude Code. Named by
    /// id, so a rename never moves a login.
    pub fn folder(&self, data: &DataDir) -> PathBuf {
        folder(data, &self.id, &self.engine)
    }
}

pub fn folder(data: &DataDir, id: &str, engine: &str) -> PathBuf {
    data.path().join("accounts").join(id).join(engine)
}

/// Why an add or rename was turned down.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Blank,
    TooLong,
    Taken,
    Unknown,
    /// The engine has no driver.
    Engine,
    /// No such kind for the engine.
    Kind,
}

impl Refused {
    pub fn why(&self) -> &'static str {
        match self {
            Refused::Blank => "the name is blank",
            Refused::TooLong => "80 characters at most",
            Refused::Taken => "That name is taken.",
            Refused::Unknown => "no such account",
            Refused::Engine => "Choose Claude Code, Codex or Antigravity",
            Refused::Kind => {
                "Amazon Bedrock and local models are Codex accounts, and Gemini an Antigravity one"
            }
        }
    }
}

pub type Changed = Result<Result<Account, Refused>, Error>;

const COLUMNS: &str = "SELECT id, name, engine, kind FROM accounts";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: r.get(0)?,
        name: r.get(1)?,
        engine: r.get(2)?,
        kind: r.get(3)?,
    })
}

/// Every account, oldest first.
pub fn list(conn: &Connection) -> Result<Vec<Account>, Error> {
    let mut statement = conn.prepare(&format!("{COLUMNS} ORDER BY created_ts, id"))?;
    let accounts = statement.query_map([], row)?.collect::<Result<_, _>>()?;
    Ok(accounts)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<Account>, Error> {
    let found = conn
        .query_row(&format!("{COLUMNS} WHERE id = ?1"), [id], row)
        .optional()?;
    Ok(found)
}

pub fn add(conn: &Connection, engine: &str, name: &str, kind: Option<&str>) -> Changed {
    if !ENGINES.contains(&engine) {
        return Ok(Err(Refused::Engine));
    }
    if !matches!(
        (engine, kind),
        (_, None) | ("codex", Some(BEDROCK | LOCAL)) | ("antigravity", Some(GEMINI))
    ) {
        return Ok(Err(Refused::Kind));
    }
    let name = match checked(name) {
        Ok(name) => name,
        Err(refused) => return Ok(Err(refused)),
    };
    let account = Account {
        id: ids::span_id(),
        name: name.to_string(),
        engine: engine.to_string(),
        kind: kind.map(String::from),
    };
    let added = conn.execute(
        "INSERT INTO accounts (id, engine, name, name_key, created_ts, kind) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            account.id,
            account.engine,
            account.name,
            key(name),
            ids::now_us(),
            account.kind
        ],
    );
    taken_or(added.map(|_| account))
}

pub fn rename(conn: &Connection, id: &str, name: &str) -> Changed {
    let name = match checked(name) {
        Ok(name) => name,
        Err(refused) => return Ok(Err(refused)),
    };
    let renamed = conn.execute(
        "UPDATE accounts SET name = ?2, name_key = ?3 WHERE id = ?1",
        params![id, name, key(name)],
    );
    match taken_or(renamed)? {
        Ok(0) => Ok(Err(Refused::Unknown)),
        Ok(_) => Ok(get(conn, id)?.ok_or(Refused::Unknown)),
        Err(refused) => Ok(Err(refused)),
    }
}

/// What Gathr keeps sealed for the account (`seal.rs`), if anything.
pub fn sealed(conn: &Connection, id: &str) -> Result<Option<Vec<u8>>, Error> {
    let found = conn
        .query_row("SELECT sealed FROM accounts WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(found.flatten())
}

/// Keeps `sealed` for the account, or clears it with `None`.
pub fn set_sealed(conn: &Connection, id: &str, sealed: Option<&[u8]>) -> Result<(), Error> {
    conn.execute(
        "UPDATE accounts SET sealed = ?2 WHERE id = ?1",
        params![id, sealed],
    )?;
    Ok(())
}

/// The name an account's sealed sign-in is kept under (the Keychain's item on a Mac).
pub fn sealed_as(id: &str) -> String {
    format!("{id} account")
}

/// Whether there was such an account.
pub fn remove(conn: &Connection, id: &str) -> Result<bool, Error> {
    Ok(conn.execute("DELETE FROM accounts WHERE id = ?1", [id])? > 0)
}

pub(crate) fn checked(name: &str) -> Result<&str, Refused> {
    let name = name.trim();
    match name.chars().count() {
        0 => Err(Refused::Blank),
        n if n > NAME_MAX => Err(Refused::TooLong),
        _ => Ok(name),
    }
}

/// Names are unique, ignoring case in any script (Équipe is équipe), so a picker never shows two
/// the same.
pub(crate) fn key(name: &str) -> String {
    name.to_lowercase()
}

/// SQLite reports every broken rule as a constraint failure: only the unique name index is a
/// taken name (the id is the primary key, its own code).
pub(crate) fn taken_or<T>(done: rusqlite::Result<T>) -> Result<Result<T, Refused>, Error> {
    match done {
        Ok(value) => Ok(Ok(value)),
        Err(rusqlite::Error::SqliteFailure(e, _))
            if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
        {
            Ok(Err(Refused::Taken))
        }
        Err(e) => Err(e.into()),
    }
}
