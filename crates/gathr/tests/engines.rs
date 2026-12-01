//! One engine per agent (0001, 0010 Sessions): an agent runs one turn at a time across its chats,
//! keeps a session in each chat, and its engine closes the gentle way to switch or when idle,
//! never killed: one that won't exit holds the switch and shows as a hold on the agent.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{TempDir, TestService, gathr, next_live, recording, sign_in_account};
use serde_json::{Value, json};

/// Every start's arguments, in order.
fn runs(args_file: &Path) -> Vec<Vec<String>> {
    let runs = std::fs::read_to_string(args_file).unwrap_or_default();
    runs.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn resumed(args: &[String]) -> bool {
    args.iter().any(|a| a == "--resume")
}

fn statuses(history: &Value) -> Vec<String> {
    let turns = history["turns"].as_array().cloned().unwrap_or_default();
    let status = |t: &Value| t["status"].as_str().unwrap_or_default().to_string();
    turns.iter().map(status).collect()
}

/// `signed_in` with the engine held after the message arrives, until `go` exists.
fn held_recording(dir: &Path) -> PathBuf {
    let held = dir.join("held.jsonl");
    let frames = std::fs::read_to_string(recording("signed_in")).unwrap();
    let (first, rest) = frames.split_once('\n').unwrap();
    std::fs::write(&held, format!("{first}\n{{\"dir\":\"hold\"}}\n{rest}")).unwrap();
    held
}

/// A signed-in account and an agent on it: the agent's id.
fn agent(service: &TestService, data: &Path, name: &str) -> String {
    let account = service.add_account(&format!("{name}'s"));
    sign_in_account(data, &account);
    let added = service.send(
        "POST",
        "/api/agents",
        json!({ "name": name, "account": account }),
    );
    assert_eq!(added.status, 200, "{}", added.body);
    added.json()["id"].as_str().unwrap().to_string()
}

fn send(service: &TestService, chat: &str, agent: &str) -> Value {
    let path = format!("/api/chats/{chat}/messages");
    let sent = service.send("POST", &path, json!({ "text": "Say hi", "agent": agent }));
    assert_eq!(sent.status, 200, "{}", sent.body);
    sent.json()
}

fn query(data: &Path, sql: &str) -> Vec<Value> {
    let (ok, rows) = gathr(data, &["diag", "query", sql]);
    assert!(ok, "{rows}");
    rows["rows"].as_array().cloned().unwrap_or_default()
}

fn until<T>(secs: u64, what: &str, mut found: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(found) = found() {
            return found;
        }
        assert!(Instant::now() < deadline, "waited {secs} s for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn an_agent_runs_one_turn_at_a_time_across_chats_and_keeps_a_session_in_each() {
    let data = TempDir::new();
    let (go, args) = (data.0.join("go"), data.0.join("args.jsonl"));
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &held_recording(&data.0)),
            ("GATHR_REPLAY_HOLD", &go),
            ("GATHR_REPLAY_ARGS", &args),
        ],
    );
    let (orin, cass) = (
        agent(&service, &data.0, "Orin"),
        agent(&service, &data.0, "Cass"),
    );
    let (a, b, c) = (service.new_chat(), service.new_chat(), service.new_chat());

    assert_eq!(send(&service, &a, &orin)["status"], "running");
    assert_eq!(
        send(&service, &b, &orin)["status"],
        "queued",
        "a second turn for a busy agent started in another chat"
    );
    // Another agent isn't held up by Orin's turn.
    assert_eq!(send(&service, &c, &cass)["status"], "running");
    assert_eq!(send(&service, &c, &orin)["status"], "queued");

    // Stop in one chat leaves the agent's turns in other chats alone.
    let stopped = service.send("POST", &format!("/api/chats/{c}/stop"), json!({}));
    assert_eq!(stopped.status, 200, "{}", stopped.body);
    let history = service.call("GET", &format!("/api/chats/{a}")).json();
    assert_eq!(statuses(&history), ["running"], "{history}");
    let history = service.call("GET", &format!("/api/chats/{b}")).json();
    assert_eq!(statuses(&history), ["queued"], "{history}");

    std::fs::write(&go, "").unwrap();
    service.wait_for(&b, 10, "chat B's turn, after A's", |h| {
        statuses(h) == ["done"]
    });
    send(&service, &a, &orin);
    service.wait_for(&a, 10, "chat A's second turn", |h| {
        statuses(h) == ["done", "done"]
    });
    send(&service, &a, &cass);
    service.wait_for(&a, 10, "Cass's first turn in chat A", |h| {
        statuses(h).len() == 3 && statuses(h)[2] == "done"
    });

    // Orin in A (new), Cass in C (new), Orin in B (new), Orin in A (resumed), Cass in A (new).
    let runs = runs(&args);
    let resumes: Vec<bool> = runs.iter().map(|r| resumed(r)).collect();
    assert_eq!(resumes, [false, false, false, true, false], "{runs:?}");
}

#[test]
fn a_switch_held_by_an_engine_that_wont_exit_shows_as_a_hold_and_is_never_killed() {
    let data = TempDir::new();
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &recording("signed_in")),
            ("GATHR_REPLAY_INIT", Path::new("linger")),
            ("GATHR_REPLAY_LINGER_MS", Path::new("2500")),
            ("GATHR_HOLD_AFTER_MS", Path::new("300")),
        ],
    );
    let orin = agent(&service, &data.0, "Orin");
    let (a, b) = (service.new_chat(), service.new_chat());
    send(&service, &a, &orin);
    service.wait_for(&a, 10, "the first turn", |h| statuses(h) == ["done"]);

    // Chat B needs its own session, so A's engine closes; it lingers past the hold time.
    let started = Instant::now();
    let waiting = send(&service, &b, &orin);
    assert_eq!(waiting["status"], "queued");
    let hold = until(5, "the agent to show a hold", || {
        let agents = service.call("GET", "/api/agents").json();
        let hold = agents["agents"][0]["hold"].clone();
        (!hold.is_null()).then_some(hold)
    });
    assert!(hold["why"].is_string(), "{hold}");
    let history = service.call("GET", &format!("/api/chats/{b}")).json();
    assert_eq!(
        statuses(&history),
        ["queued"],
        "the next turn started while the old engine was still there: {history}"
    );

    service.wait_for(&b, 10, "the turn after the hold", |h| {
        statuses(h) == ["done"]
    });
    assert!(
        started.elapsed() >= Duration::from_millis(2000),
        "the lingering engine was cut short after {:?}",
        started.elapsed()
    );
    let agents = service.call("GET", "/api/agents").json();
    assert!(agents["agents"][0]["hold"].is_null(), "{agents}");
    let closes = query(
        &data.0,
        "SELECT error_type, json_extract(attrs, '$.\"process.exit.code\"') AS code \
         FROM event_log WHERE name = 'gathr.engine.close'",
    );
    assert_eq!(closes.len(), 1, "{closes:?}");
    assert!(
        closes[0]["error_type"].is_null() && closes[0]["code"] == 0,
        "the held engine didn't exit on its own: {closes:?}"
    );
    let holds = query(
        &data.0,
        "SELECT ref FROM event_log WHERE name = 'gathr.engine.hold'",
    );
    assert_eq!(holds.len(), 1, "the hold wasn't recorded: {holds:?}");
    // The waiting turn's reference explains why it waited (0019).
    let reference = waiting["ref"].as_str().unwrap();
    let (_, trace) = gathr(&data.0, &["diag", "trace", reference]);
    assert!(
        trace.to_string().contains("gathr.engine.hold"),
        "the turn's reference doesn't find the hold: {trace}"
    );
}

#[test]
fn an_idle_engine_closes_gently_and_the_next_turn_resumes_its_session() {
    let data = TempDir::new();
    let args = data.0.join("args.jsonl");
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &recording("signed_in")),
            ("GATHR_REPLAY_ARGS", &args),
            ("GATHR_IDLE_CLOSE_MS", Path::new("300")),
        ],
    );
    let orin = agent(&service, &data.0, "Orin");
    let chat = service.new_chat();
    send(&service, &chat, &orin);
    service.wait_for(&chat, 10, "the first turn", |h| statuses(h) == ["done"]);

    let sql = "SELECT error_type, json_extract(attrs, '$.why') AS why, \
               json_extract(attrs, '$.\"process.exit.code\"') AS code \
               FROM event_log WHERE name = 'gathr.engine.close'";
    let closed = until(5, "the idle close", || query(&data.0, sql).pop());
    assert!(
        closed["error_type"].is_null() && closed["code"] == 0,
        "{closed}"
    );
    assert!(
        closed["why"].as_str().unwrap_or_default().contains("idle"),
        "{closed}"
    );

    send(&service, &chat, &orin);
    service.wait_for(&chat, 10, "the turn after the idle close", |h| {
        statuses(h) == ["done", "done"]
    });
    let runs = runs(&args);
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert!(resumed(&runs[1]), "the session wasn't resumed: {runs:?}");
}

/// `signed_in`, held until `go` exists, with a message sent into the turn read only after the
/// turn's result, 400 ms later, and answered as a turn of its own (as Claude Code does).
fn read_after_turn_recording(dir: &Path) -> PathBuf {
    let rows: Vec<Value> = std::fs::read_to_string(recording("signed_in"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let out = |frame: Value| json!({ "dir": "out", "line": frame.to_string() });
    let mut all = rows[..2].to_vec();
    all.extend([json!({ "dir": "hold" }), json!({ "dir": "in" })]);
    all.extend(rows[2..].iter().cloned());
    all.push(json!({ "dir": "sleep", "line": "400" }));
    all.push(out(json!({ "type": "user", "isReplay": true,
        "message": { "role": "user", "content": "Follow up" } })));
    all.push(out(json!({ "type": "assistant",
        "message": { "content": [{ "type": "text", "text": "FOLLOWUP REPLY" }] } })));
    all.push(rows.last().unwrap().clone());
    let file = dir.join("read-after-turn.jsonl");
    let text: Vec<String> = all.iter().map(Value::to_string).collect();
    std::fs::write(&file, text.join("\n")).unwrap();
    file
}

/// A message sent into a turn is accepted; switching the agent to another chat must wait for
/// the engine to read and answer it, or the message is lost.
#[test]
fn a_message_sent_into_a_turn_is_answered_before_the_agent_moves_to_another_chat() {
    let data = TempDir::new();
    let go = data.0.join("go");
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &read_after_turn_recording(&data.0)),
            ("GATHR_REPLAY_HOLD", &go),
        ],
    );
    let orin = agent(&service, &data.0, "Orin");
    let (a, b) = (service.new_chat(), service.new_chat());
    assert_eq!(send(&service, &a, &orin)["status"], "running");
    let path = format!("/api/chats/{a}/messages");
    let steered = service.send("POST", &path, json!({ "text": "Follow up", "agent": orin }));
    assert_eq!(steered.json()["steered"], true, "{}", steered.body);
    assert_eq!(send(&service, &b, &orin)["status"], "queued");
    // No timer gives up on it: the turn runs 31 s, past the 30 s an earlier fix allowed.
    std::thread::sleep(Duration::from_secs(31));
    std::fs::write(&go, "").unwrap();

    let history = service.wait_for(&a, 10, "the follow-up's own turn", |h| {
        statuses(h) == ["done", "done"]
    });
    assert!(
        history.to_string().contains("FOLLOWUP REPLY"),
        "the follow-up's answer was lost: {history}"
    );
    service.wait_for(&b, 10, "chat B's turn, after the follow-up", |h| {
        statuses(h) == ["running"]
    });
}

/// A turn that arrives while an idle close is held still finds the hold from its reference.
#[test]
fn a_turn_sent_during_an_idle_hold_traces_the_hold() {
    let data = TempDir::new();
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &recording("signed_in")),
            ("GATHR_REPLAY_INIT", Path::new("linger")),
            ("GATHR_REPLAY_LINGER_MS", Path::new("3000")),
            ("GATHR_HOLD_AFTER_MS", Path::new("300")),
            ("GATHR_IDLE_CLOSE_MS", Path::new("500")),
        ],
    );
    let orin = agent(&service, &data.0, "Orin");
    let chat = service.new_chat();
    send(&service, &chat, &orin);
    service.wait_for(&chat, 10, "the first turn", |h| statuses(h) == ["done"]);
    until(5, "the idle close to hold", || {
        let agents = service.call("GET", "/api/agents").json();
        (!agents["agents"][0]["hold"].is_null()).then_some(())
    });

    let waiting = send(&service, &chat, &orin);
    assert_eq!(waiting["status"], "queued", "{waiting}");
    let (_, trace) = gathr(
        &data.0,
        &["diag", "trace", waiting["ref"].as_str().unwrap()],
    );
    assert!(
        trace.to_string().contains("gathr.engine.hold"),
        "the turn's reference doesn't find the hold: {trace}"
    );
}

#[test]
fn a_deleted_agents_engine_closes_at_once() {
    let data = TempDir::new();
    let service = TestService::with_engine(&data.0, &[("GATHR_REPLAY", &recording("signed_in"))]);
    let (orin, bo) = (
        agent(&service, &data.0, "Orin"),
        agent(&service, &data.0, "Bo"),
    );
    // With Bo in it the chat stays (0069): a chat Orin was alone in would go, with its events.
    let members =
        json!([{ "agent": orin, "role": "supervisor" }, { "agent": bo, "role": "member" }]);
    let made = service.send("POST", "/api/chats", json!({ "members": members }));
    assert_eq!(made.status, 200, "{}", made.body);
    let chat = made.json()["id"].as_str().unwrap().to_string();
    send(&service, &chat, &orin);
    service.wait_for(&chat, 10, "the turn", |h| statuses(h) == ["done"]);

    let deleted = service.call("DELETE", &format!("/api/agents/{orin}"));
    assert_eq!(deleted.status, 200, "{}", deleted.body);
    let sql = "SELECT error_type, json_extract(attrs, '$.why') AS why, \
               json_extract(attrs, '$.\"process.exit.code\"') AS code \
               FROM event_log WHERE name = 'gathr.engine.close'";
    let closed = until(5, "the deleted agent's engine to close", || {
        query(&data.0, sql).pop()
    });
    assert_eq!(closed["why"], "its agent was deleted", "{closed}");
    assert!(
        closed["error_type"].is_null() && closed["code"] == 0,
        "{closed}"
    );
}

/// `signed_in` held after its init, so its conversation is kept: it never reads its input again.
fn held_after_init(dir: &Path) -> PathBuf {
    let frames = std::fs::read_to_string(recording("signed_in")).unwrap();
    let mut lines: Vec<&str> = frames.lines().collect();
    lines.insert(2, r#"{"dir":"hold"}"#);
    let held = dir.join("held-after-init.jsonl");
    std::fs::write(&held, lines.join("\n") + "\n").unwrap();
    held
}

/// Stop on an engine that never answers it (the owner's "Close the engine", 2026-11-30): after the
/// wait the engine is closed, the turn ends stopped, the chat stops working, and the next message
/// runs on a new engine in the same conversation.
#[test]
fn an_engine_that_doesnt_answer_stop_is_closed_and_the_next_turn_resumes() {
    let data = TempDir::new();
    let (go, args) = (data.0.join("go"), data.0.join("args.jsonl"));
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &held_after_init(&data.0)),
            ("GATHR_REPLAY_HOLD", &go),
            ("GATHR_REPLAY_ARGS", &args),
            ("GATHR_STOP_WAIT_MS", Path::new("300")),
        ],
    );
    let orin = agent(&service, &data.0, "Orin");
    let chat = service.new_chat();
    assert_eq!(send(&service, &chat, &orin)["status"], "running");
    let kept = format!("SELECT session_id FROM engine_sessions WHERE chat_id = '{chat}'");
    until(10, "the conversation to be kept", || {
        query(&data.0, &kept).pop()
    });

    let stopped = service.send("POST", &format!("/api/chats/{chat}/stop"), json!({}));
    assert_eq!(stopped.status, 200, "{}", stopped.body);
    service.wait_for(&chat, 10, "the stopped turn's row", |h| {
        statuses(h) == ["stopped"]
    });
    until(10, "the chat to stop working", || {
        let chats = service.call("GET", "/api/chats").json();
        let row = chats
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == chat.as_str())
            .cloned();
        (row.unwrap()["working"] == false).then_some(())
    });
    let sql = "SELECT error_type, json_extract(attrs, '$.why') AS why \
               FROM event_log WHERE name = 'gathr.engine.close'";
    let closes = query(&data.0, sql);
    assert_eq!(closes.len(), 1, "{closes:?}");
    assert_eq!(closes[0]["error_type"], "killed", "{closes:?}");

    std::fs::write(&go, "").unwrap();
    send(&service, &chat, &orin);
    service.wait_for(&chat, 10, "the next turn, on a new engine", |h| {
        statuses(h) == ["stopped", "done"]
    });
    let runs = runs(&args);
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert!(
        resumed(&runs[1]),
        "the conversation wasn't resumed: {runs:?}"
    );
}

/// The Browser tab's Stop names one agent: only its turn stops, and another agent's turn in the same chat
/// runs on.
#[test]
fn stopping_one_agent_leaves_another_agents_turn_in_the_chat_running() {
    let data = TempDir::new();
    let go = data.0.join("go");
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &held_recording(&data.0)),
            ("GATHR_REPLAY_HOLD", &go),
            ("GATHR_STOP_WAIT_MS", Path::new("300")),
        ],
    );
    let (kit, orin) = (
        agent(&service, &data.0, "Kit"),
        agent(&service, &data.0, "Orin"),
    );
    let chat = service.new_chat();
    let kits = send(&service, &chat, &kit)["turn"].clone();
    let orins = send(&service, &chat, &orin)["turn"].clone();

    let body = json!({ "agent": kit });
    let stopped = service.send("POST", &format!("/api/chats/{chat}/stop"), body);
    assert_eq!(stopped.status, 200, "{}", stopped.body);
    assert_eq!(stopped.json()["stopped"], json!([kits]), "{}", stopped.body);
    let history = service.wait_for(&chat, 10, "Kit's turn to stop", |h| {
        h["turns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == kits && t["status"] == "stopped")
    });
    let turns = history["turns"].as_array().unwrap();
    let orins = turns.iter().find(|t| t["id"] == orins).unwrap();
    assert_eq!(orins["status"], "running", "{history}");
    std::fs::write(&go, "").unwrap();
}

/// One agent busy starting holds up nobody else's chat: while Orin's start waits on the account's
/// renewal gate (Cass's start is renewing the login, up to 30 s), another chat opens, and Stop and
/// Stop now there answer, all before Orin's start goes on.
#[test]
fn an_agent_starting_its_engine_holds_up_no_other_chat() {
    let data = TempDir::new();
    let go = data.0.join("go");
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &held_recording(&data.0)),
            ("GATHR_REPLAY_HOLD", &go),
        ],
    );
    let account = service.add_account("Team");
    let login = |minutes: i64| {
        let folder = data.0.join("accounts").join(&account).join("claude");
        std::fs::create_dir_all(&folder).unwrap();
        let expires = gathr::ids::now_us() / 1000 + minutes * 60_000;
        let login = json!({ "claudeAiOauth": {
            "accessToken": "made-up", "refreshToken": "made-up", "expiresAt": expires } });
        std::fs::write(folder.join(".credentials.json"), login.to_string()).unwrap();
    };
    // Due for renewal: the first start renews it, and every other waits on the gate.
    login(1);
    let named = |name: &str| {
        let body = json!({ "name": name, "account": account });
        let added = service.send("POST", "/api/agents", body);
        assert_eq!(added.status, 200, "{}", added.body);
        added.json()["id"].as_str().unwrap().to_string()
    };
    let (cass, orin) = (named("Cass"), named("Orin"));
    let (a, b) = (service.new_chat(), service.new_chat());
    assert_eq!(send(&service, &b, &cass)["status"], "running");

    std::thread::scope(|scope| {
        let starting = scope.spawn(|| send(&service, &a, &orin));
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            !starting.is_finished(),
            "Orin's start didn't wait on the gate"
        );

        let asked = Instant::now();
        let history = service.call("GET", &format!("/api/chats/{b}"));
        assert_eq!(history.status, 200, "{}", history.body);
        let stopped = service.send("POST", &format!("/api/chats/{b}/stop"), json!({}));
        assert_eq!(stopped.status, 200, "{}", stopped.body);
        let scope_b = json!({ "scope": "chat", "target": b });
        let stopped_now = service.send("POST", "/api/pauses/stop", scope_b);
        assert_eq!(stopped_now.status, 200, "{}", stopped_now.body);
        assert!(
            !starting.is_finished(),
            "the answers came only once Orin's start went on, after {:?}",
            asked.elapsed()
        );

        login(60);
        let started = starting.join().unwrap();
        assert_eq!(started["status"], "running", "{started}");
    });
    // The held engines go on, so they exit as the service stops rather than at its grace.
    std::fs::write(&go, "").unwrap();
}

/// An engine that exits before reading a message sent into its turn: the message becomes the
/// chat's next turn and is sent again, never dropped.
#[test]
fn a_message_the_engine_never_read_becomes_the_chats_next_turn() {
    let data = TempDir::new();
    let go = data.0.join("go");
    let frames = std::fs::read_to_string(recording("signed_in")).unwrap();
    let (first, rest) = frames.split_once('\n').unwrap();
    let exits = data.0.join("exits.jsonl");
    let rows = format!(
        "{first}\n{{\"dir\":\"hold\"}}\n{{\"dir\":\"in\"}}\n{rest}\n{{\"dir\":\"exit\",\"line\":\"0\"}}"
    );
    std::fs::write(&exits, rows).unwrap();
    let service = TestService::with_engine(
        &data.0,
        &[("GATHR_REPLAY", &exits), ("GATHR_REPLAY_HOLD", &go)],
    );
    let orin = agent(&service, &data.0, "Orin");
    let chat = service.new_chat();
    let first = send(&service, &chat, &orin)["turn"].clone();
    let path = format!("/api/chats/{chat}/messages");
    let steered = service.send("POST", &path, json!({ "text": "Follow up", "agent": orin }));
    assert_eq!(steered.json()["steered"], true, "{}", steered.body);
    let mut live = service.live();
    std::fs::write(&go, "").unwrap();

    // An open window learns the message moved, so the new turn's failure or reply shows under it.
    loop {
        let update = next_live(&mut live);
        let message = &update["message"];
        if update["type"] == "message" && message["body"] == "Follow up" {
            assert_ne!(message["turn"], first, "{update}");
            break;
        }
    }

    let history = service.wait_for(&chat, 10, "the follow-up as a turn of its own", |h| {
        statuses(h).len() == 2 && statuses(h)[1] == "running"
    });
    let second = history["turns"][1]["id"].clone();
    let moved = history["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["body"] == "Follow up" && m["turn"] == second);
    assert!(moved, "the follow-up isn't the new turn's: {history}");
    let requeued = common::opened(&data.0, &second);
    assert_eq!(requeued, (json!("person"), Value::Null), "{history}");
}
