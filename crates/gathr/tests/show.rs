//! `show`: an agent puts a table, a chart, a flow, math, a diagram or a page in the chat, through a
//! real service and the replay engine. Its engine may call it without asking, a good block is kept in
//! the chat's history, and a bad one, or a file the chat doesn't show, is refused with nothing kept.

mod common;

use std::path::{Component, Path};

use common::{TempDir, TestService, call_tool, held_recording, sign_in_account, text, until};
use serde_json::{Value, json};

fn first_line(file: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(file).ok()?;
    serde_json::from_str(text.lines().next()?).ok()
}

fn blocks(service: &TestService, chat: &str) -> Vec<Value> {
    let history = service.call("GET", &format!("/api/chats/{chat}")).json();
    let messages = history["messages"].as_array().cloned().unwrap_or_default();
    messages
        .into_iter()
        .filter(|m| m["kind"] == "block")
        .collect()
}

#[test]
fn an_agent_shows_a_table_and_a_chart_and_a_bad_one_keeps_nothing() {
    let data = TempDir::new();
    let (args, env, go) = (
        data.0.join("args.jsonl"),
        data.0.join("env.jsonl"),
        data.0.join("go"),
    );
    let service = TestService::with_engine(
        &data.0,
        &[
            ("GATHR_REPLAY", &held_recording(&data.0, "signed_in")),
            ("GATHR_REPLAY_HOLD", &go),
            ("GATHR_REPLAY_ARGS", &args),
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
    let message = json!({ "text": "How did the seed orders go?", "agent": ann });
    let sent = service.send("POST", &format!("/api/chats/{chat}/messages"), message);
    assert_eq!(sent.status, 200, "{}", sent.body);
    let given: Vec<String> =
        serde_json::from_value(until(10, "the engine's start", || first_line(&args))).unwrap();
    let token = until(10, "the engine's token", || {
        first_line(&env)?["GATHR_AGENT_TOKEN"]
            .as_str()
            .map(String::from)
    });

    // It changes nothing outside the chat, so its engine never asks the person first.
    let at = given.iter().position(|a| a == "--allowedTools").unwrap();
    assert!(
        given[at + 1].split(',').any(|t| t == "mcp__gathr__show"),
        "{}",
        given[at + 1]
    );

    let columns = json!([
        { "key": "bed", "label": "Bed" },
        { "key": "cost", "label": "Cost", "as": "money", "currency": "USD" },
        { "key": "change", "label": "Change", "as": "change", "unit": "%" },
    ]);
    let rows = json!([
        { "bed": "Tomatoes", "cost": 12.5, "change": 3.2 },
        { "bed": "Beans", "cost": null, "change": -1 },
    ]);
    let table = json!({ "kind": "table", "title": "Seed orders", "table": { "columns": columns, "rows": rows } });
    assert_eq!(text(&call_tool(port, &token, "show", table)), "Shown.");
    let chart = json!({ "kind": "chart",
        "chart": { "label": "Rain", "value": "16.8 mm", "points": [1, 4, 2.5], "style": "bars" } });
    assert_eq!(text(&call_tool(port, &token, "show", chart)), "Shown.");

    let nodes = json!([
        { "id": "dig", "label": "Dig the beds", "state": "done" },
        { "id": "sow", "label": "Sow", "after": ["dig"], "state": "active" },
        { "id": "water", "label": "Water", "after": ["sow"] },
    ]);
    let flow = json!({ "kind": "flow", "title": "Planting", "flow": { "nodes": nodes } });
    assert_eq!(text(&call_tool(port, &token, "show", flow)), "Shown.");
    let steps = json!([
        { "expression": "a = 2^3" },
        { "expression": "a = 8", "note": "a cube" },
    ]);
    let math = json!({ "kind": "math", "math": { "label": "Compost", "steps": steps } });
    assert_eq!(text(&call_tool(port, &token, "show", math)), "Shown.");

    let kept = blocks(&service, &chat);
    assert_eq!(kept.len(), 4, "{kept:?}");
    assert_eq!(kept[0]["role"], "assistant");
    assert_eq!(kept[0]["body"]["title"], "Seed orders");
    assert_eq!(kept[0]["body"]["table"]["rows"], rows);
    assert_eq!(kept[0]["body"]["table"]["columns"][1]["as"], "money");
    assert_eq!(kept[1]["body"]["chart"]["points"], json!([1.0, 4.0, 2.5]));
    assert_eq!(kept[2]["body"]["flow"]["nodes"], nodes);
    assert_eq!(kept[3]["body"]["math"]["steps"], steps);

    // Refused, each with what is wrong and the shape, and nothing kept.
    let no_table = call_tool(port, &token, "show", json!({ "kind": "table" }));
    assert_eq!(no_table["isError"], true, "{no_table}");
    assert!(text(&no_table).contains("needs table"), "{no_table}");
    let many = vec![json!({ "bed": "Peas" }); 201];
    let too_many = json!({ "kind": "table", "table": { "columns": [{ "key": "bed", "label": "Bed" }], "rows": many } });
    let refused = call_tool(port, &token, "show", too_many);
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(text(&refused).contains("201 rows"), "{refused}");
    let refuses = |ask: Value, why: &str| {
        let refused = call_tool(port, &token, "show", ask);
        assert_eq!(refused["isError"], true, "{refused}");
        assert!(text(&refused).contains(why), "{refused}");
    };
    let looped = json!([
        { "id": "a", "label": "Sow", "after": ["b"] },
        { "id": "b", "label": "Water", "after": ["a"] },
    ]);
    refuses(
        json!({ "kind": "flow", "flow": { "nodes": looped } }),
        "loop: b -> a -> b",
    );
    let missing =
        json!([{ "id": "a", "label": "Sow" }, { "id": "b", "label": "Water", "after": ["c"] }]);
    refuses(
        json!({ "kind": "flow", "flow": { "nodes": missing } }),
        "after names c",
    );
    let link = json!({ "kind": "table", "table": {
        "columns": [{ "key": "shop", "label": "Shop", "as": "link" }],
        "rows": [{ "shop": "[Seed shop](javascript:alert(1))" }] } });
    refuses(link, "Row 0, shop");
    assert_eq!(blocks(&service, &chat).len(), 4);

    // An agent reading the chat sees a block as one line.
    let read = text(&call_tool(port, &token, "read_chat", json!({})));
    assert!(read.contains("[table: Seed orders, 2 rows]"), "{read}");
    assert!(read.contains("[chart: Rain, 3 points]"), "{read}");
    assert!(read.contains("[flow: Planting, 3 steps]"), "{read}");
    assert!(read.contains("[math: Compost, 2 steps]"), "{read}");

    // A diagram's picture and a page are files the window already shows from the chat's folders.
    let mermaid = json!({ "kind": "diagram", "title": "Beds", "diagram": { "mermaid": "graph TD\n  A --> B" } });
    assert_eq!(text(&call_tool(port, &token, "show", mermaid)), "Shown.");
    let saved = |name: &str| {
        let auth = format!("Bearer {}", service.info.token);
        let path = format!("/api/chats/{chat}/files?name={name}");
        let saved =
            gathr::http::post(port, &path, &[("Authorization", &auth)], "<p>A</p>").unwrap();
        assert_eq!(saved.status, 200, "{}", saved.body);
        let saved: Value = serde_json::from_str(&saved.body).unwrap();
        saved["path"].as_str().unwrap().to_string()
    };
    let (picture, page) = (saved("beds.svg"), saved("beds.html"));
    let drawn = json!({ "kind": "diagram", "diagram": { "file": picture } });
    assert_eq!(text(&call_tool(port, &token, "show", drawn)), "Shown.");
    let shown = json!({ "kind": "page", "page": { "file": page, "height": 200 } });
    assert_eq!(text(&call_tool(port, &token, "show", shown)), "Shown.");
    let kept = blocks(&service, &chat);
    assert_eq!(kept.len(), 7, "{kept:?}");
    assert_eq!(kept[4]["body"]["diagram"]["mermaid"], "graph TD\n  A --> B");
    assert_eq!(kept[6]["body"]["page"]["height"], 200);

    let both = json!({ "mermaid": "graph TD\n  A --> B", "file": picture });
    refuses(
        json!({ "kind": "diagram", "diagram": both }),
        "one of mermaid and file",
    );
    refuses(
        json!({ "kind": "diagram", "diagram": {} }),
        "one of mermaid and file",
    );
    // A file in the data folder, or one reached by climbing out of the chat's folders, is not shown.
    let (secret, secret_page) = (data.0.join("secret.png"), data.0.join("secret.html"));
    std::fs::write(&secret, "x").unwrap();
    std::fs::write(&secret_page, "<p>B</p>").unwrap();
    let folder = Path::new(&picture).parent().unwrap();
    let climb = |to: &Path| {
        let mut path = folder.to_path_buf();
        path.extend(folder.components().map(|_| ".."));
        let rest = to
            .components()
            .filter(|c| matches!(c, Component::Normal(_)));
        path.extend(rest);
        path.to_string_lossy().to_string()
    };
    for file in [secret.to_string_lossy().to_string(), climb(&secret)] {
        let ask = json!({ "kind": "diagram", "diagram": { "file": file } });
        refuses(ask, "isn't a file in this chat's folders");
    }
    for file in [
        secret_page.to_string_lossy().to_string(),
        climb(&secret_page),
    ] {
        let ask = json!({ "kind": "page", "page": { "file": file } });
        refuses(ask, "isn't a file in this chat's folders");
    }
    let markdown = saved("notes.md");
    refuses(
        json!({ "kind": "page", "page": { "file": markdown } }),
        "isn't an .html file",
    );
    assert_eq!(blocks(&service, &chat).len(), 7);

    let read = text(&call_tool(port, &token, "read_chat", json!({})));
    assert!(read.contains("[diagram: Beds]"), "{read}");
    assert!(read.contains("[page: beds.html]"), "{read}");

    // A shown picture still shows once its file is gone; one never shown, or outside the chat's
    // folders, doesn't.
    let (shown, unshown) = (saved("beds.png"), saved("rows.png"));
    let drawn = json!({ "kind": "diagram", "diagram": { "file": shown } });
    assert_eq!(text(&call_tool(port, &token, "show", drawn)), "Shown.");
    let get = |path: &str| {
        let query: String = path
            .bytes()
            .map(|b| match b.is_ascii_alphanumeric() {
                true => (b as char).to_string(),
                false => format!("%{b:02X}"),
            })
            .collect();
        service.call("GET", &format!("/api/chats/{chat}/picture?path={query}"))
    };
    let secret = secret.to_string_lossy().to_string();
    assert_eq!(get(&secret).status, 404);
    for gone in [&shown, &unshown, &secret] {
        std::fs::remove_file(gone).unwrap();
    }
    let kept = get(&shown);
    assert_eq!((kept.status, kept.body.as_str()), (200, "<p>A</p>"));
    assert_eq!(get(&unshown).status, 404, "never shown");
    assert_eq!(get(&secret).status, 404, "outside the chat's folders");
    std::fs::write(&go, "").unwrap();
}
