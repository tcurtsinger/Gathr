//! Gathr's own asks, on top of the agent's mode (0029): before a push, and before a file tool
//! writes outside the agent's folders: the one its engine runs in, its own folder and its
//! project's Shared (0034), or into Gathr's data folder whatever those say. Claude Code asks Gathr
//! through a hook before each such tool, whatever its mode or a project's rules would allow. One
//! Allow of a write outside covers its folder for that agent in that chat (`Cover`), as one Allow of
//! an agent's browser step covers its site.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// How the reason of every approval Gathr itself asks for begins: the window lets these through
/// an app-wide pause (0058).
pub const GATHR_ASKS: &str = "Gathr asks because";

/// Why Gathr asks before a file tool writes outside the agent's folders: the one ask an Allow
/// remembers (`cover`).
pub const OUTSIDE: &str = "it writes outside the agent's folders";

/// Why Gathr asks the person before this tool call, or `None` to leave it to the agent's mode.
/// `folders` are where it writes without asking, the engine's own first: a relative path is in it.
/// `data` is Gathr's data folder, never written without asking, though a link in a folder leads
/// there: only the engine's own folder when it's one `from_before` the agent folder (0034).
/// `shell` is the folder the engine says its shell is in, when it says: a command with no `cd`
/// is read as run there, else in the engine's own folder.
pub async fn ask(
    tool: &str,
    input: &Value,
    folders: &[PathBuf],
    shell: Option<&Path>,
    data: &Path,
    from_before: bool,
) -> Option<&'static str> {
    match tool {
        "Write" | "Edit" | "NotebookEdit" => {
            let path = written(tool, input, folders)?;
            let own = folders.first()?;
            // Read again at each write: a link made since the engine started counts too.
            let old_own = from_before && !linked(own, data) && inside(&path, own);
            if reaches(&path, data) && !old_own {
                return Some("it writes in Gathr's data folder");
            }
            let inside_one = folders.iter().any(|folder| inside(&path, folder));
            (!inside_one).then_some(OUTSIDE)
        }
        "Bash" | "PowerShell" => {
            let command = input.get("command").and_then(Value::as_str)?;
            if changes_hooks(command) {
                return Some(
                    "it changes where git looks for hooks, which can skip Gathr's push hook",
                );
            }
            if !runs_push(tool, input) || !pushes_risky(command) {
                return None;
            }
            let own = folders.first().map(PathBuf::as_path);
            let from = shell.filter(|s| s.is_dir()).or(own);
            let deletes = from.and_then(|from| deletions(command, tool == "PowerShell", from));
            // Claude Code gives its hook 30 s, and blocks the command past them.
            let merged = match deletes {
                Some(d) => tokio::time::timeout(MERGED_LIMIT, all_merged(d, folders)).await,
                None => Ok(false),
            };
            (!merged.unwrap_or(false)).then_some("it may force, delete or skip Gathr's push hook")
        }
        _ => None,
    }
}

const MERGED_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Whether each branch deleted is merged on the origin of the checkout its push runs in, and that
/// checkout pushes where the agent's own folder (`folders`' first) does.
async fn all_merged(deletes: Vec<(PathBuf, Vec<String>)>, folders: &[PathBuf]) -> bool {
    let env = crate::run::fresh().await;
    let Some(own) = crate::pushes::origin(&folders[0], &env).await else {
        return false;
    };
    for (dir, branches) in deletes {
        if crate::pushes::origin(&dir, &env).await.as_ref() != Some(&own) {
            return false;
        }
        for branch in branches {
            if !crate::pushes::merged(&dir, &branch, None, &env).await {
                return false;
            }
        }
    }
    true
}

/// The branches a command's pushes delete from `origin`, each push's with the folder it runs in,
/// read from the command's own words; `None` when any push does more than delete branches, or
/// when a word, a name or the folder can't be read for certain. `own` is where the shell starts.
fn deletions(command: &str, powershell: bool, own: &Path) -> Option<Vec<(PathBuf, Vec<String>)>> {
    // The first six move to the folder named.
    const MOVES: [&str; 8] = [
        "cd",
        "chdir",
        "pushd",
        "set-location",
        "sl",
        "push-location",
        "popd",
        "pop-location",
    ];
    // Anything that may change words, folders or remotes past reading: expansions, globs,
    // subshells, pipes, redirections, comments, a job in the background, git's own variables, a
    // line continued, and in Git Bash a backslash, which escapes. A `~` is the home folder only
    // where it starts a word: inside one it is a Windows short name (`RUNNER~1`).
    let unsure = |c: char| "|`$(){}[]*?<>!#".contains(c) || (c == '\\' && !powershell);
    let command = command.replace("&&", ";");
    let lower = command.to_lowercase();
    if command.contains('&') || command.chars().any(unsure) || lower.contains("git_") {
        return None;
    }
    let (mut dir, mut found) = (Some(own.to_path_buf()), Vec::new());
    for part in command.split([';', '\n', '\r']) {
        let words: Vec<&str> = part
            .split_whitespace()
            .map(|w| w.trim_matches(['"', '\'']))
            .collect();
        if words.iter().any(|w| w.starts_with('~')) {
            return None;
        }
        let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
        let git = git_words(part).next().unwrap_or_default();
        if lower.iter().any(|w| MOVES.contains(&w.as_str())) {
            dir = match (&lower[..], dir) {
                ([first, _], Some(from)) if MOVES[..6].contains(&first.as_str()) => {
                    moved(&from, words[1])
                }
                _ => None,
            };
        } else if git.len() == words.len() && pushes(part) {
            found.push(deleted(&words, dir.as_deref()?)?);
        } else if pushes(part) || git.contains(&"remote") || git.contains(&"config") {
            // A push read wrong, or a change to where origin is.
            return None;
        }
    }
    (!found.is_empty()).then_some(found)
}

/// One `git [-C <dir>] push [flags] origin <refs>` that only deletes: the folder it runs in and the
/// branches, from `--delete <name>…`, `-d <name>…` or `:<name>…`.
fn deleted(words: &[&str], dir: &Path) -> Option<(PathBuf, Vec<String>)> {
    let push = words.iter().position(|w| *w == "push")?;
    let mut dir = dir.to_path_buf();
    match &words[1..push] {
        [] => {}
        ["-C", to] => dir = moved(&dir, to)?,
        _ => return None,
    }
    let (mut delete, mut plain) = (false, Vec::new());
    for word in &words[push + 1..] {
        let short = word.strip_prefix('-').filter(|f| !f.starts_with('-'));
        match *word {
            "--delete" => delete = true,
            "--quiet" | "--verbose" => {}
            _ if short.is_some_and(|f| !f.is_empty() && f.chars().all(|c| "dqv".contains(c))) => {
                delete |= word.contains('d');
            }
            _ if word.starts_with('-') => return None,
            _ => plain.push(*word),
        }
    }
    let (&"origin", names) = plain.split_first()? else {
        return None;
    };
    let names: Option<Vec<String>> = names
        .iter()
        .map(|name| match delete {
            true => branch(name),
            false => branch(name.strip_prefix(':')?),
        })
        .collect();
    let names = names.filter(|n| !n.is_empty())?;
    Some((dir, names))
}

/// A branch's name as a push names it, plain or as `refs/heads/<name>`; `None` for anything else.
fn branch(name: &str) -> Option<String> {
    let name = name.strip_prefix("refs/heads/").unwrap_or(name);
    let plain = |c: char| c.is_ascii_alphanumeric() || "._/-".contains(c);
    let starts = name.starts_with(|c: char| c.is_ascii_alphanumeric());
    let odd = name.contains("..") || name.contains("//") || name.ends_with(['/', '.']);
    let ok =
        starts && !odd && name.chars().all(plain) && name != "HEAD" && !name.starts_with("refs/");
    ok.then(|| name.to_string())
}

/// The folder a `cd <to>` from `from` lands in, when it's one that exists: Git Bash's `/x/…` is
/// `X:/…` on Windows.
fn moved(from: &Path, to: &str) -> Option<PathBuf> {
    let drive = to.strip_prefix('/').and_then(|rest| {
        let (letter, rest) = rest.split_at_checked(1)?;
        let letter = letter.chars().next().filter(char::is_ascii_alphabetic)?;
        let rest = rest.strip_prefix('/').or(rest.is_empty().then_some(""))?;
        Some(format!("{letter}:/{rest}"))
    });
    let to = match drive {
        Some(windows) if cfg!(windows) => PathBuf::from(windows),
        _ => PathBuf::from(to),
    };
    let to = match to.is_absolute() {
        true => to,
        false if to.has_root() => return None,
        false => from.join(to),
    };
    to.is_dir().then_some(to)
}

/// The file a file tool writes, a relative path in the engine's own folder (`folders`' first);
/// `None` for any other tool.
pub fn written(tool: &str, input: &Value, folders: &[PathBuf]) -> Option<PathBuf> {
    let text = |key: &str| input.get(key).and_then(Value::as_str);
    let path = match tool {
        "Write" | "Edit" | "NotebookEdit" => text("file_path").or_else(|| text("notebook_path"))?,
        _ => return None,
    };
    Some(folders.first()?.join(path))
}

/// What one Allow covers, for that agent in that chat: of a write outside the agent's folders, so a
/// file edited six times asks once (the owner's pick: once per folder); of a browser step, its site
/// (the owner's pick: once a site).
#[derive(Clone, Debug, PartialEq)]
pub enum Cover {
    /// The top folder of a git checkout, and everything under it.
    Checkout(PathBuf),
    /// A folder in no checkout: the files directly in it, not its subfolders.
    Files(PathBuf),
    /// A site in the person's browser, by its host (`browser::site`).
    Site(String),
}

/// What an Allow of a write to `path` covers: the top of the git checkout it's in (the nearest
/// folder at or above its own that holds a `.git`), or in none, the files in its own folder. The
/// folder as the disk names it, links followed. None for a write in a `.git` folder, which no Allow
/// covers, so its card never says one does.
pub fn cover(path: &Path) -> Option<Cover> {
    if in_git(path) {
        return None;
    }
    let file = crate::folders::real(&lexical(path));
    let folder = file.parent()?;
    let git = |dir: &&Path| std::fs::symlink_metadata(dir.join(".git")).is_ok();
    Some(match folder.ancestors().find(git) {
        Some(top) => Cover::Checkout(top.to_path_buf()),
        None => Cover::Files(folder.to_path_buf()),
    })
}

impl Cover {
    pub fn folder(&self) -> Option<&Path> {
        match self {
            Cover::Checkout(folder) | Cover::Files(folder) => Some(folder),
            Cover::Site(_) => None,
        }
    }

    /// Whether a write to `path` is covered, compared as `ask` compares: never one that may land
    /// in Gathr's data folder.
    pub fn covers(&self, path: &Path, data: &Path) -> bool {
        if reaches(path, data) {
            return false;
        }
        match self {
            Cover::Checkout(top) => inside(path, top) && !in_git(&top.join(path)),
            Cover::Files(folder) => directly_in(path, folder),
            Cover::Site(_) => false,
        }
    }

    /// What the card of a write says Allow covers, after why Gathr asks. A site's card says it itself.
    pub fn said(&self) -> Option<String> {
        match self {
            Cover::Checkout(top) => Some(format!("Allow covers {} in this chat.", top.display())),
            Cover::Files(folder) => Some(format!(
                "Allow covers files in {} in this chat.",
                folder.display()
            )),
            Cover::Site(_) => None,
        }
    }
}

/// Whether `path` is a file directly in `folder`, either way `..` is worked out, links followed.
fn directly_in(path: &Path, folder: &Path) -> bool {
    let Some(base) = real(folder).map(|b| fold(&b)) else {
        return false;
    };
    let path = folder.join(path);
    [real(&path), real(&lexical(&path))].iter().all(|p| {
        p.as_ref()
            .is_some_and(|p| fold(p).parent() == Some(base.as_path()))
    })
}

/// Whether `path` is in a `.git` folder, as written or as the disk resolves it: git runs what its
/// config and hooks name, so an Allow of the checkout never covers it. Windows reads `.GIT`, `.git.`
/// and `.git::$INDEX_ALLOCATION` as `.git`.
fn in_git(path: &Path) -> bool {
    let named = |p: &PathBuf| {
        p.components().any(|c| {
            let name = c.as_os_str().to_string_lossy().to_lowercase();
            let name = name.split(':').next().unwrap_or_default();
            name.trim_end_matches(['.', ' ']) == ".git"
        })
    };
    let lexical = lexical(path);
    [real(path), real(&lexical), Some(lexical)]
        .iter()
        .flatten()
        .any(named)
}

/// Whether the call is a shell command that reads as a push. The worktree's `pre-push` hook is
/// what catches every push; this asks earlier, before the command runs.
pub fn runs_push(tool: &str, input: &Value) -> bool {
    let command = input.get("command").and_then(Value::as_str);
    matches!(tool, "Bash" | "PowerShell") && command.is_some_and(pushes)
}

/// Whether `path` is in one of `folders` as the disk resolves them, links followed.
pub fn within(path: &Path, folders: &[PathBuf]) -> bool {
    folders.iter().any(|folder| inside(path, folder))
}

/// Whether either folder holds the other, either way the disk may resolve them.
pub fn overlaps(a: &Path, b: &Path) -> bool {
    reaches(a, b) || reaches(b, a)
}

/// Whether `path`, relative to `boundary` when it isn't absolute, is in `boundary` as the disk
/// resolves both: links (symlinks, junctions) followed. Windows works out `..` by the text
/// before following a link and macOS after, so the path must be inside both ways.
fn inside(path: &Path, boundary: &Path) -> bool {
    resolved(path, boundary).iter().all(|&inside| inside)
}

/// Whether `folder` must never be given to an agent: it holds the data folder or lands in it,
/// links followed. An engine's own folder `from_before` the agent folder is in the data folder by
/// design (0034): it's shut once a link in it below the data folder leads anywhere else (the
/// logins, the database), as a link there was never Gathr's.
pub fn shut(folder: &Path, data: &Path, from_before: bool) -> bool {
    match from_before {
        true => linked(folder, data),
        false => overlaps(folder, data),
    }
}

/// Whether `folder`, below `data`, isn't on the disk where its name says: a link in it.
fn linked(folder: &Path, data: &Path) -> bool {
    let Ok(below) = folder.strip_prefix(data) else {
        return true;
    };
    let real = crate::folders::real;
    below.as_os_str().is_empty() || fold(&real(folder)) != fold(&real(data).join(below))
}

/// Whether `path` may land in `boundary`, either way `..` is worked out.
fn reaches(path: &Path, boundary: &Path) -> bool {
    resolved(path, boundary).iter().any(|&inside| inside)
}

/// Whether `path` is in `boundary` with `..` worked out after following links and before. Case is
/// folded: both systems' disks ignore it by default.
fn resolved(path: &Path, boundary: &Path) -> [bool; 2] {
    let Some(base) = real(boundary).map(|b| fold(&b)) else {
        return [false; 2];
    };
    let path = boundary.join(path);
    [real(&path), real(&lexical(&path))].map(|p| p.is_some_and(|p| fold(&p).starts_with(&base)))
}

fn fold(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

/// The path with each part that exists resolved by the disk, links followed, and the rest as
/// written; `None` past a link that leads nowhere yet, since a write there lands wherever it
/// points.
fn real(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => _ = out.pop(),
            Component::Normal(_) => {
                out.push(part);
                match std::fs::canonicalize(&out) {
                    Ok(resolved) => out = resolved,
                    Err(_) if std::fs::symlink_metadata(&out).is_ok() => return None,
                    Err(_) => {}
                }
            }
            other => out.push(other),
        }
    }
    Some(out)
}

/// The path with `.` and `..` worked out by its text alone.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => _ = out.pop(),
            other => out.push(other),
        }
    }
    out
}

/// Whether a shell command runs `git … push`: any `git` word followed by `push` in the same
/// command, so `git -C <dir> push` and `git -c k=v push` count too. A false match only asks.
fn pushes(command: &str) -> bool {
    push_words(command).next().is_some()
}

/// The words of each `git …` in a command, from `git` on.
fn git_words(command: &str) -> impl Iterator<Item = Vec<&str>> {
    let parts = command.split([';', '&', '|', '\n', '(', ')', '{', '}']);
    parts.filter_map(|part| {
        let words: Vec<&str> = part
            .split_whitespace()
            .map(|w| w.trim_matches(['"', '\'']))
            .collect();
        let git = words.iter().position(|w| {
            let name = w.rsplit(['/', '\\']).next().unwrap_or(w).to_lowercase();
            name == "git" || name == "git.exe"
        })?;
        Some(words[git..].to_vec())
    })
}

/// The words of each `git … push` in a command, from `git` on.
fn push_words(command: &str) -> impl Iterator<Item = Vec<&str>> {
    git_words(command).filter(|words| words[1..].contains(&"push"))
}

/// Whether a shell command may change where git looks for hooks, and so the worktree's own
/// `core.hooksPath` that runs Gathr's `pre-push` hook: any git command naming `core.hooksPath`
/// (`git config …`, `git -c core.hooksPath=…`), or a `git config` that edits the config or
/// removes or renames a whole section. A false match only asks.
fn changes_hooks(command: &str) -> bool {
    const WHOLE: [&str; 7] = [
        "-e",
        "--edit",
        "edit",
        "--remove-section",
        "remove-section",
        "--rename-section",
        "rename-section",
    ];
    git_words(command).any(|words| {
        let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
        let config = lower[1..].iter().any(|w| w == "config");
        lower.iter().any(|w| w.contains("hookspath"))
            || config && lower.iter().any(|w| WHOLE.contains(&w.as_str()))
    })
}

/// Whether a push command asks for what its worktree's `pre-push` hook can't see or stop: a force
/// (`--force`, `-f`, a `+` refspec), a deletion (`--delete`, `-d`, `:branch`), `--mirror`, or a
/// way past the hook (`--no-verify`; another `core.hooksPath` is `changes_hooks`). The hook still
/// sees the refs of what goes through and asks for the rest (`crate::pushes`).
fn pushes_risky(command: &str) -> bool {
    push_words(command).any(|words| {
        words.iter().any(|w| {
            let lower = w.to_lowercase();
            let short = w.strip_prefix('-').filter(|f| !f.starts_with('-'));
            lower.starts_with("--force")
                || ["--delete", "--mirror", "--no-verify"].contains(&lower.as_str())
                || short.is_some_and(|f| f.contains(['f', 'd']))
                || w.starts_with('+')
                || w.starts_with(':')
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ask(
        tool: &str,
        input: &Value,
        folders: &[PathBuf],
        data: &Path,
        from_before: bool,
    ) -> Option<&'static str> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(super::ask(tool, input, folders, None, data, from_before))
    }

    /// A path from its parts under this computer's kind of root.
    fn at(parts: &[&str]) -> PathBuf {
        let root = PathBuf::from(if cfg!(windows) { r"X:\" } else { "/" });
        parts.iter().fold(root, |path, part| path.join(part))
    }

    #[test]
    fn a_write_outside_the_worktree_asks_and_one_inside_does_not() {
        let tree = at(&["work", "trees", "pia-ui"]);
        let folders = [tree.clone()];
        let write = |path: PathBuf| {
            ask(
                "Write",
                &json!({ "file_path": path }),
                &folders,
                &data(),
                false,
            )
        };
        assert_eq!(write(at(&["work", "trees", "pia-ui", "src", "a.rs"])), None);
        assert_eq!(
            write(at(&["WORK", "trees", "Pia-UI", "b.rs"])),
            None,
            "case is folded"
        );
        assert_eq!(
            write(PathBuf::from("src").join("c.rs")),
            None,
            "relative to the worktree"
        );
        let outside = Some("it writes outside the agent's folders");
        let sibling = at(&["work", "trees", "pia-ui-2", "a.rs"]);
        assert_eq!(
            write(sibling),
            outside,
            "a sibling whose name starts the same"
        );
        let climbs = at(&["work", "trees", "pia-ui", "..", "cass", "a.rs"]);
        assert_eq!(write(climbs), outside, "climbs out");
        assert_eq!(
            write(at(&["work", "gathr", "AGENTS.md"])),
            outside,
            "another checkout"
        );
        let notebook = json!({ "notebook_path": at(&["elsewhere", "n.ipynb"]) });
        assert_eq!(
            ask("NotebookEdit", &notebook, &folders, &data(), false),
            outside
        );
        let read = json!({ "file_path": at(&["elsewhere", "x"]) });
        assert_eq!(
            ask("Read", &read, &folders, &data(), false),
            None,
            "reads never ask"
        );
    }

    /// A data folder none of the other paths are in.
    fn data() -> PathBuf {
        at(&["gathr-data"])
    }

    /// A link at `link` to the folder `to`: a junction on Windows (no admin needed), else a
    /// symlink. `to` need not exist.
    fn link(to: &Path, link: &Path) {
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(to)
                .output()
                .unwrap();
            assert!(made.status.success(), "mklink: {made:?}");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, link).unwrap();
    }

    #[test]
    fn links_are_followed_before_a_write_is_called_inside() {
        let root = std::env::temp_dir().join(format!("gathr-links-{}", crate::ids::span_id()));
        let (tree, outside) = (root.join("tree"), root.join("outside"));
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        link(&outside, &tree.join("out"));
        link(&root.join("gone"), &tree.join("dangling"));
        link(&tree, &root.join("tree-link"));
        let write = |path: PathBuf, tree: &Path| {
            ask(
                "Write",
                &json!({ "file_path": path }),
                &[tree.to_path_buf()],
                &data(),
                false,
            )
        };
        let asks = Some("it writes outside the agent's folders");
        let through = tree.join("out").join("proof.txt");
        assert_eq!(write(through, &tree), asks, "through a link out");
        let deeper = tree.join("out").join("new").join("proof.txt");
        assert_eq!(write(deeper, &tree), asks, "a new folder past a link out");
        let dangling = tree.join("dangling").join("x.txt");
        assert_eq!(write(dangling, &tree), asks, "a link to nowhere yet");
        let real = tree.join("a.txt");
        let linked = root.join("tree-link");
        assert_eq!(
            write(real, &linked),
            None,
            "the worktree named through a link"
        );
        let via = linked.join("b.txt");
        assert_eq!(
            write(via, &tree),
            None,
            "a file named through a link to the worktree"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_data_folder_asks_whatever_the_folders_say() {
        let root = std::env::temp_dir().join(format!("gathr-data-{}", crate::ids::span_id()));
        let (data, own) = (root.join("data"), root.join("agents").join("Pia"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        let shared = root.join("agents").join("Shared");
        link(&data, &shared);
        let folders = [own.join("tree"), own.clone(), shared.clone()];
        let write = |path: PathBuf, folders: &[PathBuf]| {
            ask(
                "Write",
                &json!({ "file_path": path }),
                folders,
                &data,
                false,
            )
        };
        let old_write = |path: PathBuf, folders: &[PathBuf], from_before: bool| {
            ask(
                "Write",
                &json!({ "file_path": path }),
                folders,
                &data,
                from_before,
            )
        };
        let asks = Some("it writes in Gathr's data folder");
        assert_eq!(
            write(shared.join("gathr.db"), &folders),
            asks,
            "through Shared"
        );
        assert_eq!(write(data.join("gathr.db"), &folders), asks, "the database");
        let climbs = own.join("..").join("..").join("data").join("gathr.db");
        assert_eq!(write(climbs, &folders), asks, "climbs into it");
        assert_eq!(
            write(own.join("notes.md"), &folders),
            None,
            "its own folder"
        );
        // A chat's folder Gathr made in the data folder before the agent folder, and only that.
        let old = [data.join("chats").join("c1")];
        let mine = old[0].join("a.md");
        assert_eq!(
            old_write(mine.clone(), &old, true),
            None,
            "its own old folder"
        );
        assert_eq!(
            old_write(mine, &old, false),
            asks,
            "a folder in data made since"
        );
        let db = data.join("gathr.db");
        assert_eq!(
            old_write(db, &old, true),
            asks,
            "the rest of the data folder"
        );
        assert!(shut(&shared, &data, false), "a link into it");
        assert!(!shut(&old[0], &data, true), "a folder from before");
        assert!(shut(&data, &data, true), "one from before that holds it");
        // A folder from before, made a link to the logins.
        let logins = data.join("accounts");
        std::fs::create_dir_all(&logins).unwrap();
        std::fs::create_dir_all(data.join("chats")).unwrap();
        let moved = [data.join("chats").join("c2")];
        link(&logins, &moved[0]);
        assert!(shut(&moved[0], &data, true), "a link from before");
        let login = moved[0].join(".credentials.json");
        assert_eq!(old_write(login, &moved, true), asks, "through it");
        let login = logins.join(".credentials.json");
        assert_eq!(
            old_write(login, &moved, true),
            asks,
            "the logins themselves"
        );
        assert!(
            super::overlaps(&shared, &data.join("accounts")),
            "a link above it"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn one_allow_covers_the_checkout_or_the_files_beside_the_one_written() {
        let root = std::env::temp_dir().join(format!("gathr-cover-{}", crate::ids::span_id()));
        let (repo, loose, data) = (root.join("notes"), root.join("loose"), root.join("data"));
        for dir in [
            repo.join("src").join("deep"),
            loose.join("sub"),
            data.clone(),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::create_dir_all(root.join("notes-2")).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let real = |p: &Path| crate::folders::real(p);

        let checkout = cover(&repo.join("src").join("a.rs")).unwrap();
        assert_eq!(checkout, Cover::Checkout(real(&repo)), "the checkout's top");
        let covers = |c: &Cover, p: PathBuf| c.covers(&p, &data);
        assert!(covers(
            &checkout,
            repo.join("src").join("deep").join("b.rs")
        ));
        assert!(
            covers(&checkout, repo.join("new").join("c.md")),
            "a new folder in it"
        );
        assert!(covers(&checkout, repo.join("README.md")));
        let sibling = root.join("notes-2").join("a.rs");
        assert!(
            !covers(&checkout, sibling),
            "a sibling whose name starts the same"
        );
        let climbs = repo.join("..").join("loose").join("a.md");
        assert!(!covers(&checkout, climbs), "climbs out");
        let said = checkout.said().unwrap();
        assert!(said.ends_with(" in this chat."), "{said}");

        let files = cover(&loose.join("a.md")).unwrap();
        assert_eq!(files, Cover::Files(real(&loose)), "no checkout: its folder");
        assert!(covers(&files, loose.join("b.md")), "a file beside it");
        assert!(
            !covers(&files, loose.join("sub").join("c.md")),
            "a subfolder"
        );
        assert!(!covers(&files, root.join("d.md")), "the folder above");
        assert!(files.said().unwrap().starts_with("Allow covers files in "));

        // A link in a covered folder that leads out, to the data folder or elsewhere.
        link(&root.join("loose"), &repo.join("out"));
        link(&data, &repo.join("db"));
        link(&data, &loose.join("db"));
        let out = repo.join("out").join("a.md");
        assert!(!covers(&checkout, out), "through a link out");
        assert!(
            !covers(&checkout, repo.join("db").join("gathr.db")),
            "into data"
        );
        assert!(!covers(&files, loose.join("db").join("x")), "into data");
        // A checkout that holds the data folder still never covers it.
        let holds = Cover::Checkout(root.clone());
        assert!(!covers(&holds, data.join("gathr.db")), "the data folder");
        assert!(covers(&holds, root.join("x.md")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_allow_of_a_checkout_never_covers_its_git_folder() {
        let root = std::env::temp_dir().join(format!("gathr-cover-git-{}", crate::ids::span_id()));
        let (repo, data) = (root.join("notes"), root.join("data"));
        std::fs::create_dir_all(repo.join(".git").join("hooks")).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        link(&repo.join(".git"), &repo.join("g"));
        let checkout = cover(&repo.join("a.md")).unwrap();
        assert!(checkout.covers(&repo.join("b.md"), &data));
        for path in [
            repo.join(".git").join("config"),
            repo.join(".git").join("hooks").join("pre-commit"),
            repo.join(".GIT").join("config"),
            repo.join("src").join("..").join(".git").join("config"),
            repo.join("g").join("config"),
            repo.join("sub").join(".git"),
        ] {
            assert!(!checkout.covers(&path, &data), "{}", path.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn claude_codes_forward_slashes_on_windows_are_the_same_path() {
        let tree = Path::new(r"X:\work\tree");
        let write = |path: &str| {
            ask(
                "Write",
                &json!({ "file_path": path }),
                &[tree.to_path_buf()],
                &data(),
                false,
            )
        };
        assert_eq!(write("X:/work/tree/a.rs"), None);
        assert!(write("X:/work/other/a.rs").is_some());
    }

    #[test]
    fn a_push_reads_as_one_however_it_is_written() {
        let push = |command: &str| runs_push("Bash", &json!({ "command": command }));
        for yes in [
            "git push",
            "cargo fmt && git push -u origin room/x",
            "git -c credential.helper= push",
            "/usr/bin/git push",
            r"& 'C:\Program Files\Git\cmd\git.exe' push",
        ] {
            assert!(push(yes), "{yes}");
        }
        for not in [
            "git status",
            "cargo test",
            "echo push; git log",
            "git log --grep=x",
        ] {
            assert!(!push(not), "{not}");
        }
    }

    #[test]
    fn only_a_push_that_may_force_delete_or_skip_the_hook_asks() {
        let tree = at(&["w"]);
        let folders = [tree];
        let run = |tool: &str, command: &str| {
            ask(
                tool,
                &json!({ "command": command }),
                &folders,
                &data(),
                false,
            )
        };
        for risky in [
            "git push --force",
            "cargo fmt && git push -fu origin room/x",
            "git -C ../other push --force-with-lease",
            "git push origin +room/x",
            "git push origin :room/x",
            "git push -d origin room/x",
            "git push --mirror",
            "/usr/bin/git push --no-verify",
            "git -c core.hooksPath=/dev/null push",
            r"& 'C:\Program Files\Git\cmd\git.exe' push --force",
        ] {
            assert!(run("Bash", risky).is_some(), "{risky}");
        }
        assert!(run("PowerShell", "git push -f").is_some());
        for not in [
            "git push",
            "git push origin main",
            "git push -u origin room/x",
            "git -C ../other push origin HEAD:refs/heads/room/x",
            "git status -f",
            "echo --force; git log",
            "cargo test -- --force",
        ] {
            assert_eq!(run("Bash", not), None, "{not}");
        }
    }

    #[test]
    fn a_command_that_changes_git_hooks_path_asks() {
        let folders = [at(&["w"])];
        let run = |tool: &str, command: &str| {
            ask(
                tool,
                &json!({ "command": command }),
                &folders,
                &data(),
                false,
            )
        };
        for changes in [
            "git config --worktree --unset core.hooksPath",
            "git config core.hookspath /tmp/none",
            "git config --unset-all core.hooksPath && git push origin HEAD:main",
            "git config unset --worktree core.hooksPath",
            "git -c core.hooksPath=/dev/null commit -m x",
            "git config --worktree --remove-section core",
            "git config --worktree -e",
        ] {
            assert!(run("Bash", changes).is_some(), "{changes}");
        }
        assert!(run("PowerShell", "git config --worktree --unset core.hooksPath").is_some());
        for not in ["git config user.name x", "git status"] {
            assert_eq!(run("Bash", not), None, "{not}");
        }
    }

    #[test]
    fn only_a_push_that_plainly_deletes_branches_from_origin_is_read_as_one() {
        let own = std::env::temp_dir();
        let read = |command: &str, powershell: bool| {
            let found = deletions(command, powershell, &own)?;
            Some(found.into_iter().flat_map(|(_, b)| b).collect::<Vec<_>>())
        };
        let tidy = "git worktree remove ../x && git branch -D claude/x && git push -q origin --delete claude/x";
        assert_eq!(read(tidy, false), Some(vec!["claude/x".to_string()]));
        let two = Some(vec!["a".to_string(), "b".to_string()]);
        assert_eq!(read("git push origin -d a refs/heads/b", false), two);
        assert_eq!(read("git push origin :a; git push origin :b", true), two);
        // A `~` inside a word is a Windows short name, as a CI runner's temp folder has.
        let short = own.join(format!("gathr~{}", std::process::id()));
        std::fs::create_dir_all(&short).unwrap();
        let moves = format!("cd {}; git push origin :a", short.display());
        let found = deletions(&moves, true, Path::new("/"));
        std::fs::remove_dir(&short).unwrap();
        assert_eq!(found.unwrap()[0].0, short, "the folder it moved to");
        for asks in [
            "cd ~; git push origin --delete a",
            "git -C ~/x push origin --delete a",
            "git push origin --delete $B",
            "git push origin --delete feat/*",
            "git push origin --delete x{,-old}",
            "echo a | xargs git push origin --delete",
            "git push upstream --delete a",
            "git push -f origin --delete a",
            "git push origin --delete a --no-verify",
            "git push origin :a HEAD:refs/heads/b",
            "git push origin --delete refs/tags/v1",
            "git push origin --delete HEAD",
            "git -c remote.origin.url=/x push origin --delete a",
            "git remote set-url origin /x; git push origin --delete a",
            "GIT_DIR=/x git push origin --delete a",
            "cd nowhere-at-all && git push origin --delete a",
            "git push origin --delete a \\\n b",
            "git push origin --delete",
        ] {
            assert_eq!(read(asks, false), None, "{asks}");
        }
    }
}
