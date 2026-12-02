//! An agent's command in a terminal that ends by itself wakes the agent: one turn for it in that chat, with how it
//! ended and its last line, queued behind the turn it is running. One sent Ctrl+C wakes nobody, nor does one that ended
//! before terminal_run answered, whose answer says how it ended. Only the wake's own words carry the command, its code
//! and its terminal for the window, not a teammate's message handed into that turn. One a restart ended is named in the
//! agent's carry-on. Each run would spend the person's tokens.

mod common;

use std::time::Duration;

use common::replay::LetGo;
use common::{TempDir, TestService, call_tool, next_live, nth, team, text, until};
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

/// Claude Code's stand-in saying `@Ann` in each of two turns, each held after the message arrives until the test lets
/// that engine go (`go.<pid>`).
fn naming_ann(dir: &std::path::Path) -> std::path::PathBuf {
    let frames = std::fs::read_to_string(common::recording("signed_in")).unwrap();
    let frames = frames.replace("Hi!", "@Ann please check the map.");
    let (first, rest) = frames.split_once('\n').unwrap();
    let hold = r#"{"dir":"hold","line":"take"}"#;
    let turn = format!("{first}\n{hold}\n{}\n", rest.trim_end());
    let file = dir.join("naming.jsonl");
    std::fs::write(&file, turn.repeat(2)).unwrap();
    file
}

/// Lets the engine started on line `n` of `env` go on.
fn go_to(data: &std::path::Path, n: usize) {
    let pid = nth(&data.join("env.jsonl"), n)["pid"].as_u64().unwrap();
    std::fs::write(data.join("go").with_extension(pid.to_string()), "").unwrap();
}

/// Runs `command` as the agent: its terminal's id. No window shows the chat's terminals.
fn run(port: u16, token: &str, command: &str) -> String {
    let said = text(&call_tool(
        port,
        token,
        "terminal_run",
        json!({ "command": command }),
    ));
    assert!(said.starts_with("Terminal "), "{said}");
    said.split_whitespace().nth(1).unwrap().to_string()
}

/// A restart ends the agent's command left running in a terminal: at the next start the agent gets one carry-on
/// naming it. One the agent stopped before the restart is not named.
#[test]
fn a_command_a_restart_ended_is_named_in_a_carry_on_and_a_stopped_one_is_not() {
    let data = TempDir::new();
    let go = data.0.join("go");
    let _go = LetGo(go.clone());
    let held = common::held_recording(&data.0, "signed_in");
    let env_file = data.0.join("env.jsonl");
    let env = [
        ("GATHR_REPLAY", held.as_path()),
        ("GATHR_REPLAY_HOLD", go.as_path()),
        ("GATHR_REPLAY_ENV", env_file.as_path()),
    ];
    let service = TestService::with_engine(&data.0, &env);
    let (_, chat) = common::update::agent_says(&service, &data.0, "Build the tiles");
    let token = common::first_token(&data.0);
    let port = service.info.port;
    let sleeps = |name: &str, secs: u32| match cfg!(windows) {
        true => format!("echo {name}; Start-Sleep {secs}"),
        false => format!("echo {name}; sleep {secs}"),
    };
    // Sent Ctrl+C, the stopped one ends soon whether or not it heeds it.
    let (left, stopped) = (sleeps("made-up-tiles", 600), sleeps("made-up-stopped", 5));
    run(port, &token, &left);
    let id = run(port, &token, &stopped);
    call_tool(
        port,
        &token,
        "terminal_send",
        json!({ "id": id, "stop": true }),
    );
    until(20, "the stopped command's end", || {
        let listed = text(&call_tool(port, &token, "terminal_list", json!({})));
        let line = listed.lines().find(|l| l.starts_with(&id))?;
        line.ends_with("ended").then_some(())
    });
    std::fs::write(&go, "").unwrap();
    service.wait_for(&chat, 20, "the turn to end", |h| {
        h["turns"][0]["status"] == "done"
    });
    assert!(service.stop().success());

    let service = TestService::with_engine(&data.0, &env);
    let history = service.wait_for(&chat, 20, "the carry-on", |h| {
        h["turns"].as_array().is_some_and(|t| t.len() > 1)
    });
    let turns = history["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2, "{history}");
    let told = history["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["turn"] == turns[1]["id"]);
    let told = told.and_then(|m| m["body"].as_str()).unwrap_or_default();
    let named =
        format!("Gathr's restart ended the command you left running in a terminal ({left}).");
    assert!(told.starts_with(&named), "{history}");
}

#[test]
fn a_command_that_ends_by_itself_wakes_its_agent_and_a_stopped_one_does_not() {
    let data = TempDir::new();
    let _go = LetGo(data.0.join("go"));
    let env = data.0.join("env.jsonl");
    let (service, chat, lead) = team(&data.0, &naming_ann(&data.0), &[]);
    let port = service.info.port;
    let history = service.call("GET", &format!("/api/chats/{chat}")).json();
    let members = history["members"].as_array().unwrap().iter();
    let ann = members.clone().find(|m| m["name"] == "Ann").unwrap()["agent"].clone();
    let ann = ann.as_str().unwrap().to_string();
    let message = json!({ "text": "Run the build", "agent": ann });
    let sent = service.send("POST", &format!("/api/chats/{chat}/messages"), message);
    assert_eq!(sent.status, 200, "{}", sent.body);
    // Ann's turn is held running: the wake waits behind it.
    let token = until(10, "the engine's token", || {
        let line = std::fs::read_to_string(&env).ok()?;
        let first: Value = serde_json::from_str(line.lines().next()?).ok()?;
        first["GATHR_AGENT_TOKEN"].as_str().map(String::from)
    });

    // A command asked of the person with a line break in it is refused before any card.
    let asked = json!({ "command": "npm login\rRemove-Item x" });
    let refused = call_tool(port, &token, "ask_to_run", asked);
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(text(&refused).contains("one line"), "{refused}");

    // Sent Ctrl+C, as terminal_send's stop types it: whether or not the command heeds it, its end wakes nobody.
    let wait = match cfg!(windows) {
        true => "echo started; Start-Sleep 5",
        false => "echo started; sleep 5",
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

    // Ended before terminal_run answered: the answer says so, and nobody is woken for it.
    let said = text(&call_tool(
        port,
        &token,
        "terminal_run",
        json!({ "command": "echo at-once" }),
    ));
    assert!(said.contains("It ended, code 0."), "{said}");

    // Its last line printed as it ends, after terminal_run answered: one turn for Ann, saying how it ended, with that
    // line. Its name holds `"`, which the window's reading of those words gets past.
    let then = match cfg!(windows) {
        true => "echo \"first-line\"; Start-Sleep 3; echo the-last-line",
        false => "echo \"first-line\"; sleep 3; echo the-last-line",
    };
    let id = run(port, &token, then);
    let words = until(20, "the wake", || woken(&service, &chat).into_iter().next());
    let first = format!("The terminal \"{then}\" ended by itself, with exit code 0.");
    assert!(words.starts_with(&first), "{words}");
    assert!(words.trim_end().ends_with("the-last-line"), "{words}");

    // The stopped one and the one that ended at once never woke anyone, a while on.
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(woken(&service, &chat).len(), 1);

    // The Lead's @Ann handed into the running wake turn: Gathr's copy there shows as itself, not as the wake.
    go_to(&data.0, 0);
    let wake = until(20, "the wake turn running", || {
        let history = service.call("GET", &format!("/api/chats/{chat}")).json();
        let turns = history["turns"].as_array().cloned().unwrap_or_default();
        let wake = turns.into_iter().find(|t| t["opened"] == "terminal")?;
        (wake["status"] == "running").then(|| wake["id"].clone())
    });
    let started = std::fs::read_to_string(&env).unwrap().lines().count();
    let mut live = service.live();
    let path = format!("/api/chats/{chat}/messages");
    let sent = service.send(
        "POST",
        &path,
        json!({ "text": "Plan the walk", "agent": lead }),
    );
    assert_eq!(sent.status, 200, "{}", sent.body);
    go_to(&data.0, started);
    let told = until(30, "the Lead's message in the wake turn", || {
        let history = service.call("GET", &format!("/api/chats/{chat}")).json();
        let messages = history["messages"].as_array().cloned().unwrap_or_default();
        let told: Vec<Value> = messages
            .into_iter()
            .filter(|m| m["turn"] == wake && m["role"] == "gathr")
            .collect();
        told.iter()
            .any(|m| m["copy_of"].is_string())
            .then_some(told)
    });
    let (copies, own): (Vec<&Value>, Vec<&Value>) =
        told.iter().partition(|m| m["copy_of"].is_string());
    assert!(
        copies.iter().all(|m| m.get("terminal").is_none()),
        "{told:?}"
    );
    assert_eq!(own.len(), 1, "{told:?}");
    // And as the window first got it, live.
    let sent = loop {
        let event = next_live(&mut live);
        let message = &event["message"];
        if event["type"] == "message" && message["turn"] == wake && message["copy_of"].is_string() {
            break message.clone();
        }
    };
    assert!(sent.get("terminal").is_none(), "{sent}");
    let shown = json!({ "name": then, "code": 0, "id": id });
    assert_eq!(own[0]["terminal"], shown, "{told:?}");
}
