//! An agent's wait with a check (`wait`, migration 0091): it waits in its chat for something that takes time, and Gathr
//! runs the check, a command, every 2 minutes in the shell and folder its `terminal_run` would use, hidden. The wait
//! ends, and wakes its agent with a turn (`Opened::Wait`), when a look passes (`ready`), at its limit (`timed_out`), or
//! after 5 looks in a row that could not run (`cant_check`). The agent's `wait_done` (`done`) and the person's Stop
//! (`stopped`) end it waking nobody, as do its chat archived and its agent removed. An update or Stop now ends none.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

use crate::Error;
use crate::ids::{now_us, ulid};
use crate::platform::env::Vars;
use crate::store::Start;
use crate::words::Opened;

/// Looks in a row that could not run before the wait ends as `cant_check`.
pub const MOST_FAILS: i64 = 5;
/// The last lines of what a look printed that are kept, and told when the wait times out.
const LAST_LINES: usize = 20;

/// How often each open wait is looked at; `GATHR_WAIT_EVERY_MS` shortens it in dev and tests only.
pub fn every() -> Duration {
    ms("GATHR_WAIT_EVERY_MS", 120_000)
}

/// How long one look may run before it counts as one that could not run; `GATHR_WAIT_CHECK_MS` in dev and tests.
pub fn cap() -> Duration {
    ms("GATHR_WAIT_CHECK_MS", 30_000)
}

fn ms(name: &str, default: u64) -> Duration {
    let set = std::env::var(name).ok().and_then(|v| v.parse().ok());
    Duration::from_millis(set.unwrap_or(default))
}

/// How a wait ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    Ready,
    TimedOut,
    CantCheck,
    Stopped,
    Done,
}

impl How {
    pub fn as_str(self) -> &'static str {
        match self {
            How::Ready => "ready",
            How::TimedOut => "timed_out",
            How::CantCheck => "cant_check",
            How::Stopped => "stopped",
            How::Done => "done",
        }
    }
}

/// What one run of the check said: it passed, with what it printed; it ran and fails, with its last lines; or it could
/// not be run, and why.
pub enum Look {
    Passed(String),
    Fails(String),
    CantRun(String),
}

/// Runs `check` once in the agent's shell in `folder`, hidden and capped (`run::run`, which ends it past the cap).
/// It passes when it exits 0 and its last line is not `False`: PowerShell's `Test-Path` prints `False` and exits 0.
pub async fn look(check: &str, folder: &Path, vars: &Vars, cap: Duration) -> Look {
    let (program, args) = crate::terminal::shell_program(vars, Some(check));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let ran = match crate::run::run(&program, &args, folder, vars, cap).await {
        Ok(ran) => ran,
        Err(why) => return Look::CantRun(why),
    };
    let said = format!("{}\n{}", ran.out, ran.err.trim());
    let lines: Vec<&str> = said.trim().lines().collect();
    let last = lines[lines.len().saturating_sub(LAST_LINES)..].join("\n");
    let false_said = ran.out.lines().rev().map(str::trim).find(|l| !l.is_empty()) == Some("False");
    match ran.code == Some(0) && !false_said {
        true => Look::Passed(last),
        false => Look::Fails(last),
    }
}

/// What an agent asks to wait for, and where its check runs.
pub struct Asked<'a> {
    pub what: &'a str,
    pub check: &'a str,
    pub minutes: i64,
    pub then: &'a str,
    pub folder: &'a Path,
}

/// Saves an open wait of `agent`'s in `chat`, made in `turn`, with what its first look printed: its id.
pub fn add(
    conn: &Connection,
    (chat, agent): (&str, &str),
    turn: Option<&str>,
    asked: &Asked,
    last: &str,
) -> Result<String, Error> {
    let now = now_us();
    let id = ulid(now);
    let until = now + asked.minutes * 60_000_000;
    let folder = asked.folder.to_string_lossy();
    conn.execute(
        "INSERT INTO checked_waits (id, chat_id, agent_id, turn_id, what, check_cmd, folder, minutes, then_do, started_ts,
                            until_ts, last)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![id, chat, agent, turn, asked.what, asked.check, folder, asked.minutes, asked.then, now, until, last],
    )?;
    Ok(id)
}

/// An open wait, as the looks need it.
pub struct Wait {
    pub id: String,
    pub chat: String,
    pub agent: String,
    pub what: String,
    pub check: String,
    pub folder: PathBuf,
    pub minutes: i64,
    pub then: String,
    pub until_us: i64,
    /// When it was last looked at, or made.
    pub looked_us: i64,
    pub fails: i64,
    pub last: Option<String>,
    /// Its chat is archived or its agent was removed from it: it ends waking nobody.
    pub gone: bool,
}

/// Every open wait, oldest first.
pub fn open(conn: &Connection) -> Result<Vec<Wait>, Error> {
    let mut stmt = conn.prepare_cached(
        "SELECT w.id, w.chat_id, w.agent_id, w.what, w.check_cmd, w.folder, w.minutes, w.then_do, w.until_ts,
                coalesce(w.looked_ts, w.started_ts), w.fails, w.last,
                c.archived_ts IS NOT NULL OR NOT EXISTS (SELECT 1 FROM chat_members m JOIN agents a ON a.id = m.agent_id
                    WHERE m.chat_id = w.chat_id AND m.agent_id = w.agent_id AND a.removed_ts IS NULL)
         FROM checked_waits w JOIN chats c ON c.id = w.chat_id WHERE w.ended_ts IS NULL ORDER BY w.started_ts",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Wait {
            id: r.get(0)?,
            chat: r.get(1)?,
            agent: r.get(2)?,
            what: r.get(3)?,
            check: r.get(4)?,
            folder: PathBuf::from(r.get::<_, String>(5)?),
            minutes: r.get(6)?,
            then: r.get(7)?,
            until_us: r.get(8)?,
            looked_us: r.get(9)?,
            fails: r.get(10)?,
            last: r.get(11)?,
            gone: r.get(12)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A look that ran and fails (`ran`), or could not run: when it looked and what it printed or why; a look that ran
/// starts the count of those that could not again. The count now.
pub fn looked(conn: &Connection, id: &str, ran: bool, last: &str) -> Result<i64, Error> {
    let fails: Option<i64> = conn
        .prepare_cached(
            "UPDATE checked_waits SET looked_ts = ?2, last = ?3, fails = CASE WHEN ?4 THEN 0 ELSE fails + 1 END
             WHERE id = ?1 AND ended_ts IS NULL RETURNING fails",
        )?
        .query_row(params![id, now_us(), last, ran], |r| r.get(0))
        .optional()?;
    Ok(fails.unwrap_or(0))
}

/// Ends the open wait `wait` as `how`, in the caller's transaction. A wait that wakes its agent queues its turn, opened
/// by the wait, unless its chat is archived: then it ends `stopped`. None when nobody is woken, or it had already ended.
pub fn end(conn: &Connection, wait: &Wait, how: How) -> Result<Option<Start>, Error> {
    let wakes = matches!(how, How::Ready | How::TimedOut | How::CantCheck);
    let how = match wakes && crate::archive::archived(conn, &wait.chat)?.is_some() {
        true => How::Stopped,
        false => how,
    };
    let ended = conn.execute(
        "UPDATE checked_waits SET ended_ts = ?2, how = ?3 WHERE id = ?1 AND ended_ts IS NULL",
        params![wait.id, now_us(), how.as_str()],
    )?;
    if ended == 0 || how == How::Stopped || !wakes {
        return Ok(None);
    }
    let place = (wait.chat.as_str(), wait.agent.as_str());
    let mut start = Start::queue(conn, place, None, Opened::Wait, words(wait, how))?;
    conn.execute(
        "UPDATE checked_waits SET woke = ?2 WHERE id = ?1",
        params![wait.id, start.turn],
    )?;
    // Read again, so the window's first sight of it carries the wait.
    let id = start.message["id"].as_str().unwrap_or_default().to_string();
    start.message = crate::store::message(conn, &id)?;
    Ok(Some(start))
}

/// Ends an open wait of `chat` by its id, waking nobody: the agent's `wait_done` (only its own, `agent`) or the
/// person's Stop. Whether one ended.
pub fn stop(
    conn: &Connection,
    chat: &str,
    id: &str,
    agent: Option<&str>,
    how: How,
) -> Result<bool, Error> {
    let ended = conn.execute(
        "UPDATE checked_waits SET ended_ts = ?4, how = ?5
         WHERE id = ?1 AND chat_id = ?2 AND (?3 IS NULL OR agent_id = ?3) AND ended_ts IS NULL",
        params![id, chat, agent, now_us(), how.as_str()],
    )?;
    Ok(ended > 0)
}

/// The person's Clear: the chat's ended waits leave its Background list. Their rows stay, for the turns they woke.
pub fn clear_ended(conn: &Connection, chat: &str) -> Result<(), Error> {
    conn.execute(
        "UPDATE checked_waits SET cleared = 1 WHERE chat_id = ?1 AND ended_ts IS NOT NULL",
        [chat],
    )?;
    Ok(())
}

/// An agent's open wait, as it is told of it.
pub struct Mine {
    pub id: String,
    pub what: String,
    pub started_us: i64,
    pub minutes: i64,
}

/// `agent`'s open waits in `chat`, oldest first.
pub fn mine(conn: &Connection, chat: &str, agent: &str) -> Result<Vec<Mine>, Error> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, what, started_ts, minutes FROM checked_waits
         WHERE chat_id = ?1 AND agent_id = ?2 AND ended_ts IS NULL ORDER BY started_ts",
    )?;
    let rows = stmt.query_map([chat, agent], |r| {
        Ok(Mine {
            id: r.get(0)?,
            what: r.get(1)?,
            started_us: r.get(2)?,
            minutes: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A line for the agent per wait: its id, what it waits for, how long ago it was set and its limit.
pub fn lines(waits: &[Mine]) -> Vec<String> {
    let now = now_us();
    let line = |w: &Mine| {
        let ago = match (now - w.started_us) / 60_000_000 {
            n if n < 1 => "just now".to_string(),
            n => format!("{} ago", minutes(n)),
        };
        let (id, what, limit) = (&w.id, &w.what, minutes(w.minutes));
        format!("{id}: \"{what}\", set {ago}, limit {limit}")
    };
    waits.iter().map(line).collect()
}

fn minutes(n: i64) -> String {
    match n {
        1 => "1 minute".to_string(),
        n => format!("{n} minutes"),
    }
}

const TOOK_LONG: &str = "If you already dealt with this, or stopped or replaced it, end your turn without a \
                         message. Otherwise find out why it is taking this long, then carry on or say plainly what \
                         is stuck.";

/// Gathr's words to the agent its wait's end wakes.
pub fn words(wait: &Wait, how: How) -> String {
    let (what, then) = (&wait.what, wait.then.trim().trim_end_matches('.'));
    let last = wait
        .last
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty());
    let last = last.map(crate::redact::redact);
    let (head, ask) = match how {
        How::Ready => {
            return format!(
                "Your wait for \"{what}\" is over: the check passed. You said you would then: {then}. Check where \
                 things stand, then carry on. If you already dealt with this, end your turn without a message."
            );
        }
        How::TimedOut => {
            let limit = minutes(wait.minutes);
            let mut head = format!(
                "Your wait for \"{what}\" reached its limit of {limit} and the check still fails."
            );
            if let Some(last) = &last {
                head = format!("{head}\n\n{last}");
            }
            (head, TOOK_LONG)
        }
        _ => {
            let why = last.unwrap_or_default();
            let head = format!(
                "Gathr could not run the check of your wait for \"{what}\" {MOST_FAILS} times in a row:\n\n{why}"
            );
            (
                head,
                "Find out what is wrong, then carry on or say plainly what is stuck.",
            )
        }
    };
    format!("{head}\n\nYou said you would then: {then}. {ask}")
}
