//! The person's message as its agent reads it: one line of Gathr's before their words, when it is a
//! scheduled run's, a project's brief, an AI app's, or went to several agents (0028).

use rusqlite::{Connection, OptionalExtension};

use crate::Error;

/// The person's saved `message` as its agent reads it: Gathr's line naming who else got it, then
/// their words; their words alone when it went to one agent.
pub fn read_as(conn: &Connection, message: &str, body: &str) -> Result<String, Error> {
    Ok(match line(conn, message)? {
        Some(line) => format!("{line}\n\n{body}"),
        None => body.to_string(),
    })
}

/// The person's `message` as `reader`, another agent they picked, reads it in Gathr's copy (0028).
pub fn copy_for(conn: &Connection, message: &str, reader: &str) -> Result<String, Error> {
    let Some(sent) = sent(conn, message)? else {
        return Err(Error::Refused(format!(
            "No message {message} of the person's."
        )));
    };
    let words = conn.query_row("SELECT body FROM messages WHERE id = ?1", [message], |r| {
        r.get::<_, String>(0)
    })?;
    Ok(match said_to(conn, Some(reader), &sent.everyone)? {
        Some(line) => format!("{line}\n\n{words}"),
        None => words,
    })
}

/// Gathr's line before the person's `message`, for the agent of the turn it is in: none for a
/// message that went to that agent alone, or one that isn't the person's. A
/// scheduled run's words get the line that says which schedule it is, a project's brief the line that says who wrote it,
/// and words an AI app sent the line that names the app.
pub fn line(conn: &Connection, message: &str) -> Result<Option<String>, Error> {
    if let Some(line) = crate::schedules::line(conn, message)? {
        return Ok(Some(line));
    }
    if let Some(line) = crate::proposals::line(conn, message)? {
        return Ok(Some(line));
    }
    if let Some(line) = crate::from_app::line(conn, message)? {
        return Ok(Some(line));
    }
    match sent(conn, message)? {
        Some(sent) => said_to(conn, sent.agent.as_deref(), &sent.everyone),
        None => Ok(None),
    }
}

/// The agent the person's message was sent to, and everyone it went to: that agent, then each
/// picked agent in the order the names stand.
struct Sent {
    agent: Option<String>,
    everyone: Vec<String>,
}

fn sent(conn: &Connection, message: &str) -> Result<Option<Sent>, Error> {
    let found = conn
        .query_row(
            "SELECT t.agent_id, m.picks FROM messages m
             LEFT JOIN turns t ON t.id = m.turn_id WHERE m.id = ?1 AND m.role = 'user'",
            [message],
            |r| {
                let agent: Option<String> = r.get(0)?;
                let picks: Option<String> = r.get(1)?;
                let mut everyone: Vec<String> = agent.iter().cloned().collect();
                for picked in crate::picks::agents(picks.as_deref()) {
                    if !everyone.contains(&picked) {
                        everyone.push(picked);
                    }
                }
                Ok(Sent { agent, everyone })
            },
        )
        .optional()?;
    Ok(found)
}

/// Gathr's line for `reader` before the person's words: who else of `everyone` got it; none when it
/// went to `reader` alone.
fn said_to(
    conn: &Connection,
    reader: Option<&str>,
    everyone: &[String],
) -> Result<Option<String>, Error> {
    let mut names = vec!["you".to_string()];
    for agent in everyone.iter().filter(|a| Some(a.as_str()) != reader) {
        names.push(crate::agents::name(conn, agent)?.unwrap_or_else(|| "an agent".into()));
    }
    Ok((names.len() > 1).then(|| format!("The person sent this to {}.", listed(&names))))
}

/// "you and Bo", "you, Ann and Bo".
fn listed(names: &[String]) -> String {
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// The line before a queued turn's opening message, for a turn taken over after a restart.
pub fn of_turn(conn: &Connection, turn: &str) -> Result<Option<String>, Error> {
    let sql = "SELECT id FROM messages WHERE turn_id = ?1 AND role IN ('user', 'gathr')
               ORDER BY ts, rowid LIMIT 1";
    let opening: Option<String> = conn.query_row(sql, [turn], |r| r.get(0)).optional()?;
    match opening {
        Some(id) => line(conn, &id),
        None => Ok(None),
    }
}
