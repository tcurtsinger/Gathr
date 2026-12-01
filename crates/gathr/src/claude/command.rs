//! How Claude Code is started: its arguments and an environment built, not inherited as is
//! (docs/archive/decisions/0001-engine-interface.md, 0002-login-folders.md, 0021-no-prompting-needed.md).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::agents::Approvals;

/// Tools turned off for every agent, each with its reason (0001).
pub const DENIED_TOOLS: &[(&str, &str)] = &[
    (
        "CronCreate",
        "a wake-up lives only as long as the process, which Gathr closes",
    ),
    ("CronDelete", "goes with CronCreate"),
    ("CronList", "goes with CronCreate"),
    (
        "ScheduleWakeup",
        "a wake-up lives only as long as the process; coming back later is Gathr's job (0010)",
    ),
    // Makes and runs scheduled tasks in the cloud on claude.ai (tools reference, 2026-11-22).
    (
        "RemoteTrigger",
        "it schedules work outside the chat; coming back later is Gathr's job (0010)",
    ),
    // Offered only once the folder is signed in to a claude.ai account: they come with the
    // account and act outside Gathr. Agents get only what Gathr gives them (0024).
    ("PublishPlugin", "comes with the claude.ai account (0024)"),
    (
        "PushNotification",
        "comes with the claude.ai account (0024)",
    ),
    ("SendToProject", "comes with the claude.ai account (0024)"),
    (
        "SendToProjectContext",
        "comes with the claude.ai account (0024)",
    ),
    (
        "ShareOnboardingGuide",
        "comes with the claude.ai account (0024)",
    ),
];

/// Every tool Claude Code 2.1.318 offered in `system/init` with the flags below, looked at.
/// A tool missing here is one nobody has looked at yet: the driver records it. An `mcp__` tool is a
/// server's, not Claude Code's own, so it's never listed.
pub const KNOWN_TOOLS: &[&str] = &[
    "Task",
    "AskUserQuestion",
    "Bash",
    "DesignSync",
    "Edit",
    "EnterPlanMode",
    "EnterWorktree",
    "ExitPlanMode",
    "ExitWorktree",
    "Glob",
    "Grep",
    "ListAgents",
    "Monitor",
    "NotebookEdit",
    "PowerShell",
    "Read",
    "ReportFindings",
    "SendMessage",
    "Skill",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskStop",
    "TaskUpdate",
    "ToolSearch",
    "WebFetch",
    "WebSearch",
    "Workflow",
    "Write",
];

/// Reads `AGENTS.md` next to any `CLAUDE.md`, in every project (0021). No auto-memory, which
/// would load Claude Code's own notes for the folder, and no claude.ai connectors: the account
/// brings them with the login, and `--strict-mcp-config` isn't documented to cover them (0024).
/// Passed as `--settings`, so nothing is written into the account's folder.
const SETTINGS: &str = r#"{"autoMemoryEnabled":false,"disableClaudeAiConnectors":true,"pluginConfigs":{"cc-plugin-agents-md@builtin":{"options":{"instructionFiles":"claude-md-and-agents-md"}}}}"#;

/// A new session gets the id Gathr chose; a known one is resumed.
pub enum Session<'a> {
    New(&'a str),
    Resume(&'a str),
}

/// The agent's model and effort (0026), `None` leaving each to Claude Code's own default, what it
/// may do without asking (0029), and the folders it may read anywhere in (its project's).
#[derive(Clone, Copy, Default)]
pub struct Assigned<'a> {
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub approvals: Approvals,
    pub read: &'a [PathBuf],
}

impl Assigned<'_> {
    /// For an engine started only for its handshake, which runs no tools: nothing to allow.
    pub fn handshake() -> Self {
        Assigned {
            approvals: Approvals::Ask,
            ..Assigned::default()
        }
    }
}

/// Claude Code's permission mode for each of Gathr's (0029).
pub fn mode(approvals: Approvals) -> &'static str {
    match approvals {
        Approvals::Ask => "default",
        Approvals::Edits => "acceptEdits",
        Approvals::Auto => "auto",
        Approvals::Full => "bypassPermissions",
    }
}

/// `SETTINGS`, plus Gathr's hook at `hook`, if there is one, before each file write and command
/// (0029). It asks with the engine's own token, and a hook that fails blocks the call, so a Gathr
/// that can't answer never lets a push through. Full never asks, so it has no hook. Each folder in
/// `read` is allowed for reading only: `--add-dir` would allow writing there too.
fn settings(approvals: Approvals, hook: Option<&str>, read: &[PathBuf]) -> String {
    let mut settings: serde_json::Value = serde_json::from_str(SETTINGS).expect("SETTINGS is JSON");
    if !read.is_empty() {
        let allow: Vec<String> = read.iter().map(|dir| read_rule(dir)).collect();
        settings["permissions"] = serde_json::json!({ "allow": allow });
    }
    if let Some(hook) = hook.filter(|_| approvals != Approvals::Full) {
        let auth = format!("Bearer ${TOKEN_VAR}");
        let entry = serde_json::json!({ "type": "http", "url": hook, "timeout": 30,
            "headers": { "Authorization": auth }, "allowedEnvVars": [TOKEN_VAR],
            "onFailure": "block" });
        settings["hooks"] = serde_json::json!({ "PreToolUse": [{
            "matcher": "Write|Edit|NotebookEdit|Bash|PowerShell", "hooks": [entry] }] });
    }
    settings.to_string()
}

/// `Read(//…/**)` for everything in `dir`: `//` starts a path at the disk's root, and Windows paths
/// are matched in POSIX form, `C:\x` as `/c/x` (Claude Code's permissions docs, 2026-11-20).
fn read_rule(dir: &Path) -> String {
    let text = dir.display().to_string().replace('\\', "/");
    let text = text.trim_end_matches('/');
    let posix = match text.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => {
            format!("/{}{}", drive.to_ascii_lowercase() as char, &text[2..])
        }
        _ => text.to_string(),
    };
    format!("Read(/{posix}/**)")
}

/// Claude Code's arguments, with Gathr's hook at `hook` for an engine that runs turns (0029).
pub fn args(session: Session<'_>, assigned: Assigned<'_>, hook: Option<&str>) -> Vec<String> {
    let denied: Vec<&str> = DENIED_TOOLS.iter().map(|(name, _)| *name).collect();
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--replay-user-messages",
        // Without it a foreground sub-agent's text is dropped, so what it said can't be shown.
        "--forward-subagent-text",
        "--permission-prompt-tool",
        "stdio",
        // Agents get only what Gathr gives them (0024), as SerenityOS starts Claude Code: no
        // skills or commands, no MCP servers but Gathr's, and no user settings, which is where
        // plugins (synced from claude.ai too), their hooks and the person's sub-agents come from.
        NO_SLASH,
        "--strict-mcp-config",
        "--setting-sources",
        "project,local",
        "--disallowedTools",
    ]
    .map(String::from)
    .into();
    args.push(denied.join(","));
    args.extend([
        "--settings".into(),
        settings(assigned.approvals, hook, assigned.read),
    ]);
    args.push(format!("--permission-mode={}", mode(assigned.approvals)));
    match session {
        Session::New(id) => args.extend(["--session-id".into(), id.into()]),
        Session::Resume(id) => args.extend(["--resume".into(), id.into()]),
    }
    // Each value in the same argument as its switch, so one starting with `-` is never a switch.
    if let Some(model) = assigned.model {
        args.push(format!("--model={model}"));
    }
    if let Some(effort) = assigned.effort {
        args.push(format!("--effort={effort}"));
    }
    args
}

/// Claude Code's print mode for one answer to `ask`, with what it reads after it on its input, as
/// `cat file | claude -p "query"` (CLI reference and "Run Claude Code programmatically", 2026-11-21):
/// plain text out, no tools (`--tools ""`), no session kept on disk (`--no-session-persistence`),
/// and none of the customizations `--safe-mode` turns off (CLAUDE.md, skills, plugins, hooks, MCP
/// servers, auto memory). Each switch is in 2.1.318's `--help`. User settings stay out as for a
/// chat's engine, and the folder it runs in is empty, so it has no project settings either.
pub fn one_shot(model: Option<&str>, ask: &str) -> Vec<String> {
    let settings = r#"{"autoMemoryEnabled":false,"disableClaudeAiConnectors":true}"#;
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "text",
        "--no-session-persistence",
        "--safe-mode",
        // A list: what follows it must be a switch, never the question.
        "--tools",
        "",
        "--strict-mcp-config",
        NO_SLASH,
        "--setting-sources",
        "project,local",
        "--settings",
        settings,
    ]
    .map(String::from)
    .into();
    if let Some(model) = model {
        args.push(format!("--model={model}"));
    }
    args.push(ask.to_string());
    args
}

/// Keeps slash commands off: Gathr leaves it out only to run `/compact` (compaction plan, K4).
pub const NO_SLASH: &str = "--disable-slash-commands";

/// The engine's own token for Gathr's tools, in its environment: never in its arguments, which any
/// process on the computer can read (0005).
pub const TOKEN_VAR: &str = "GATHR_AGENT_TOKEN";

/// Where the worktree's `pre-push` hook asks Gathr, with the token above (0029).
pub const PUSH_VAR: &str = "GATHR_PUSH_URL";

/// Gathr's tools an engine asks about as the agent's Approvals say, as it does a tool on the web:
/// what they add reaches every agent, and what they run is a command as the engine's own are.
pub const ASKED_TOOLS: &[&str] = &["add_tool", "add_skill", "terminal_run", "terminal_send"];

/// Gathr's tools (`tools`, by name) at `url` with the engine's token, allowed without asking but
/// `ASKED_TOOLS`, and the briefing in `briefing`, a file for the same reason as the token (0005,
/// 0021). Beside them, each tool on the web (`outside`: its entry's name and Gathr's relay for it),
/// with the same token, asked about as the agent's permission mode says and loaded only when needed.
pub fn given(
    url: &str,
    briefing: &Path,
    tools: &[String],
    outside: &[(String, String)],
) -> Vec<String> {
    let allowed: Vec<String> = tools
        .iter()
        .filter(|name| !ASKED_TOOLS.contains(&name.as_str()))
        .map(|name| format!("mcp__gathr__{name}"))
        .collect();
    let auth = format!("Bearer ${{{TOKEN_VAR}}}");
    // `alwaysLoad` puts the tools in context from the start, not behind ToolSearch, whatever
    // ENABLE_TOOL_SEARCH says (Claude Code's MCP docs, "Exempt a server from deferral").
    let mut servers = serde_json::json!({ "mcpServers": { "gathr": {
        "type": "http", "url": url, "headers": { "Authorization": auth }, "alwaysLoad": true } } });
    for (name, relay) in outside {
        servers["mcpServers"][name] = serde_json::json!({
            "type": "http", "url": relay, "headers": { "Authorization": auth } });
    }
    vec![
        "--mcp-config".into(),
        servers.to_string(),
        "--allowedTools".into(),
        allowed.join(","),
        "--append-system-prompt-file".into(),
        briefing.display().to_string(),
    ]
}

/// The agent's folders beside the one it runs in (0034): its file tools reach them, and Edits mode
/// takes edits there as it does in its own folder.
pub fn folders(dirs: &[PathBuf]) -> Vec<String> {
    let dirs = dirs.iter().map(|d| format!("--add-dir={}", d.display()));
    dirs.collect()
}

/// Points the engine's temporary files (TEMP, TMP, TMPDIR) at `scratch` (0034).
pub fn scratch(env: &mut Vec<(OsString, OsString)>, scratch: &Path) {
    let names = ["TEMP", "TMP", "TMPDIR"];
    env.retain(|(name, _)| !names.iter().any(|n| name.eq_ignore_ascii_case(n)));
    env.extend(names.map(|n| (n.into(), scratch.into())));
}

/// The parent's environment without anything that picks a credential, a provider or another
/// Claude Code session, plus the account's folder.
pub fn env(
    inherited: impl Iterator<Item = (OsString, OsString)>,
    folder: &Path,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = inherited.filter(|(name, _)| keep(name)).collect();
    env.push(("CLAUDE_CONFIG_DIR".into(), folder.into()));
    env.push(("CLAUDE_CODE_ENABLE_TODO_TOOLS".into(), "1".into()));
    // Gathr's copy changes only through its own checks (0025); `claude update` still works.
    env.push(("DISABLE_AUTOUPDATER".into(), "1".into()));
    env
}

/// Drops every `ANTHROPIC_*` and `CLAUDE*` variable (selectors, keys, tokens, base URLs, and a
/// parent Claude Code's own session) and Bedrock's bearer token. Also the person's tuning of
/// Claude Code's MCP client, `MCP_*` and `MAX_MCP_OUTPUT_TOKENS`: its timeouts, cache and output
/// limit would reach Gathr's server, the agent's only one.
fn keep(name: &OsString) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    !(name.starts_with("ANTHROPIC_")
        || name.starts_with("CLAUDE")
        || name.starts_with("MCP_")
        || name == "MAX_MCP_OUTPUT_TOKENS"
        || name == "AWS_BEARER_TOKEN_BEDROCK")
}

/// Stands in for Gathr's copy in dev and tests: the replay engine, or a missing file for a
/// forced failure. Settings has no path (0026).
pub const PATH_VAR: &str = "GATHR_CLAUDE_PATH";
/// Where Claude Code compacts its conversation, in tokens (Auto-compact, compaction plan K3).
pub const COMPACT_VAR: &str = "CLAUDE_CODE_AUTO_COMPACT_WINDOW";

/// The engine's path: the dev/test override, else Gathr's own copy (0025). Never the person's PATH.
pub fn find(copy: Option<PathBuf>) -> Result<PathBuf, String> {
    let set = std::env::var_os(PATH_VAR).filter(|p| !p.is_empty());
    if let Some(path) = set.map(PathBuf::from) {
        return match path.is_file() {
            true => Ok(path),
            false => Err(format!(
                "Claude Code's path {} isn't a file",
                path.display()
            )),
        };
    }
    if let Some(copy) = copy {
        return Ok(copy);
    }
    Err("Claude Code is downloading".to_string())
}

/// The oldest Claude Code all the switches above were proven on (0024). Its changelog has
/// older ones lacking `--forward-subagent-text` (2.1.211), `AGENTS.md` (2.1.277), or keeping user
/// settings out under `--setting-sources` (2.1.314).
const MIN_VERSION: [u32; 3] = [2, 1, 318];

/// How long `--version` may take: Claude Code answers in tens of milliseconds, and a launcher
/// that hangs would otherwise hold the chat's Send and Stop with it.
const VERSION_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Claude Code's version from `<program> --version`, and why Gathr can't run it if it can't
/// (with the version, when one was read). Blocks until it exits or `VERSION_WAIT` passes; the
/// service calls it off its async threads.
pub fn version(program: &Path) -> (Option<String>, Result<(), String>) {
    match read_version(program) {
        Ok(answer) => usable(&answer),
        Err(why) => (None, Err(why)),
    }
}

/// What `<program> --version` printed, or why it wasn't read.
fn read_version(program: &Path) -> Result<String, String> {
    let mut command = std::process::Command::new(program);
    command
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    crate::platform::no_window(&mut command);
    let unread = |e: String| {
        Err(format!(
            "Claude Code's version wasn't read from {}: {e}",
            program.display()
        ))
    };
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return unread(e.to_string()),
    };
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut answer = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut answer);
        let _ = tx.send(answer);
    });
    // The deadline is on its exit, not its output: a launcher can close its output and hang.
    let deadline = std::time::Instant::now() + VERSION_WAIT;
    let timed_out = || unread(format!("it didn't answer in {} s", VERSION_WAIT.as_secs()));
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            // Safe to kill: `--version` only prints, it never renews a login.
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return timed_out();
            }
        }
    }
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    rx.recv_timeout(left).or_else(|_| timed_out())
}

/// An engine file as it is now: its path, size and modified time.
type Stamp = (PathBuf, u64, std::time::SystemTime);

/// The versions read, each by the file it was read from, for the life of the service.
static READ: std::sync::Mutex<Vec<(Stamp, String)>> = std::sync::Mutex::new(Vec::new());

/// [`version`], asked once per engine file: the same file, unchanged, answers as it did without
/// being started. Only an answer is kept, a too old one too; a read that failed is asked again.
pub fn known_version(program: &Path) -> (Option<String>, Result<(), String>) {
    let stamp = std::fs::metadata(program)
        .and_then(|m| Ok((program.to_path_buf(), m.len(), m.modified()?)))
        .ok();
    let read = || READ.lock().unwrap_or_else(|e| e.into_inner());
    let known = stamp.as_ref().and_then(|now| {
        read()
            .iter()
            .find(|(s, _)| s == now)
            .map(|(_, a)| a.clone())
    });
    if let Some(answer) = known {
        return usable(&answer);
    }
    let answer = match read_version(program) {
        Ok(answer) => answer,
        Err(why) => return (None, Err(why)),
    };
    let found = usable(&answer);
    if let (Some(stamp), Some(_)) = (stamp, &found.0) {
        let mut read = read();
        read.retain(|(s, _)| s.0 != stamp.0);
        read.push((stamp, answer));
    }
    found
}

/// `2.1.318 (Claude Code)` is fine; an older one, or one that can't be read, isn't.
fn usable(answer: &str) -> (Option<String>, Result<(), String>) {
    let version = answer.split_whitespace().next().unwrap_or_default();
    let parts: Option<Vec<u32>> = version.split('.').map(|p| p.parse().ok()).collect();
    let min = MIN_VERSION.map(|n| n.to_string()).join(".");
    match parts {
        Some(parts) if parts.len() == 3 => {
            let fine = parts[..] >= MIN_VERSION[..];
            let why = format!("Claude Code {version} is too old. Needs {min} or later.");
            (
                Some(version.to_string()),
                if fine { Ok(()) } else { Err(why) },
            )
        }
        _ => (
            None,
            Err(format!(
                "Claude Code's version wasn't readable from {:?}",
                answer.trim()
            )),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_usable_from_the_oldest_proven_one_on_compared_by_number() {
        assert_eq!(
            usable("2.1.318 (Claude Code)\n"),
            (Some("2.1.318".into()), Ok(()))
        );
        assert_eq!(usable("2.10.0 (Claude Code)").1, Ok(()));
        let old = "Claude Code 2.1.183 is too old. Needs 2.1.318 or later.";
        assert_eq!(
            usable("2.1.183 (Claude Code)"),
            (Some("2.1.183".into()), Err(old.into()))
        );
        assert!(
            usable("2.1.99 (Claude Code)").1.is_err(),
            "2.1.99 compared as text"
        );
        for unreadable in ["", "2.1 beta"] {
            let (version, why) = usable(unreadable);
            assert!(version.is_none() && why.unwrap_err().contains("wasn't readable"));
        }
    }

    #[test]
    fn the_engine_gets_none_of_the_credentials_or_sessions_it_could_inherit() {
        let inherited = [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_SOMETHING_NEW",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDECODE",
            "AWS_BEARER_TOKEN_BEDROCK",
            "MCP_TIMEOUT",
            "MAX_MCP_OUTPUT_TOKENS",
            "PATH",
            "USERPROFILE",
        ]
        .map(|name| (OsString::from(name), OsString::from("x")));
        let folder = Path::new("data/accounts/main/claude");
        let env = env(inherited.into_iter(), folder);
        let names: Vec<String> = env
            .iter()
            .map(|(n, _)| n.to_string_lossy().into())
            .collect();
        assert_eq!(
            names,
            [
                "PATH",
                "USERPROFILE",
                "CLAUDE_CONFIG_DIR",
                "CLAUDE_CODE_ENABLE_TODO_TOOLS",
                "DISABLE_AUTOUPDATER"
            ]
        );
        assert_eq!(env[2].1, folder.as_os_str());
    }
}
