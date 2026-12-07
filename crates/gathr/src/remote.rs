//! Remote control: the person's other computers, each running its own Gathr, paired with this one by a one-time code
//! made on one and pasted on the other. Here: the code, the paired computers as stored, and this computer's name and
//! system. The service's endpoint that carries them is `gathrd`'s `remote`.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params};
use serde_json::{Value, json};

use crate::Error;
use crate::ids::{hex, random, same};

/// How long a code works.
pub const CODE_LIFE_US: i64 = 10 * 60 * 1_000_000;
/// The wrong secrets a live code takes before it is cancelled.
const MOST_WRONG: u8 = 5;
/// The most a computer's name may be.
const MOST_NAME: usize = 64;
/// A code: this computer's endpoint id then the secret, each in hex.
const ID_LEN: usize = 64;
const CODE_LEN: usize = ID_LEN + 32;

/// This computer's system, as the other computer is told it.
pub const SYSTEM: &str = if cfg!(windows) {
    "windows"
} else if cfg!(target_os = "macos") {
    "macos"
} else {
    "linux"
};

/// This computer's name: Windows' computer name, elsewhere the host name without `.local`.
pub fn this_name() -> String {
    let found = match cfg!(windows) {
        true => std::env::var("COMPUTERNAME").ok(),
        false => {
            let mut command = std::process::Command::new("hostname");
            crate::platform::no_window(&mut command);
            let out = command.output().ok();
            out.and_then(|o| String::from_utf8(o.stdout).ok())
        }
    };
    let name = found.map(|n| n.trim().trim_end_matches(".local").to_string());
    match name.filter(|n| !n.is_empty()) {
        Some(name) => named(&name),
        None if cfg!(windows) => "PC".into(),
        None if cfg!(target_os = "macos") => "Mac".into(),
        None => "Computer".into(),
    }
}

/// A name or system another computer gave, on one line and kept short.
pub fn named(name: &str) -> String {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::text::cut(&name, MOST_NAME, false)
}

/// The live code, while there is one: it works once, until its time is up.
#[derive(Default)]
pub struct Codes(Option<Live>);

struct Live {
    secret: [u8; 16],
    until: i64,
    wrong: u8,
}

impl Codes {
    /// A new code for this computer's endpoint `id` (hex), in place of any before: the code and until when it works.
    pub fn make(&mut self, id: &str, now: i64) -> (String, i64) {
        let live = Live {
            secret: random(),
            until: now + CODE_LIFE_US,
            wrong: 0,
        };
        let made = (format!("{id}{}", hex(&live.secret)), live.until);
        self.0 = Some(live);
        made
    }

    pub fn live(&self, now: i64) -> bool {
        self.0.as_ref().is_some_and(|l| l.until > now)
    }

    /// Whether `secret` (hex) is the live code's: a match uses the code up, and the last wrong one it takes cancels it.
    pub fn take(&mut self, secret: &str, now: i64) -> bool {
        let Some(live) = self.0.as_mut().filter(|l| l.until > now) else {
            self.0 = None;
            return false;
        };
        if same(secret.as_bytes(), hex(&live.secret).as_bytes()) {
            self.0 = None;
            return true;
        }
        live.wrong += 1;
        if live.wrong >= MOST_WRONG {
            self.0 = None;
        }
        false
    }

    pub fn cancel(&mut self) {
        self.0 = None;
    }
}

/// A pasted code's two halves: the other computer's endpoint id and the secret, each in hex.
pub fn parse(code: &str) -> Option<(String, String)> {
    let code = code.trim().to_ascii_lowercase();
    let hex = code.len() == CODE_LEN && code.bytes().all(|b| b.is_ascii_hexdigit());
    hex.then(|| (code[..ID_LEN].to_string(), code[ID_LEN..].to_string()))
}

/// A paired computer as stored.
pub struct Computer {
    pub id: String,
    pub name: String,
    pub system: String,
}

/// Every paired computer, oldest first.
pub fn list(conn: &Connection) -> Result<Vec<Computer>, Error> {
    let mut stmt =
        conn.prepare_cached("SELECT id, name, system FROM computers ORDER BY added_ts, id")?;
    let rows = stmt.query_map([], |r| {
        Ok(Computer {
            id: r.get(0)?,
            name: r.get(1)?,
            system: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Keeps a computer that paired; one paired before takes its new name and system.
pub fn add(conn: &Connection, c: &Computer, now: i64) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO computers (id, name, system, added_ts) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, system = excluded.system",
        params![c.id, c.name, c.system, now],
    )?;
    Ok(())
}

/// Forgets a paired computer.
pub fn remove(conn: &Connection, id: &str) -> Result<(), Error> {
    match conn.execute("DELETE FROM computers WHERE id = ?1", [id])? {
        0 => Err(Error::Refused("That computer isn't paired.".into())),
        _ => Ok(()),
    }
}

/// Turns a chat's switch on or off (migration 0098): on, the chat is listed on the paired computers.
pub fn share(conn: &Connection, chat: &str, on: bool) -> Result<(), Error> {
    crate::archive::refuse_archived(conn, chat)?;
    conn.execute(
        "UPDATE chats SET remote = ?2 WHERE id = ?1",
        params![chat, on],
    )?;
    Ok(())
}

/// The chats a paired computer may open: each not archived with its switch on (the owner's pick, 2026-12-07).
pub fn reachable(conn: &Connection) -> Result<HashSet<String>, Error> {
    let mut stmt =
        conn.prepare_cached("SELECT id FROM chats WHERE remote = 1 AND archived_ts IS NULL")?;
    let ids = stmt.query_map([], |r| r.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

/// What the paired computers list, from the chat list's rows (`store::chats`, newest first): each with its switch on, as
/// `{id, title, project, working, needs, mark}` with its project's name. Other versions of Gathr read it: these six only.
pub fn shared(conn: &Connection, listed: &Value) -> Result<Value, Error> {
    let mut stmt = conn.prepare_cached(
        "SELECT c.id, p.name FROM chats c LEFT JOIN projects p ON p.id = c.project_id WHERE c.remote = 1",
    )?;
    let on: HashMap<String, Option<String>> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let chats: Vec<Value> = (listed.as_array().into_iter().flatten())
        .filter_map(|c| {
            let project = on.get(c["id"].as_str()?)?;
            Some(json!({ "id": c["id"], "title": c["title"], "project": project, "working": c["working"],
                "needs": c["needs"], "mark": c["mark"] }))
        })
        .collect();
    Ok(json!({ "chats": chats }))
}

/// A chat another computer shares, as last listed there: its project by name.
#[derive(Clone, PartialEq)]
pub struct Listed {
    pub id: String,
    pub title: String,
    pub project: Option<String>,
}

/// Every paired computer's shared chats as last listed, by computer id, in each one's order.
pub fn listed(conn: &Connection) -> Result<Vec<(String, Listed)>, Error> {
    let mut stmt = conn.prepare_cached(
        "SELECT computer_id, chat_id, title, project_name FROM remote_chats ORDER BY computer_id, rowid",
    )?;
    let rows = stmt.query_map([], |r| {
        let chat = Listed {
            id: r.get(1)?,
            title: r.get(2)?,
            project: r.get(3)?,
        };
        Ok((r.get(0)?, chat))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Keeps a computer's shared chats in place of those before, when they changed.
pub fn keep_listed(conn: &mut Connection, computer: &str, chats: &[Listed]) -> Result<(), Error> {
    let kept: Vec<Listed> = listed(conn)?
        .into_iter()
        .filter_map(|(c, chat)| (c == computer).then_some(chat))
        .collect();
    if kept == chats {
        return Ok(());
    }
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM remote_chats WHERE computer_id = ?1",
        [computer],
    )?;
    for chat in chats {
        tx.execute(
            "INSERT OR IGNORE INTO remote_chats (computer_id, chat_id, title, project_name) VALUES (?1, ?2, ?3, ?4)",
            params![computer, chat.id, chat.title, chat.project],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "4f1c2a7e9b3d5f60718293a4b5c6d7e8f9011223344556677889900aabbccdde";

    #[test]
    fn a_code_works_once_for_its_time_and_five_wrong_tries_cancel_it() {
        let mut codes = Codes::default();
        let (code, until) = codes.make(ID, 0);
        assert_eq!((code.len(), until), (CODE_LEN, CODE_LIFE_US));
        let (id, secret) = parse(&format!(" {} ", code.to_uppercase())).unwrap();
        assert_eq!(id, ID);
        assert!(parse(&code[1..]).is_none());

        assert!(codes.take(&secret, 1));
        assert!(!codes.take(&secret, 2), "a used code is refused");

        let (code, _) = codes.make(ID, 0);
        let (_, secret) = parse(&code).unwrap();
        assert!(
            !codes.take(&secret, CODE_LIFE_US),
            "an expired code is refused"
        );

        let (code, _) = codes.make(ID, 0);
        let (_, secret) = parse(&code).unwrap();
        let wrong = "0".repeat(32);
        for _ in 0..4 {
            assert!(!codes.take(&wrong, 1));
        }
        assert!(codes.live(1));
        assert!(!codes.take(&wrong, 1));
        assert!(!codes.live(1), "the fifth wrong try cancels it");
        assert!(!codes.take(&secret, 1));
    }

    #[test]
    fn shared_chats_are_replaced_when_they_change_and_go_with_their_computer() {
        let dir = std::env::temp_dir().join(format!("gathr-remote-{}", crate::ids::span_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut conn = crate::db::open(&dir.join("gathr.db")).unwrap();
        let computer = Computer {
            id: ID.into(),
            name: "Laptop".into(),
            system: "macos".into(),
        };
        add(&conn, &computer, 1).unwrap();
        let chat = |id: &str, project: Option<&str>| Listed {
            id: id.into(),
            title: format!("Chat {id}"),
            project: project.map(String::from),
        };
        let first = [chat("b", Some("Site")), chat("a", None)];
        keep_listed(&mut conn, ID, &first).unwrap();
        let shown = |conn: &Connection| -> Vec<Listed> {
            listed(conn).unwrap().into_iter().map(|(_, c)| c).collect()
        };
        assert!(shown(&conn) == first, "kept in the other computer's order");
        keep_listed(&mut conn, ID, &first[1..]).unwrap();
        assert!(shown(&conn) == first[1..]);
        remove(&conn, ID).unwrap();
        assert!(shown(&conn).is_empty());
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
