//! A project the person's assistant proposes (`propose_project`) is made from its card once: a second Make is refused,
//! and no second project, chat or turn is made, so the person's tokens are never spent twice. A proposed delete
//! deletes nothing until the person presses Delete, and a proposed change or assistant changes nothing until Save or
//! Make assistant, once.

mod common;

use common::{
    TempDir, TestService, call_tool, first_token, held_recording, project, rows, sign_in_account,
    text,
};
use std::path::{Path, PathBuf};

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

/// A service on the held stand-in engine with the person's agents, the first the assistant, and a turn of the
/// assistant's running in its chat: the service, the agents' ids, the chat, the turn's token and the file that lets the
/// turn end.
fn assistant_at_work(
    data: &Path,
    names: &[&str],
) -> (TestService, Vec<String>, String, String, PathBuf) {
    let go = data.join("go");
    let service = TestService::with_engine(
        data,
        &[
            ("GATHR_REPLAY", &held_recording(data, "signed_in")),
            ("GATHR_REPLAY_HOLD", &go),
            ("GATHR_REPLAY_ENV", &data.join("env.jsonl")),
        ],
    );
    let account = service.add_account("Team");
    sign_in_account(data, &account);
    let ids = (names.iter())
        .map(|name| add_agent(&service, &account, name))
        .collect();
    let chat = service.send("POST", "/api/chats", json!({ "assistant": true }));
    let chat = chat.json()["id"].as_str().unwrap().to_string();
    let message = json!({ "text": "Help me with my projects" });
    let sent = service.send("POST", &format!("/api/chats/{chat}/messages"), message);
    assert_eq!(sent.status, 200, "{}", sent.body);
    let token = first_token(data);
    (service, ids, chat, token, go)
}

fn add_agent(service: &TestService, account: &str, name: &str) -> String {
    let body = json!({ "name": name, "account": account });
    let made = service.send("POST", "/api/agents", body);
    assert_eq!(made.status, 200, "{}", made.body);
    made.json()["id"].as_str().unwrap().to_string()
}

/// The tool's card, called as the assistant: the route that acts on it, `make` or `save`.
fn proposed(
    service: &TestService,
    (chat, token): (&str, &str),
    (tool, ask): (&str, Value),
    act: &str,
) -> String {
    let said = call_tool(service.info.port, token, tool, ask);
    assert!(text(&said).contains("card is shown"), "{said}");
    let history = service.call("GET", &format!("/api/chats/{chat}")).json();
    let mut blocks = history["messages"].as_array().unwrap().iter();
    let block = blocks.rfind(|m| m["kind"] == "block").unwrap();
    format!("/api/proposals/{}/{act}", block["id"].as_str().unwrap())
}

/// A project proposed in a folder that isn't there yet makes nothing; Make makes the folder, sets git up in it with one
/// commit, and makes the project.
#[test]
fn a_project_in_a_new_folder_is_made_with_its_folder() {
    let data = TempDir::new();
    let folders = TempDir::new();
    let folder = folders.0.join("New").join("Garden");
    let (service, _, chat, token, go) = assistant_at_work(&data.0, &["Mira", "Ann"]);
    let ask = json!({ "name": "Garden app", "folder": folder, "team": ["Ann"], "lead": "Ann",
        "chat": "First steps", "brief": "Build a planting calendar." });
    let make = proposed(&service, (&chat, &token), ("propose_project", ask), "make");
    assert!(!folders.0.join("New").exists());
    let checked = service.send("POST", "/api/projects/check", json!({ "folder": folder }));
    assert_eq!(checked.json()["new"], true, "{}", checked.body);

    let made = service.send("POST", &make, json!({ "init": true }));
    assert_eq!(made.status, 200, "{}", made.body);
    let commits = std::process::Command::new("git")
        .args(["rev-list", "--count", "HEAD"])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&commits.stdout).trim(), "1");
    assert_eq!(
        rows(&data.0, "SELECT count(*) AS n FROM projects")[0]["n"],
        1
    );
    std::fs::write(&go, "").unwrap();
}

/// A change to a project with an agent the person doesn't have yet adds it on the team when saved, once, and to the
/// project's chats where it fits; when its name was taken in between, Save changes nothing at all.
#[test]
fn a_project_change_with_a_new_agent_saves_it_once_or_nothing() {
    let data = TempDir::new();
    let repos = TempDir::new();
    let (folder, _) = project(&repos.0);
    let (service, ids, chat, token, go) = assistant_at_work(&data.0, &["Mira", "Ann"]);
    let team = json!([{ "agent": ids[1], "role": "supervisor" }]);
    let made = service.send(
        "POST",
        "/api/projects",
        json!({ "name": "Larder", "folder": folder, "members": team }),
    );
    assert_eq!(made.status, 200, "{}", made.body);
    let larder = made.json()["id"].as_str().unwrap().to_string();
    let change = |new: &str| {
        let ask = json!({ "project": "Larder", "team": ["Ann", new],
            "new_agents": [{ "name": new, "description": "Keeps the shelves" }] });
        proposed(
            &service,
            (&chat, &token),
            ("propose_project_change", ask),
            "save",
        )
    };
    let (ivy, rue) = (change("Ivy"), change("Rue"));
    let count = |sql: &str| rows(&data.0, sql)[0]["n"].as_i64().unwrap();
    let members =
        format!("SELECT count(*) AS n FROM project_members WHERE project_id = '{larder}'");
    assert_eq!(count("SELECT count(*) AS n FROM agents"), 2);

    // Rue is proposed new, then the person adds an agent called Rue themselves: Save changes nothing.
    let account = rows(&data.0, "SELECT account_id AS a FROM agents LIMIT 1")[0]["a"].clone();
    let account = account.as_str().unwrap();
    let rue_id = add_agent(&service, account, "Rue");
    let refused = service.send("POST", &rue, json!({}));
    assert_eq!(refused.status, 409, "{}", refused.body);
    assert!(refused.body.contains("Rue"), "{}", refused.body);
    assert_eq!(count("SELECT count(*) AS n FROM agents"), 3);
    assert_eq!(count(&members), 1);

    // Ivy joins the project's open chat as a member, not an archived one nor a full one.
    let in_larder = || {
        let made = service.send("POST", "/api/chats", json!({ "project": larder }));
        made.json()["id"].as_str().unwrap().to_string()
    };
    let (open, shut, full) = (in_larder(), in_larder(), in_larder());
    let archived = service.call("POST", &format!("/api/chats/{shut}/archive"));
    assert_eq!(archived.status, 200, "{}", archived.body);
    let (bo, cy) = (
        add_agent(&service, account, "Bo"),
        add_agent(&service, account, "Cy"),
    );
    let five =
        [&ids[1], &ids[0], &rue_id, &bo, &cy].map(|a| json!({ "agent": a, "role": "member" }));
    let mut five = five.to_vec();
    five[0]["role"] = json!("supervisor");
    let filled = service.send(
        "PATCH",
        &format!("/api/chats/{full}"),
        json!({ "members": five }),
    );
    assert_eq!(filled.status, 200, "{}", filled.body);

    let saved = service.send("POST", &ivy, json!({}));
    assert_eq!(saved.status, 200, "{}", saved.body);
    let ivy_in = |chat: &str| {
        count(&format!(
            "SELECT count(*) AS n FROM chat_members m JOIN agents a ON a.id = m.agent_id
             WHERE m.chat_id = '{chat}' AND a.name = 'Ivy' AND m.role = 'member'"
        ))
    };
    assert_eq!([ivy_in(&open), ivy_in(&shut), ivy_in(&full)], [1, 0, 0]);
    let again = service.send("POST", &ivy, json!({}));
    assert_eq!(again.status, 409, "{}", again.body);
    assert_eq!(
        count("SELECT count(*) AS n FROM agents WHERE name = 'Ivy'"),
        1
    );
    let seated = format!(
        "SELECT count(*) AS n FROM project_members m JOIN agents a ON a.id = m.agent_id
         WHERE m.project_id = '{larder}' AND a.name = 'Ivy' AND m.role = 'member'"
    );
    assert_eq!(count(&seated), 1);
    assert_eq!(count(&members), 2);
    std::fs::write(&go, "").unwrap();
}

/// Another agent proposed as the assistant changes nothing until Make assistant, which makes it the assistant once.
#[test]
fn a_proposed_assistant_is_made_once() {
    let data = TempDir::new();
    let (service, ids, chat, token, go) = assistant_at_work(&data.0, &["Mira", "Ann"]);
    let assistant = || service.call("GET", "/api/settings").json()["assistant"].clone();
    let refused = call_tool(
        service.info.port,
        &token,
        "propose_assistant",
        json!({ "agent": "Mira" }),
    );
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(text(&refused).contains("assistant already"), "{refused}");

    let ask = ("propose_assistant", json!({ "agent": "ann" }));
    let save = proposed(&service, (&chat, &token), ask, "save");
    assert_eq!(assistant(), ids[0].as_str());
    let made = service.send("POST", &save, json!({}));
    assert_eq!(made.status, 200, "{}", made.body);
    assert_eq!(made.json()["message"]["body"]["assistant"]["made"], true);
    assert_eq!(assistant(), ids[1].as_str());
    let again = service.send("POST", &save, json!({}));
    assert_eq!(again.status, 409, "{}", again.body);
    std::fs::write(&go, "").unwrap();
}
