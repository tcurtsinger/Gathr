//! A chat's time limit through a real service on the replay stand-in: when it is up the chat pauses, the running turn
//! is ended and its agent gets one wrap-up that runs in the pause, a teammate's turn its words start is held, the
//! pause line follows the wrap-up, the limit is used up, and Resume lets the held turn run. An agent with nothing
//! going gets no turn; a chat where nobody has anything going gets its line at once.

mod common;

use std::path::Path;

use common::{TempDir, opened, recording, team};
use serde_json::{Value, json};

#[test]
fn when_the_time_is_up_each_agent_at_work_wraps_up_and_the_chat_pauses() {
    let data = TempDir::new();
    std::fs::write(data.0.join("go"), "").unwrap();
    let stopped = std::fs::read_to_string(recording("stopped_before_reply")).unwrap();
    let wrap_up = std::fs::read_to_string(recording("signed_in")).unwrap();
    let wrap_up = wrap_up.replace("Hi!", "Done so far. @Ann, take it from here.");
    let replay = data.0.join("timer.jsonl");
    std::fs::write(&replay, format!("{}\n{wrap_up}", stopped.trim_end())).unwrap();
    let quick = [
        ("GATHR_WAIT_EVERY_MS", Path::new("200")),
        ("GATHR_TIMER_MINUTE_MS", Path::new("500")),
    ];
    let (service, chat, lead) = team(&data.0, &replay, &quick);
    let history = |chat: &str| service.call("GET", &format!("/api/chats/{chat}")).json();
    let members = history(&chat)["members"].as_array().unwrap().clone();
    let ann = members.iter().find(|m| m["name"] == "Ann").unwrap()["agent"].clone();

    let path = format!("/api/chats/{chat}/messages");
    let sent = service.send("POST", &path, json!({ "text": "Write it", "agent": lead }));
    assert_eq!(sent.status, 200, "{}", sent.body);
    service.wait_for(&chat, 10, "the turn", |h| {
        h["turns"][0]["status"] == "running"
    });
    let set = service.send(
        "POST",
        &format!("/api/chats/{chat}/timer"),
        json!({ "minutes": 1 }),
    );
    assert_eq!(set.status, 200, "{}", set.body);
    assert_eq!(set.json()["timer"]["minutes"], 1, "{}", set.body);
    assert_eq!(history(&chat)["timer"]["minutes"], 1);

    let of = |h: &Value, agent: &Value| -> Vec<Value> {
        let turns = h["turns"].as_array().cloned().unwrap_or_default();
        turns.into_iter().filter(|t| t["agent"] == *agent).collect()
    };
    let paused_line = |h: &Value| -> Option<Value> {
        let messages = h["messages"].as_array()?;
        messages.iter().find(|m| m["paused"] == true).cloned()
    };
    let lead = json!(lead);
    let done = service.wait_for(&chat, 30, "the wrap-up, the held turn and the line", |h| {
        let leads = of(h, &lead);
        leads.len() == 2
            && leads[1]["status"] == "done"
            && of(h, &ann).first().is_some_and(|t| t["held"] == "pause")
            && paused_line(h).is_some()
    });
    let leads = of(&done, &lead);
    assert_eq!(leads[0]["status"], "stopped", "{done}");
    assert_eq!(leads[1]["answers"], leads[0]["id"], "{done}");
    assert_eq!(opened(&data.0, &leads[1]["id"]).0, "carry_on");
    let messages = done["messages"].as_array().unwrap();
    let told = messages
        .iter()
        .find(|m| m["turn"] == leads[1]["id"] && m["role"] == "gathr");
    let told = told.unwrap_or_else(|| panic!("no wrap-up words: {done}"));
    assert_eq!(told["time_up"], true, "{done}");
    let words = told["body"].as_str().unwrap();
    let head = "Time is up: this chat was set to work for 1 minute, so Gathr ended your turn. Start nothing new.";
    assert!(words.starts_with(head), "{words}");

    // Ann had nothing going: her only turn is the teammate's message, held by the pause.
    let anns = of(&done, &ann);
    assert_eq!(anns.len(), 1, "{done}");
    assert_eq!(opened(&data.0, &anns[0]["id"]).0, "teammate");
    let line = paused_line(&done).unwrap();
    assert_eq!(line["body"], "Paused after 1 minute. Resume to carry on.");
    assert!(
        line["time"].as_str() >= leads[1]["ended"].as_str(),
        "{done}"
    );
    assert_eq!(done["timer"], Value::Null, "used up: {done}");

    let resume = json!({ "scope": "chat", "target": chat });
    let resumed = service.send("POST", "/api/pauses/resume", resume);
    assert_eq!(resumed.status, 200, "{}", resumed.body);
    service.wait_for(&chat, 10, "Ann's turn after Resume", |h| {
        of(h, &ann)[0]["status"] != "queued"
    });

    // Nobody at work: no turn, and the line at once.
    let members = json!([{ "agent": ann, "role": "supervisor" }]);
    let idle = service.send("POST", "/api/chats", json!({ "members": members }));
    let idle = idle.json()["id"].as_str().unwrap().to_string();
    let set = service.send(
        "POST",
        &format!("/api/chats/{idle}/timer"),
        json!({ "minutes": 1 }),
    );
    assert_eq!(set.status, 200, "{}", set.body);
    let quiet = service.wait_for(&idle, 10, "the line and the pause", |h| {
        paused_line(h).is_some() && h["run"]["state"] == "paused"
    });
    assert_eq!(quiet["turns"].as_array().map(Vec::len), Some(0), "{quiet}");
}
