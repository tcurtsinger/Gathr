use super::*;

#[test]
fn local_pause_migration_preserves_existing_reasons() {
    let mut conn = Connection::open_in_memory().unwrap();
    for sql in &MIGRATIONS[..101] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 101;
         INSERT INTO pauses VALUES ('app', '', 12, 34, 1);
         INSERT INTO pauses VALUES ('chat', 'example', 56, NULL, 0);",
    )
    .unwrap();
    migrate(&mut conn).unwrap();
    let rows = crate::pauses::list(&conn).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].since_us, 12);
    assert_eq!(rows[0].quiet_us, Some(34));
    assert!(rows[0].stopped);
    assert_eq!(rows[1].target, "example");
    assert_eq!(rows[1].quiet_us, None);
    crate::pauses::pause(&conn, "local", "manual", false, "test").unwrap();
    migrate(&mut conn).unwrap();
    assert_eq!(crate::pauses::list(&conn).unwrap().len(), 3);
}

pub(super) fn temp_db(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("gathr-db-{name}-{}", crate::ids::span_id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("gathr.db")
}

#[test]
fn an_empty_database_gets_every_migration_once() {
    let path = temp_db("empty");
    drop(open(&path).unwrap());
    let conn = open(&path).unwrap();
    assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('events', 'chats', 'messages')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 3);
}

/// Before 0004 every chat ran on the oldest account, and a new oldest one cleared the sessions,
/// so a session left then lives in the oldest account's folder and must still resume there.
#[test]
fn a_chat_session_from_before_agents_resumes_on_the_oldest_account() {
    let path = temp_db("sessions");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..3] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 3;
         INSERT INTO accounts (id, engine, name, name_key, created_ts) VALUES
             ('newer', 'claude', 'Newer', 'newer', 2), ('oldest', 'claude', 'Oldest', 'oldest', 1);
         INSERT INTO chats (id, title, created_ts, engine_session) VALUES
             ('talked', 'Talked', 1, 'session-1'), ('quiet', 'Quiet', 1, NULL);
         INSERT INTO turns (id, chat_id, trace_id, status, created_ts) VALUES ('t', 'talked', 'x', 'done', 1);
         INSERT INTO engine_raw (ts, chat_id, turn_id, direction, frame_type, size) VALUES
             (1, 'talked', 't', 'out', 'system/init', 1);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let session = |chat| crate::store::engine_session(&conn, chat, None, "oldest").unwrap();
    assert_eq!(session("talked").as_deref(), Some("session-1"));
    assert_eq!(session("quiet"), None);
}

/// A chat's session belongs to the agent that ran it (F2): each agent keeps its own session in
/// each chat, so the session a chat had before is the agent's of the last turn its engine ran,
/// not of a newer turn that never started.
#[test]
fn a_chat_session_moves_to_the_agent_of_its_last_turn() {
    let path = temp_db("agent-sessions");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..4] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 4;
         INSERT INTO accounts (id, engine, name, name_key, created_ts) VALUES ('work', 'claude', 'Work', 'work', 1);
         INSERT INTO chats (id, title, created_ts, engine_session, engine_account) VALUES
             ('by-agent', 'A', 1, 'session-a', 'work'), ('no-agent', 'B', 1, 'session-b', 'work');
         INSERT INTO turns (id, chat_id, trace_id, status, created_ts, agent_id) VALUES
             ('t1', 'by-agent', 'x', 'done', 1, 'orin'), ('t2', 'by-agent', 'x', 'done', 2, 'cass'),
             ('t3', 'no-agent', 'x', 'done', 1, NULL),
             ('t4', 'by-agent', 'x', 'failed', 3, 'vale'), ('t5', 'no-agent', 'x', 'queued', 2, 'pia');
         -- Only turns whose engine ran have its frames; t4 failed before it started, t5 never did.
         INSERT INTO engine_raw (ts, chat_id, turn_id, direction, frame_type, size) VALUES
             (1, 'by-agent', 't1', 'out', 'system/init', 1), (2, 'by-agent', 't2', 'out', 'system/init', 1),
             (3, 'no-agent', 't3', 'out', 'system/init', 1);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let session = |chat, agent| crate::store::engine_session(&conn, chat, agent, "work").unwrap();
    assert_eq!(
        session("by-agent", Some("cass")).as_deref(),
        Some("session-a")
    );
    assert_eq!(session("by-agent", Some("orin")), None);
    assert_eq!(session("no-agent", None).as_deref(), Some("session-b"));
    assert_eq!(session("no-agent", Some("cass")), None);
    assert_eq!(session("by-agent", Some("vale")), None);
    assert_eq!(session("no-agent", Some("pia")), None);
}

/// 0028 rebuilds `messages`, which the search index points at by rowid: every message keeps
/// its rowid and columns, search finds what it found, and a thinking row is never indexed.
#[test]
fn messages_keep_their_rowids_and_search_through_the_thinking_rebuild() {
    let path = temp_db("thinking");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..27] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 27;
         INSERT INTO chats (id, title, created_ts) VALUES ('c', 'C', 1);
         INSERT INTO turns (id, chat_id, trace_id, status, created_ts) VALUES ('t', 'c', 'x', 'done', 1);
         INSERT INTO messages (id, chat_id, turn_id, ts, role, kind, body, to_agent, copy_of) VALUES
             ('gone', 'c', 't', 1, 'user', 'text', 'gravel deleted', NULL, NULL),
             ('asked', 'c', 't', 2, 'user', 'text', 'gravel road', NULL, NULL),
             ('ran', 'c', 't', 3, 'assistant', 'tool', '{\"tool\":\"gravel\",\"status\":\"ok\"}', NULL, NULL),
             ('sent', 'c', 't', 4, 'assistant', 'text', 'gravel for Bo', 'bo', NULL),
             ('told', 'c', NULL, 5, 'gathr', 'text', 'gravel told', NULL, 'sent');
         DELETE FROM messages WHERE id = 'gone';",
    )
    .unwrap();
    let rows = |conn: &Connection| -> Vec<(i64, String, Option<String>, Option<String>)> {
        let mut stmt = conn
            .prepare(
                "SELECT rowid, id || role || kind || body || ts || coalesce(turn_id, '-'),
                             to_agent, copy_of FROM messages ORDER BY rowid",
            )
            .unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)));
        rows.unwrap().map(Result::unwrap).collect()
    };
    let found = |conn: &Connection| -> Vec<i64> {
        let mut stmt = conn
            .prepare("SELECT rowid FROM message_search WHERE message_search MATCH 'gravel' ORDER BY rowid")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let before = rows(&conn);
    assert_eq!(found(&conn), [2, 4, 5], "the gap a deleted message left");
    drop(conn);

    let conn = open(&path).unwrap();
    assert_eq!(rows(&conn), before);
    assert_eq!(before[2].2.as_deref(), Some("bo"));
    assert_eq!(before[3].3.as_deref(), Some("sent"));
    assert_eq!(found(&conn), [2, 4, 5]);
    // The index still follows the table: a new text is found, a thinking row never is.
    conn.execute_batch(
        "INSERT INTO messages (id, chat_id, turn_id, ts, role, kind, body) VALUES
             ('thought', 'c', 't', 6, 'assistant', 'thinking', '{\"status\":\"gravel\"}'),
             ('later', 'c', 't', 7, 'assistant', 'text', 'gravel later');
         UPDATE messages SET body = 'sand road' WHERE id = 'asked';
         INSERT INTO message_search (message_search) VALUES ('integrity-check');",
    )
    .unwrap();
    assert_eq!(found(&conn), [4, 5, 7]);
    conn.execute("DELETE FROM messages WHERE id = 'sent'", [])
        .unwrap();
    assert_eq!(found(&conn), [5, 7]);
    let plan: String = conn
        .query_row(
            "EXPLAIN QUERY PLAN SELECT id FROM messages WHERE chat_id = 'c' ORDER BY ts",
            [],
            |r| r.get(3),
        )
        .unwrap();
    assert!(plan.contains("messages_by_chat"), "{plan}");
}

/// 0051 rebuilds `agents`, which teams point at, and `agent_folders`: every row stays with its
/// columns, the name stays unique among agents not removed, and a folder may have no chat.
#[test]
fn agents_and_their_folders_outlast_the_removed_agents_rebuild() {
    let path = temp_db("removed-agents");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..50] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 50;
         INSERT INTO accounts VALUES ('acc', 'claude', 'Main', 'main', 1);
         INSERT INTO agents (id, name, name_key, account_id, model, effort, created_ts, approvals, folder_name)
             VALUES ('mira', 'Mira', 'mira', 'acc', 'opus', 'high', 1, 'full', 'Mira'),
                    ('ann', 'Ann', 'ann', 'acc', NULL, NULL, 2, 'auto', NULL);
         INSERT INTO projects (id, name, name_key, folder, created_ts) VALUES ('p', 'Notes', 'notes', 'x', 1);
         INSERT INTO project_members VALUES ('p', 'mira', 'supervisor', 0), ('p', 'ann', 'member', 1);
         INSERT INTO chats (id, title, created_ts, project_id) VALUES ('c', 'C', 1, 'p');
         INSERT INTO chat_members VALUES ('c', 'mira', 'supervisor', 1), ('c', 'ann', 'member', 2);
         INSERT INTO agent_folders (path, kind, chat_id, agent_id, project, made_ts, due_ts, trace, skipped, removed_ts)
             VALUES ('w', 'worktree', 'c', 'mira', 'x', 1, 2, 'tr', 'in_use', NULL);",
    )
    .unwrap();
    let agents = |conn: &Connection| -> Vec<String> {
        let sql = "SELECT id || name || name_key || account_id || coalesce(model, '-') || coalesce(effort, '-')
                   || created_ts || approvals || coalesce(folder_name, '-') FROM agents ORDER BY id";
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let before = agents(&conn);
    drop(conn);

    let conn = open(&path).unwrap();
    assert_eq!(agents(&conn), before);
    let kept: (i64, i64, String) = conn
        .query_row(
            "SELECT (SELECT count(*) FROM chat_members), (SELECT count(*) FROM project_members),
                    (SELECT path || kind || chat_id || agent_id || project || made_ts || due_ts || trace || skipped
                     FROM agent_folders)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(kept, (2, 2, "wworktreecmirax12trin_use".to_string()));
    let broken: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(broken, 0);
    // A removed agent lets go of its account and its name; a live one needs both.
    crate::agents::mark_removed(&conn, "ann").unwrap();
    conn.execute_batch(
        "INSERT INTO agents (id, name, name_key, account_id, created_ts) VALUES ('ann2', 'Ann', 'ann', 'acc', 3);
         INSERT INTO agent_folders (path, kind, made_ts) VALUES ('Notes/Mira', 'folder', 3);",
    )
    .unwrap();
    let taken = "INSERT INTO agents (id, name, name_key, account_id, created_ts) VALUES ('x', 'ANN', 'ann', 'acc', 4)";
    assert!(conn.execute(taken, []).is_err(), "a live name taken twice");
    let no_account =
        "INSERT INTO agents (id, name, name_key, created_ts) VALUES ('y', 'Bo', 'bo', 4)";
    assert!(
        conn.execute(no_account, []).is_err(),
        "a live agent with no account"
    );
    conn.execute("DELETE FROM chat_members WHERE agent_id = 'ann'", [])
        .unwrap();
    conn.execute("DELETE FROM project_members WHERE agent_id = 'ann'", [])
        .unwrap();
    crate::agents::mark_removed(&conn, "mira").unwrap();
    conn.execute("DELETE FROM agents WHERE id = 'ann2'", [])
        .unwrap();
    conn.execute("DELETE FROM accounts WHERE id = 'acc'", [])
        .unwrap();
}

/// 0071 drops the old faces' columns: every agent keeps its row and id, and has no picture picked.
#[test]
fn agents_keep_their_rows_through_the_marks_and_pick_none() {
    let path = temp_db("marks");
    let conn = Connection::open(&path).unwrap();
    let before = 70;
    for sql in &MIGRATIONS[..before] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", before as i64)
        .unwrap();
    conn.execute_batch(
        "INSERT INTO accounts VALUES ('acc', 'claude', 'Main', 'main', 1);
         INSERT INTO agents (id, name, name_key, account_id, model, effort, created_ts, approvals,
                             folder_name, face_seed, skin, background, picture, description) VALUES
             ('mira', 'Mira', 'mira', 'acc', 'opus', 'high', 1, 'full', 'Mira', 'x7', 3, '#7FB5A8',
              'data:image/png;base64,AA', 'Everyday help'),
             ('bo', 'Bo', 'bo', 'acc', NULL, NULL, 2, 'auto', NULL, 'Bo', NULL, NULL, NULL, NULL);
         INSERT INTO agents (id, name, name_key, created_ts, removed_ts) VALUES ('ann', 'Ann', 'ann', 3, 4);",
    )
    .unwrap();
    let rows = |conn: &Connection| -> Vec<String> {
        let sql = "SELECT id || name || name_key || coalesce(account_id, '-') || coalesce(model, '-')
                   || coalesce(effort, '-') || created_ts || approvals || coalesce(folder_name, '-')
                   || coalesce(removed_ts, '-') || coalesce(description, '-') FROM agents ORDER BY id";
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let kept = rows(&conn);
    drop(conn);

    let conn = open(&path).unwrap();
    assert_eq!(rows(&conn), kept);
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info('agents') ORDER BY cid")
        .unwrap();
    let columns: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for gone in ["face_seed", "gender", "skin", "background", "picture"] {
        assert!(!columns.iter().any(|c| c == gone), "{gone} is still there");
    }
    let mira = crate::agents::get(&conn, "mira").unwrap().unwrap();
    assert_eq!((mira.shape, mira.eyes, mira.colour), (None, None, None));
}

/// 0053: a turn a restart cut before reads stopped, as one cut now does; a turn that failed stays failed.
#[test]
fn a_turn_a_restart_cut_before_0053_reads_stopped() {
    let path = temp_db("cut");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..52] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 52;
         INSERT INTO chats (id, title, created_ts) VALUES ('c', 'C', 1);
         INSERT INTO turns (id, chat_id, trace_id, status, why, created_ts) VALUES
             ('cut', 'c', 'a', 'failed', 'the service stopped during this turn', 1),
             ('broke', 'c', 'b', 'failed', 'the engine exited', 2);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let mut stmt = conn
        .prepare("SELECT id || ' ' || status FROM turns ORDER BY created_ts")
        .unwrap();
    let rows: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows, ["cut stopped", "broke failed"]);
}

/// 0090 adds which apps of a tool are switched off: a tool from before keeps its row, with every app on.
#[test]
fn a_tool_from_before_has_every_app_on() {
    let path = temp_db("apps-off");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..89] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 89;
         INSERT INTO tools (id, name, link, enabled, sign_in, added_ts) VALUES
             ('t1', 'Pipedream', 'https://mcp.pipedream.net/v2', 1, x'0102', 5);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let kept: String = conn
        .query_row(
            "SELECT name || ' ' || link || ' ' || hex(sign_in) || ' [' || apps_off || ']' FROM tools
             WHERE id = 't1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kept, "Pipedream https://mcp.pipedream.net/v2 0102 []");
}

#[test]
fn a_database_from_a_newer_build_is_refused() {
    let path = temp_db("newer");
    let newer = SCHEMA_VERSION + 1;
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", newer)
        .unwrap();
    match open(&path) {
        Err(Error::NewerDatabase {
            found,
            known: SCHEMA_VERSION,
        }) if found == newer => {}
        other => panic!("expected a refusal of schema {newer}, got {other:?}"),
    }
}

/// 0091 adds the agents' waits: a database made by 0090 takes it, and its chats' waits are saved and listed open.
#[test]
fn a_database_from_before_waits_takes_them() {
    let path = temp_db("waits");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..90] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 90;
         INSERT INTO chats (id, title, created_ts) VALUES ('c', 'Greenhouse', 1);
         INSERT INTO accounts VALUES ('acc', 'claude', 'Main', 'main', 1);
         INSERT INTO agents (id, name, name_key, account_id, created_ts) VALUES ('ann', 'Ann', 'ann', 'acc', 1);
         INSERT INTO chat_members (chat_id, agent_id, role, added_ts) VALUES ('c', 'ann', 'supervisor', 1);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let asked = crate::waits::Asked {
        what: "the seed trays",
        check: "test -f trays",
        minutes: 30,
        then: "water them",
        folder: std::path::Path::new("/tmp"),
    };
    let id = crate::waits::add(&conn, ("c", "ann"), None, &asked, "").unwrap();
    let open = crate::waits::open(&conn).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!((open[0].id.as_str(), open[0].gone), (id.as_str(), false));
}

/// 0092 adds a chat's time limit: a chat from 0091 keeps its rows with none, and takes one.
#[test]
fn a_chat_from_before_time_limits_has_none_and_takes_one() {
    let path = temp_db("timer");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..91] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 91;
         INSERT INTO chats (id, title, created_ts) VALUES ('c', 'Greenhouse', 1);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let history = crate::store::history(&conn, "c").unwrap();
    assert_eq!(history["timer"], serde_json::Value::Null);
    let minutes = serde_json::json!(90);
    crate::timer::set(&conn, "c", Some(&minutes), "trace").unwrap();
    let history = crate::store::history(&conn, "c").unwrap();
    assert_eq!(history["timer"]["minutes"], 90);
}

/// 0093 adds how an account signs in: an account from 0092 has no kind, and a Bedrock one can be added.
#[test]
fn an_account_from_before_kinds_has_none() {
    let path = temp_db("kind");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..92] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 92;
         INSERT INTO accounts VALUES ('acc', 'codex', 'Work', 'work', 1);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let work = crate::accounts::get(&conn, "acc").unwrap().unwrap();
    assert_eq!(work.kind, None);
    let team = crate::accounts::add(&conn, "codex", "Team", Some("bedrock"));
    assert!(team.unwrap().unwrap().bedrock());
}

/// 0094 makes `accounts` again without its CHECK on the engine: every row, its kind, the agents on it and the unique
/// name stay, nothing is sealed yet, and an Antigravity account can be added.
#[test]
fn accounts_made_again_keep_every_row_and_take_antigravity() {
    let path = temp_db("sealed");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..93] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 93;
         INSERT INTO accounts VALUES ('acc', 'codex', 'Work', 'work', 1, NULL), ('bed', 'codex', 'Team', 'team', 2, 'bedrock');
         INSERT INTO agents (id, name, name_key, account_id, created_ts) VALUES ('ann', 'Ann', 'ann', 'bed', 3);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let listed = crate::accounts::list(&conn).unwrap();
    let kept: Vec<_> = listed
        .iter()
        .map(|a| (a.id.as_str(), a.kind.as_deref()))
        .collect();
    assert_eq!(kept, [("acc", None), ("bed", Some("bedrock"))]);
    let sealed: i64 = conn
        .query_row(
            "SELECT count(*) FROM accounts WHERE sealed IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sealed, 0);
    let on: String = conn
        .query_row("SELECT account_id FROM agents WHERE id = 'ann'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(on, "bed");
    let again = crate::accounts::add(&conn, "codex", "WORK", None).unwrap();
    assert_eq!(again.unwrap_err(), crate::accounts::Refused::Taken);
    let studio = crate::accounts::add(&conn, "antigravity", "Studio", Some("gemini"));
    assert_eq!(studio.unwrap().unwrap().engine, "antigravity");
    let google = crate::accounts::add(&conn, "antigravity", "Google", None);
    assert_eq!(google.unwrap().unwrap().kind, None);
    let wrong = crate::accounts::add(&conn, "antigravity", "Wrong", Some("bedrock"));
    assert_eq!(wrong.unwrap().unwrap_err(), crate::accounts::Refused::Kind);
}

/// 0095 adds why a question was closed: questions from 0094, open, answered or closed by an archive, keep their
/// state and read with no why.
#[test]
fn questions_from_before_keep_their_state_and_have_no_why() {
    let path = temp_db("closed-why");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..94] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 94;
         INSERT INTO chats (id, title, created_ts) VALUES ('c', 'Greenhouse', 1);
         INSERT INTO questions (id, chat_id, agent, question, words, asked_ts, answered_ts, closed_ts) VALUES
             (1, 'c', 'ann', 'Open?', NULL, 1, NULL, NULL),
             (2, 'c', 'ann', 'Answered?', 'Yes.', 1, 2, NULL),
             (3, 'c', 'ann', 'Archived?', NULL, 1, NULL, 3);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let questions = crate::questions::of_chat(&conn, "c").unwrap();
    let kept: Vec<_> = (questions.as_array().unwrap().iter())
        .map(|q| {
            let (answered, closed) = (q["answered"].is_string(), q["closed"].is_string());
            (
                q["id"].as_i64().unwrap(),
                q["words"].clone(),
                answered,
                closed,
                q["closed_why"].clone(),
            )
        })
        .collect();
    let none = serde_json::Value::Null;
    assert_eq!(
        kept,
        [
            (1, none.clone(), false, false, none.clone()),
            (2, serde_json::json!("Yes."), true, false, none.clone()),
            (3, none.clone(), false, true, none),
        ]
    );
}
