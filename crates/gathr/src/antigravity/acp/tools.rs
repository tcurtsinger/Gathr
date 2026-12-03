//! What a tool call of agy's is, for its step in the chat: its name, what it ran and what came back. The fields are
//! the protocol's (`kind`, `title`, `locations`, `rawInput`, `content`); agy 1.5.23 ran no tool on a made-up key,
//! so how it fills `rawInput` is not seen: the title stands in when a field is missing.

use serde_json::{Value, json};

use crate::steps::{self, StepInput, StepResult};

/// The step's name, by the call's kind: Gathr's names where they mean the same, else agy's title.
pub(super) fn name(call: &Value) -> String {
    let title = call["title"].as_str().filter(|t| !t.is_empty());
    match call["kind"].as_str().unwrap_or_default() {
        "execute" => "Shell".into(),
        "edit" | "delete" | "move" => "Edit".into(),
        "read" => "Read".into(),
        "search" => "Search".into(),
        "fetch" => "WebFetch".into(),
        _ => title.unwrap_or("Tool").to_string(),
    }
}

fn path(call: &Value) -> Option<&str> {
    let located = call["locations"].as_array().and_then(|l| l.first());
    let diff = call["content"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["type"] == "diff");
    (located.and_then(|l| l["path"].as_str())).or(diff.and_then(|d| d["path"].as_str()))
}

fn command(call: &Value) -> Option<String> {
    match &call["rawInput"]["command"] {
        Value::String(line) => Some(line.clone()),
        Value::Array(words) => Some(
            words
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        _ => None,
    }
}

/// What the step keeps of what it ran: a command, a file, a search's words or a page, else its title.
pub(super) fn input(call: &Value) -> Option<StepInput> {
    let raw = |key: &str| call["rawInput"][key].as_str();
    let title = call["title"].as_str().unwrap_or_default();
    match call["kind"].as_str().unwrap_or_default() {
        "execute" => steps::command(&command(call).unwrap_or_else(|| title.to_string()), None),
        "edit" | "delete" | "move" | "read" => {
            path(call).map_or_else(|| steps::input(title, None), steps::file)
        }
        "search" => steps::input(raw("query").or(raw("pattern")).unwrap_or(title), None),
        "fetch" => steps::input(raw("url").unwrap_or(title), None),
        _ => steps::input(title, None),
    }
}

/// What the approval card shows: the command or file it asks about, as Claude Code's and Codex's asks carry them.
pub(super) fn asked(call: &Value) -> Value {
    match (call["kind"].as_str(), command(call), path(call)) {
        (Some("execute"), Some(command), _) => json!({ "command": command }),
        (_, _, Some(path)) => json!({ "file_path": path }),
        _ => json!({ "description": call["title"] }),
    }
}

/// What came back: each file a diff changed, a command's last lines, else the first lines of its text.
pub(super) fn result(call: &Value) -> Option<StepResult> {
    let content = call["content"].as_array().cloned().unwrap_or_default();
    let said: Vec<&str> = content
        .iter()
        .filter(|c| c["type"] == "content")
        .filter_map(|c| c["content"]["text"].as_str())
        .collect();
    let said = said.join("\n");
    let mut kept = match call["kind"].as_str() {
        Some("execute") => steps::last_lines(&said, call["rawOutput"]["exitCode"].as_i64()),
        _ => steps::first_lines(&said),
    };
    let changed: Vec<steps::Changed> = content
        .iter()
        .filter(|c| c["type"] == "diff" && call["status"] == "completed")
        .filter_map(|d| {
            let path = d["path"].as_str()?;
            let (hunk, added, removed) = hunk(
                d["oldText"].as_str(),
                d["newText"].as_str().unwrap_or_default(),
            );
            Some(steps::changed(path, added, removed).with(&hunk, d["oldText"].is_null()))
        })
        .collect();
    if !changed.is_empty() {
        let lines: Vec<String> = changed
            .iter()
            .map(|c| format!("+{} −{} {}", c.added, c.removed, c.path))
            .collect();
        let said = kept.get_or_insert_with(|| steps::said(lines.join("\n")));
        said.changed = changed;
    }
    kept
}

/// One hunk from a file's text before and after: the lines between what both start and end with. A file made
/// (`old` none) is all added. Lines added and removed come with it.
fn hunk(old: Option<&str>, new: &str) -> (String, usize, usize) {
    let Some(old) = old else {
        return (steps::whole(new, '+'), new.lines().count(), 0);
    };
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (gone, came) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    let range = |at: usize, n: usize| match n {
        0 => format!("{at},0"),
        _ => format!("{},{n}", at + 1),
    };
    let mut out = format!(
        "@@ -{} +{} @@\n",
        range(start, gone.len()),
        range(start, came.len())
    );
    for line in gone {
        out.push_str(&format!("-{line}\n"));
    }
    for line in came {
        out.push_str(&format!("+{line}\n"));
    }
    (out, came.len(), gone.len())
}
