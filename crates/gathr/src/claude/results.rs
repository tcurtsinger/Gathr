//! What came back from a Claude Code tool call, for its step (docs/archive/decisions/0044-what-a-step-returned.md).
//! The `tool_result` block is what the model was given; Claude Code's own `tool_use_result` beside
//! it says what kind of step it was, as recorded live (Claude Code 2.1.322, `tests/frames/results_claude.jsonl`).

use serde_json::Value;

use crate::steps::{self, StepResult, counted};

/// The step's result, and whether Claude Code told what kind of step it was: the call failed (its
/// text is the error), or its `tool_use_result` held a kind Gathr knows. Untold, the text could be a
/// file's own lines, and the service keeps none of it for a step that reads or writes a file
/// (#161's review: an empty or unknown object tells nothing either). `done` is read only when the
/// frame ends one call: with several, it can't say whose it is.
pub(super) fn of(block: &Value, done: Option<&Value>) -> (Option<StepResult>, bool) {
    let said = content(&block["content"]);
    let failed = block.get("is_error") == Some(&Value::Bool(true));
    let known = done
        .filter(|d| d.is_object() && !failed)
        .and_then(|d| kind(d, &said));
    match known {
        Some(result) => (result, true),
        None => (steps::first_lines(&said), failed),
    }
}

/// What a `tool_use_result` of a kind Gathr knows says came back; `None` for any other.
fn kind(done: &Value, said: &str) -> Option<Option<StepResult>> {
    // A command: its output's last lines. Claude Code gives no exit code (not seen live).
    if let Some(out) = done["stdout"].as_str() {
        let err = done["stderr"].as_str().unwrap_or_default();
        let all = [out, err]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>();
        return Some(steps::last_lines(&all.join("\n"), None));
    }
    // A read: how many lines, never what they hold.
    if let Some(n) = done["file"]["numLines"].as_i64() {
        return Some(Some(steps::said(counted(n, "line", "lines"))));
    }
    // An edit or a new file: lines added and removed, the file they're in, and the change itself. A
    // new file's patch is empty: each of its lines is added.
    if let Some(patch) = done["structuredPatch"].as_array() {
        let ((added, removed), hunks) = match (patch.is_empty(), done["content"].as_str()) {
            (true, Some(made)) => ((made.lines().count(), 0), steps::whole(made, '+')),
            _ => (patch_counts(patch), hunks(patch)),
        };
        let mut said = steps::said(format!("+{added} −{removed}"));
        let file = done["filePath"].as_str().filter(|p| !p.is_empty());
        let new = done["type"] == "create";
        said.changed = file
            .map(|path| steps::changed(path, added, removed).with(&hunks, new))
            .into_iter()
            .collect();
        return Some(Some(said));
    }
    // A search: how many it found, then its first hits.
    if let Some(files) = done["numFiles"].as_i64() {
        if done["mode"] == "content" {
            let n = done["numLines"].as_i64().unwrap_or_default();
            let hits = done["content"].as_str().unwrap_or(said);
            return Some(Some(steps::found(
                counted(n, "matching line", "matching lines"),
                hits,
            )));
        }
        let names: Vec<&str> = done["filenames"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        return Some(Some(steps::found(
            counted(files, "file", "files"),
            &names.join("\n"),
        )));
    }
    None
}

/// The text the model was given: a string, or text blocks joined; an image reads "[image]".
fn content(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| match b["type"].as_str() {
                Some("text") => b["text"].as_str().map(String::from),
                Some("image") => Some("[image]".to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Claude Code's patch as unified diff hunks: each its `@@` line, then its lines as given.
fn hunks(patch: &[Value]) -> String {
    let mut out = String::new();
    for hunk in patch {
        let n = |key: &str| hunk[key].as_u64().unwrap_or_default();
        let (old, new) = (n("oldStart"), n("newStart"));
        let head = format!("@@ -{old},{} +{new},{} @@\n", n("oldLines"), n("newLines"));
        out.push_str(&head);
        for line in hunk["lines"].as_array().into_iter().flatten() {
            out.push_str(line.as_str().unwrap_or_default());
            out.push('\n');
        }
    }
    out
}

fn patch_counts(patch: &[Value]) -> (usize, usize) {
    let lines = patch
        .iter()
        .flat_map(|hunk| hunk["lines"].as_array().into_iter().flatten())
        .filter_map(Value::as_str);
    lines.fold((0, 0), |(added, removed), line| match line.chars().next() {
        Some('+') => (added + 1, removed),
        Some('-') => (added, removed + 1),
        _ => (added, removed),
    })
}
