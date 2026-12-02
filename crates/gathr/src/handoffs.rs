//! Messages between agents, counted (0010's hand-off counter): `@Name` in an agent's words when its
//! turn ends (0081), or a quote of a member's line (`> Name: …`). Each is a record, never memory: its depth is the sender's chain plus one, and a
//! chain starts over after the person writes in the chat, or after the line that paused it at the limit. Past the limit the chat pauses,
//! and what it named waits for Resume.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::Error;

/// The limit until the person picks another (Settings > General).
pub const DEFAULT_LIMIT: i64 = 50;
const KEY: &str = "handoff_limit";
/// How a limit of none is saved: the settings table holds text.
const NO_LIMIT: &str = "none";
/// The pause line at the limit, around the limit: `paused_line`, and how `record` finds it.
const PAUSED: (&str, &str) = (
    "Paused after ",
    " agent messages in a row. Resume to carry on.",
);
/// How every pause line ends, this one and a time limit's (`paused_after`).
const RESUME: &str = ". Resume to carry on.";

/// The lowest limit the person may pick: 25. `GATHR_HANDOFF_MIN` lowers it in debug builds, for tests that reach
/// the limit quickly.
fn least() -> i64 {
    #[cfg(debug_assertions)]
    if let Some(n) = std::env::var("GATHR_HANDOFF_MIN")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return n;
    }
    25
}

/// The hand-offs a chain may reach before the chat pauses, or `None` for no limit. One saved under the lowest
/// reads as the lowest.
pub fn limit(conn: &Connection) -> Result<Option<i64>, Error> {
    let saved: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [KEY], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(match saved.as_deref() {
        None => Some(DEFAULT_LIMIT),
        Some(NO_LIMIT) => None,
        Some(n) => Some(n.parse().unwrap_or(DEFAULT_LIMIT).max(least())),
    })
}

/// Saves the limit: 25 to 1,000 hand-offs, or `None` for no limit.
pub fn set_limit(conn: &Connection, limit: Option<i64>) -> Result<(), Error> {
    let least = least();
    if limit.is_some_and(|n| !(least..=1000).contains(&n)) {
        return Err(Error::Refused(format!("Use {least} to 1000, or none")));
    }
    let value = limit.map_or(NO_LIMIT.to_string(), |n| n.to_string());
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![KEY, value],
    )?;
    Ok(())
}

/// A hand-off as recorded: its depth, and the limit it went past, if it did.
pub struct Counted {
    pub depth: i64,
    pub over: Option<i64>,
}

/// Records a message from `from` to `to` in the chat as a hand-off.
pub fn record(conn: &Connection, chat: &str, from: &str, to: &str) -> Result<Counted, Error> {
    // The person's words start a chain over, and so does the line that paused the chat at the limit: after
    // Resume, what it held counts from there.
    let person: Option<i64> = conn.query_row(
        "SELECT max(ts) FROM messages WHERE chat_id = ?1 AND role = 'user'",
        [chat],
        |r| r.get(0),
    )?;
    let person = person.unwrap_or(0);
    let paused: Option<i64> = conn.query_row(
        "SELECT max(ts) FROM messages WHERE chat_id = ?1 AND ts > ?2 AND role = 'gathr' AND body LIKE ?3",
        params![chat, person, format!("{}%{}", PAUSED.0, PAUSED.1)],
        |r| r.get(0),
    )?;
    let since = paused.unwrap_or(person);
    let chain: Option<i64> = conn.query_row(
        "SELECT max(depth) FROM handoffs WHERE chat_id = ?1 AND to_agent = ?2 AND created_ts > ?3",
        params![chat, from, since],
        |r| r.get(0),
    )?;
    let depth = chain.unwrap_or(0) + 1;
    conn.execute(
        "INSERT INTO handoffs (chat_id, from_agent, to_agent, depth, created_ts) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![chat, from, to, depth, crate::ids::now_us()],
    )?;
    let over = limit(conn)?.filter(|&n| depth > n);
    Ok(Counted { depth, over })
}

/// What the chat says when a chain goes past the limit and pauses it.
pub fn paused_line(limit: i64) -> String {
    format!("{}{limit}{}", PAUSED.0, PAUSED.1)
}

/// A pause line naming what the chat paused after: a time limit's (`timer`).
pub fn paused_after(what: &str) -> String {
    format!("{}{what}{RESUME}", PAUSED.0)
}

/// Whether a line of Gathr's paused its chat: at the limit, or at a time limit. History marks it (`paused`) for the
/// window, which draws it as a compaction's line.
pub fn is_paused_line(body: &str) -> bool {
    body.starts_with(PAUSED.0) && body.ends_with(RESUME)
}

/// A member an agent's words named (0081): what it is told, `{from}: {words}`, and the message of
/// those words, which Gathr's copy carries.
#[derive(Debug)]
pub struct Named {
    pub to: String,
    pub told: String,
    pub message: String,
    pub depth: i64,
}

/// The member a chain went past the limit at, and so paused the chat.
#[derive(Debug)]
pub struct Over {
    pub limit: i64,
    pub depth: i64,
    /// The pause line, as saved.
    pub line: Value,
}

/// Whom a turn's words woke.
#[derive(Debug, Default)]
pub struct Mentions {
    pub chat: String,
    pub from: String,
    pub named: Vec<Named>,
    pub over: Option<Over>,
    /// The chat's agents, when the words brought one in.
    pub joined: Option<Vec<crate::team::Member>>,
    /// In the assistant's chat, a line for each agent that joined it.
    pub stays: Vec<Value>,
}

/// The members `turn`'s words name with `@Name` (0081), then those of the chat whose line they quote
/// (`> Name: …`), but its own agent and, for a check, the lead it checks, each once and recorded as a
/// hand-off from the turn's agent. Its words are its last words (`room::last_words`), never its working notes. Past the limit the chat pauses and the line saying
/// so goes in the turn; that member and the rest are still named, and the pause holds their turns. In a chat with no project, an agent
/// of the person's from outside it joins it when named, while the chat has room. None in an archived
/// chat.
pub fn mentions(conn: &Connection, turn: &str, trace: &str) -> Result<Mentions, Error> {
    let found: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT chat_id, agent_id FROM turns WHERE id = ?1",
            [turn],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((chat, Some(from))) = found else {
        return Ok(Mentions::default());
    };
    let mut woke = Mentions {
        chat: chat.clone(),
        from: from.clone(),
        ..Mentions::default()
    };
    match crate::archive::archived(conn, &chat) {
        Ok(None) => {}
        Ok(Some(_)) | Err(Error::Refused(_)) => return Ok(woke),
        Err(e) => return Err(e),
    }
    let mut team = crate::team::members(conn, &chat)?;
    let Some(sender) = team.iter().find(|m| m.agent == from).cloned() else {
        return Ok(woke);
    };
    let inside = team.len();
    team.extend(outsiders(conn, &chat)?);
    let Some((message, words)) = crate::room::last_words(conn, turn)? else {
        return Ok(woke);
    };
    // A check's words reach the lead whose answer it checks in the lead's last word (0080): naming
    // the lead there wakes nobody.
    let lead: Option<String> = conn
        .prepare_cached(
            "SELECT a.agent_id FROM turns u JOIN turns a ON a.id = u.answers
             WHERE u.id = ?1 AND u.opened_by = 'check'",
        )?
        .query_row([turn], |r| r.get::<_, Option<String>>(0))
        .optional()?
        .flatten();
    let outside = &team[inside..];
    let mut woken = crate::team::mentioned(&team, &words);
    // A quote wakes only the chat's own: it never brings an agent in.
    for member in crate::team::quoted(&team[..inside], &words) {
        if !woken.iter().any(|m| m.agent == member.agent) {
            woken.push(member);
        }
    }
    for member in woken {
        if member.agent == from || lead.as_deref() == Some(member.agent.as_str()) {
            continue;
        }
        let joins = outside.iter().any(|o| o.agent == member.agent);
        if joins && !crate::team::seat(conn, &chat, &member.agent)? {
            continue;
        }
        if joins {
            woke.joined = Some(crate::team::members(conn, &chat)?);
            let line = crate::assistant::stay_in(conn, &chat, &member.agent, "joined")?;
            woke.stays.extend(line);
        }
        let counted = record(conn, &chat, &from, &member.agent)?;
        if let Some(limit) = counted.over {
            crate::pauses::pause(conn, "chat", &chat, false, trace)?;
            let line =
                crate::store::add_message(conn, &chat, turn, "gathr", "text", &paused_line(limit))?;
            woke.over = Some(Over {
                limit,
                depth: counted.depth,
                line,
            });
        }
        woke.named.push(Named {
            to: member.agent.clone(),
            told: format!("{}: {words}", sender.name),
            message: message.clone(),
            depth: counted.depth,
        });
    }
    Ok(woke)
}

/// The person's agents a chat with no project can bring in: every one not in it. None for a project's
/// chat, whose team is its team.
pub fn outsiders(conn: &Connection, chat: &str) -> Result<Vec<crate::team::Member>, Error> {
    let mut statement = conn.prepare_cached(
        "SELECT a.id, a.name FROM agents a JOIN chats c ON c.id = ?1 AND c.project IS NULL
         WHERE a.removed_ts IS NULL
           AND a.id NOT IN (SELECT agent_id FROM chat_members WHERE chat_id = ?1)
         ORDER BY a.created_ts, a.id",
    )?;
    let rows = statement.query_map([chat], |r| {
        Ok(crate::team::Member {
            agent: r.get(0)?,
            name: r.get(1)?,
            role: crate::team::Role::Member,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}
