use super::*;

/// Plays a recording's `out` lines through a session opened as the recording's was.
fn played(name: &str, opening: Opening) -> (Session, Vec<Frame>, Vec<Value>) {
    let path = format!("{}/tests/frames/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
    let (mut session, first) = Session::open(opening);
    let (mut frames, mut sent) = (Vec::new(), vec![first]);
    for row in std::fs::read_to_string(path).unwrap().lines() {
        let row: Value = serde_json::from_str(row).unwrap();
        if row["dir"] != "out" {
            continue;
        }
        let line: Value = serde_json::from_str(row["line"].as_str().unwrap()).unwrap();
        let read = session.read(&line);
        frames.extend(read.frames);
        sent.extend(read.send);
        // The recording's prompt went out as Gathr's would: the message given before the session was ready.
    }
    (session, frames, sent)
}

fn opening() -> Opening {
    Opening {
        key: Some("made-up-gemini-key".into()),
        cwd: "gathr-test-data".into(),
        instructions: Some("briefing".into()),
        servers: vec![server("gathr", "http://127.0.0.1:1/mcp", "made-up-token")],
        // Ask runs in agy's own mode, `default`, so the recordings' prompts go with nothing set first.
        approvals: Approvals::Ask,
        ..Opening::default()
    }
}

fn methods(sent: &[Value]) -> Vec<&str> {
    sent.iter()
        .map(|s| s["method"].as_str().unwrap_or(""))
        .collect()
}

/// agy 1.5.23 on a made-up key: the key goes in `authenticate`, the session opens, and Google's refusal comes as
/// the agent's words with an ordinary end. It reads as a refused sign-in, none of its words shown.
#[test]
fn a_refused_key_reads_as_a_sign_in_and_none_of_its_words() {
    let (mut session, first) = Session::open(opening());
    assert!(
        session.user("Say hi").is_none(),
        "a message went before the session was ready"
    );
    let path = format!(
        "{}/tests/frames/agy_key_refused.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let (mut frames, mut sent) = (Vec::new(), vec![first]);
    for row in std::fs::read_to_string(path).unwrap().lines() {
        let row: Value = serde_json::from_str(row).unwrap();
        if row["dir"] == "out" {
            let read = session.read(&serde_json::from_str(row["line"].as_str().unwrap()).unwrap());
            frames.extend(read.frames);
            sent.extend(read.send);
        }
    }
    assert_eq!(
        methods(&sent),
        [
            "initialize",
            "authenticate",
            "session/new",
            "session/prompt"
        ]
    );
    assert_eq!(sent[1]["params"]["_meta"]["apiKey"], "made-up-gemini-key");
    assert_eq!(session.version.as_deref(), Some("1.5.23"));
    let new = &sent[2]["params"];
    assert_eq!(
        new["_meta"]["antigravity"]["systemPrompt"]["append"],
        "briefing"
    );
    assert_eq!(
        new["mcpServers"][0]["headers"][0]["value"],
        "Bearer made-up-token"
    );

    let shown = frames
        .iter()
        .any(|f| matches!(f, Frame::Replied | Frame::TextDelta(_) | Frame::Text(_)));
    assert!(!shown, "the refusal was shown as words: {frames:?}");
    let signed_out = frames
        .iter()
        .any(|f| matches!(f, Frame::EngineError { kind, .. } if kind == "authentication_failed"));
    assert!(signed_out, "{frames:?}");
    let Some(Frame::TurnEnd(end)) = frames.last() else {
        panic!("the turn didn't end: {frames:?}");
    };
    assert!(!end.ok);
    let recorded = recorded(&sent[1]).to_string() + &recorded(&sent[2]).to_string();
    assert!(
        !recorded.contains("made-up-gemini-key") && !recorded.contains("made-up-token"),
        "{recorded}"
    );
    // Every engine's frames are recorded through it: one with nothing to hide is kept as it was.
    for kept in [
        json!({ "type": "user" }),
        json!({ "method": "initialize", "params": { "protocolVersion": 1 } }),
    ] {
        assert_eq!(super::recorded(&kept), kept);
    }
}

/// A Google sign-in: no `authenticate`, the session opens at once. agy 1.5.23 with nobody signed in answered
/// `session/new` so (run): the turn ends as a refused sign-in.
#[test]
fn with_no_key_the_session_opens_at_once_and_a_missing_sign_in_ends_the_turn_signed_out() {
    let (mut session, first) = Session::open(Opening {
        key: None,
        ..opening()
    });
    session.user("Say hi");
    let initialized =
        json!({ "jsonrpc": "2.0", "id": 1, "result": { "agentInfo": { "version": "1.5.23" } } });
    let sent: Vec<Value> = std::iter::once(first)
        .chain(session.read(&initialized).send)
        .collect();
    assert_eq!(methods(&sent), ["initialize", "session/new"]);
    let error = json!({ "code": -32000, "message": "Authentication required" });
    let frames = session
        .read(&json!({ "jsonrpc": "2.0", "id": sent[1]["id"], "error": error }))
        .frames;
    let signed_out = Frame::EngineError {
        kind: "authentication_failed".into(),
        message: "Authentication required".into(),
    };
    assert!(frames.contains(&signed_out), "{frames:?}");
    let Some(Frame::TurnEnd(end)) = frames.last() else {
        panic!("the turn didn't end: {frames:?}");
    };
    assert!(!end.ok);
    assert_eq!(end.reason.as_deref(), Some("authentication_failed"));
}

/// agy 1.5.24 when Google answered 429 to every request: its error comes as the agent's words with an ordinary end.
/// None of them is shown, the whole of it is the engine's error, and the turn fails in plain words.
#[test]
fn a_quota_refusal_fails_the_turn_and_none_of_its_words() {
    let (mut session, _) = Session::open(opening());
    session.user("Say hi");
    let (_, frames, _) = played_into(session, "agy_quota_refused");
    let shown = frames
        .iter()
        .any(|f| matches!(f, Frame::Replied | Frame::TextDelta(_) | Frame::Text(_)));
    assert!(!shown, "the error was shown as words: {frames:?}");
    let error = frames.iter().find_map(|f| match f {
        Frame::EngineError { kind, message } => Some((kind.as_str(), message.as_str())),
        _ => None,
    });
    let (kind, message) = error.expect("no engine error");
    assert_eq!(kind, "quota_exceeded");
    assert!(
        message.starts_with("\n⚠ agent executor error: generating and executing: Error 429")
            && message.ends_with("request_increase]]]]\n"),
        "{message}"
    );
    let Some(Frame::TurnEnd(end)) = frames.last() else {
        panic!("the turn didn't end: {frames:?}");
    };
    assert!(!end.ok);
    assert_eq!(end.message.as_deref(), Some("Google quota exceeded"));
}

/// Any other error agy reports the same way fails the turn; an agent that only writes about one is heard.
#[test]
fn another_executor_error_fails_the_turn_and_words_about_one_stay_words() {
    let chunk = |text: &str| {
        let update = json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } });
        json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "s", "update": update } })
    };
    let said = "The log says ⚠ agent executor error: Error 429, RESOURCE_EXHAUSTED.";
    let error = "\n⚠ agent executor error: generating and executing: Error 500, Status: INTERNAL\n";
    let (mut session, id) = prompting(opening());
    let mut frames = session.read(&chunk(said)).frames;
    frames.extend(session.read(&chunk(error)).frames);
    let end = json!({ "jsonrpc": "2.0", "id": id, "result": { "stopReason": "end_turn" } });
    frames.extend(session.read(&end).frames);
    assert!(frames.contains(&Frame::Text(said.into())), "{frames:?}");
    assert!(frames.contains(&Frame::EngineError {
        kind: "error".into(),
        message: error.into()
    }));
    let Some(Frame::TurnEnd(end)) = frames.last() else {
        panic!("the turn didn't end: {frames:?}");
    };
    assert!(!end.ok);
    assert_eq!(end.message.as_deref(), Some("Google returned an error"));
}

/// `agy_turn_live` is the real handshake, then a turn hand-written in the protocol's shapes (its first row says
/// so): words stream and close as a block, a thought starts and ends, a command and an edit are steps with what
/// they returned, and usage says how full the context is.
#[test]
fn a_turn_streams_its_words_thoughts_steps_and_usage() {
    let (mut session, _) = Session::open(opening());
    session.user("Say hi");
    let (session, frames, sent) = played_into(session, "agy_turn_live");
    assert!(session.tools.is_empty(), "a step stayed open");
    assert_eq!(
        methods(&sent),
        ["authenticate", "session/new", "session/prompt"]
    );
    let kinds: Vec<&str> = frames
        .iter()
        .filter_map(|f| match f {
            Frame::Thinking { .. } => Some("thinking"),
            Frame::Thought => Some("thought"),
            Frame::Text(_) => Some("text"),
            Frame::ToolStart { .. } => Some("start"),
            Frame::ToolEnd { .. } => Some("end"),
            Frame::TurnEnd(_) => Some("ended"),
            _ => None,
        })
        .collect();
    let expected = [
        "thinking", "thought", "text", "start", "end", "start", "end", "text", "ended",
    ];
    assert_eq!(kinds, expected, "{frames:?}");
    assert!(frames.contains(&Frame::Text("Checking the status.".into())));
    let steps: Vec<(String, Option<String>)> = frames
        .iter()
        .filter_map(|f| match f {
            Frame::ToolEnd { input, result, .. } => Some((
                input.as_ref()?.text.clone(),
                result.as_ref().map(|r| r.text.clone()),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        steps[0],
        ("git status --short".into(), Some(" M notes.md".into()))
    );
    let changed = frames.iter().find_map(|f| match f {
        Frame::ToolEnd {
            result: Some(r), ..
        } if !r.changed.is_empty() => Some(r.changed[0].clone()),
        _ => None,
    });
    let changed = changed.expect("the edit kept its file");
    assert_eq!((changed.added, changed.removed), (1, 1));
    assert_eq!(changed.diff.as_deref(), Some("@@ -2,1 +2,1 @@\n-two\n+2\n"));
    assert!(frames.contains(&Frame::Fill {
        used: 18_240,
        model: None
    }));
    assert!(frames.contains(&Frame::Windows(vec![(None, 1_048_576)])));
    let Some(Frame::TurnEnd(end)) = frames.last() else {
        panic!("no end: {frames:?}");
    };
    assert!(end.ok, "{end:?}");
}

/// Plays a recording's `out` lines through a session already holding its message.
fn played_into(mut session: Session, name: &str) -> (Session, Vec<Frame>, Vec<Value>) {
    let path = format!("{}/tests/frames/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
    let (mut frames, mut sent) = (Vec::new(), Vec::new());
    for row in std::fs::read_to_string(path).unwrap().lines() {
        let row: Value = serde_json::from_str(row).unwrap();
        if row["dir"] == "out" {
            let read = session.read(&serde_json::from_str(row["line"].as_str().unwrap()).unwrap());
            frames.extend(read.frames);
            sent.extend(read.send);
        }
    }
    (session, frames, sent)
}

/// A session opened as `agy_key_refused` opens one, with a prompt under way: its request's id.
fn prompting(opening: Opening) -> (Session, Value) {
    let (mut session, _, _) = played("agy_key_refused", opening);
    // A mode to set (Full's accept-edits) is answered as agy answers it.
    while !session.ready {
        let id = session.next;
        session.read(&json!({ "jsonrpc": "2.0", "id": id, "result": {} }));
    }
    let prompt = session.user("Say hi").expect("the session was ready");
    (session, prompt["id"].clone())
}

#[test]
fn a_message_sent_while_a_prompt_runs_goes_once_it_ends_and_reads_as_read() {
    let (mut session, id) = prompting(opening());
    assert!(session.user("one more").is_none());
    let read = session
        .read(&json!({ "jsonrpc": "2.0", "id": id, "result": { "stopReason": "end_turn" } }));
    assert!(
        matches!(&read.frames[0], Frame::TurnEnd(end) if end.ok),
        "{:?}",
        read.frames
    );

    let prompt = read
        .send
        .iter()
        .find(|s| s["method"] == "session/prompt")
        .expect("it went");
    assert_eq!(prompt["params"]["prompt"][0]["text"], "one more");
    assert!(
        read.frames.contains(&Frame::Read("one more".into())),
        "{:?}",
        read.frames
    );
}

/// Stop cancels the prompt and answers every ask still open as cancelled; a permission is answered with one of
/// agy's own options, Full answers it without asking.
#[test]
fn stop_cancels_and_a_permission_is_answered_with_an_offered_option() {
    let ask = json!({ "jsonrpc": "2.0", "id": 30, "method": "session/request_permission", "params": {
        "sessionId": "s", "toolCall": { "toolCallId": "c", "title": "rm notes.md", "kind": "execute",
            "rawInput": { "command": "rm notes.md" } },
        "options": [{ "optionId": "yes", "name": "Allow", "kind": "allow_once" },
            { "optionId": "no", "name": "Reject", "kind": "reject_once" }] } });
    let (mut session, _) = prompting(opening());
    let read = session.read(&ask);
    assert!(
        matches!(&read.frames[0], Frame::ApprovalAsked { request_id, tool, input, .. }
            if request_id == "30" && tool == "Shell" && input["command"] == "rm notes.md"),
        "{:?}",
        read.frames
    );
    let denied = session.approval("30", false).unwrap();
    assert_eq!(
        denied["result"]["outcome"],
        json!({ "outcome": "selected", "optionId": "no" })
    );
    assert!(session.approval("30", true).is_none(), "answered once");
    session.read(&ask);
    let stopped = session.interrupt();
    assert_eq!(stopped[0]["method"], "session/cancel");
    assert_eq!(stopped[1]["result"]["outcome"]["outcome"], "cancelled");
    let full = Opening {
        approvals: Approvals::Full,
        ..opening()
    };
    let (mut session, _) = prompting(full);
    let read = session.read(&ask);
    assert_eq!(read.send[0]["result"]["outcome"]["optionId"], "yes");
    assert!(
        !read
            .frames
            .iter()
            .any(|f| matches!(f, Frame::ApprovalAsked { .. }))
    );
}

/// The audit's case (2026-12-07): a message sent into a prompt that Stop cancelled went to agy as a prompt of its own.
#[test]
fn a_message_sent_into_a_stopped_prompt_is_not_sent_after_it() {
    let (mut session, id) = prompting(opening());
    assert!(session.user("one more").is_none());
    let stopped = session.interrupt();
    assert_eq!(stopped[0]["method"], "session/cancel");
    let read = session
        .read(&json!({ "jsonrpc": "2.0", "id": id, "result": { "stopReason": "cancelled" } }));
    assert!(
        matches!(&read.frames[0], Frame::TurnEnd(end) if end.subtype == "interrupted"),
        "{:?}",
        read.frames
    );
    assert!(read.send.is_empty(), "{:?}", read.send);
    assert!(!read.frames.iter().any(|f| matches!(f, Frame::Read(_))));
    // The next message is a prompt of its own, without the dropped one.
    let next = session.user("next").expect("ready");
    assert_eq!(next["params"]["prompt"][0]["text"], "next");
}
