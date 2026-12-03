//! What an agent had in hand before an engine compacted its conversation, from Gathr's record of its
//! steps: what it changed against the main line and the files its steps named most. Its next turn
//! is sent it before its ask, so it needn't find them again. The same record says where an agent
//! works (`checkouts`), which the code tools answer from.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use rusqlite::Connection;
use serde_json::Value;

use crate::Error;

/// The most steps read, newest first: where an agent works and what it had in hand both come from
/// this many of its latest steps.
const STEPS: usize = 400;
/// The most files `looked` gives.
const FILES: usize = 12;
/// The most characters the whole part takes.
const MOST: usize = 2_000;

/// The words of each of the agent's steps in the chat since its compaction before the last one, or
/// the chat's start, newest first, at most `STEPS`: the file a file tool or `code_outline` names, or
/// those of a command that may be paths (`words`).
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

/// Where an agent works: the checkouts the full paths in its `steps` (newest first) lie in, as
/// `top` finds them (`top` itself on the disk), newest first, each once. A relative word names none.
pub fn checkouts(
    steps: &[Vec<String>],
    mut top: impl FnMut(&Path) -> Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut found: HashMap<&str, Option<PathBuf>> = HashMap::new();
    let mut out: Vec<PathBuf> = Vec::new();
    for word in steps.iter().flatten() {
        let at = found.entry(word).or_insert_with(|| {
            let path = Path::new(word);
            path.is_absolute().then(|| top(path)).flatten()
        });
        if let Some(at) = at.as_ref().filter(|at| !out.contains(at)) {
            out.push(at.clone());
        }
    }
    out
}

/// The git checkout `path` lies in: the nearest folder at or above it that holds a `.git` (a
/// worktree's is a file), as the disk names it.
pub fn top(path: &Path) -> Option<PathBuf> {
    let git = |dir: &&Path| std::fs::symlink_metadata(dir.join(".git")).is_ok();
    path.ancestors().find(git).map(crate::folders::real)
}

/// `word` as a full path, when it is one: Git Bash's `/x/...` on Windows is `X:\...`.
pub fn full(word: &str) -> Option<PathBuf> {
    let word = word.trim();
    if cfg!(windows)
        && let Some(rest) = word.strip_prefix('/')
    {
        let (drive, rest) = rest.split_once('/').unwrap_or((rest, ""));
        if drive.len() == 1 && drive.chars().all(|c| c.is_ascii_alphabetic()) {
            let rest = rest.replace('/', "\\");
            return Some(PathBuf::from(format!("{}:\\{rest}", drive.to_uppercase())));
        }
    }
    let path = PathBuf::from(word);
    path.is_absolute().then_some(path)
}

/// What a step's body names that may be a file.
fn words(body: &Value) -> Vec<String> {
    let input = &body["input"];
    let one = |file: Option<&str>| {
        let file = file.map(|f| full(f).map_or(f.to_string(), |p| p.display().to_string()));
        file.into_iter().collect()
    };
    match body["tool"].as_str().unwrap_or_default() {
        "Read" | "Write" | "Edit" => one(crate::changes::named(input)),
        "mcp__gathr__code_outline" => one(input["text"].as_str()),
        "Bash" | "Shell" | "PowerShell" | "mcp__gathr__terminal_run" => {
            let command = input["request"].as_str().or(input["text"].as_str());
            command.map(paths).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// The words of a shell command that may be paths (with a `.` or a path separator), each once. A
/// full path is given whole; a relative one after a `cd` to a full path, in this command, from
/// there. A variable set to a word is that word where it is used later in the command.
fn paths(command: &str) -> Vec<String> {
    let punctuation =
        |c: char| matches!(c, ',' | ':' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>');
    let mut vars: Vec<(String, String)> = Vec::new();
    let (mut at, mut last, mut out): (Option<PathBuf>, String, Vec<String>) = Default::default();
    for word in split(command) {
        let cd = matches!(
            last.to_lowercase().as_str(),
            "cd" | "pushd" | "set-location" | "sl"
        );
        last = word.clone();
        let word = word.trim_matches(punctuation);
        let word = match assigned(word) {
            Some((name, value)) => {
                let value = expand(value, &vars);
                vars.push((name.to_string(), value.clone()));
                value
            }
            None => expand(word, &vars),
        };
        let path = match full(&word) {
            Some(path) => path,
            None if !word.contains(['.', '/', '\\']) => continue,
            None => match &at {
                Some(at) => at.join(&word),
                None => PathBuf::from(&word),
            },
        };
        if cd && path.is_absolute() {
            at = Some(path.clone());
        }
        let path = path.display().to_string();
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// A shell command's words: quotes keep what is in them together, and a space, `;`, `|`, `&` or a
/// line break outside them ends a word.
fn split(command: &str) -> Vec<String> {
    let (mut out, mut word, mut quote) = (Vec::new(), String::new(), None);
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if matches!(c, '"' | '\'' | '`') => quote = Some(c),
            None if c.is_whitespace() || matches!(c, ';' | '|' | '&') => {
                out.extend((!word.is_empty()).then(|| std::mem::take(&mut word)));
            }
            None => word.push(c),
        }
    }
    out.extend((!word.is_empty()).then_some(word));
    out
}

/// `word` with each `$name` or `${name}` of `vars` (the latest set last) as its value.
fn expand(word: &str, vars: &[(String, String)]) -> String {
    let (mut out, mut rest) = (String::new(), word);
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, skip) = match after.strip_prefix('{').and_then(|b| b.split_once('}')) {
            Some((name, _)) => (name, name.len() + 2),
            None => {
                let end = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
                let end = end.unwrap_or(after.len());
                (&after[..end], end)
            }
        };
        match vars.iter().rev().find(|(v, _)| v == name) {
            Some((_, value)) if !name.is_empty() => {
                out.push_str(value);
                rest = &after[skip..];
            }
            _ => {
                out.push('$');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `name=value` or `$name=value`, a variable set: its name and value.
fn assigned(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    let name = name.strip_prefix('$').unwrap_or(name);
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let named = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    (named && name.chars().all(plain) && !value.is_empty()).then_some((name, value))
}

/// A file the agent looked at: the checkout it is in when that isn't the folder it works in, its
/// path (from that checkout, or that folder, with `/`; else whole), and how many steps name it.
#[derive(Debug, PartialEq)]
pub struct Looked {
    pub at: Option<PathBuf>,
    pub file: String,
    pub steps: usize,
}

/// The files `steps` (newest first, as `steps` reads them) name that `is_file` finds, each resolved
/// against `dir`, the folder the agent works in, and asked of `is_file` once: at most `FILES`, the
/// most named first, ties newest first. One outside `dir` in a checkout `top` finds is given from
/// that checkout.
pub fn looked(
    steps: &[Vec<String>],
    dir: &Path,
    mut is_file: impl FnMut(&Path) -> bool,
    mut top: impl FnMut(&Path) -> Option<PathBuf>,
) -> Vec<Looked> {
    let mut found: HashMap<&str, Option<(Option<PathBuf>, String)>> = HashMap::new();
    // By file: how many steps name it, and the newest of them.
    let mut named: HashMap<(Option<PathBuf>, String), (usize, usize)> = HashMap::new();
    for (at, words) in steps.iter().enumerate() {
        let mut once = HashSet::new();
        for word in words {
            let file = found.entry(word).or_insert_with(|| {
                let path = dir.join(word);
                if !is_file(&path) {
                    return None;
                }
                if path.starts_with(dir) {
                    return Some((None, shown(dir, &path)));
                }
                let real = crate::folders::real(&path);
                Some(match top(&real) {
                    Some(top) => (Some(top.clone()), shown(&top, &real)),
                    // As the disk names it: one file reached two ways (`../x`) is one file.
                    None => (None, shown(dir, &real)),
                })
            });
            if let Some(file) = file.clone().filter(|f| once.insert(f.clone())) {
                named.entry(file).or_insert((0, at)).0 += 1;
            }
        }
    }
    let mut out: Vec<_> = named.into_iter().collect();
    out.sort_by(|(_, (n, at)), (_, (m, other))| m.cmp(n).then(at.cmp(other)));
    out.into_iter()
        .take(FILES)
        .map(|((at, file), (steps, _))| Looked { at, file, steps })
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
/// the main line, and the files it `looked` at most, those of each other checkout on a line of
/// their own after the checkout's path; with `tools`, a pointer to the code tools. None when both
/// are empty.
pub fn told(changed: &str, looked: &[Looked], tools: bool) -> Option<String> {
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
    let mut used: usize = lines.iter().chain(&last).map(|l| l.len() + 1).sum();
    // The folder it works in first, then each checkout in the order its files come.
    let mut groups: Vec<Option<&PathBuf>> = vec![None];
    for l in looked {
        if !groups.contains(&l.at.as_ref()) {
            groups.push(l.at.as_ref());
        }
    }
    'groups: for group in groups {
        let mut most = String::new();
        let files = looked.iter().filter(|l| l.at.as_ref() == group);
        for (i, l) in files.enumerate() {
            let (file, n) = (&l.file, l.steps);
            let first = match group {
                None => format!("Looked at most: {file}"),
                Some(at) => format!("Looked at most in {}: {file}", at.display()),
            };
            let each = match (i, n) {
                (0, 1) => format!("{first} (1 step)"),
                (0, n) => format!("{first} ({n} steps)"),
                _ => format!(", {file} ({n})"),
            };
            if used + most.len() + each.len() > MOST {
                lines.extend((!most.is_empty()).then_some(most));
                break 'groups;
            }
            most.push_str(&each);
        }
        used += most.len() + 1;
        lines.extend((!most.is_empty()).then_some(most));
    }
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
        let is_file = |p: &Path| {
            asked.push(p.to_path_buf());
            !p.ends_with("gone.rs")
        };
        let looked = looked(&steps, dir, is_file, |_| None);
        let n = |f: &str, n| (f.to_string(), n);
        let files: Vec<_> = looked.iter().map(|l| (l.file.clone(), l.steps)).collect();
        assert_eq!(
            files,
            [n("src/b.rs", 3), n("a.rs", 2), n("d.md", 1), n("c.rs", 1)]
        );
        assert_eq!(asked.len(), 8, "each distinct word once: {asked:?}");

        let many: Vec<_> = (0..20).map(|i| step(&[&format!("f{i}.rs")])).collect();
        let looked = super::looked(&many, dir, |_| true, |_| None);
        assert_eq!(looked.len(), FILES);
        assert_eq!((looked[0].file.as_str(), looked[0].steps), ("f0.rs", 1));
    }

    #[test]
    fn a_shell_step_names_the_checkout_of_its_full_paths_and_its_cd() {
        let shell = |tool: &str, command: &str| {
            words(&serde_json::json!({ "tool": tool, "input": { "text": command } }))
        };
        // Git Bash on Windows: `/x/...` is `X:\...`; a path with spaces comes quoted.
        let (bash, clone) = match cfg!(windows) {
            true => ("/x/Some Folder/Ann/clone-a", r"X:\Some Folder\Ann\clone-a"),
            false => ("/x/Some Folder/Ann/clone-a", "/x/Some Folder/Ann/clone-a"),
        };
        let cd = format!(
            r#"cd "{bash}/crates/k/src"; sed -n 1,60p known.rs; grep -n "fn load" known.rs"#
        );
        let words = shell("Bash", &cd);
        let src = Path::new(clone).join("crates").join("k").join("src");
        let known = src.join("known.rs").display().to_string();
        assert_eq!(words, [src.display().to_string(), known], "{words:?}");

        let other = match cfg!(windows) {
            true => r"X:\Some Folder\Ann\clone-b",
            false => "/x/Some Folder/Ann/clone-b",
        };
        let set =
            format!(r#"$s="{other}"; Select-String -Path "$s\apps\v\src\main.rs" -Pattern 'x'"#);
        let words2 = shell("PowerShell", &set);
        assert_eq!(words2[0], other, "{words2:?}");
        assert!(words2[1].starts_with(other), "{words2:?}");

        // Newest first; a relative cd names none.
        let steps = [words2, shell("Bash", "cd ../x && ls"), words];
        let top = |p: &Path| {
            let p = p.display().to_string();
            [clone, other]
                .into_iter()
                .find(|c| p.starts_with(c))
                .map(PathBuf::from)
        };
        assert_eq!(
            checkouts(&steps, top),
            [PathBuf::from(other), PathBuf::from(clone)]
        );
    }
}
