//! An agent's command in a terminal that ends by itself wakes the agent: one turn for it in that chat, with how it
//! ended and its last line, queued behind the turn it is running. One sent Ctrl+C wakes nobody. Each run would
//! spend the person's tokens.

mod common;

use std::time::Duration;

use common::{TempDir, TestService, call_tool, held_recording, sign_in_account, text, until};
use serde_json::{Value, json};

/// The chat's turns a terminal's end opened: the words of each.
fn woken(service: &TestService, chat: &str) -> Vec<String> {
    let history = service.call("GET", &format!("/api/chats/{chat}")).json();
    let turns = history["turns"].as_array().cloned().unwrap_or_default();
    let messages = history["messages"].as_array().cloned().unwrap_or_default();
    let opened = turns.iter().filter(|t| t["opened"] == "terminal");
    opened
        .map(|t| {
            let said = messages
                .iter()
                .find(|m| m["turn"] == t["id"] && m["role"] == "gathr");
            said.and_then(|m| m["body"].as_str())
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Runs `command` as the agent: its terminal's id. Windows' console asks where the cursor is before it runs anything,
/// which a window's terminal answers; here the agent does.
fn run(port: u16, token: &str, command: &str) -> String {
    let said = text(&call_tool(
        port,
        token,
        "terminal_run",
        json!({ "command": command }),
    ));
    assert!(said.starts_with("Terminal "), "{said}");
    let id = said.split_whitespace().nth(1).unwrap().to_string();
    if cfg!(windows) {
        let answer = json!({ "id": id, "text": "\u{1b}[1;1R", "enter": false });
        let sent = call_tool(port, token, "terminal_send", answer);
        assert_ne!(sent["isError"], true, "{sent}");
    }
    id
}

#[test]
fn a_command_that_ends_by_itself_wakes_its_agent_and_a_stopped_one_does_not() {
    let data = TempDir::new();
    let env = data.0.join("env.jsonl");
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &held_recording(&data.0, "signed_in")),
            ("GATHR_REPLAY_HOLD", &data.0.join("go")),
            ("GATHR_REPLAY_ENV", &env),
        ],
    );
    let port = service.info.port;
    let account = service.add_account("Ann's");
    sign_in_account(&data.0, &account);
    let ann = service.send(
        "POST",
        "/api/agents",
        json!({ "name": "Ann", "account": account }),
    );
    let ann = ann.json()["id"].as_str().unwrap().to_string();
    let chat = service.new_chat();
    let message = json!({ "text": "Run the build", "agent": ann });
    let sent = service.send("POST", &format!("/api/chats/{chat}/messages"), message);
    assert_eq!(sent.status, 200, "{}", sent.body);
    // Ann's turn is held running: the wake waits behind it.
    let token = until(10, "the engine's token", || {
        let line = std::fs::read_to_string(&env).ok()?;
        let first: Value = serde_json::from_str(line.lines().next()?).ok()?;
        first["GATHR_AGENT_TOKEN"].as_str().map(String::from)
    });

    // Sent Ctrl+C, as terminal_send's stop types it: whether or not the command heeds it, its end wakes nobody.
    let wait = match cfg!(windows) {
        true => "Start-Sleep 3",
        false => "sleep 3",
    };
    let id = run(port, &token, wait);
    let stopped = call_tool(
        port,
        &token,
        "terminal_send",
        json!({ "id": id, "stop": true }),
    );
    assert_ne!(stopped["isError"], true, "{stopped}");
    until(20, "the stopped command's end", || {
        let listed = text(&call_tool(port, &token, "terminal_list", json!({})));
        let line = listed.lines().find(|l| l.starts_with(&id))?;
        line.ends_with("ended").then_some(())
    });

    // Its last line printed as it ends: one turn for Ann, saying how it ended, with that line.
    run(port, &token, "echo first-line; echo the-last-line");
    let words = until(20, "the wake", || woken(&service, &chat).into_iter().next());
    let first =
        "The terminal \"echo first-line; echo the-last-line\" ended by itself, with exit code 0.";
    assert!(words.starts_with(first), "{words}");
    assert!(words.trim_end().ends_with("the-last-line"), "{words}");

    // The stopped one never woke anyone, a while on.
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(woken(&service, &chat).len(), 1);
}
