//! An agent's wait with a check (`gathr::waits`) through a real service and the replay engine: saved, it is still
//! looked at after a restart, and its passing check gives the agent one turn opened by the wait; one past its limit
//! gives the timed-out turn, which a pause holds until Resume. Looks are shortened with `GATHR_WAIT_EVERY_MS`. Each
//! run would spend the person's tokens.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, TestService, call_tool, held_recording, sign_in_account, text, until};
use serde_json::{Value, json};

/// A service whose engine holds its first turn until `go` exists, looking at waits every half second.
fn service(data: &Path, replay: &Path) -> TestService {
    let (go, env) = (data.join("go"), data.join("env.jsonl"));
    let every = PathBuf::from("500");
    TestService::with_engine(
        data,
        &[
            ("GATHR_REPLAY", replay),
            ("GATHR_REPLAY_HOLD", &go),
            ("GATHR_REPLAY_ENV", &env),
            ("GATHR_WAIT_EVERY_MS", &every),
        ],
    )
}

/// A chat whose agent's turn is held running: the chat and the engine's token.
fn held_turn(service: &TestService, data: &Path) -> (String, String) {
    let account = service.add_account("Garden");
    sign_in_account(data, &account);
    let made = service.send(
        "POST",
        "/api/agents",
        json!({ "name": "Ann", "account": account }),
    );
    assert_eq!(made.status, 200, "{}", made.body);
    let ann = made.json()["id"].as_str().unwrap().to_string();
    let chat = service.new_chat();
    let path = format!("/api/chats/{chat}/messages");
    let sent = service.send(
        "POST",
        &path,
        json!({ "text": "Water the trays", "agent": ann }),
    );
    assert_eq!(sent.status, 200, "{}", sent.body);
    let token = until(10, "the engine's token", || {
        let line = std::fs::read_to_string(data.join("env.jsonl")).ok()?;
        let first: Value = serde_json::from_str(line.lines().next()?).ok()?;
        first["GATHR_AGENT_TOKEN"].as_str().map(String::from)
    });
    (chat, token)
}

/// A check that passes once `file` exists, in the shell `terminal_run` uses.
fn exists(file: &Path) -> String {
    match cfg!(windows) {
        true => format!("Test-Path '{}'", file.display()),
        false => format!("test -f '{}'", file.display()),
    }
}

/// Calls `wait` as the agent: the wait's id.
fn wait(service: &TestService, token: &str, check: &str, minutes: i64) -> String {
    let asked = json!({ "for": "the seed trays", "check": check, "minutes": minutes, "then": "water them" });
    let said = text(&call_tool(service.info.port, token, "wait", asked));
    assert!(said.starts_with("Wait "), "{said}");
    said.split_whitespace().nth(1).unwrap().to_string()
}

/// The chat's turn a wait opened, once its `done` holds, and Gathr's words in it.
fn woken(service: &TestService, chat: &str, done: impl Fn(&Value) -> bool) -> (Value, Value) {
    let history = service.wait_for(chat, 30, "the wait's turn", |h| {
        let turns = h["turns"].as_array().unwrap();
        turns.iter().any(|t| t["opened"] == "wait" && done(t))
    });
    let turns = history["turns"].as_array().unwrap();
    let turn = turns
        .iter()
        .find(|t| t["opened"] == "wait")
        .unwrap()
        .clone();
    let messages = history["messages"].as_array().unwrap();
    let said = messages
        .iter()
        .find(|m| m["turn"] == turn["id"] && m["role"] == "gathr");
    (turn, said.unwrap().clone())
}

#[test]
fn a_wait_saved_before_a_restart_is_looked_at_after_it_and_wakes_its_agent_when_ready() {
    let data = TempDir::new();
    let replay = held_recording(&data.0, "signed_in");
    let first = service(&data.0, &replay);
    let (chat, token) = held_turn(&first, &data.0);
    let ready = data.0.join("trays-ready");
    let id = wait(&first, &token, &exists(&ready), 30);
    let history = first.call("GET", &format!("/api/chats/{chat}")).json();
    let row = history["background"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == id.as_str());
    let row = row.unwrap_or_else(|| panic!("no row for the wait: {history}"));
    assert_eq!(
        (&row["kind"], &row["description"]),
        (&json!("wait"), &json!("the seed trays"))
    );
    std::fs::write(data.0.join("go"), "").unwrap();
    first.wait_for(&chat, 20, "Ann's turn", |h| {
        h["turns"][0]["status"] == "done"
    });
    assert!(first.stop().success());

    // Its check passes while Gathr is closed: the look after the start wakes Ann once, with the ready words.
    std::fs::write(&ready, "").unwrap();
    let second = service(&data.0, &replay);
    let (turn, said) = woken(&second, &chat, |t| t["status"] == "done");
    assert_eq!(turn["agent"], said["agent"]);
    let body = said["body"].as_str().unwrap();
    assert!(
        body.starts_with("Your wait for \"the seed trays\" is over: the check passed."),
        "{body}"
    );
    assert_eq!(
        said["wait"],
        json!({ "id": id, "for": "the seed trays", "how": "ready" })
    );
    std::thread::sleep(std::time::Duration::from_secs(2));
    let history = second.call("GET", &format!("/api/chats/{chat}")).json();
    let turns = history["turns"].as_array().unwrap();
    assert_eq!(
        turns.iter().filter(|t| t["opened"] == "wait").count(),
        1,
        "{history}"
    );
    let row = history["background"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == id.as_str());
    assert_eq!(row.unwrap()["status"], "ready", "{history}");
}

#[test]
fn a_wait_past_its_limit_wakes_its_agent_timed_out_held_by_a_pause_until_resume() {
    let data = TempDir::new();
    let replay = held_recording(&data.0, "signed_in");
    let service = service(&data.0, &replay);
    let (chat, token) = held_turn(&service, &data.0);
    let id = wait(&service, &token, &exists(&data.0.join("never")), 5);
    std::fs::write(data.0.join("go"), "").unwrap();
    service.wait_for(&chat, 20, "Ann's turn", |h| {
        h["turns"][0]["status"] == "done"
    });
    let paused = service.send(
        "POST",
        "/api/pauses",
        json!({ "scope": "chat", "target": chat }),
    );
    assert_eq!(paused.status, 200, "{}", paused.body);

    // Its limit passes: the wake is held by the pause.
    let db = gathr::db::open(&data.0.join("gathr.db")).unwrap();
    db.execute("UPDATE checked_waits SET until_ts = 0 WHERE id = ?1", [&id])
        .unwrap();
    let (_, said) = woken(&service, &chat, |t| t["held"] == "pause");
    let body = said["body"].as_str().unwrap();
    let head = "Your wait for \"the seed trays\" reached its limit of 5 minutes and the check still fails.";
    assert!(body.starts_with(head), "{body}");
    assert_eq!(said["wait"]["how"], "timed_out");

    let resumed = service.send(
        "POST",
        "/api/pauses/resume",
        json!({ "scope": "chat", "target": chat }),
    );
    assert_eq!(resumed.status, 200, "{}", resumed.body);
    // It starts: the stand-in engine, kept open from Ann's first turn, has no second reply to give.
    woken(&service, &chat, |t| {
        t["status"] == "running" && t["held"].is_null()
    });
}
