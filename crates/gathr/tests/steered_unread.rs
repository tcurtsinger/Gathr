//! B4: a message sent into a turn that the engine answers in a turn of its own, but never says it
//! read in the words it was sent, still gets that turn, and the agent's next turn isn't held behind it.
mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, TestService, gathr, recording};
use serde_json::{Value, json};

const FIRST: &str = "Count slowly from 1 to 200, one number per line. Use no tools.";
const STEER: &str = "Change of plan: stop counting now and reply with only the word STEERED.";
const NEXT: &str = "Now reply with only the word NEXT.";

fn rows(name: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(recording(name)).unwrap();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn line(row: &Value) -> Value {
    serde_json::from_str(row["line"].as_str().unwrap_or("null")).unwrap_or_default()
}

/// `steered_after_turn`, held after the first turn's result until `go` exists, with the steer's echo
/// in other words or (`None`) gone, then `read_merged`'s last turn, the one queued behind it.
fn recording_from_steered(dir: &Path, echo: Option<&str>) -> PathBuf {
    let mut all = Vec::new();
    for row in rows("steered_after_turn") {
        let frame = line(&row);
        if frame["isReplay"] == true && frame["message"]["content"] == STEER {
            if let Some(echo) = echo {
                let mut frame = frame.clone();
                frame["message"]["content"] = echo.into();
                all.push(json!({ "dir": "out", "line": frame.to_string() }));
            }
            continue;
        }
        let first_result = frame["type"] == "result" && !all.iter().any(|r| r["dir"] == "hold");
        all.push(row);
        if first_result {
            all.push(json!({ "dir": "hold" }));
        }
    }
    let next = rows("read_merged");
    let at = next
        .iter()
        .position(|r| r["dir"] == "in" && line(r)["message"]["content"] == NEXT);
    all.extend(next[at.expect("read_merged sends NEXT")..].iter().cloned());
    let file = dir.join("steered.jsonl");
    let text: Vec<String> = all.iter().map(Value::to_string).collect();
    std::fs::write(&file, text.join("\n")).unwrap();
    file
}

fn answered_once_and_next_runs(echo: Option<&str>) {
    let data = TempDir::new();
    let go = data.0.join("go");
    let replay = recording_from_steered(&data.0, echo);
    let service = TestService::with_engine(
        &data.0,
        &[("GATHR_REPLAY", &replay), ("GATHR_REPLAY_HOLD", &go)],
    );
    service.signed_in(&data.0);
    let chat = service.new_chat();
    let path = format!("/api/chats/{chat}/messages");
    let first = service.send("POST", &path, json!({ "text": FIRST }));
    assert_eq!(first.json()["status"], "running", "{}", first.body);
    let steer = service.send("POST", &path, json!({ "text": STEER }));
    assert_eq!(steer.json()["steered"], true, "{}", steer.body);
    service.wait_for(&chat, 10, "the first turn's end", |h| {
        h["turns"][0]["status"] == "done"
    });
    // The steer is still unread: the next message waits behind its answer.
    let next = service.send("POST", &path, json!({ "text": NEXT }));
    assert_eq!(next.json()["status"], "queued", "{}", next.body);
    std::fs::write(&go, "").unwrap();

    let history = service.wait_for(&chat, 10, "three turns, all done", |h| {
        let turns = h["turns"].as_array().unwrap();
        turns.len() == 3 && turns.iter().all(|t| t["status"] == "done")
    });
    // Each message's turn, and what that turn holds.
    let messages = history["messages"].as_array().unwrap();
    let turn_of = |body: &str| {
        let message = messages.iter().find(|m| m["body"] == body);
        message.map(|m| m["turn"].clone()).unwrap()
    };
    let bodies = |turn: &Value| -> Vec<String> {
        let mine = messages.iter().filter(|m| &m["turn"] == turn);
        mine.filter_map(|m| m["body"].as_str().map(String::from))
            .collect()
    };
    let (read_turn, next_turn) = (turn_of(STEER), turn_of(NEXT));
    assert_ne!(read_turn, history["turns"][0]["id"], "{history}");
    let (read, queued) = (bodies(&read_turn), bodies(&next_turn));
    assert_eq!(read.len(), 2, "the steer and its answer: {read:?}");
    assert!(read[1].contains("STEERED"), "{read:?}");
    let opened = common::opened(&data.0, &read_turn);
    assert_eq!(opened, (json!("person"), Value::Null), "{history}");
    assert_eq!(
        queued.len(),
        2,
        "the next message and its answer: {queued:?}"
    );
    assert_eq!(queued[0], NEXT);
    assert!(queued[1].contains("NEXT"), "{queued:?}");

    for (text, said) in [(STEER, "STEERED"), (NEXT, "the word NEXT")] {
        let sql = format!(
            "SELECT count(*) AS n FROM engine_raw WHERE direction = 'in' AND body LIKE '%{said}%'"
        );
        let (ok, rows) = gathr(&data.0, &["diag", "query", &sql]);
        assert!(ok, "{rows}");
        assert_eq!(rows["rows"][0]["n"], 1, "{text:?} wasn't sent once: {rows}");
    }
}

#[test]
fn a_message_read_back_in_other_words_gets_its_turn_and_the_next_one_runs() {
    let echo = "[queued] Change of plan: stop counting now and reply with only the word STEERED.";
    answered_once_and_next_runs(Some(echo));
}

#[test]
fn a_message_answered_with_no_word_that_it_was_read_gets_its_turn_and_the_next_one_runs() {
    answered_once_and_next_runs(None);
}

/// The audit's case (2026-12-07): a message sent into a turn under way, still unread when the service crashed, was in
/// the chat but never reached the agent. The next start queues it as a turn of its own.
#[test]
fn a_message_unread_at_a_crash_gets_its_own_turn_at_the_next_start() {
    let data = TempDir::new();
    let go = data.0.join("go");
    let held = common::held_recording(&data.0, "signed_in");
    let service = TestService::with_engine(
        &data.0,
        &[("GATHR_REPLAY", &held), ("GATHR_REPLAY_HOLD", &go)],
    );
    service.signed_in(&data.0);
    let chat = service.new_chat();
    let path = format!("/api/chats/{chat}/messages");
    let first = service.send("POST", &path, json!({ "text": FIRST }));
    assert_eq!(first.json()["status"], "running", "{}", first.body);
    let steer = service.send("POST", &path, json!({ "text": STEER }));
    assert_eq!(steer.json()["steered"], true, "{}", steer.body);
    common::kill(&service.info.pid.to_string());
    let mut service = service;
    let _ = service.child.wait();

    let answers = recording("signed_in");
    let service = TestService::with_engine(&data.0, &[("GATHR_REPLAY", &answers)]);
    let history = service.wait_for(&chat, 20, "the steer's own turn, done", |h| {
        let messages = h["messages"].as_array().cloned().unwrap_or_default();
        let turn = messages
            .iter()
            .find(|m| m["body"] == STEER)
            .map(|m| m["turn"].clone());
        let turns = h["turns"].as_array().cloned().unwrap_or_default();
        turns
            .iter()
            .any(|t| Some(&t["id"]) == turn.as_ref() && t["status"] == "done")
    });
    let messages = history["messages"].as_array().unwrap();
    let turn_of = |body: &str| messages.iter().find(|m| m["body"] == body).unwrap()["turn"].clone();
    assert_ne!(turn_of(STEER), turn_of(FIRST), "{history}");
    let opened = common::opened(&data.0, &turn_of(STEER));
    assert_eq!(opened, (json!("person"), Value::Null), "{history}");
}
