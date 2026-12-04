//! Which of an agent's pushes ask the person (0029, amended by the owner's "Ask only for risky
//! pushes"): its worktree's `pre-push` hook passes git's refs here, and only a push to the
//! remote's default branch, one that rewrites or deletes a branch, or one to anywhere but the
//! worktree's origin asks. Read in the worktree itself, so Claude Code and Codex are alike.
//! Deleting a branch already merged into the default branch loses nothing, so it doesn't ask.

use std::path::Path;
use std::time::Duration;

use crate::platform::env::Vars;

const LIMIT: Duration = Duration::from_secs(10);
/// `ls-remote` asks the remote itself, so it gets the time a fetch would.
const REMOTE_LIMIT: Duration = Duration::from_secs(30);

/// What lets a push through that deletes only merged branches, as `gathr.approvals.push` says it.
const MERGED: &str = "the branch is merged";

/// Why the push asks the person (`Err`), or what lets it through (`Ok`): an ordinary push, or one
/// whose only risk is deleting branches already merged. `dir` is the worktree; `remote` and `url`
/// are git's two arguments to the hook; `refs` its lines on standard input
/// (`<local ref> <local sha> <remote ref> <remote sha>`). What can't be read asks.
pub async fn why_ask(
    dir: &Path,
    remote: &str,
    url: &str,
    refs: &[&str],
    env: &Vars,
) -> Result<&'static str, String> {
    if !origin(dir, env)
        .await
        .is_some_and(|urls| urls.lines().any(|u| u.trim() == url))
    {
        return Err(format!("it pushes to {url}, not the worktree's origin"));
    }
    let (mut default, mut allowed) = (None, "an ordinary push");
    for line in refs {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let [_, local, remote_ref, remote_sha] = parts[..] else {
            return Err(format!("git gave a ref Gathr can't read: {line}"));
        };
        if zero(local) {
            let branch = remote_ref.strip_prefix("refs/heads/");
            match branch {
                Some(branch) if merged(dir, branch, Some(remote_sha), env).await => {
                    allowed = MERGED;
                    continue;
                }
                _ => return Err(format!("it deletes {remote_ref}")),
            }
        }
        if default.is_none() {
            default = Some(default_branch(dir, remote, env).await);
        }
        match default.as_ref().expect("just read") {
            Some(branch) if *remote_ref == format!("refs/heads/{branch}") => {
                return Err(format!("it pushes to the default branch, {branch}"));
            }
            Some(_) => {}
            None => return Err("the remote's default branch isn't known".into()),
        }
        if !zero(remote_sha) {
            let ancestor = ["merge-base", "--is-ancestor", remote_sha, local];
            let ran = crate::run::run(Path::new("git"), &ancestor, dir, env, LIMIT).await;
            match ran.map(|r| r.code) {
                Ok(Some(0)) => {}
                Ok(Some(1)) => return Err(format!("it rewrites {remote_ref} (a force push)")),
                _ => {
                    let why = format!("it may rewrite {remote_ref}: its commit isn't known here");
                    return Err(why);
                }
            }
        }
    }
    Ok(allowed)
}

/// Where `dir`'s `origin` pushes, one address a line.
pub async fn origin(dir: &Path, env: &Vars) -> Option<String> {
    let args = ["remote", "get-url", "--push", "--all", "origin"];
    git(env, dir, &args, LIMIT).await.ok()
}

/// Whether `branch` on `dir`'s origin is already in origin's default branch, and isn't that
/// branch itself: its commit `sha`, as git's push saw it, else origin's as fetched now. The default
/// branch is fetched when the commit isn't in it as last fetched: the merge is often a moment old.
/// Squash and rebase merges aren't seen, so deleting those still asks.
pub async fn merged(dir: &Path, branch: &str, sha: Option<&str>, env: &Vars) -> bool {
    let Some(default) = default_branch(dir, "origin", env).await else {
        return false;
    };
    if branch == default {
        return false;
    }
    let main = format!("refs/remotes/origin/{default}");
    let fetch_main = format!("+refs/heads/{default}:{main}");
    let Some(sha) = sha else {
        // No commit in hand: fetch the branch too, so a commit pushed to it since is seen.
        let tracking = format!("refs/remotes/origin/{branch}");
        let fetch_branch = format!("+refs/heads/{branch}:{tracking}");
        let args = [
            "fetch",
            "-q",
            "--no-tags",
            "origin",
            &fetch_main,
            &fetch_branch,
        ];
        let fetched = git(env, dir, &args, REMOTE_LIMIT).await.is_ok();
        return fetched && ancestor(dir, &tracking, &main, env).await;
    };
    if zero(sha) {
        return false;
    }
    if ancestor(dir, sha, &main, env).await {
        return true;
    }
    let args = ["fetch", "-q", "--no-tags", "origin", &fetch_main];
    git(env, dir, &args, REMOTE_LIMIT).await.is_ok() && ancestor(dir, sha, &main, env).await
}

/// Whether commit `sha` is in `of`; not when either can't be read.
async fn ancestor(dir: &Path, sha: &str, of: &str, env: &Vars) -> bool {
    let args = ["merge-base", "--is-ancestor", sha, of];
    let ran = crate::run::run(Path::new("git"), &args, dir, env, LIMIT).await;
    ran.is_ok_and(|r| r.code == Some(0))
}

fn zero(sha: &str) -> bool {
    sha.bytes().all(|b| b == b'0')
}

/// The remote's default branch: as the worktree's last fetch saw it, else as the remote says.
async fn default_branch(dir: &Path, remote: &str, env: &Vars) -> Option<String> {
    let head = format!("refs/remotes/{remote}/HEAD");
    let local = git(env, dir, &["symbolic-ref", "--quiet", &head], LIMIT).await;
    let prefix = format!("refs/remotes/{remote}/");
    if let Some(branch) = local
        .ok()
        .and_then(|r| r.trim().strip_prefix(&prefix).map(String::from))
    {
        return Some(branch);
    }
    let said = git(
        env,
        dir,
        &["ls-remote", "--symref", remote, "HEAD"],
        REMOTE_LIMIT,
    )
    .await;
    said.ok()?.lines().find_map(|line| {
        let target = line.strip_prefix("ref: refs/heads/")?;
        Some(target.split_whitespace().next()?.to_string())
    })
}

async fn git(env: &Vars, dir: &Path, args: &[&str], limit: Duration) -> Result<String, String> {
    let ran = crate::run::run(Path::new("git"), args, dir, env, limit).await?;
    match ran.code {
        Some(0) => Ok(ran.out),
        _ => Err(ran.reason().to_string()),
    }
}
