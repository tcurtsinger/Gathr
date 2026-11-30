use super::*;

/// The kept tables' kept columns, rowid first where a table has one.
const KEPT: &[(&str, &str)] = &[
    (
        "chats",
        "rowid, id, title, created_ts, project, project_id, archived_ts",
    ),
    (
        "turns",
        "rowid, id, chat_id, trace_id, status, created_ts, ended_ts, why, agent_id, position, answers, held, opened_by, opened_version",
    ),
    (
        "messages",
        "rowid, id, chat_id, turn_id, ts, role, kind, body, to_agent, copy_of, picks, reply_to",
    ),
    ("background", "rowid, id, turn_id, description, started_ts"),
    ("reads", "chat_id, topic, seen_ts, folded"),
    (
        "projects",
        "rowid, id, name, name_key, folder, created_ts, folder_name",
    ),
    (
        "project_members",
        "rowid, project_id, agent_id, role, position",
    ),
    (
        "agents",
        "rowid, id, name, name_key, account_id, created_ts",
    ),
    (
        "agent_context",
        "rowid, chat_id, agent_id, used, updated_ts",
    ),
    (
        "questions",
        "rowid, id, chat_id, agent, question, choices, pick, words, asked_ts, answered_ts",
    ),
    ("board_lines", "rowid, id, chat_id, owner, text, state"),
    (
        "reactions",
        "rowid, message_id, agent_id, chat_id, created_ts",
    ),
];

fn kept(conn: &Connection) -> Vec<String> {
    let mut all = Vec::new();
    for (table, columns) in KEPT {
        let sql = format!("SELECT '{table}' || json_array({columns}) FROM {table} ORDER BY 1");
        let mut stmt = conn.prepare(&sql).unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        all.extend(rows.map(Result::unwrap));
    }
    all
}

/// 0068 drops the old machinery's tables and columns: every kept row stays with its rowid and
/// values, search still finds its words, and no reference is left broken.
#[test]
fn the_old_tables_go_and_every_kept_row_stays() {
    let path = std::env::temp_dir()
        .join(format!("gathr-db-drop-{}", crate::ids::span_id()))
        .join("gathr.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..67] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 67;
         INSERT INTO accounts VALUES ('acc', 'claude', 'Main', 'main', 1);
         INSERT INTO agents (id, name, name_key, account_id, created_ts) VALUES
             ('mira', 'Mira', 'mira', 'acc', 1), ('ann', 'Ann', 'ann', 'acc', 2);
         INSERT INTO projects (id, name, name_key, folder, created_ts, folder_name, ci, merge_method)
             VALUES ('p', 'Notes', 'notes', 'x', 1, 'Notes', 'ci', 'squash');
         INSERT INTO project_members VALUES ('p', 'mira', 'supervisor', 0), ('p', 'ann', 'member', 1);
         INSERT INTO chats (id, title, created_ts, project, project_id, room) VALUES
             ('c', 'Walk', 1, 'x', 'p', 1), ('d', 'Map', 2, NULL, NULL, 0);
         INSERT INTO asks (id, chat_id, size) VALUES ('a', 'c', 'new');
         INSERT INTO turns (id, chat_id, trace_id, status, created_ts, agent_id, position, task,
                            answers, held, stop_why, opened_by, ask_id, result_of, placed, session_id)
             VALUES ('t1', 'c', 'x', 'done', 5, 'mira', 1, 7, NULL, NULL, 'stopped', 'person', 'a',
                     NULL, 'main', 's1'),
                    ('t0', 'c', 'y', 'queued', 5, 'ann', NULL, NULL, 't1', 'pause', NULL, 'teammate',
                     NULL, 't1', NULL, NULL);
         INSERT INTO background VALUES ('b', 't1', 'Made-up command', 6);
         INSERT INTO messages (id, chat_id, turn_id, ts, role, kind, body, about, reply_task, reply_to) VALUES
             ('m1', 'c', 't1', 1, 'user', 'text', 'Plan the gravel walk', 't:7', 7, NULL),
             ('gone', 'c', 't1', 2, 'assistant', 'text', 'gravel deleted', NULL, NULL, NULL),
             ('m2', 'c', 't1', 3, 'assistant', 'text', 'The gravel map is ready', 't:7', NULL, 'm1'),
             ('m3', 'd', NULL, 4, 'user', 'text', 'Another road', NULL, NULL, NULL);
         DELETE FROM messages WHERE id = 'gone';
         INSERT INTO reactions VALUES ('m2', 'ann', 'c', 7);
         INSERT INTO reads VALUES ('c', '', 3, NULL), ('c', 't:7', 3, 1);
         INSERT INTO agent_context (chat_id, agent_id, used, updated_ts, told) VALUES ('c', 'mira', 9, 8, 1);
         INSERT INTO questions (chat_id, agent, question, choices, asked_ts) VALUES
             ('c', 'mira', 'Which name?', '[{\"label\":\"Ridge\"}]', 9);
         INSERT INTO board_lines (chat_id, owner, text, state) VALUES ('c', 'ann', 'Draw the map', 'doing');
         INSERT INTO tasks (number, chat_id, giver, owner, kind, what, state, created_ts, updated_ts, ask_id)
             VALUES (7, 'c', 'mira', 'ann', 'work', 'Draw it', 'done', 1, 1, 'a');
         INSERT INTO task_after VALUES (7, 7);
         INSERT INTO turn_answers VALUES ('t1', 7);
         INSERT INTO task_sessions VALUES (7, 'ann', 'c', 'acc', 's2', NULL, 0, 0);
         INSERT INTO plans (id, chat_id, ask_id, lead, created_ts) VALUES (1, 'c', 'a', 'mira', 1);
         INSERT INTO plan_versions (id, plan_id, n, message_id, turn_id, title, text, created_ts)
             VALUES (1, 1, 1, 'm2', 't1', 'Walk', 'Draw it', 1);
         INSERT INTO waits (id, chat_id, agent_id, task, kind, then_do, state, until_ts, created_ts)
             VALUES ('w', 'c', 'ann', 7, 'pr', 'merge', 'open', 9, 2);
         INSERT INTO quiet (chat_id) VALUES ('c');
         INSERT INTO check_runs VALUES ('r', 'p', 'abc', 'passed', NULL, 0, 'x', 1, 2);
         INSERT INTO check_steps VALUES ('r', 0, 'cargo test', 0, 5, 'ok');
         INSERT INTO project_checks VALUES ('p', 0, 'cargo test', 'person', 1);",
    )
    .unwrap();
    let before = kept(&conn);
    drop(conn);

    let conn = open(&path).unwrap();
    assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(kept(&conn), before);
    let found: Vec<i64> = conn
        .prepare(
            "SELECT rowid FROM message_search WHERE message_search MATCH 'gravel' ORDER BY rowid",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(found, [1, 3]);
    let broken: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(broken, 0);
    let left: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('tasks', 'task_after', 'waits', 'asks',
                 'plans', 'plan_versions', 'plan_parts', 'held_turns', 'turn_answers', 'task_sessions',
                 'review_notes', 'landings', 'changes', 'quiet', 'pr_cleanup', 'project_checks',
                 'project_check_allowed', 'check_runs', 'check_steps', 'check_caches', 'turns_next')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

/// 0069 removes the pauses of one agent; a chat's and the app's stay.
#[test]
fn an_agents_pause_goes_and_a_chats_and_the_apps_stay() {
    let path = std::env::temp_dir()
        .join(format!("gathr-db-agent-pause-{}", crate::ids::span_id()))
        .join("gathr.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..68] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 68;
         INSERT INTO pauses (scope, target, since_ts) VALUES
             ('app', '', 1), ('chat', 'c', 2), ('agent', 'mira', 3);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let left: Vec<String> = conn
        .prepare("SELECT scope FROM pauses ORDER BY since_ts")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(left, ["app", "chat"]);
}

/// 0070 gives agents a description: every agent from before stays, with none.
#[test]
fn agents_from_before_stay_with_no_description() {
    let path = std::env::temp_dir()
        .join(format!("gathr-db-description-{}", crate::ids::span_id()))
        .join("gathr.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..69] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 69;
         INSERT INTO accounts VALUES ('acc', 'claude', 'Main', 'main', 1);
         INSERT INTO agents (id, name, name_key, account_id, created_ts) VALUES
             ('mira', 'Mira', 'mira', 'acc', 1), ('bo', 'Bo', 'bo', 'acc', 2);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let rows: Vec<String> = conn
        .prepare("SELECT rowid || ' ' || id || ' ' || coalesce(description, '-') FROM agents ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows, ["1 mira -", "2 bo -"]);
}

/// 0072 adds the tools table, empty: every agent and setting from before stays as it was.
#[test]
fn tools_arrive_empty_and_what_was_there_stays() {
    let path = std::env::temp_dir()
        .join(format!("gathr-db-tools-{}", crate::ids::span_id()))
        .join("gathr.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..71] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 71;
         INSERT INTO accounts VALUES ('acc', 'claude', 'Main', 'main', 1);
         INSERT INTO agents (id, name, name_key, account_id, created_ts, shape) VALUES
             ('mira', 'Mira', 'mira', 'acc', 1, 'round');
         INSERT INTO settings (key, value) VALUES ('skills_off', '[\"old-notes\"]');",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let kept: String = conn
        .query_row(
            "SELECT a.id || ' ' || a.shape || ' ' || s.value FROM agents a, settings s
             WHERE s.key = 'skills_off'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kept, "mira round [\"old-notes\"]");
    let tools: i64 = conn
        .query_row(
            "SELECT count(*) FROM tools WHERE id != 'computer'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    // 0085 adds computer use, switched off: nothing else.
    assert_eq!(tools, 0);
}

/// 0073 adds a tool's sign-in, empty: a tool from before keeps its name, link and key.
#[test]
fn a_tool_from_before_keeps_its_key_and_has_no_sign_in() {
    let path = std::env::temp_dir()
        .join(format!("gathr-db-sign-in-{}", crate::ids::span_id()))
        .join("gathr.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..72] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 72;
         INSERT INTO tools (id, name, link, enabled, key, added_ts) VALUES
             ('t1', 'Tracker', 'https://tracker.example.com/mcp', 1, x'0102', 5);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let kept: String = conn
        .query_row(
            "SELECT name || ' ' || link || ' ' || hex(key) || ' ' || (sign_in IS NULL) FROM tools",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kept, "Tracker https://tracker.example.com/mcp 0102 1");
}

/// 0074 adds a tool's Client ID, empty: a tool from before keeps its name, link and sign-in.
#[test]
fn a_tool_from_before_keeps_its_sign_in_and_has_no_client_id() {
    let path = std::env::temp_dir()
        .join(format!("gathr-db-client-id-{}", crate::ids::span_id()))
        .join("gathr.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..73] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 73;
         INSERT INTO tools (id, name, link, enabled, sign_in, added_ts) VALUES
             ('t1', 'Tracker', 'https://tracker.example.com/mcp', 1, x'0102', 5);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let kept: String = conn
        .query_row(
            "SELECT name || ' ' || link || ' ' || hex(sign_in) || ' ' || (client_id IS NULL)
             FROM tools",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kept, "Tracker https://tracker.example.com/mcp 0102 1");
}

/// 0075 makes every reviewer a member: it stays on its chat and its project, the lead stays.
#[test]
fn a_reviewer_from_before_stays_as_a_member() {
    let path = std::env::temp_dir()
        .join(format!("gathr-db-no-reviewer-{}", crate::ids::span_id()))
        .join("gathr.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..74] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 74;
         INSERT INTO accounts VALUES ('acc', 'claude', 'Main', 'main', 1);
         INSERT INTO agents (id, name, name_key, account_id, created_ts, approvals)
             VALUES ('mira', 'Mira', 'mira', 'acc', 1, 'full'), ('rev', 'Rev', 'rev', 'acc', 2, 'full');
         INSERT INTO projects (id, name, name_key, folder, created_ts) VALUES ('p', 'Notes', 'notes', 'x', 1);
         INSERT INTO project_members VALUES ('p', 'mira', 'supervisor', 0), ('p', 'rev', 'reviewer', 1);
         INSERT INTO chats (id, title, created_ts, project_id) VALUES ('c', 'C', 1, 'p');
         INSERT INTO chat_members VALUES ('c', 'mira', 'supervisor', 1), ('c', 'rev', 'reviewer', 2);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let roles: String = conn
        .query_row(
            "SELECT (SELECT group_concat(agent_id || ' ' || role, ', ') FROM project_members)
                 || '; ' || (SELECT group_concat(agent_id || ' ' || role, ', ') FROM chat_members)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        roles,
        "mira supervisor, rev member; mira supervisor, rev member"
    );
}

/// 0076 closes the open questions of a chat archived before, from when it was archived; a listed
/// chat's open question and an answered one stay as they were.
#[test]
fn an_archived_chats_open_question_is_closed() {
    let path = std::env::temp_dir()
        .join(format!(
            "gathr-db-closed-questions-{}",
            crate::ids::span_id()
        ))
        .join("gathr.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..75] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 75;
         INSERT INTO chats (id, title, created_ts, archived_ts) VALUES ('old', 'Old', 1, 50), ('on', 'On', 1, NULL);
         INSERT INTO questions (chat_id, agent, question, asked_ts, answered_ts) VALUES
             ('old', 'mira', 'Open?', 2, NULL), ('old', 'mira', 'Answered?', 3, 4), ('on', 'mira', 'Open?', 5, NULL);",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let closed: String = conn
        .query_row(
            "SELECT group_concat(id || ' ' || coalesce(closed_ts, '-'), ', ') FROM questions",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(closed, "1 50, 2 -, 3 -");
}

/// 0078 rebuilds `messages` for a block: every message keeps its rowid and columns, its indexes
/// and search come back, a thumbs-up still points at its message, and a block is never indexed.
#[test]
fn messages_keep_everything_through_the_blocks_rebuild() {
    let path = super::tests::temp_db("blocks");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..77] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 77;
         INSERT INTO chats (id, title, created_ts) VALUES ('c', 'C', 1);
         INSERT INTO turns (id, chat_id, trace_id, status, created_ts) VALUES ('t', 'c', 'x', 'done', 1);
         INSERT INTO messages (id, chat_id, turn_id, ts, role, kind, body, to_agent, copy_of, picks, reply_to)
         VALUES ('gone', 'c', 't', 1, 'user', 'text', 'tomato deleted', NULL, NULL, NULL, NULL),
             ('asked', 'c', 't', 2, 'user', 'text', 'tomato bed', NULL, NULL, '[{\"at\":0}]', NULL),
             ('ran', 'c', 't', 3, 'assistant', 'tool', '{\"tool\":\"tomato\"}', NULL, NULL, NULL, NULL),
             ('said', 'c', 't', 4, 'assistant', 'text', 'tomato seeds', 'bo', 'asked', NULL, 'asked');
         DELETE FROM messages WHERE id = 'gone';
         INSERT INTO reactions (message_id, agent_id, chat_id, created_ts) VALUES ('said', 'person', 'c', 5);",
    )
    .unwrap();
    let rows = |conn: &Connection| -> Vec<String> {
        let sql = "SELECT rowid || id || chat_id || turn_id || ts || role || kind || body
                     || coalesce(to_agent, '-') || coalesce(copy_of, '-') || coalesce(picks, '-')
                     || coalesce(reply_to, '-') FROM messages ORDER BY rowid";
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let schema = |conn: &Connection| -> Vec<String> {
        let sql = "SELECT name FROM sqlite_schema WHERE tbl_name = 'messages' ORDER BY name";
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let found = |conn: &Connection| -> Vec<i64> {
        let sql =
            "SELECT rowid FROM message_search WHERE message_search MATCH 'tomato' ORDER BY rowid";
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let (before, mut names) = (rows(&conn), schema(&conn));
    // 0088 puts one index of a turn's every message in place of its openings' alone.
    for name in &mut names {
        if name == "messages_opening" {
            *name = "messages_by_turn".into();
        }
    }
    assert_eq!(found(&conn), [2, 4]);
    drop(conn);

    let conn = open(&path).unwrap();
    assert_eq!(rows(&conn), before);
    assert_eq!(schema(&conn), names);
    assert_eq!(found(&conn), [2, 4]);
    conn.execute_batch(
        "INSERT INTO messages (id, chat_id, turn_id, ts, role, kind, body) VALUES
             ('shown', 'c', 't', 6, 'assistant', 'block', '{\"kind\":\"table\",\"title\":\"tomato\"}');
         INSERT INTO message_search (message_search) VALUES ('integrity-check');",
    )
    .unwrap();
    assert_eq!(found(&conn), [2, 4]);
    let broken: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(broken, 0);
}

/// 0088 changes indexes only: every message, frame and event stays with its rowid, search finds what it found, the
/// new indexes serve the reads they're for, and the dropped ones are gone.
#[test]
fn every_row_stays_through_the_index_change() {
    let path = super::tests::temp_db("indexes");
    let conn = Connection::open(&path).unwrap();
    for sql in &MIGRATIONS[..87] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 87;
         INSERT INTO chats (id, title, created_ts) VALUES ('c', 'C', 1);
         INSERT INTO turns (id, chat_id, trace_id, status, created_ts) VALUES ('t', 'c', 'x', 'done', 1);
         INSERT INTO messages (id, chat_id, turn_id, ts, role, kind, body) VALUES
             ('gone', 'c', 't', 1, 'user', 'text', 'pebble deleted'),
             ('asked', 'c', 't', 2, 'user', 'text', 'pebble path'),
             ('ran', 'c', 't', 3, 'assistant', 'tool', '{\"tool\":\"pebble\"}'),
             ('said', 'c', 't', 4, 'assistant', 'text', 'pebble laid');
         DELETE FROM messages WHERE id = 'gone';
         INSERT INTO engine_raw (ts, chat_id, turn_id, direction, frame_type, size, body) VALUES
             (1, 'c', 't', 'out', 'system/init', 1, '{}'), (2, '', NULL, 'err', 'stderr', 1, 'oops');
         INSERT INTO events (id, ts, name, phase, trace_id, conversation_id, attrs) VALUES
             ('e1', 1, 'gathr.turn', 'point', 'x', 'c', jsonb('{\"a\":1}'));",
    )
    .unwrap();
    let rows = |conn: &Connection| -> Vec<String> {
        let sql = "SELECT 'm' || json_array(rowid, id, chat_id, turn_id, ts, role, kind, body) FROM messages
                   UNION ALL SELECT 'r' || json_array(id, ts, chat_id, turn_id, direction, frame_type, size, body)
                   FROM engine_raw
                   UNION ALL SELECT 'e' || json_array(rowid, id, ts, name, phase, trace_id, conversation_id, json(attrs))
                   FROM events ORDER BY 1";
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let found = |conn: &Connection| -> Vec<i64> {
        let sql =
            "SELECT rowid FROM message_search WHERE message_search MATCH 'pebble' ORDER BY rowid";
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let indexes = |conn: &Connection| -> String {
        let sql = "SELECT group_concat(name, ' ') FROM (SELECT name FROM sqlite_schema WHERE type = 'index'
                   AND name IN ('engine_raw_by_chat', 'messages_by_turn', 'messages_opening', 'events_by_room')
                   ORDER BY name)";
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    };
    let before = rows(&conn);
    assert_eq!(found(&conn), [2, 4]);
    assert_eq!(indexes(&conn), "events_by_room messages_opening");
    drop(conn);

    let conn = open(&path).unwrap();
    assert_eq!(rows(&conn), before);
    assert_eq!(found(&conn), [2, 4]);
    assert_eq!(indexes(&conn), "engine_raw_by_chat messages_by_turn");
    let plan = |sql: &str| -> String {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(3)).unwrap();
        rows.map(Result::unwrap).collect::<Vec<_>>().join("; ")
    };
    let last_words = "SELECT id, body FROM messages WHERE turn_id = 't' AND role = 'assistant'
                      AND kind = 'text' ORDER BY ts DESC, rowid DESC LIMIT 1";
    assert!(
        plan(last_words).contains("messages_by_turn"),
        "{}",
        plan(last_words)
    );
    let frames = "DELETE FROM engine_raw WHERE chat_id = 'c'";
    assert!(
        plan(frames).contains("engine_raw_by_chat"),
        "{}",
        plan(frames)
    );
}
