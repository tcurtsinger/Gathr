//! Gathr's words for the open check (0080), adapted from SerenityOS's `checkText` and its settle
//! text: what a checking member reads, and what wakes the lead for its last word.

use rusqlite::Connection;

use crate::Error;
use crate::agents::name_of;

/// How a check that holds up or finds nothing ends, and how an objection reads: AGREE puts the member's thumbs-up
/// on the answer (`reactions::agree`). An objection starts with REPLY, which marks it as an answer to the lead.
fn verdict(author: &str) -> String {
    format!(
        "If it holds up, end your turn with only AGREE: your thumbs-up goes on the answer and is your whole \
         check, so write nothing else, not even what you checked. If something in it is wrong, missing or claimed \
         without evidence, start with REPLY on a line of its own, quote the line as a markdown blockquote \
         (> {author}: their words) and say what is wrong in a few lines with your evidence. Object only to what \
         would mislead the person: wording you would have put differently is not a reason."
    )
}

/// A member's check of `answer`, the lead's answer to `asked`, the person's message or Gathr's line
/// with their answer to a question, as SerenityOS checks one.
pub(super) fn check(
    conn: &Connection,
    (asked, answer): (&str, &str),
    lead: &str,
) -> Result<String, Error> {
    let author = name_of(conn, lead)?;
    let body = |id: &str| -> Result<String, Error> {
        Ok(
            conn.query_row("SELECT body FROM messages WHERE id = ?1", [id], |r| {
                r.get(0)
            })?,
        )
    };
    // The person's role, but an AI app outside Gathr sent it, or it is a scheduled run: asked by the app or the
    // schedule, never by the person.
    let (by_person, app, scheduled, name): (bool, Option<String>, bool, Option<String>) = conn.query_row(
        "SELECT m.role = 'user', f.app, r.message_id IS NOT NULL, a.name FROM messages m
         LEFT JOIN from_app f ON f.message_id = m.id LEFT JOIN schedule_runs r ON r.message_id = m.id
         LEFT JOIN turns t ON t.id = m.turn_id LEFT JOIN agents a ON a.id = t.agent_id WHERE m.id = ?1",
        [asked],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let asked = match (by_person, app) {
        (true, Some(app)) => format!("{} asked: {}", crate::from_app::speaker(&app), body(asked)?),
        (true, None) if scheduled => {
            let by = crate::schedules::speaker(name.as_deref());
            format!("{by} asked: {}", body(asked)?)
        }
        (true, None) => format!("The person asked: {}", body(asked)?),
        (false, _) => body(asked)?,
    };
    let lines = [
        format!(
            "Check {author}'s answer before the person relies on it, by reading: the answer, what was said in the \
             room, and the change itself. Don't run or rebuild the work. Run something yourself only when what \
             you read looks wrong, or a claim has nothing behind it."
        ),
        asked,
        format!("{author}'s answer:\n{}", body(answer)?),
        format!(
            "{} If there's nothing to check, such as small talk, write only AGREE.",
            verdict(&author)
        ),
    ];
    Ok(lines.join("\n"))
}

/// The lead's last word on its answer, with each member's message that questioned it.
pub(super) fn last_word(conn: &Connection, objected: &[(String, String)]) -> Result<String, Error> {
    let mut names = Vec::new();
    let mut said = Vec::new();
    for (agent, words) in objected {
        let name = name_of(conn, agent)?;
        said.push(format!("{name}: {words}"));
        names.push(name);
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let lines = [
        format!("{} questioned your answer:", crate::text::list(&names)),
        said.join("\n\n"),
        "This is your last word on it: look at each point, correct your answer if they're right, or say plainly \
         why it stands. A few lines, to the person."
            .to_string(),
    ];
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use crate::room::tests::{chat, say, scheduled, turn};

    #[test]
    fn a_checker_reads_a_scheduled_run_as_its_agents_schedule() {
        let conn = chat();
        turn(&conn, "run", "lo", 10, Some(10));
        scheduled(&conn);
        say(&conn, "answer", "run", 20, "assistant", "CI is green.");
        let text = super::check(&conn, ("words", "answer"), "lo").unwrap();
        let asked = "Lo's schedule (Lo's own words, not a new message from the person) asked: Check CI on #40.";
        assert!(text.contains(asked), "{text}");
    }
}
