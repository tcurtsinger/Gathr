//! A chat's time limit, set by the person (migration 0092): it runs from when it is set, and the person's messages
//! never restart it. When it is up, on the scheduled look's tick, the chat pauses with its own pause (`pauses`) and
//! each agent with something going in it gets one wrap-up: a carry-on with Gathr's words, which runs in spite of that
//! pause. A turn that runs is ended as an update ends one, the wrap-up in place of its carry-on. Once the wrap-ups
//! have all ended, Gathr's line says the chat paused. The limit is then used up: Resume doesn't set it again.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::Error;
use crate::event::Event;
use crate::ids::now_us;
use crate::store::Start;
use crate::terminal::Info;
use crate::words::Opened;

macro_rules! wrap_up {
    () => {
        "Time is up: this chat was set to work for "
    };
}

/// How a wrap-up's words start: what tells it from other carry-ons.
const WRAP_UP: &str = wrap_up!();

/// Whether the turn `t` is a wrap-up, in SQL.
pub const WRAP_UP_TURN: &str = concat!(
    "(t.opened_by = 'carry_on' AND (SELECT w.body FROM messages w WHERE w.turn_id = t.id AND w.role = 'gathr'
      ORDER BY w.ts LIMIT 1) LIKE '",
    wrap_up!(),
    "%')"
);

/// Who ends a running turn when the time is up, as a carry-on names it: only one that started after the wrap-ups
/// were saved gets one.
pub const BY: &str = "The chat's time limit";

/// The longest limit, in minutes: a day.
const MOST: i64 = 1440;

/// How long a minute of a limit lasts: `GATHR_TIMER_MINUTE_MS` shortens it in debug builds, for tests and to try it.
fn minute_us() -> i64 {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("GATHR_TIMER_MINUTE_MS")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
    {
        return ms * 1_000;
    }
    60_000_000
}

/// A limit as the API shows it: `null`, or the minutes it was set for and when it is up.
pub fn shown(minutes: Option<i64>, until: Option<i64>) -> Value {
    match (minutes, until) {
        (Some(minutes), Some(until)) => {
            json!({ "minutes": minutes, "until": crate::ids::utc(until) })
        }
        _ => Value::Null,
    }
}

/// Sets the chat's limit to end `minutes` from now, replacing one set, or clears it (`null`): the limit now. A limit
/// that is up keeps its minutes when cleared: its pause line is still to come.
pub fn set(
    conn: &Connection,
    chat: &str,
    minutes: Option<&Value>,
    trace: &str,
) -> Result<Value, Error> {
    crate::archive::refuse_archived(conn, chat)?;
    let refused = || Error::Refused(format!("Use 1 to {MOST} minutes, or null"));
    let minutes = match minutes {
        Some(Value::Null) => None,
        given => Some(
            given
                .and_then(Value::as_i64)
                .filter(|n| (1..=MOST).contains(n))
                .ok_or_else(refused)?,
        ),
    };
    let until = minutes.map(|m| now_us() + m * minute_us());
    conn.execute(
        "UPDATE chats SET timer_until_ts = ?3,
             timer_minutes = CASE WHEN ?2 IS NOT NULL THEN ?2 WHEN timer_until_ts IS NULL THEN timer_minutes END
         WHERE id = ?1",
        params![chat, minutes, until],
    )?;
    let event = Event::point("gathr.timer.set").trace(trace).chat(chat);
    event.ok().attr("minutes", minutes).insert(conn)?;
    Ok(shown(minutes, until))
}

/// Whether Gathr's words open a wrap-up.
pub fn is_wrap_up(body: &str) -> bool {
    body.starts_with(WRAP_UP)
}

/// How long a limit was, as Gathr says it: "1 hour", "5 hours", "90 minutes".
fn span(minutes: i64) -> String {
    match (minutes % 60, minutes / 60) {
        (0, 1) => "1 hour".into(),
        (0, hours) => format!("{hours} hours"),
        _ if minutes == 1 => "1 minute".into(),
        _ => format!("{minutes} minutes"),
    }
}

/// Gathr's words to an agent whose chat's time is up, naming its turn when the limit ended it.
pub fn words(minutes: i64, ended: bool) -> String {
    let ended = match ended {
        true => format!(", so Gathr ended {}", crate::carry::ended(true, 0, &[])),
        false => String::new(),
    };
    format!(
        "{WRAP_UP}{}{ended}. Start nothing new. Stop what you still have running (terminals, background commands, \
         waits), then say in one message what is done, what is left and how to carry on. The chat is paused until \
         the person resumes it.",
        span(minutes)
    )
}

/// A chat whose limit is up: the wrap-ups queued, the running turns they take the carry-on's place of, and Gathr's
/// pause line, when nobody had anything going. `held` when the person had paused it already: nothing is done there.
pub struct Up {
    pub chat: String,
    pub held: bool,
    pub starts: Vec<Start>,
    pub ended: Vec<String>,
    pub line: Option<Value>,
}

/// Each chat, not archived, whose limit is up by `now`: the limit used up, the chat paused, and a wrap-up queued for
/// each agent with something going in it: a turn running or queued there, a background command its engine runs for
/// it, an open wait, or a command of its own running in one of `terminals`. One transaction.
pub fn fire(
    conn: &mut Connection,
    now: i64,
    terminals: &[Info],
    trace: &str,
) -> Result<Vec<Up>, Error> {
    let tx = conn.transaction()?;
    let due: Vec<(String, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT id, timer_minutes FROM chats
             WHERE timer_until_ts <= ?1 AND timer_minutes IS NOT NULL AND archived_ts IS NULL",
        )?;
        let rows = stmt.query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let paused = crate::pauses::list(&tx)?;
    let mut ups = Vec::new();
    for (chat, minutes) in due {
        // The person paused this chat, or the app, themself: the limit is used up with no word, and no turn starts.
        if crate::pauses::holding(&paused, &chat).is_some() {
            tx.execute(
                "UPDATE chats SET timer_minutes = NULL, timer_until_ts = NULL WHERE id = ?1",
                [&chat],
            )?;
            let (starts, ended) = (Vec::new(), Vec::new());
            ups.push(Up {
                chat,
                held: true,
                starts,
                ended,
                line: None,
            });
            continue;
        }
        tx.execute(
            "UPDATE chats SET timer_until_ts = NULL WHERE id = ?1",
            [&chat],
        )?;
        crate::pauses::pause(&tx, "chat", &chat, false, trace)?;
        let mut agents: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT agent_id FROM turns WHERE chat_id = ?1 AND status IN ('running', 'queued', 'waiting_sign_in')
                 UNION SELECT t.agent_id FROM background b JOIN turns t ON t.id = b.turn_id WHERE t.chat_id = ?1
                 UNION SELECT agent_id FROM checked_waits WHERE chat_id = ?1 AND ended_ts IS NULL",
            )?;
            let rows = stmt.query_map([&chat], |r| r.get::<_, Option<String>>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect()
        };
        let mine = terminals.iter().filter(|t| t.chat == chat);
        agents.extend(mine.filter_map(|t| t.agent.clone()));
        agents.sort();
        agents.dedup();
        let (mut starts, mut ended) = (Vec::new(), Vec::new());
        for agent in agents {
            let kept: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM agents WHERE id = ?1 AND removed_ts IS NULL)",
                [&agent],
                |r| r.get(0),
            )?;
            if !kept {
                continue;
            }
            let running: Option<String> = tx
                .query_row(
                    "SELECT id FROM turns WHERE chat_id = ?1 AND agent_id = ?2 AND status = 'running'",
                    [&chat, &agent],
                    |r| r.get(0),
                )
                .optional()?;
            let said = words(minutes, running.is_some());
            let place = (chat.as_str(), agent.as_str());
            starts.push(Start::queue(
                &tx,
                place,
                running.as_deref(),
                Opened::CarryOn,
                said,
            )?);
            ended.extend(running);
        }
        let line = match starts.is_empty() {
            true => Some(written(&tx, &chat, minutes)?),
            false => None,
        };
        let event = Event::point("gathr.timer.up").trace(trace).chat(&chat);
        let event = event.ok().attr("minutes", minutes);
        event.attr("wrap_ups", starts.len()).insert(&tx)?;
        ups.push(Up {
            chat,
            held: false,
            starts,
            ended,
            line,
        });
    }
    tx.commit()?;
    Ok(ups)
}

/// The pause line of each chat whose limit is up and whose wrap-ups have all ended, written once: by chat.
pub fn lines(conn: &mut Connection) -> Result<Vec<(String, Value)>, Error> {
    let tx = conn.transaction()?;
    let done: Vec<(String, i64)> = {
        let mut stmt = tx.prepare(&format!(
            "SELECT c.id, c.timer_minutes FROM chats c
             WHERE c.timer_minutes IS NOT NULL AND c.timer_until_ts IS NULL AND NOT EXISTS (SELECT 1 FROM turns t
                 WHERE t.chat_id = c.id AND t.status IN ('queued', 'running', 'waiting_sign_in') AND {WRAP_UP_TURN})"
        ))?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let mut lines = Vec::new();
    for (chat, minutes) in done {
        let line = written(&tx, &chat, minutes)?;
        lines.push((chat, line));
    }
    tx.commit()?;
    Ok(lines)
}

/// Writes the chat's pause line, said in no turn, and lets go of the limit's minutes.
fn written(conn: &Connection, chat: &str, minutes: i64) -> Result<Value, Error> {
    conn.execute(
        "UPDATE chats SET timer_minutes = NULL WHERE id = ?1",
        [chat],
    )?;
    let line = crate::handoffs::paused_after(&span(minutes));
    crate::store::add_line(conn, chat, &line)
}
