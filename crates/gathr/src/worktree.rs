//! Each agent's own git worktree of its chat's project (0028, S18), adapted from the owner's
//! SerenityOS `worktrees.ts`.
//!
//! Two agents in one folder step on each other: one's half-made change is in the other's tests.
//! So each agent in a project chat works in a worktree of its own, on a branch of its own, made
//! the first time it needs one, from the project's remote default branch fetched then, in the
//! agent's own folder (0034). Archiving or deleting the chat removes it (F11, 0034), and its branch
//! stays in the project with what was committed on it: a restored chat's next turn checks it out
//! again.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::platform::env::Vars;

/// How long a fetch may take before the worktree starts from what was fetched last.
const FETCH_LIMIT: Duration = Duration::from_secs(120);
const LOCAL_LIMIT: Duration = Duration::from_secs(30);

/// Where an agent's worktree for a chat was made before the agent folder (0034): kept there.
pub fn old_folder(data: &Path, chat: &str, agent: &str) -> PathBuf {
    data.join("worktrees").join(chat).join(agent)
}

/// The branch a new worktree takes: the agent's name, the chat and the start of the agent's id,
/// such as `gathr/orin-x4k2pq-85613e`. Names that read the same here ("Build A", "Build-A") are
/// told apart by the id.
pub fn branch(name: &str, agent: &str, chat: &str) -> String {
    let mut slug = String::new();
    for c in name.to_lowercase().chars() {
        match c.is_ascii_alphanumeric() {
            true => slug.push(c),
            false if !slug.ends_with('-') => slug.push('-'),
            false => {}
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(30).collect();
    let slug = if slug.is_empty() {
        "agent".into()
    } else {
        slug
    };
    let id: String = agent.chars().take(6).collect();
    format!("gathr/{slug}-{}-{id}", crate::folders::chat_part(chat))
}

/// A worktree just made: its branch, the commit it started from, and why the fetch before it
/// failed, if it did (it then starts from what was fetched last).
pub struct Made {
    pub branch: String,
    pub base: String,
    pub fetch_failed: Option<String>,
}

/// The top folder of the git repository `dir` is in: what a chat's project folder is saved as.
pub async fn top_level(dir: &Path, env: &Vars) -> Result<PathBuf, String> {
    if !dir.is_dir() {
        return Err(format!("{} isn't a folder", dir.display()));
    }
    let top = git(env, dir, &["rev-parse", "--show-toplevel"], LOCAL_LIMIT).await;
    let top = top.map_err(|why| format!("{} isn't in a git repository: {why}", dir.display()))?;
    Ok(PathBuf::from(top))
}

/// Whether `dir` is a folder in a git repository: one git reads, or one with a `.git` in it or above that git refuses
/// (another owner's, which git's ownership check turns down). Such a folder is never set up again: `git init` there
/// and the rollback of a failed first commit would take its history.
pub async fn in_repo(dir: &Path, env: &Vars) -> bool {
    dir.is_dir()
        && (dir.ancestors().any(|d| d.join(".git").exists())
            || git(env, dir, &["rev-parse", "--show-toplevel"], LOCAL_LIMIT)
                .await
                .is_ok())
}

/// Makes `dir` a git repository with its files as they are as the first commit, so worktrees have a
/// commit to start from: New project's "Set up git and create" and "Create folder and project". A folder already in one
/// is left as it is.
pub async fn init(dir: &Path, env: &Vars) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("{} isn't a folder", dir.display()));
    }
    if in_repo(dir, env).await {
        return Ok(());
    }
    let git_dir = dir.join(".git");
    git(env, dir, &["init", "--quiet"], LOCAL_LIMIT).await?;
    let made = first_commit(dir, env).await;
    if made.is_err() {
        // A repository left without its first commit would pass for set up the next time, and no worktree can start
        // from it. `in_repo` above found no `.git`: this one is the call's own.
        unmake(&git_dir).await;
    }
    made
}

/// `.git` taken away again; a git just stopped past its limit can hold its files for a moment on Windows.
async fn unmake(git_dir: &Path) {
    for _ in 0..20 {
        if tokio::fs::remove_dir_all(git_dir).await.is_ok() || !git_dir.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn first_commit(dir: &Path, env: &Vars) -> Result<(), String> {
    git(env, dir, &["add", "--all"], FETCH_LIMIT).await?;
    // Someone who never set a git name still gets a commit, under Gathr's.
    let named = git(env, dir, &["config", "user.email"], LOCAL_LIMIT).await;
    let mut commit = vec!["-c", "commit.gpgsign=false"];
    if named.map_or(true, |email| email.is_empty()) {
        commit.extend(["-c", "user.name=Gathr", "-c", "user.email=gathr@localhost"]);
    }
    commit.extend([
        "commit",
        "--quiet",
        "--allow-empty",
        "--no-verify",
        "-m",
        "Start",
    ]);
    git(env, dir, &commit, FETCH_LIMIT).await?;
    Ok(())
}

/// The agent's worktree at `folder`, made from `project` on `branch` if it isn't there yet:
/// `None` when it was. A branch already there is checked out again, never made afresh.
pub async fn ensure(
    project: &Path,
    folder: &Path,
    branch: &str,
    env: &Vars,
) -> Result<Option<Made>, String> {
    if folder.join(".git").exists() {
        return Ok(None);
    }
    if !project.is_dir() {
        return Err(format!("the project folder {} is gone", project.display()));
    }
    let remotes = git(env, project, &["remote"], LOCAL_LIMIT).await?;
    let origin = remotes.lines().any(|r| r == "origin");
    let fetch_failed = match origin {
        true => git(env, project, &["fetch", "--quiet", "origin"], FETCH_LIMIT)
            .await
            .err(),
        false => None,
    };
    let remote_head = match origin {
        true => git(
            env,
            project,
            &["rev-parse", "--verify", "--quiet", "origin/HEAD^{commit}"],
            LOCAL_LIMIT,
        )
        .await
        .ok(),
        false => None,
    };
    let base = match remote_head {
        Some(base) => base,
        None => git(
            env,
            project,
            &["rev-parse", "--verify", "HEAD^{commit}"],
            LOCAL_LIMIT,
        )
        .await
        .map_err(|_| "The project needs a commit before it can create a worktree".to_string())?,
    };
    // A worktree folder deleted by hand stays registered until pruned, and blocks its branch.
    git(env, project, &["worktree", "prune"], LOCAL_LIMIT).await?;
    if let Some(parent) = folder.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("{} wasn't made: {e}", parent.display()))?;
    }
    let path = folder.to_string_lossy();
    let reference = format!("refs/heads/{branch}");
    let exists = git(
        env,
        project,
        &["rev-parse", "--verify", "--quiet", &reference],
        LOCAL_LIMIT,
    )
    .await;
    let add: Vec<&str> = match exists {
        Ok(_) => vec!["worktree", "add", &path, branch],
        Err(_) => vec!["worktree", "add", "-b", branch, &path, &base],
    };
    git(env, project, &add, LOCAL_LIMIT).await?;
    Ok(Some(Made {
        branch: branch.to_string(),
        base,
        fetch_failed,
    }))
}

/// Where Gathr's git hooks for an agent's worktree are written.
pub fn hooks_folder(data: &Path, chat: &str, agent: &str) -> PathBuf {
    data.join("hooks").join(chat).join(agent)
}

/// Removes the chat's worktrees of `project` under `chat_folder` (each agent's, F11), with what
/// wasn't committed in them; their branches stay. Fails only when a folder is left behind.
pub async fn remove_chat(
    project: Option<&Path>,
    chat_folder: &Path,
    env: &Vars,
) -> Result<(), String> {
    let folders = std::fs::read_dir(chat_folder)
        .into_iter()
        .flatten()
        .flatten();
    let mut left = Ok(());
    for folder in folders.map(|e| e.path()).filter(|p| p.is_dir()) {
        left = left.and(remove(project, &folder, env).await);
    }
    left.and(remove_dir(chat_folder))
}

/// Removes the worktree at `folder` of `project`, with what wasn't committed in it; its branch
/// stays, and so does a commit no branch holds (`keep_detached`). Fails when the folder is left
/// behind, or when such a commit couldn't be kept: the folder then stays too.
pub async fn remove(project: Option<&Path>, folder: &Path, env: &Vars) -> Result<(), String> {
    let project = project.filter(|p| p.is_dir());
    if let Some(project) = project {
        keep_detached(project, folder, env).await?;
        // Unregistered by git if it can; the folder goes below either way.
        let path = folder.to_string_lossy();
        let remove = ["worktree", "remove", "--force", &path];
        let _ = git(env, project, &remove, LOCAL_LIMIT).await;
    }
    let removed = remove_dir(folder);
    if let Some(project) = project {
        let _ = git(env, project, &["worktree", "prune"], LOCAL_LIMIT).await;
    }
    removed
}

/// A worktree on no branch (its HEAD detached) loses its HEAD and reflog with it: a commit made
/// there that no branch or tag holds, here or fetched, is kept on a branch of its own, `gathr/detached-<commit>`.
async fn keep_detached(project: &Path, folder: &Path, env: &Vars) -> Result<(), String> {
    if !folder.join(".git").exists() {
        return Ok(());
    }
    let on_branch = git(
        env,
        folder,
        &["symbolic-ref", "--quiet", "HEAD"],
        LOCAL_LIMIT,
    )
    .await;
    let head = git(
        env,
        folder,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        LOCAL_LIMIT,
    )
    .await;
    let (Err(_), Ok(head)) = (on_branch, head) else {
        // On a branch, or no commit to keep.
        return Ok(());
    };
    let held = [
        "for-each-ref",
        "--count=1",
        "--contains",
        &head,
        "refs/heads",
        "refs/tags",
        "refs/remotes",
    ];
    let held = git(env, project, &held, LOCAL_LIMIT).await;
    if held.as_deref().is_ok_and(|refs| !refs.is_empty()) {
        return Ok(());
    }
    let short: String = head.chars().take(12).collect();
    let branch = format!("refs/heads/gathr/detached-{short}");
    git(env, project, &["update-ref", &branch, &head], LOCAL_LIMIT)
        .await
        .map(drop)
        .map_err(|why| {
            format!(
                "{}'s commit {short} on no branch wasn't kept: {why}",
                folder.display()
            )
        })
}

fn remove_dir(folder: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(folder) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{} wasn't deleted: {e}", folder.display()))
        }
        _ => Ok(()),
    }
}

/// Whether the worktree at `folder` has changes not committed: an archive keeps those (0034).
pub async fn changed(folder: &Path, env: &Vars) -> Result<bool, String> {
    let env = crate::files::git_env(folder, env.clone()).await?;
    let status = ["status", "--porcelain", "--untracked-files=normal"];
    Ok(!git(&env, folder, &status, LOCAL_LIMIT)
        .await?
        .trim()
        .is_empty())
}

const HOOK: &str = include_str!("git-hook.sh");

/// Hooks git runs from a hooks folder; Gathr's stands in for each the project has, so the
/// project's own still run.
const HOOK_NAMES: &[&str] = &[
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "post-rewrite",
    "reference-transaction",
    "pre-auto-gc",
    "post-index-change",
];

/// Sends every `git push` from the worktree at `folder` through Gathr (0029), which asks the person
/// before a risky one: a
/// `pre-push` hook in `hooks`, set for this worktree alone (`extensions.worktreeConfig`), so the
/// project's own checkout and other worktrees keep theirs. The project's hooks folder is kept as
/// `gathr.hooks`, and Gathr's runs the project's hook of each name after its own part.
pub async fn guard_pushes(folder: &Path, hooks: &Path, env: &Vars) -> Result<(), String> {
    let pattern = r"^(core\.hookspath|gathr\.hooks)$";
    let set = git(
        env,
        folder,
        &["config", "--worktree", "--get-regexp", pattern],
        LOCAL_LIMIT,
    )
    .await
    .unwrap_or_default();
    let value = |key: &str| {
        set.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
            .map(PathBuf::from)
    };
    let (own, kept) = match value("gathr.hooks") {
        Some(own) => (own, true),
        None => {
            // Before Gathr's is set: the folder git runs this worktree's hooks from now.
            let path = ["rev-parse", "--path-format=absolute", "--git-path", "hooks"];
            (
                PathBuf::from(git(env, folder, &path, LOCAL_LIMIT).await?),
                false,
            )
        }
    };
    write_hooks(hooks, &own).map_err(|e| format!("{} wasn't written: {e}", hooks.display()))?;
    let pointed = value("core.hookspath").as_deref() == Some(hooks);
    if kept && pointed {
        return Ok(());
    }
    // Without the extension, `--worktree` writes the project's shared config: every checkout's.
    let on = ["config", "extensions.worktreeConfig", "true"];
    git(env, folder, &on, LOCAL_LIMIT).await?;
    let (own, hooks) = (own.to_string_lossy(), hooks.to_string_lossy());
    for (key, value) in [("gathr.hooks", own), ("core.hooksPath", hooks)] {
        let set = ["config", "--worktree", key, &value];
        git(env, folder, &set, LOCAL_LIMIT).await?;
    }
    Ok(())
}

/// Gathr's hook as `pre-push`, and under the name of each hook the project has in `own`.
fn write_hooks(hooks: &Path, own: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(hooks)?;
    let names = HOOK_NAMES.iter().filter(|name| own.join(name).is_file());
    for name in std::iter::once(&"pre-push").chain(names) {
        let file = hooks.join(name);
        std::fs::write(&file, HOOK)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

/// Runs git in `dir` with `env`: its output, or the line of what it said that gives the reason.
pub(crate) async fn git(
    env: &Vars,
    dir: &Path,
    args: &[&str],
    limit: Duration,
) -> Result<String, String> {
    Ok(git_printed(env, dir, args, limit).await?.trim().to_string())
}

/// `git`, with its output kept as git printed it.
pub(crate) async fn git_printed(
    env: &Vars,
    dir: &Path,
    args: &[&str],
    limit: Duration,
) -> Result<String, String> {
    let ran = crate::run::printed(Path::new("git"), args, dir, env, limit).await?;
    match ran.code {
        Some(0) => Ok(ran.out),
        code => {
            // Progress lines ("Preparing worktree …") come first; the reason is its `fatal:` line.
            let what = format!("git {}", args.first().unwrap_or(&""));
            let status = code.map_or("a signal".to_string(), |c| format!("exit code: {c}"));
            Err(format!("{what} failed ({status}): {}", ran.reason()))
        }
    }
}
