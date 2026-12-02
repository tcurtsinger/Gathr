//! What an agent had in hand before an engine compacted its conversation, from Gathr's record of its
//! steps: what it changed against the main line and the files its steps named most. Its next turn
//! is sent it before its ask, so it needn't find them again.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};

use rusqlite::Connection;
use serde_json::Value;

use crate::Error;

/// The most steps read, newest first.
const STEPS: usize = 400;
/// The most files `looked` gives.
const FILES: usize = 12;
/// The most characters the whole part takes.
const MOST: usize = 2_000;

/// The words of each of the agent's steps in the chat since its compaction before the last one, or
/// the chat's start, newest first, at most `STEPS`: the file a file tool or `code_outline` names, or
/// those of a command that may be paths (with a `.` or a path separator).
pub fn steps(conn: &Connection, chat: &str, agent: &str) -> Result<Vec<Vec<String>>, Error> {
    let mut statement = conn.prepare(
        "SELECT m.role, m.kind, m.body FROM messages m JOIN turns t ON t.id = m.turn_id
         WHERE m.chat_id = ?1 AND t.agent_id = ?2 AND (m.kind = 'tool' OR m.role = 'gathr')
         ORDER BY m.ts DESC, m.rowid DESC",
    )?;
    let mut rows = statement.query([chat, agent])?;
    let (mut out, mut compactions) = (Vec::new(), 0);
    while let Some(row) = rows.next()? {
        let (role, kind, body): (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        if kind != "tool" {
            let compacted = role == "gathr" && crate::context::is_compacted_line(&body);
            compactions += usize::from(compacted);
            if compactions == 2 {
                break;
            }
            continue;
        }
        let body: Value = serde_json::from_str(&body).unwrap_or_default();
        out.push(words(&body));
        if out.len() == STEPS {
            break;
        }
    }
    Ok(out)
}

/// What a step's body names that may be a file.
fn words(body: &Value) -> Vec<String> {
    let input = &body["input"];
    let one = |file: Option<&str>| file.map(String::from).into_iter().collect();
    let command = match body["tool"].as_str().unwrap_or_default() {
        "Read" | "Write" | "Edit" => return one(crate::changes::named(input)),
        "mcp__gathr__code_outline" => return one(input["text"].as_str()),
        "Bash" | "Shell" | "PowerShell" | "mcp__gathr__terminal_run" => {
            input["request"].as_str().or(input["text"].as_str())
        }
        _ => None,
    };
    let quote = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`');
    let punctuation = |c: char| {
        matches!(
            c,
            ',' | ';' | ':' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '|' | '&'
        )
    };
    let mut out: Vec<String> = Vec::new();
    for word in command.unwrap_or_default().split(quote) {
        let word = word.trim_matches(punctuation);
        if word.contains(['.', '/', '\\']) && !out.iter().any(|w| w == word) {
            out.push(word.to_string());
        }
    }
    out
}

/// The files `steps` (newest first, as `steps` reads them) name that `is_file` finds, each resolved
/// against `dir`, the folder the agent works in, and asked of `is_file` once: at most `FILES`, the
/// most named first, ties newest first, each with how many steps name it. One inside `dir` is given
/// from it, with `/`.
pub fn looked(
    steps: &[Vec<String>],
    dir: &Path,
    mut is_file: impl FnMut(&Path) -> bool,
) -> Vec<(String, usize)> {
    let mut found: HashMap<&str, Option<String>> = HashMap::new();
    // By file: how many steps name it, and the newest of them.
    let mut named: HashMap<String, (usize, usize)> = HashMap::new();
    for (at, words) in steps.iter().enumerate() {
        let mut once = HashSet::new();
        for word in words {
            let file = found.entry(word).or_insert_with(|| {
                let path = dir.join(word);
                is_file(&path).then(|| shown(dir, &path))
            });
            if let Some(file) = file.clone().filter(|f| once.insert(f.clone())) {
                named.entry(file).or_insert((0, at)).0 += 1;
            }
        }
    }
    let mut out: Vec<(String, (usize, usize))> = named.into_iter().collect();
    out.sort_by(|(_, (n, at)), (_, (m, other))| m.cmp(n).then(at.cmp(other)));
    out.into_iter()
        .take(FILES)
        .map(|(file, (n, _))| (file, n))
        .collect()
}

/// `path` from `dir` with `/` when it is inside it, else as it is.
fn shown(dir: &Path, path: &Path) -> String {
    let Ok(rest) = path.strip_prefix(dir) else {
        return path.display().to_string();
    };
    let steps = rest.components().filter(|c| *c != Component::CurDir);
    let steps: Vec<_> = steps.map(|c| c.as_os_str().to_string_lossy()).collect();
    steps.join("/")
}

/// The part as the agent is sent it, at most `MOST` characters: `changed`, what it changed against
/// the main line, and the files it `looked` at most; with `tools`, a pointer to the code tools.
/// None when both are empty.
pub fn told(changed: &str, looked: &[(String, usize)], tools: bool) -> Option<String> {
    if changed.is_empty() && looked.is_empty() {
        return None;
    }
    let mut lines = vec![
        "From Gathr's record of your steps before your conversation was compacted:".to_string(),
    ];
    if !changed.is_empty() {
        lines.push(format!("Changed against the main line:\n{changed}"));
    }
    let last = tools.then(|| {
        "code_outline and code_find give a file's symbols without reading it again.".to_string()
    });
    let used: usize = lines.iter().chain(&last).map(|l| l.len() + 1).sum();
    let mut most = String::new();
    for (i, (file, n)) in looked.iter().enumerate() {
        let each = match i {
            0 if *n == 1 => format!("Looked at most: {file} (1 step)"),
            0 => format!("Looked at most: {file} ({n} steps)"),
            _ => format!(", {file} ({n})"),
        };
        if used + most.len() + each.len() > MOST {
            break;
        }
        most.push_str(&each);
    }
    lines.extend((!most.is_empty()).then_some(most));
    lines.extend(last);
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_named_most_come_first_ties_newest_first_counted_once_a_step() {
        let step = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let dir = Path::new("/work");
        // Newest first: b.rs in three steps (twice in one), a.rs in two, c.rs and d.md in one.
        let steps = [
            step(&["d.md", "gone.rs"]),
            step(&["src/b.rs", "./src/b.rs", "a.rs"]),
            step(&["src/b.rs"]),
            step(&["c.rs", "/work/a.rs"]),
            step(&["/work/src/b.rs"]),
        ];
        let mut asked = Vec::new();
        let looked = looked(&steps, dir, |p| {
            asked.push(p.to_path_buf());
            !p.ends_with("gone.rs")
        });
        let n = |f: &str, n| (f.to_string(), n);
        assert_eq!(
            looked,
            [n("src/b.rs", 3), n("a.rs", 2), n("d.md", 1), n("c.rs", 1)]
        );
        assert_eq!(asked.len(), 8, "each distinct word once: {asked:?}");

        let many: Vec<_> = (0..20).map(|i| step(&[&format!("f{i}.rs")])).collect();
        let looked = super::looked(&many, dir, |_| true);
        assert_eq!(looked.len(), FILES);
        assert_eq!(looked[0], n("f0.rs", 1));
    }
}
