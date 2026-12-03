//! Questions an agent asks the person (`ask_person`): open until the person answers with one of its
//! choices, their own words or both, and the answer starts the asking agent's turn. Archiving the
//! chat closes them unanswered (`archive`), as do the asker asking again in their place or taking one back
//! (`take_back`) and the person's Dismiss (`dismiss`). An agent can ask several at once (`ask_all`): one card the
//! person answers whole (`answer_all`), and one turn with every answer.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Error;
use crate::ids::{now_us, utc};
use crate::store::Start;
use crate::words::Opened;

#[derive(Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub detail: Option<String>,
}

/// One of several questions asked together: a word or two naming it, the question, and its choices.
#[derive(Serialize, Deserialize)]
pub struct Part {
    pub topic: String,
    pub question: String,
    #[serde(default)]
    pub choices: Vec<Choice>,
}

/// The person's answer to one of several questions: a pick of its choices, their own words or both.
#[derive(Serialize, Deserialize, Default)]
pub struct Given {
    pub pick: Option<String>,
    pub words: Option<String>,
}

/// The most questions one card holds.
pub const MOST: usize = 4;

/// Asks the person `question` for `agent` in `chat`, in place of its open questions `replaces`: the question's id.
pub fn ask(
    conn: &Connection,
    (chat, agent): (&str, &str),
    question: &str,
    choices: &[Choice],
    replaces: &[i64],
) -> Result<i64, Error> {
    let question = question.trim();
    if question.is_empty() {
        return Err(Error::Refused("say what you ask.".into()));
    }
    replace(conn, (chat, agent), replaces)?;
    let choices = match choices.is_empty() {
        true => None,
        false => Some(serde_json::to_string(choices)?),
    };
    conn.execute(
        "INSERT INTO questions (chat_id, agent, question, choices, asked_ts) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![chat, agent, question, choices, now_us()],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Asks the person `parts` together for `agent` in `chat`, under `title` when given, in place of its open questions
/// `replaces`: the card's id. Its question, as a line elsewhere (Needs you, other agents' chat), is the title, or
/// "N questions", then each topic and question.
pub fn ask_all(
    conn: &Connection,
    (chat, agent): (&str, &str),
    title: &str,
    parts: &[Part],
    replaces: &[i64],
) -> Result<i64, Error> {
    if parts.len() < 2 || parts.len() > MOST {
        return Err(Error::Refused(format!(
            "ask 2 to {MOST} questions together, or one with `what`."
        )));
    }
    for p in parts {
        let topic = p.topic.trim();
        if topic.is_empty() || topic.chars().count() > 24 {
            return Err(Error::Refused(
                "give each question a topic of a word or two.".into(),
            ));
        }
        if p.question.trim().is_empty() {
            return Err(Error::Refused(format!("say what you ask on {topic}.")));
        }
    }
    let title = match title.trim() {
        "" => format!("{} questions", parts.len()),
        t => t.to_string(),
    };
    let lines: Vec<String> = parts
        .iter()
        .map(|p| format!("- {}: {}", p.topic.trim(), first_line(&p.question)))
        .collect();
    let question = format!("{title}\n\n{}", lines.join("\n"));
    let parts = serde_json::to_string(parts)?;
    replace(conn, (chat, agent), replaces)?;
    conn.execute(
        "INSERT INTO questions (chat_id, agent, question, parts, asked_ts) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![chat, agent, question, parts, now_us()],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Closes `agent`'s open questions `ids` in `chat` as asked again, or refuses and closes none.
fn replace(conn: &Connection, (chat, agent): (&str, &str), ids: &[i64]) -> Result<(), Error> {
    close(conn, (chat, agent), ids, "asked_again").map_err(|e| match e {
        Error::Refused(why) => Error::Refused(format!("{why} Nothing was asked.")),
        e => e,
    })
}

/// `agent` takes back its open question `id` in `chat`, unanswered: it wakes nobody.
pub fn take_back(conn: &Connection, (chat, agent): (&str, &str), id: i64) -> Result<(), Error> {
    close(conn, (chat, agent), &[id], "taken_back")
}

/// Closes `agent`'s open questions `ids` in `chat` for `why`, or, when one isn't, refuses and closes none.
fn close(
    conn: &Connection,
    (chat, agent): (&str, &str),
    ids: &[i64],
    why: &str,
) -> Result<(), Error> {
    for id in ids {
        let found = conn
            .query_row(
                "SELECT chat_id = ?2, agent = ?3, answered_ts IS NOT NULL, closed_ts IS NOT NULL FROM questions
                 WHERE id = ?1",
                params![id, chat, agent],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let refused = match found {
            None | Some((false, ..)) => format!("there's no question {id} in this chat."),
            Some((_, false, ..)) => format!("question {id} isn't yours."),
            Some((.., true, _)) => format!("question {id} is answered already."),
            Some((.., true)) => format!("question {id} is closed already."),
            Some(_) => continue,
        };
        return Err(Error::Refused(refused));
    }
    for id in ids {
        conn.execute(
            "UPDATE questions SET closed_ts = ?2, closed_why = ?3 WHERE id = ?1",
            params![id, now_us(), why],
        )?;
    }
    Ok(())
}

/// The person dismisses question `id`, open, whole: the question as closed, and the asking agent's turn that opens
/// with it, as an answer's does.
pub fn dismiss(conn: &Connection, id: i64) -> Result<(Value, Start), Error> {
    let q = open(conn, id)?;
    conn.execute(
        "UPDATE questions SET closed_ts = ?2, closed_why = 'dismissed' WHERE id = ?1",
        params![id, now_us()],
    )?;
    let text = format!(
        "The person dismissed your question \"{}\": it needs no answer.",
        first_line(str(&q["question"]))
    );
    started(conn, &q, text)
}

/// `chat`'s questions in the order they were asked, open and answered, each with its agent's name.
pub fn of_chat(conn: &Connection, chat: &str) -> Result<Value, Error> {
    let sql = format!("{SELECT} WHERE q.chat_id = ?1 ORDER BY q.id");
    let mut statement = conn.prepare_cached(&sql)?;
    let rows = statement.query_map([chat], row)?;
    Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
}

/// The person answers question `id` with `pick`, one of its choices, `words` of their own, or both:
/// the question as answered, and the asking agent's turn that opens with the answer.
pub fn answer(
    conn: &Connection,
    id: i64,
    pick: Option<&str>,
    words: Option<&str>,
) -> Result<(Value, Start), Error> {
    let q = open(conn, id)?;
    if !q["parts"].is_null() {
        return Err(Error::Refused("answer each of its questions.".into()));
    }
    let (pick, words) = given(&q["choices"], pick, words)?;
    conn.execute(
        "UPDATE questions SET pick = ?2, words = ?3, answered_ts = ?4 WHERE id = ?1",
        params![id, pick, words, now_us()],
    )?;
    let text = format!(
        "The person answered your question \"{}\": {}",
        str(&q["question"]),
        said(pick, words)
    );
    started(conn, &q, text)
}

/// The person answers every one of question `id`'s questions, in order: the card as answered, and the asking agent's
/// turn that opens with all the answers.
pub fn answer_all(conn: &Connection, id: i64, answers: &[Given]) -> Result<(Value, Start), Error> {
    let q = open(conn, id)?;
    let Some(parts) = q["parts"].as_array() else {
        return Err(Error::Refused("it's one question: answer it alone.".into()));
    };
    if answers.len() != parts.len() {
        return Err(Error::Refused("answer each of its questions.".into()));
    }
    let mut kept = Vec::new();
    let mut lines = Vec::new();
    let mut short = Vec::new();
    for (part, a) in parts.iter().zip(answers) {
        let topic = str(&part["topic"]);
        let (pick, words) = given(&part["choices"], a.pick.as_deref(), a.words.as_deref())
            .map_err(|e| match e {
                Error::Refused(why) => Error::Refused(format!("{topic}: {why}")),
                e => e,
            })?;
        lines.push(format!(
            "- {topic}, \"{}\": {}",
            str(&part["question"]),
            said(pick, words)
        ));
        short.push(format!(
            "{topic}: {}",
            [pick, words]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ")
        ));
        kept.push(json!({ "pick": pick, "words": words }));
    }
    conn.execute(
        "UPDATE questions SET answers = ?2, words = ?3, answered_ts = ?4 WHERE id = ?1",
        params![
            id,
            Value::Array(kept).to_string(),
            short.join(". "),
            now_us()
        ],
    )?;
    let text = format!(
        "The person answered your questions \"{}\":\n{}",
        first_line(str(&q["question"])),
        lines.join("\n")
    );
    started(conn, &q, text)
}

/// Question `id` while it waits for the person.
fn open(conn: &Connection, id: i64) -> Result<Value, Error> {
    let sql = format!("{SELECT} WHERE q.id = ?1");
    let found = conn.prepare_cached(&sql)?.query_row([id], row).optional()?;
    let q = found.ok_or_else(|| Error::Refused("there's no such question.".into()))?;
    if !q["answered"].is_null() {
        return Err(Error::Refused("it's answered already.".into()));
    }
    if !q["closed"].is_null() {
        return Err(Error::Refused("it's closed already.".into()));
    }
    Ok(q)
}

/// A pick of `choices` and the person's words, trimmed: refused when the pick isn't a choice or neither is given.
fn given<'a>(
    choices: &Value,
    pick: Option<&'a str>,
    words: Option<&'a str>,
) -> Result<(Option<&'a str>, Option<&'a str>), Error> {
    let pick = pick.map(str::trim).filter(|p| !p.is_empty());
    let words = words.map(str::trim).filter(|w| !w.is_empty());
    let labels = choices.as_array().into_iter().flatten();
    let mut labels = labels.filter_map(|c| c["label"].as_str());
    if let Some(pick) = pick.filter(|p| !labels.any(|l| l == *p)) {
        return Err(Error::Refused(format!("it has no choice {pick}.")));
    }
    if pick.is_none() && words.is_none() {
        return Err(Error::Refused("pick a choice or write an answer.".into()));
    }
    Ok((pick, words))
}

/// An answer as the asking agent hears it.
fn said(pick: Option<&str>, words: Option<&str>) -> String {
    let said: Vec<String> = [
        pick.map(|p| format!("Picked: {p}")),
        words.map(|w| format!("Their words: {w}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    said.join(". ")
}

/// The asking agent's turn that opens with `text`, and question `q` as it now is: answered or dismissed.
fn started(conn: &Connection, q: &Value, text: String) -> Result<(Value, Start), Error> {
    let (chat, agent) = (str(&q["chat"]), str(&q["agent"]));
    // The person's own act, as a pick of several agents is: a pause never holds the turn it opens.
    let start = Start::queue(conn, (chat, agent), None, Opened::Picked, text)?;
    let sql = format!("{SELECT} WHERE q.id = ?1");
    let answered = conn
        .prepare_cached(&sql)?
        .query_row([q["id"].as_i64().unwrap_or_default()], row)?;
    Ok((answered, start))
}

/// `text`'s first line with words, trimmed.
pub fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
}

const SELECT: &str = "SELECT q.id, q.chat_id, q.agent, COALESCE(a.name, 'An agent'), q.question,
    q.choices, q.pick, q.words, q.asked_ts, q.answered_ts, q.closed_ts, q.parts, q.answers, a.removed_ts IS NOT NULL,
    q.closed_why FROM questions q LEFT JOIN agents a ON a.id = q.agent";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let choices: Option<String> = r.get(5)?;
    let choices = choices.and_then(|c| serde_json::from_str::<Value>(&c).ok());
    Ok(json!({
        "id": r.get::<_, i64>(0)?,
        "chat": r.get::<_, String>(1)?,
        "agent": r.get::<_, String>(2)?,
        "name": r.get::<_, String>(3)?,
        "question": r.get::<_, String>(4)?,
        "choices": choices.unwrap_or_else(|| json!([])),
        "pick": r.get::<_, Option<String>>(6)?,
        "words": r.get::<_, Option<String>>(7)?,
        "asked": utc(r.get(8)?),
        "answered": r.get::<_, Option<i64>>(9)?.map(utc),
        "closed": r.get::<_, Option<i64>>(10)?.map(utc),
        "parts": json_of(r.get(11)?),
        "answers": json_of(r.get(12)?),
        // Deleting an agent closes its open questions, as archiving a chat does: this tells the two apart.
        "agent_deleted": r.get::<_, bool>(13)?,
        // Who closed it, when its agent or the person did: `taken_back`, `asked_again` or `dismissed`.
        "closed_why": r.get::<_, Option<String>>(14)?,
    }))
}

fn json_of(text: Option<String>) -> Value {
    text.and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

fn str(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat() -> Connection {
        let dir = std::env::temp_dir().join(format!("gathr-questions-{}", crate::ids::span_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = crate::db::open(&dir.join("gathr.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO chats (id, title, created_ts) VALUES ('c', 'Chat', 0), ('d', 'Other', 0);
             INSERT INTO accounts (id, engine, name, name_key, created_ts) VALUES ('a1', 'claude', 'A', 'a', 0);
             INSERT INTO agents (id, name, name_key, account_id, created_ts) VALUES
                 ('ann', 'Ann', 'ann', 'a1', 0), ('bo', 'Bo', 'bo', 'a1', 0);
             INSERT INTO chat_members (chat_id, agent_id, role, added_ts) VALUES
                 ('c', 'ann', 'supervisor', 0), ('c', 'bo', 'member', 0), ('d', 'ann', 'supervisor', 0);",
        )
        .unwrap();
        conn
    }

    /// Each question's id with whether it is open and why it was closed.
    fn states(conn: &Connection) -> Vec<(i64, bool, Option<String>)> {
        let sql = "SELECT id, answered_ts IS NULL AND closed_ts IS NULL, closed_why FROM questions ORDER BY id";
        let mut statement = conn.prepare(sql).unwrap();
        let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
        rows.unwrap().map(Result::unwrap).collect()
    }

    fn turns(conn: &Connection) -> i64 {
        conn.query_row("SELECT count(*) FROM turns", [], |r| r.get(0))
            .unwrap()
    }

    fn refused(result: Result<impl Sized, Error>) -> String {
        match result {
            Err(Error::Refused(why)) => why,
            Err(e) => panic!("not refused: {e}"),
            Ok(_) => panic!("not refused"),
        }
    }

    /// Asking again closes the asker's old question and asks the new one; a replace of a question that isn't the
    /// asker's own open one in the chat does neither.
    #[test]
    fn asking_again_closes_the_old_question_or_does_nothing() {
        let conn = chat();
        let old = ask(&conn, ("c", "ann"), "Which name?", &[], &[]).unwrap();
        let bos = ask(&conn, ("c", "bo"), "Which colour?", &[], &[]).unwrap();
        let elsewhere = ask(&conn, ("d", "ann"), "Which day?", &[], &[]).unwrap();
        let before = states(&conn);
        for id in [bos, elsewhere, 99] {
            refused(ask(&conn, ("c", "ann"), "Which?", &[], &[old, id]));
        }
        let parts = [("A", "One?"), ("B", "Two?")].map(|(topic, question)| Part {
            topic: topic.into(),
            question: question.into(),
            choices: vec![],
        });
        refused(ask_all(&conn, ("c", "ann"), "", &parts, &[old, bos]));
        assert_eq!(states(&conn), before);

        let new = ask(
            &conn,
            ("c", "ann"),
            "Which name, Ridge or Brook?",
            &[],
            &[old],
        )
        .unwrap();
        let after = states(&conn);
        assert_eq!(after[0], (old, false, Some("asked_again".into())));
        assert_eq!(after[3], (new, true, None));
        refused(ask(&conn, ("c", "ann"), "Again?", &[], &[old]));
        let all = ask_all(&conn, ("c", "ann"), "", &parts, &[new]).unwrap();
        assert_eq!(states(&conn)[3].2.as_deref(), Some("asked_again"));
        assert_eq!(states(&conn)[4], (all, true, None));
        assert_eq!(turns(&conn), 0, "asking again wakes nobody");
    }

    /// A take-back closes only the asker's own open question, waking nobody; an answer to it is then refused.
    #[test]
    fn a_question_is_taken_back_only_by_its_asker_while_open() {
        let conn = chat();
        let open = ask(&conn, ("c", "ann"), "Which name?", &[], &[]).unwrap();
        let answered = ask(&conn, ("c", "ann"), "Which path?", &[], &[]).unwrap();
        answer(&conn, answered, None, Some("The ridge.")).unwrap();
        let bos = ask(&conn, ("c", "bo"), "Which colour?", &[], &[]).unwrap();
        let before = (states(&conn), turns(&conn));
        refused(take_back(&conn, ("c", "ann"), answered));
        refused(take_back(&conn, ("c", "ann"), bos));
        refused(take_back(&conn, ("d", "ann"), open));
        assert_eq!((states(&conn), turns(&conn)), before);

        take_back(&conn, ("c", "ann"), open).unwrap();
        assert_eq!(states(&conn)[0], (open, false, Some("taken_back".into())));
        assert_eq!(turns(&conn), before.1, "a take-back wakes nobody");
        refused(take_back(&conn, ("c", "ann"), open));
        refused(answer(&conn, open, None, Some("Ridge.")));
        refused(dismiss(&conn, open));
        assert_eq!(turns(&conn), before.1);
    }

    /// The person's Dismiss closes an open question and wakes its asker once; it is refused for one answered or
    /// closed, and an answer after it is refused.
    #[test]
    fn a_dismiss_closes_an_open_question_and_wakes_its_asker_once() {
        let conn = chat();
        let asked = ask(&conn, ("c", "ann"), "Which name?\n\nBoth fit.", &[], &[]).unwrap();
        let answered = ask(&conn, ("c", "bo"), "Which colour?", &[], &[]).unwrap();
        answer(&conn, answered, None, Some("Green.")).unwrap();
        let woken = turns(&conn);
        refused(dismiss(&conn, answered));
        refused(dismiss(&conn, 99));

        let (question, start) = dismiss(&conn, asked).unwrap();
        assert_eq!(question["closed_why"], "dismissed");
        assert_eq!(start.agent, "ann");
        assert_eq!(
            start.text,
            "The person dismissed your question \"Which name?\": it needs no answer."
        );
        assert_eq!(turns(&conn), woken + 1);
        refused(dismiss(&conn, asked));
        refused(answer(&conn, asked, None, Some("Ridge.")));
        assert_eq!(turns(&conn), woken + 1);
    }
}
