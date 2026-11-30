use super::*;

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

/// 0089 drops where the person left off: every other table keeps every row, and search finds what it found.
#[test]
fn the_reads_go_and_every_other_row_stays() {
    let path = temp_db("reads");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..88] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 88;
         INSERT INTO chats (id, title, created_ts) VALUES ('c', 'C', 1);
         INSERT INTO turns (id, chat_id, trace_id, status, created_ts, opened_by) VALUES ('t', 'c', 'x', 'done', 1, 'reply');
         INSERT INTO messages (id, chat_id, turn_id, ts, role, kind, body, reply_to) VALUES
             ('gone', 'c', 't', 1, 'user', 'text', 'clover deleted', NULL),
             ('said', 'c', 't', 2, 'assistant', 'text', 'clover field', NULL),
             ('asked', 'c', 't', 3, 'user', 'text', 'clover seeds', 'said');
         DELETE FROM messages WHERE id = 'gone';
         INSERT INTO reactions (message_id, agent_id, chat_id, created_ts) VALUES ('said', 'person', 'c', 4);
         INSERT INTO reads VALUES ('c', '', 3, NULL), ('c', 'm:said', 3, 1);",
    )
    .unwrap();
    let rows = |conn: &Connection| -> Vec<String> {
        let mut tables = conn
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name != 'reads' ORDER BY name")
            .unwrap();
        let tables: Vec<String> = tables
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut all = Vec::new();
        for table in tables {
            let sql = format!("SELECT rowid, * FROM \"{table}\"");
            let sql = conn
                .prepare(&sql)
                .map_or(format!("SELECT * FROM \"{table}\""), |_| sql);
            let mut stmt = conn.prepare(&sql).unwrap();
            let width = stmt.column_count();
            let rows = stmt.query_map([], |r| {
                let values: Vec<String> = (0..width)
                    .map(|i| format!("{:?}", r.get_ref(i).unwrap()))
                    .collect();
                Ok(format!("{table} {}", values.join(" ")))
            });
            all.extend(rows.unwrap().map(Result::unwrap));
        }
        all.sort();
        all
    };
    let found = |conn: &Connection| -> Vec<i64> {
        let sql =
            "SELECT rowid FROM message_search WHERE message_search MATCH 'clover' ORDER BY rowid";
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let before = rows(&conn);
    assert!(
        before.iter().any(|r| r.starts_with("messages ")),
        "{before:?}"
    );
    assert_eq!(found(&conn), [2, 3]);
    drop(conn);

    let conn = open(&path).unwrap();
    assert_eq!(rows(&conn), before);
    assert_eq!(found(&conn), [2, 3]);
    // A reply the person sent before still loads with what it answered, and its turn as a reply's.
    let history = crate::store::history(&conn, "c").unwrap();
    assert_eq!(history["messages"][1]["reply_to"], "said", "{history}");
    assert_eq!(history["turns"][0]["opened"], "reply", "{history}");
    let left: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name = 'reads'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
    let broken: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(broken, 0);
}

#[test]
fn a_database_from_a_newer_build_is_refused() {
    let path = temp_db("newer");
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    match open(&path) {
        Err(Error::NewerDatabase {
            found: 99,
            known: SCHEMA_VERSION,
        }) => {}
        other => panic!("expected a refusal of schema 99, got {other:?}"),
    }
}
