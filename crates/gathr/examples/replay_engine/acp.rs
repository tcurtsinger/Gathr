//! Stand-in for agy 1.5.23's `acp`: the handshake as the recording answered it, then the recording's turn
//! after its `session/prompt`. A key holding `refused` is refused as Google refused a made-up one
//! (`agy_key_refused`): the words, then an ordinary end. `GATHR_REPLAY_KEYS` names a file each key given is
//! appended to, so a test sees which one agy got. `GATHR_REPLAY_RESUME=missing` fails a `session/resume`.
use serde_json::{Value, json};
use std::io::{BufRead, Write};

fn send(value: &Value) {
    println!("{value}");
    std::io::stdout().flush().unwrap();
}

/// The recorded refusal's words, as agy sent them for a made-up key.
fn refusal(session: &str) -> Value {
    let recorded = include_str!("../../tests/frames/agy_key_refused.jsonl");
    let row = recorded
        .lines()
        .find(|l| l.contains("API_KEY_INVALID"))
        .unwrap();
    let row: Value = serde_json::from_str(row).unwrap();
    let mut frame: Value = serde_json::from_str(row["line"].as_str().unwrap()).unwrap();
    frame["params"]["sessionId"] = session.into();
    frame
}

pub fn run() {
    let recorded = std::env::var("GATHR_REPLAY")
        .or_else(|_| super::recording_beside_me())
        .unwrap_or_default();
    let text = std::fs::read_to_string(recorded).unwrap_or_default();
    let rows: Vec<Value> = text
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let lines = || {
        rows.iter()
            .filter_map(|r| serde_json::from_str::<Value>(r["line"].as_str()?).ok())
    };
    let answered = |method: &str| -> Value {
        let asked = lines()
            .find(|l| l["method"] == method)
            .map(|l| l["id"].clone());
        let answer = lines()
            .find(|l| l.get("method").is_none() && asked.as_ref().is_some_and(|id| l["id"] == *id));
        answer.map(|a| a["result"].clone()).unwrap_or(json!({}))
    };
    let (mut refused, mut session) = (false, String::new());
    let mut stdin = std::io::stdin().lock().lines();
    while let Some(Ok(line)) = stdin.next() {
        let v: Value = serde_json::from_str(&line).unwrap_or_default();
        let p = &v["params"];
        let result = match v["method"].as_str().unwrap_or_default() {
            "initialize" => answered("initialize"),
            "authenticate" => {
                let key = p["_meta"]["apiKey"].as_str().unwrap_or_default();
                if key.is_empty() {
                    send(
                        &json!({ "jsonrpc": "2.0", "id": v["id"], "error": { "code": -32602, "message": "no API key" } }),
                    );
                    continue;
                }
                if let Ok(file) = std::env::var("GATHR_REPLAY_KEYS") {
                    let mut out = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(file)
                        .unwrap();
                    super::append_line(&mut out, key.to_string());
                }
                refused = key.contains("refused");
                json!({})
            }
            "session/resume"
                if std::env::var("GATHR_REPLAY_RESUME").as_deref() == Ok("missing") =>
            {
                let message = format!("test session not found: {}", p["sessionId"]);
                send(
                    &json!({ "jsonrpc": "2.0", "id": v["id"], "error": { "code": -32602, "message": message } }),
                );
                continue;
            }
            method @ ("session/new" | "session/resume") => {
                let mut result = answered("session/new");
                session = match method {
                    "session/resume" => p["sessionId"].as_str().unwrap_or_default().to_string(),
                    _ => format!("session-{}", std::process::id()),
                };
                result["sessionId"] = session.clone().into();
                result
            }
            "session/set_config_option" => json!({ "configOptions": [] }),
            "session/set_mode" => json!({}),
            "session/cancel" => continue,
            "session/prompt" if refused => {
                send(&refusal(&session));
                json!({ "stopReason": "end_turn" })
            }
            "session/prompt" => {
                let at = rows.iter().position(|r| {
                    r["dir"] == "in"
                        && r["line"]
                            .as_str()
                            .is_some_and(|l| l.contains("session/prompt"))
                });
                let asked = at
                    .and_then(|at| serde_json::from_str::<Value>(rows[at]["line"].as_str()?).ok());
                for row in at.map_or(&rows[..0], |at| &rows[at + 1..]) {
                    match row["dir"].as_str() {
                        Some("out") => {
                            let mut frame: Value =
                                serde_json::from_str(row["line"].as_str().unwrap()).unwrap();
                            if asked.as_ref().is_some_and(|a| frame["id"] == a["id"])
                                && frame.get("method").is_none()
                            {
                                frame["id"] = v["id"].clone();
                            }
                            if frame["params"]["sessionId"].is_string() {
                                frame["params"]["sessionId"] = session.clone().into();
                            }
                            send(&frame);
                        }
                        // An ask of Gathr's (a permission) waits for its answer.
                        Some("in") if stdin.next().is_none() => return,
                        _ => {}
                    }
                }
                continue;
            }
            _ => {
                send(
                    &json!({ "jsonrpc": "2.0", "id": v["id"], "error": { "code": -32601, "message": "test method unsupported" } }),
                );
                continue;
            }
        };
        send(&json!({ "jsonrpc": "2.0", "id": v["id"], "result": result }));
    }
}
