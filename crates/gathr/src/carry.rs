//! Carry-ons for an update (0032): a queued turn for every agent the update is about to stop, saved
//! all at once before any engine is told to stop. So each is there whatever an engine does next,
//! and when one can't be saved, none is and nothing is stopped. A turn a restart cut, and a command
//! an agent left running in a terminal (`gathr::terminal`), gets its carry-on at the next start (0010).

use rusqlite::{Connection, params};

use crate::Error;
use crate::event::Event;
use crate::ids::now_us;
use crate::store::Start;
use crate::terminal::Info;
use crate::words::Opened;

/// What every carry-on ends with.
pub const CHECK_FIRST: &str = "Check what is already done before repeating work, then continue.";

/// Who ended a turn a restart cut, as its carry-on says it.
pub const RESTART: &str = "Gathr's restart";

/// The most of a terminal's command a carry-on names: of its first line.
const NAMED: usize = 120;

/// What a stop ended for one agent, as its carry-on says it: its turn, its engine's background
/// commands, and the commands it left running in terminals, each named.
pub fn ended(turn: bool, commands: usize, terminals: &[String]) -> String {
    let mut parts = Vec::new();
    if turn {
        parts.push("your turn".to_string());
    }
    match (turn, commands) {
        (_, 0) => {}
        (true, n) => parts.push(format!("{n} background command(s)")),
        (false, n) => parts.push(format!("{n} background command(s) of yours")),
    }
    match terminals {
        [] => {}
        [one] => parts.push(format!(
            "the command you left running in a terminal ({one})"
        )),
        all => parts.push(format!(
            "the commands you left running in terminals ({})",
            all.join("; ")
        )),
    }
    match parts.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// The carry-on's words: who ended what, and to check first.
pub fn said(by: &str, ended: &str) -> String {
    format!("{by} ended {ended}. {CHECK_FIRST}")
}

/// An agent's place: its chat, and the agent (none in a chat sent to no agent).
type Place = (String, Option<String>);

/// Commands left running in terminals, by place: each named, and the turn that ran the newest.
type Left = Vec<(Place, Vec<String>, Option<String>)>;

/// The agents' commands in `terminals` that a stop ends, by place: only an agent not removed, in a
/// chat not archived.
fn left_running(conn: &Connection, terminals: &[Info]) -> Result<Left, Error> {
    let mut terminals: Vec<&Info> = terminals.iter().filter(|i| i.agent.is_some()).collect();
    terminals.sort_by_key(|i| i.began_us);
    let mut left: Left = Vec::new();
    for info in terminals {
        let place = (info.chat.clone(), info.agent.clone());
        let kept: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM chats c, agents a WHERE c.id = ?1 AND c.archived_ts IS NULL
                AND a.id = ?2 AND a.removed_ts IS NULL)",
            params![place.0, place.1],
            |r| r.get(0),
        )?;
        if !kept {
            continue;
        }
        let first = info.name.lines().next().unwrap_or_default();
        let named: String = first.chars().take(NAMED).collect();
        match left.iter_mut().find(|l| l.0 == place) {
            Some(l) => {
                l.1.push(named);
                l.2 = info.turn.clone().or(l.2.take());
            }
            None => left.push((place, vec![named], info.turn.clone())),
        }
    }
    Ok(left)
}

/// The commands left running at `place`, named, taken from `left`.
fn take(left: &mut Left, place: &Place) -> Vec<String> {
    let at = left.iter().position(|l| l.0 == *place);
    at.map(|at| left.remove(at).1).unwrap_or_default()
}

/// A carry-on saved: its own turn, the turn it answers, and whether that turn ran then and the
/// carry-on names no command in a terminal (else it names background commands, or such a command).
pub struct Saved {
    carry_on: String,
    pub answers: Option<String>,
    droppable: bool,
}

/// Saves a carry-on for every turn that runs, and for every agent with no turn running whose
/// engine runs background commands or who left a command running in one of `terminals`: one per
/// agent per chat, answering the turn it carries on from. One transaction, so all of them or none.
pub fn save_all(conn: &mut Connection, by: &str, terminals: &[Info]) -> Result<Vec<Saved>, Error> {
    let tx = conn.transaction()?;
    // Each place's background commands: how many, and the turn of the newest.
    let commands: Vec<(Place, usize, String)> = {
        let mut stmt = tx.prepare(
            "SELECT s.chat_id, s.agent_id, count(*), b.turn_id, max(b.started_ts)
             FROM background b JOIN turns s ON s.id = b.turn_id GROUP BY s.chat_id, s.agent_id",
        )?;
        let rows = stmt.query_map([], |r| {
            let count: i64 = r.get(2)?;
            Ok(((r.get(0)?, r.get(1)?), count as usize, r.get(3)?))
        })?;
        rows.collect::<Result<_, _>>()?
    };
    let running: Vec<(Place, String)> = {
        let mut stmt =
            tx.prepare("SELECT chat_id, agent_id, id FROM turns WHERE status = 'running'")?;
        let rows = stmt.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let mut left = left_running(&tx, terminals)?;
    let mut saved = Vec::new();
    let mut save = |place: &Place, turn: Option<String>, droppable: bool, ended: String| {
        let (carry_on, ..) = Start::save(
            &tx,
            (&place.0, place.1.as_deref()),
            turn.as_deref(),
            Opened::CarryOn,
            &said(by, &ended),
        )?;
        saved.push(Saved {
            carry_on,
            answers: turn,
            droppable,
        });
        Ok::<_, Error>(())
    };
    for (place, turn) in &running {
        let count = commands.iter().find(|c| c.0 == *place).map_or(0, |c| c.1);
        let named = take(&mut left, place);
        let droppable = named.is_empty();
        save(
            place,
            Some(turn.clone()),
            droppable,
            ended(true, count, &named),
        )?;
    }
    for (place, count, turn) in &commands {
        if !running.iter().any(|r| r.0 == *place) {
            let named = take(&mut left, place);
            save(
                place,
                Some(turn.clone()),
                false,
                ended(false, *count, &named),
            )?;
        }
    }
    for (place, named, turn) in left {
        save(&place, turn, false, ended(false, 0, &named))?;
    }
    tx.commit()?;
    Ok(saved)
}

/// At a start, one carry-on for what the stop ended at `place`: `turn`, when it was still running,
/// and the commands its agent left running in terminals (`named`, answering `turn`). One an update
/// or Stop now saved before the stop stays as it is, with its words and holds: one answering the
/// running turn, or with none running, any waiting at the place.
fn restarted(
    conn: &Connection,
    place: &Place,
    (turn, running): (Option<&str>, bool),
    named: &[String],
) -> Result<(), Error> {
    let pending: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM turns c WHERE c.opened_by = 'carry_on'
                AND c.status IN ('queued', 'waiting_sign_in')
                AND CASE WHEN ?4 THEN c.answers IS ?1 ELSE c.chat_id = ?2 AND c.agent_id IS ?3 END)",
        params![turn, place.0, place.1, running],
        |r| r.get(0),
    )?;
    if !pending {
        let said = said(RESTART, &ended(running, 0, named));
        Start::save(
            conn,
            (&place.0, place.1.as_deref()),
            turn,
            Opened::CarryOn,
            &said,
        )?;
    }
    Ok(())
}

/// The service started: each turn the stop cut off is cut, with the steps it left running, and
/// carries on in one carry-on (0010, 0032); background commands ended with their engines. Each
/// agent's command in `terminals`, running as the service stopped, is named in its carry-on. All
/// in one transaction: when it fails, nothing is cut and the next start tries again. How many
/// turns were cut.
pub fn recover(conn: &mut Connection, terminals: &[Info]) -> Result<usize, Error> {
    let mut tx = conn.transaction()?;
    let trace = crate::ids::trace_id();
    let running: Vec<(String, Place)> = {
        let mut stmt =
            tx.prepare("SELECT id, chat_id, agent_id FROM turns WHERE status = 'running'")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
        rows.collect::<Result<_, _>>()?
    };
    let mut left = left_running(&tx, terminals)?;
    let mut each: Vec<(Place, Option<String>, bool, Vec<String>)> = Vec::new();
    for (turn, place) in &running {
        let named = take(&mut left, place);
        each.push((place.clone(), Some(turn.clone()), true, named));
    }
    each.extend(
        left.into_iter()
            .map(|(p, named, turn)| (p, turn, false, named)),
    );
    // What was sent into a turn and never read goes first, as when an engine exits (`requeue_unread`).
    crate::unread::requeue(&tx)?;
    for (place, turn, running, named) in &each {
        // Each in its own savepoint: one that fails leaves nothing, and is recorded.
        let saved = {
            let point = tx.savepoint()?;
            restarted(&point, place, (turn.as_deref(), *running), named)
                .and_then(|()| Ok(point.commit()?))
        };
        if let Err(e) = saved {
            Event::point("gathr.turn.carry_on")
                .trace(&trace)
                .chat(&place.0)
                .error("sqlite")
                .attr("gathr.turn.id", turn.as_deref())
                .attr("why", e.to_string())
                .insert(&tx)?;
        }
    }
    crate::store::cut_running(&tx)?;
    crate::background::clear(&tx)?;
    tx.commit()?;
    Ok(running.len())
}

/// Before the hand-over: a carry-on stands only for a turn the update stopped, or one still running
/// that the hand-over cuts off. A turn that ended by itself after its carry-on was saved (done, or
/// failed) has its carry-on ended unstarted: it would only repeat the work. One that names a
/// command in a terminal stands: the update still ends that. How many were ended.
pub fn drop_unneeded(conn: &mut Connection, saved: &[Saved]) -> Result<usize, Error> {
    let tx = conn.transaction()?;
    let mut dropped = 0;
    for s in saved.iter().filter(|s| s.droppable) {
        dropped += tx.execute(
            "UPDATE turns SET status = 'stopped', ended_ts = ?3,
                 why = 'its turn ended by itself before Gathr''s update stopped it'
             WHERE id = ?1 AND status = 'queued' AND EXISTS
             (SELECT 1 FROM turns was WHERE was.id = ?2 AND was.status NOT IN ('running', 'stopped'))",
            params![s.carry_on, s.answers, now_us()],
        )?;
    }
    tx.commit()?;
    Ok(dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_carry_on_says_who_ended_what() {
        let by = "Gathr's update to 9.9.9";
        assert_eq!(
            said(by, &ended(true, 0, &[])),
            format!("{by} ended your turn. {CHECK_FIRST}")
        );
        assert_eq!(ended(true, 2, &[]), "your turn and 2 background command(s)");
        assert_eq!(ended(false, 1, &[]), "1 background command(s) of yours");
    }
}
