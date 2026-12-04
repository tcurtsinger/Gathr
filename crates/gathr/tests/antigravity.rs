//! Antigravity accounts through the service boundary, with the replay engine standing in for agy (`acp`).
mod common;
use common::{TempDir, TestService};
use serde_json::json;

/// A Gemini account on the replay engine, with `env` besides: the service, its id and the file of keys agy got.
fn gemini(
    data: &TempDir,
    env: &[(&str, &std::path::Path)],
) -> (TestService, String, std::path::PathBuf) {
    let replay = common::replay_engine();
    let recording = common::recording("agy_turn_live");
    let keys = data.0.join("keys-given");
    let mut all = vec![
        ("GATHR_ANTIGRAVITY_PATH", replay.as_path()),
        ("GATHR_REPLAY", &recording),
        ("GATHR_REPLAY_KEYS", &keys),
    ];
    all.extend_from_slice(env);
    let service = TestService::with_engine(&data.0, &all);
    let added = service.send(
        "POST",
        "/api/accounts",
        json!({"engine":"antigravity", "name":"Team", "kind":"gemini"}),
    );
    assert_eq!(added.status, 200, "{}", added.body);
    assert_eq!(added.json()["login"], "signed_out", "{}", added.body);
    // One that signs in with Google reads signed out until agy has signed it in. Added after, so chats stay on the
    // Gemini one.
    let google = service.send(
        "POST",
        "/api/accounts",
        json!({"engine":"antigravity", "name":"Google"}),
    );
    assert_eq!(google.status, 200, "{}", google.body);
    assert_eq!(google.json()["login"], "signed_out", "{}", google.body);
    let id = added.json()["id"].as_str().unwrap().to_string();
    (service, id, keys)
}

#[test]
fn a_gemini_key_signs_in_runs_a_turn_and_is_kept_nowhere_else() {
    let data = TempDir::new();
    let (service, id, keys) = gemini(&data, &[]);
    let route = format!("/api/accounts/{id}/sign-in");
    let keyless = service.send("POST", &route, json!({}));
    assert_eq!(keyless.status, 400, "{}", keyless.body);
    const KEY: &str = "made-up-gemini-key-000";
    let mut answers = vec![service.send("POST", &route, json!({"key":KEY}))];
    assert_eq!(answers[0].status, 200, "{}", answers[0].body);
    answers.push(service.call("GET", &format!("/api/accounts/{id}")));
    assert_eq!(
        answers[1].json()["login"],
        "signed_in",
        "{}",
        answers[1].body
    );
    answers.push(service.call("GET", &format!("/api/accounts/{id}/models")));
    let listed = answers[2].json();
    assert_eq!(listed["version"], "1.5.23", "{listed}");
    assert_eq!(listed["models"][0]["id"], "default", "{listed}");

    let chat = service.new_chat();
    let sent = service.send(
        "POST",
        &format!("/api/chats/{chat}/messages"),
        json!({"text":"Say hi"}),
    );
    assert_eq!(sent.status, 200, "{}", sent.body);
    let history = service.wait_for(&chat, 20, "the turn to answer", |h| {
        h.to_string().contains("notes.md now says 2")
    });
    answers.push(service.call("GET", &format!("/api/chats/{chat}")));
    assert!(
        std::fs::read_to_string(&keys).unwrap().contains(KEY),
        "agy wasn't given the key: {history}"
    );

    let kept = [
        common::rows(&data.0, "SELECT * FROM events"),
        common::rows(&data.0, "SELECT * FROM engine_raw"),
    ];
    assert!(
        kept[1]
            .iter()
            .any(|r| r.to_string().contains("authenticate")),
        "nothing was recorded"
    );
    assert!(
        !json!(kept).to_string().contains(KEY),
        "the key was recorded"
    );
    assert!(
        !answers.iter().any(|a| a.body.contains(KEY)),
        "the key was answered"
    );

    let out = service.call("POST", &format!("/api/accounts/{id}/sign-out"));
    assert_eq!(out.status, 200, "{}", out.body);
    assert_eq!(
        service.call("GET", &format!("/api/accounts/{id}")).json()["login"],
        "signed_out"
    );
    let sealed = common::rows(
        &data.0,
        &format!("SELECT sealed FROM accounts WHERE id = '{id}'"),
    );
    assert!(sealed[0]["sealed"].is_null(), "{sealed:?}");
}

/// Google's refusal of a key comes as agy's words: the turn waits for a sign-in, and the account reads refused
/// until a new key comes, which lets the turn carry on.
#[test]
fn a_refused_key_holds_the_turn_until_a_new_key_comes() {
    let data = TempDir::new();
    let (service, id, _) = gemini(&data, &[]);
    let route = format!("/api/accounts/{id}/sign-in");
    assert_eq!(
        service
            .send("POST", &route, json!({"key":"made-up-refused-key"}))
            .status,
        200
    );
    let chat = service.new_chat();
    let sent = service.send(
        "POST",
        &format!("/api/chats/{chat}/messages"),
        json!({"text":"Say hi"}),
    );
    assert_eq!(sent.status, 200, "{}", sent.body);
    let held = service.wait_for(&chat, 20, "the turn to wait for a sign-in", |h| {
        h["turns"][0]["status"] == "waiting_sign_in"
    });
    assert!(
        !held.to_string().contains("API key not valid"),
        "the refusal was shown: {held}"
    );
    let account = service.call("GET", &format!("/api/accounts/{id}")).json();
    assert_eq!(
        (&account["login"], &account["refused"]),
        (&json!("signed_out"), &json!(true)),
        "{account}"
    );

    assert_eq!(
        service
            .send("POST", &route, json!({"key":"made-up-gemini-key-001"}))
            .status,
        200
    );
    let account = service.call("GET", &format!("/api/accounts/{id}")).json();
    assert_eq!(
        (&account["login"], &account["refused"]),
        (&json!("signed_in"), &json!(false)),
        "{account}"
    );
    service.wait_for(&chat, 20, "the turn to carry on", |h| {
        h.to_string().contains("notes.md now says 2")
    });
}
