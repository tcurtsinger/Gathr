//! A project the person's assistant proposes (`propose_project`) is made from its card once: a second Make is refused,
//! and no second project, chat or turn is made, so the person's tokens are never spent twice. A proposed delete
//! deletes nothing until the person presses Delete.

mod common;

use common::{
    TempDir, TestService, call_tool, first_token, held_recording, project, rows, sign_in_account,
    text,
};
use serde_json::{Value, json};

#[test]
fn a_proposal_is_made_once() {
    let data = TempDir::new();
    let repos = TempDir::new();
    let (folder, _) = project(&repos.0);
    let go = data.0.join("go");
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &held_recording(&data.0, "signed_in")),
            ("GATHR_REPLAY_HOLD", &go),
            ("GATHR_REPLAY_ENV", &data.0.join("env.jsonl")),
        ],
    );
    let account = service.add_account("Team");
    sign_in_account(&data.0, &account);
    let agent = |name: &str| {
        let made = service.send(
            "POST",
            "/api/agents",
            json!({ "name": name, "account": account }),
        );
        assert_eq!(made.status, 200, "{}", made.body);
        made.json()["id"].as_str().unwrap().to_string()
    };
    let (mira, ann, _ben) = (agent("Mira"), agent("Ann"), agent("Ben"));
    let chat = service.send("POST", "/api/chats", json!({ "assistant": true }));
    let chat = chat.json()["id"].as_str().unwrap().to_string();
    let message = json!({ "text": "Start a project for the garden app" });
    let sent = service.send("POST", &format!("/api/chats/{chat}/messages"), message);
    assert_eq!(sent.status, 200, "{}", sent.body);
    let token = first_token(&data.0);

    let ask = json!({ "name": "Garden app", "folder": folder, "team": ["Ann", "Ben"], "lead": "Ann",
        "chat": "Planting calendar", "brief": "Build a planting calendar for the raised beds." });
    let said = call_tool(service.info.port, &token, "propose_project", ask);
    assert!(text(&said).contains("card is shown"), "{said}");
    let history = service.call("GET", &format!("/api/chats/{chat}")).json();
    let messages = history["messages"].as_array().unwrap();
    let block = messages
        .iter()
        .find(|m| m["kind"] == "block")
        .expect("the proposal");
    let make = format!("/api/proposals/{}/make", block["id"].as_str().unwrap());

    let made = service.send("POST", &make, json!({}));
    assert_eq!(made.status, 200, "{}", made.body);
    let made = made.json();
    assert!(
        made["message"]["body"]["project"]["made"].is_object(),
        "{made}"
    );
    let again = service.send("POST", &make, json!({}));
    assert_eq!(again.status, 409, "{}", again.body);

    let count = |sql: &str| rows(&data.0, sql)[0]["n"].as_i64().unwrap();
    assert_eq!(count("SELECT count(*) AS n FROM projects"), 1);
    assert_eq!(
        count("SELECT count(*) AS n FROM chats WHERE project_id IS NOT NULL"),
        1
    );
    assert_eq!(
        count("SELECT count(*) AS n FROM turns WHERE opened_by = 'brief'"),
        1
    );
    // The brief is the person's message in the project's chat, to its lead, from the assistant that wrote it.
    let project_chat = made["chat"].as_str().unwrap();
    let history = service
        .call("GET", &format!("/api/chats/{project_chat}"))
        .json();
    let brief = &history["messages"][0];
    assert_eq!(brief["role"], "user", "{history}");
    assert_eq!(brief["from"], mira.as_str(), "{history}");
    assert_eq!(history["turns"][0]["agent"], ann.as_str(), "{history}");
    std::fs::write(&go, "").unwrap();
}

/// Proposing a delete deletes nothing: the agent and the project stay, with their chats, until the person presses
/// Delete on the card. A name the person has no agent or project by is refused.
#[test]
fn a_proposed_delete_deletes_nothing() {
    let data = TempDir::new();
    let repos = TempDir::new();
    let (folder, _) = project(&repos.0);
    let go = data.0.join("go");
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &held_recording(&data.0, "signed_in")),
            ("GATHR_REPLAY_HOLD", &go),
            ("GATHR_REPLAY_ENV", &data.0.join("env.jsonl")),
        ],
    );
    let account = service.add_account("Team");
    sign_in_account(&data.0, &account);
    let agent = |name: &str| {
        let body = json!({ "name": name, "account": account });
        let made = service.send("POST", "/api/agents", body);
        assert_eq!(made.status, 200, "{}", made.body);
        made.json()["id"].as_str().unwrap().to_string()
    };
    let (_mira, ann) = (agent("Mira"), agent("Ann"));
    let team = json!([{ "agent": ann, "role": "supervisor" }]);
    let made = service.send(
        "POST",
        "/api/projects",
        json!({ "name": "Larder", "folder": folder, "members": team }),
    );
    assert_eq!(made.status, 200, "{}", made.body);
    let larder = made.json()["id"].as_str().unwrap().to_string();
    let in_larder = service.send("POST", "/api/chats", json!({ "project": larder }));
    assert_eq!(in_larder.status, 200, "{}", in_larder.body);
    let chat = service.send("POST", "/api/chats", json!({ "assistant": true }));
    let chat = chat.json()["id"].as_str().unwrap().to_string();
    let message = json!({ "text": "Delete Ann and the larder" });
    let sent = service.send("POST", &format!("/api/chats/{chat}/messages"), message);
    assert_eq!(sent.status, 200, "{}", sent.body);
    let token = first_token(&data.0);

    for (tool, ask) in [
        ("propose_agent_delete", json!({ "agent": "ann" })),
        ("propose_project_delete", json!({ "project": "Larder" })),
    ] {
        let said = call_tool(service.info.port, &token, tool, ask);
        assert!(text(&said).contains("card is shown"), "{said}");
    }
    let history = service.call("GET", &format!("/api/chats/{chat}")).json();
    let kinds: Vec<&str> = (history["messages"].as_array().unwrap().iter())
        .filter(|m| m["kind"] == "block")
        .filter_map(|m| m["body"]["kind"].as_str())
        .collect();
    assert_eq!(kinds, ["agent_delete", "project_delete"], "{history}");

    let count = |sql: &str| rows(&data.0, sql)[0]["n"].as_i64().unwrap();
    let ann_there =
        format!("SELECT count(*) AS n FROM agents WHERE id = '{ann}' AND removed_ts IS NULL");
    assert_eq!(count(&ann_there), 1);
    let larder_there = format!("SELECT count(*) AS n FROM projects WHERE id = '{larder}'");
    assert_eq!(count(&larder_there), 1);
    let larder_chats = format!("SELECT count(*) AS n FROM chats WHERE project_id = '{larder}'");
    assert_eq!(count(&larder_chats), 1);

    for (tool, ask, names) in [
        (
            "propose_agent_delete",
            json!({ "agent": "Zed" }),
            "their agents are Mira, Ann",
        ),
        (
            "propose_project_delete",
            json!({ "project": "Pantry" }),
            "their projects are Larder",
        ),
    ] {
        let refused = call_tool(service.info.port, &token, tool, ask);
        assert_eq!(refused["isError"], true, "{refused}");
        assert!(text(&refused).contains(names), "{refused}");
    }
    std::fs::write(&go, "").unwrap();
}

/// A project proposed with agents the person doesn't have yet adds them with the project, once; when a new agent's
/// name is taken between proposing and making, Make adds nothing at all.
#[test]
fn a_proposal_with_new_agents_adds_them_with_the_project_or_nothing() {
    let data = TempDir::new();
    let repos = TempDir::new();
    let (folder, _) = project(&repos.0);
    let go = data.0.join("go");
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &held_recording(&data.0, "signed_in")),
            ("GATHR_REPLAY_HOLD", &go),
            ("GATHR_REPLAY_ENV", &data.0.join("env.jsonl")),
        ],
    );
    let account = service.add_account("Team");
    sign_in_account(&data.0, &account);
    let agent = |name: &str| {
        let body = json!({ "name": name, "account": account });
        let made = service.send("POST", "/api/agents", body);
        assert_eq!(made.status, 200, "{}", made.body);
        made.json()["id"].as_str().unwrap().to_string()
    };
    let (_mira, ann) = (agent("Mira"), agent("Ann"));
    let chat = service.send("POST", "/api/chats", json!({ "assistant": true }));
    let chat = chat.json()["id"].as_str().unwrap().to_string();
    let message = json!({ "text": "Set up the garden app with a new team" });
    let sent = service.send("POST", &format!("/api/chats/{chat}/messages"), message);
    assert_eq!(sent.status, 200, "{}", sent.body);
    let token = first_token(&data.0);
    let propose = |name: &str, team: Value, lead: &str, new: Value| {
        let ask = json!({ "name": name, "folder": folder, "team": team, "lead": lead, "chat": "First steps",
            "brief": "Build a planting calendar.", "new_agents": new });
        let said = call_tool(service.info.port, &token, "propose_project", ask);
        assert!(text(&said).contains("card is shown"), "{said}");
        let history = service.call("GET", &format!("/api/chats/{chat}")).json();
        let mut blocks = history["messages"].as_array().unwrap().iter();
        let block = blocks.rfind(|m| m["kind"] == "block").unwrap();
        format!("/api/proposals/{}/make", block["id"].as_str().unwrap())
    };
    let ivy = json!({ "name": "Ivy", "description": "Plans the beds", "model": "opus", "effort": "high",
        "approvals": "edits" });
    let kit = json!({ "name": "Kit", "description": "Waters", "approvals": "full" });
    let make = propose(
        "Garden app",
        json!(["Ann", "Ivy", "Kit"]),
        "Ivy",
        json!([ivy, kit]),
    );
    let made = service.send("POST", &make, json!({}));
    assert_eq!(made.status, 200, "{}", made.body);
    let again = service.send("POST", &make, json!({}));
    assert_eq!(again.status, 409, "{}", again.body);

    let agents = service.call("GET", "/api/agents").json();
    let named = |name: &str| {
        let all = agents["agents"].as_array().unwrap().iter();
        all.into_iter()
            .find(|a| a["name"] == name)
            .cloned()
            .unwrap()
    };
    let (ivy, kit) = (named("Ivy"), named("Kit"));
    assert_eq!(
        (&ivy["effort"], &ivy["approvals"]),
        (&json!("high"), &json!("edits"))
    );
    assert_eq!(kit["approvals"], "full");
    let projects = service.call("GET", "/api/projects").json();
    let members = &projects["projects"][0]["members"];
    let seats: Vec<(&str, &str)> = (members.as_array().unwrap().iter())
        .map(|m| (m["agent"].as_str().unwrap(), m["role"].as_str().unwrap()))
        .collect();
    let ids = |a: &Value| a["id"].as_str().unwrap().to_string();
    let (ivy, kit) = (ids(&ivy), ids(&kit));
    assert_eq!(seats.len(), 3, "{members}");
    for (id, role) in [(&ivy, "supervisor"), (&ann, "member"), (&kit, "member")] {
        assert!(seats.contains(&(id.as_str(), role)), "{members}");
    }

    // Rue is proposed new, then the person adds an agent called Rue themselves: Make adds nothing.
    let rue = json!({ "name": "Rue", "description": "Keeps the herbs" });
    let make = propose("Herb shelf", json!(["Rue", "Ann"]), "Rue", json!([rue]));
    agent("Rue");
    let count = |sql: &str| rows(&data.0, sql)[0]["n"].as_i64().unwrap();
    let before = count("SELECT count(*) AS n FROM agents");
    let refused = service.send("POST", &make, json!({}));
    assert_eq!(refused.status, 409, "{}", refused.body);
    assert!(refused.body.contains("Rue"), "{}", refused.body);
    assert_eq!(count("SELECT count(*) AS n FROM agents"), before);
    assert_eq!(count("SELECT count(*) AS n FROM projects"), 1);
    assert_eq!(
        count("SELECT count(*) AS n FROM chats WHERE project_id IS NOT NULL"),
        1
    );
    std::fs::write(&go, "").unwrap();
}
