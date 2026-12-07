//! Messages sent into a turn under way (`turns/send.rs`) until its engine says it read them, kept in the database as
//! well as in the agent's memory: a crash would lose them there. The next start queues each as a turn of its own, as
//! a clean exit does (`requeue_unread`).

use rusqlite::{Connection, params};

use crate::Error;
use crate::ids::{now_us, trace_id, ulid};
use crate::words::Opened;

/// `message` went into a turn under way: never read, it opens a turn of `opened`'s kind.
pub fn sent(conn: &Connection, message: &str, opened: Opened) -> Result<(), Error> {
    conn.prepare_cached("UPDATE messages SET unread = ?2 WHERE id = ?1")?
        .execute(params![message, opened.as_str()])?;
    Ok(())
}

/// The engine read them.
pub fn read(conn: &Connection, messages: &[String]) -> Result<(), Error> {
    let ids = serde_json::to_string(messages).unwrap_or_default();
    conn.prepare_cached(
        "UPDATE messages SET unread = NULL WHERE id IN (SELECT value FROM json_each(?1))",
    )?
    .execute([ids])?;
    Ok(())
}

/// At a start: each message still unread opens a queued turn of its own for the agent it was sent to, oldest first.
/// One sent before Stop now waits for Resume, as `requeue_unread` keeps it. How many.
pub fn requeue(conn: &Connection) -> Result<usize, Error> {
    type Row = (String, String, Option<String>, String);
    let rows: Vec<Row> = conn
        .prepare(
            "SELECT m.id, m.chat_id, t.agent_id, m.unread FROM messages m LEFT JOIN turns t ON t.id = m.turn_id
             WHERE m.unread IS NOT NULL ORDER BY m.ts",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    let pauses = crate::pauses::list(conn)?;
    for (message, chat, agent, opened) in &rows {
        let turn = ulid(now_us());
        let by = Opened::named(opened).unwrap_or(Opened::Person);
        crate::store::add_turn(conn, chat, &turn, &trace_id(), (agent.as_deref(), None), by)?;
        crate::store::move_message(conn, message, &turn)?;
        if crate::pauses::holding(&pauses, chat).is_some_and(|p| p.stopped) {
            crate::store::set_held(conn, &turn, Some("pause"), Some("paused"))?;
        }
    }
    Ok(rows.len())
}
