//! Scheduled work through a real service and the replay engine: a schedule that came due while the service was
//! stopped queues exactly one turn in its chat for its agent as the service starts, and a start after that queues no
//! second one. Each run would spend the person's tokens.

mod common;

use common::{TempDir, TestService, recording, sign_in_account, until};
use gathr::schedules::{self, When, when};
use serde_json::{Value, json};

/// The chat's turns that scheduled words opened, with their agents and states.
fn scheduled(history: &Value) -> Vec<Value> {
    let turns = history["turns"].as_array().cloned().unwrap_or_default();
    turns
        .into_iter()
        .filter(|t| t["opened"] == "scheduled")
        .collect()
}

/// A schedule of `agent`'s in `chat` that is due now: made earlier, with its time the minute this PC's clock shows.
fn due_now(
    data: &std::path::Path,
    chat: &str,
    agent: &str,
    kept: (&str, &str),
    once: bool,
) -> String {
    let conn = gathr::db::open(&data.join("gathr.db")).unwrap();
    let now = gathr::ids::now_us();
    let clock = when::local(&conn, now).unwrap();
    let (at, _) = when::at(&conn, &clock.date, 0, clock.minute).unwrap();
    let every = When::Days {
        minute: clock.minute,
        days: "0123456".into(),
    };
    let made = match once {
        true => schedules::add(
            &conn,
            (chat, agent),
            kept,
            &When::Once(now + 60_000_000),
            now,
        ),
        false => schedules::add(&conn, (chat, agent), kept, &every, now),
    };
    let id = made.unwrap().id;
    conn.execute(
        "UPDATE schedules SET next_ts = ?2, once_ts = CASE WHEN once_ts IS NOT NULL THEN ?2 END WHERE id = ?1",
        rusqlite::params![id, at],
    )
    .unwrap();
    id
}

fn agent(service: &TestService, name: &str, account: &str) -> String {
    let made = service.send(
        "POST",
        "/api/agents",
        json!({ "name": name, "account": account }),
    );
    assert_eq!(made.status, 200, "{}", made.body);
    made.json()["id"].as_str().unwrap().to_string()
}

/// A chat of `agents`, the first leading.
fn chat_of(service: &TestService, agents: &[&str]) -> String {
    let role = |i: usize| if i == 0 { "supervisor" } else { "member" };
    let members: Vec<Value> = agents
        .iter()
        .enumerate()
        .map(|(i, a)| json!({ "agent": a, "role": role(i) }))
        .collect();
    let made = service.send("POST", "/api/chats", json!({ "members": members }));
    assert_eq!(made.status, 200, "{}", made.body);
    made.json()["id"].as_str().unwrap().to_string()
}

#[test]
fn a_due_schedule_queues_one_turn_and_a_restart_queues_no_second() {
    let data = TempDir::new();
    let replay = recording("signed_in");
    let start = || TestService::with_engine(&data.0, &[("GATHR_REPLAY", &replay)]);
    let service = start();
    let account = service.add_account("Garden");
    sign_in_account(&data.0, &account);
    let made = service.send(
        "POST",
        "/api/agents",
        json!({ "name": "Ann", "account": account }),
    );
    assert_eq!(made.status, 200, "{}", made.body);
    let ann = made.json()["id"].as_str().unwrap().to_string();
    let chat = chat_of(&service, &[&ann]);
    assert!(service.stop().success());

    // Due while the service was stopped: it runs as the service starts, once, for Ann.
    let water = due_now(
        &data.0,
        &chat,
        &ann,
        ("Water the trays", "Remind me to water the seed trays"),
        false,
    );
    let service = start();
    let history = service.wait_for(&chat, 30, "the scheduled turn to end", |h| {
        scheduled(h).iter().any(|t| t["status"] == "done")
    });
    let turns = scheduled(&history);
    assert_eq!(turns.len(), 1, "{history}");
    assert_eq!(turns[0]["agent"], json!(ann));
    let messages = history["messages"].as_array().unwrap();
    let words = messages.iter().find(|m| m["role"] == "user").unwrap();
    assert_eq!(words["body"], "Remind me to water the seed trays");
    assert_eq!(words["turn"], turns[0]["id"]);
    assert!(words["scheduled"].is_string(), "{words}");
    let shown = service
        .call("GET", &format!("/api/schedules/{water}"))
        .json();
    assert_eq!(shown["runs"].as_array().unwrap().len(), 1, "{shown}");
    assert_eq!(shown["name"], "Water the trays");
    assert!(service.stop().success());

    // Started again: the first schedule's next time is tomorrow, so only the one due now runs.
    let report = ("Planting report", "Send the planting report");
    let report = due_now(&data.0, &chat, &ann, report, true);
    let service = start();
    let history = service.wait_for(&chat, 30, "the second scheduled turn to end", |h| {
        scheduled(h)
            .iter()
            .filter(|t| t["status"] == "done")
            .count()
            == 2
    });
    assert_eq!(scheduled(&history).len(), 2, "{history}");
    let shown = service
        .call("GET", &format!("/api/schedules/{water}"))
        .json();
    assert_eq!(shown["runs"].as_array().unwrap().len(), 1, "{shown}");
    // A once that ran leaves the list.
    let listed = service.call("GET", "/api/schedules").json();
    let ids: Vec<&Value> = listed["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| &s["id"])
        .collect();
    assert_eq!(ids, [&json!(water)], "{listed} {report}");
}

/// The audit's case (2026-12-07): an agent that left a chat had its schedule there still queue its turn.
#[test]
fn a_schedule_of_an_agent_that_left_its_chat_queues_no_turn() {
    let data = TempDir::new();
    let replay = recording("signed_in");
    let start = || TestService::with_engine(&data.0, &[("GATHR_REPLAY", &replay)]);
    let service = start();
    let account = service.add_account("Garden");
    sign_in_account(&data.0, &account);
    let (ann, bo) = (
        agent(&service, "Ann", &account),
        agent(&service, "Bo", &account),
    );
    let chat = chat_of(&service, &[&ann, &bo]);
    assert!(service.stop().success());
    let water = due_now(
        &data.0,
        &chat,
        &ann,
        ("Water the trays", "Remind me to water the seed trays"),
        false,
    );
    // Not due before Ann leaves.
    let db = rusqlite::Connection::open(data.0.join("gathr.db")).unwrap();
    db.execute("UPDATE schedules SET next_ts = next_ts + 3600000000", [])
        .unwrap();
    drop(db);

    // Ann leaves: the schedule is disabled, and Run now and enabling it are refused.
    let service = start();
    let members = json!([{ "agent": bo, "role": "supervisor" }]);
    let left = service.send(
        "PATCH",
        &format!("/api/chats/{chat}"),
        json!({ "members": members }),
    );
    assert_eq!(left.status, 200, "{}", left.body);
    let path = format!("/api/schedules/{water}");
    let shown = service.call("GET", &path).json();
    assert_eq!(shown["enabled"], false, "{shown}");
    let run = service.call("POST", &format!("{path}/run"));
    assert_ne!(run.status, 200, "{}", run.body);
    let on = service.send("PATCH", &path, json!({ "enabled": true }));
    assert_ne!(on.status, 200, "{}", on.body);
    assert!(service.stop().success());

    // Enabled and due anyway, as one saved before this fix: the start disables it and queues nothing.
    let db = rusqlite::Connection::open(data.0.join("gathr.db")).unwrap();
    let now = gathr::ids::now_us();
    db.execute("UPDATE schedules SET next_ts = ?1", [now])
        .unwrap();
    drop(db);
    let service = start();
    until(20, "the schedule disabled", || {
        let shown = service.call("GET", &path).json();
        (shown["enabled"] == false).then_some(())
    });
    let history = service.call("GET", &format!("/api/chats/{chat}")).json();
    assert!(scheduled(&history).is_empty(), "{history}");
    let shown = service.call("GET", &path).json();
    assert!(shown["runs"].as_array().unwrap().is_empty(), "{shown}");
}

/// The audit's case (2026-12-07): a scheduled run a pause held started at the next start, read as the person's message.
#[test]
fn a_scheduled_run_a_pause_holds_stays_held_after_a_restart() {
    let data = TempDir::new();
    let replay = recording("signed_in");
    let start = || TestService::with_engine(&data.0, &[("GATHR_REPLAY", &replay)]);
    let service = start();
    let account = service.add_account("Garden");
    sign_in_account(&data.0, &account);
    let ann = agent(&service, "Ann", &account);
    let chat = chat_of(&service, &[&ann]);
    let pause = json!({ "scope": "chat", "target": chat });
    assert_eq!(
        service.send("POST", "/api/pauses", pause.clone()).status,
        200
    );
    assert!(service.stop().success());
    let kept = ("Water the trays", "Remind me to water the seed trays");
    due_now(&data.0, &chat, &ann, kept, false);
    let service = start();
    service.wait_for(&chat, 20, "the run held by the pause", |h| {
        scheduled(h).iter().any(|t| t["held"] == "pause")
    });
    assert!(service.stop().success());

    let service = start();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let history = service.call("GET", &format!("/api/chats/{chat}")).json();
    let turns = scheduled(&history);
    assert_eq!(turns.len(), 1, "{history}");
    assert_eq!(turns[0]["status"], "queued", "{history}");
    assert_eq!(turns[0]["held"], "pause", "{history}");
    assert_eq!(
        service.send("POST", "/api/pauses/resume", pause).status,
        200
    );
    service.wait_for(&chat, 20, "the run after Resume", |h| {
        scheduled(h).iter().any(|t| t["status"] == "done")
    });
}
