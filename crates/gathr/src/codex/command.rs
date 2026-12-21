//! How Gathr starts `codex app-server` (0033): its switches, its environment and where it's found.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::agents::Approvals;

/// Stands in for Gathr's copy in dev and tests: the replay engine, or a missing file for a
/// forced failure.
pub const PATH_VAR: &str = "GATHR_CODEX_PATH";

/// What Codex's own setup would add that Gathr doesn't give (0024), and how it runs under Gathr.
/// Each is read back through `config/read` in the driver's tests.
pub const SWITCHES: &[(&str, &str)] = &[
    // ChatGPT apps (connectors) reach any folder signed in to the account.
    ("features.apps", "false"),
    ("features.plugins", "false"),
    ("features.hooks", "false"),
    ("skills.bundled.enabled", "false"),
    ("skills.include_instructions", "false"),
    ("notify", "[]"),
    // Gathr's copy changes only through its own checks (0025).
    ("check_for_update_on_startup", "false"),
    // The login stays in the account's folder, never the system's keyring (0002).
    ("cli_auth_credentials_store", "\"file\""),
    // Codex's recommended Windows sandbox: no administrator setup, no extra Windows users (0033).
    ("windows.sandbox", "\"mxc\""),
];

/// What a Bedrock account's Codex runs on: the provider AWS documents for Codex (its `bedrock-runtime` host), which
/// takes the key and Region Codex's own login keeps in the account's folder; the Region wins over the person's
/// `AWS_REGION` (0.166.0, run). AWS's page for Ergo with Codex says web search must be off, and gives Ergo's window,
/// which Codex doesn't know.
pub fn bedrock(on: bool, model: Option<&str>) -> Vec<String> {
    if !on {
        return Vec::new();
    }
    let mut set = vec![
        r#"model_provider="amazon-bedrock-runtime""#,
        r#"web_search="disabled""#,
    ];
    if model.is_some_and(|m| super::models::ERGO.iter().any(|(id, _)| *id == m)) {
        set.push("model_context_window=1048568");
    }
    set.into_iter()
        .flat_map(|s| ["-c".to_string(), s.to_string()])
        .collect()
}

/// What a local account's Codex runs on: Gathr's relay for the agent, which forwards to the model
/// loaded on this computer and takes the engine's token, the one Gathr's tools take. Codex 0.178.0
/// speaks only the Responses API to a provider (`wire_api = "chat"` is refused) and has no
/// metadata for a local model, so its window is given. Its hosted web search can't run there.
pub fn local(relay: &str, context: u32) -> Vec<String> {
    let quoted = |s: &str| serde_json::Value::from(s).to_string();
    let provider = "model_providers.gathr_local";
    [
        ("model_provider".to_string(), quoted("gathr_local")),
        (format!("{provider}.name"), quoted("Local")),
        (format!("{provider}.base_url"), quoted(relay)),
        (format!("{provider}.wire_api"), quoted("responses")),
        (format!("{provider}.requires_openai_auth"), "false".into()),
        (format!("{provider}.env_key"), quoted(TOKEN_VAR)),
        // A request waits in Gathr's relay while another agent's runs on the same model.
        (
            format!("{provider}.stream_idle_timeout_ms"),
            "3600000".into(),
        ),
        ("web_search".to_string(), quoted("disabled")),
        ("model_context_window".to_string(), context.to_string()),
    ]
    .into_iter()
    .flat_map(|(key, value)| ["-c".to_string(), format!("{key}={value}")])
    .collect()
}

/// A local model's Codex lists again a tool whose list changed, within the turn: so `find_tools`
/// can list an added tool's actions to it as it finds them (0.179.0, a feature under development).
/// Set in the account's own `config.toml`, not with `-c`: a Codex that no longer knows a feature
/// refuses to start for `-c`, and only warns for the file (0.179.0, run). Its sub-agents and goals
/// are off: about 2,800 tokens of tools at every request, for a model that answers one at a time.
pub fn local_config(folder: &Path) -> std::io::Result<()> {
    let file = folder.join("config.toml");
    let had = match std::fs::read_to_string(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        read => read?,
    };
    let text = with_features(&had);
    if text == had {
        return Ok(());
    }
    std::fs::create_dir_all(folder)?;
    std::fs::write(file, text)
}

/// A local model's Codex's features, as `config.toml` lines.
const FEATURES: [&str; 3] = [
    "mcp_tool_list_changed = true",
    "multi_agent = false",
    "goals = false",
];

/// The config with [`FEATURES`], the rest kept: a key the file sets already is left as it is.
fn with_features(had: &str) -> String {
    let set = |key: &str| {
        had.lines()
            .any(|line| line.split('=').next().is_some_and(|k| k.trim() == key))
    };
    let mut lines: Vec<&str> = had.lines().collect();
    let key = |line: &str| line.split(' ').next().unwrap_or_default().to_string();
    let missing: Vec<&str> = FEATURES.into_iter().filter(|f| !set(&key(f))).collect();
    // A table's header may have spaces inside its brackets and a comment after it.
    let header = |line: &&str| {
        let line = line.split('#').next().unwrap_or_default();
        line.split_whitespace().collect::<String>() == "[features]"
    };
    match lines.iter().position(header) {
        Some(at) => drop(lines.splice(at + 1..at + 1, missing)),
        None if missing.is_empty() => {}
        None => lines.extend(["", "[features]"].into_iter().chain(missing)),
    }
    // A key before any table is the file's own, as this one has to be.
    if !set("suppress_unstable_features_warning") {
        lines.insert(0, "suppress_unstable_features_warning = true");
    }
    let text = lines.join("\n") + "\n";
    if had.lines().eq(text.lines()) {
        had.to_string()
    } else {
        text
    }
}

/// Gathr's tools may hold a call a while: `update_pr` waits for GitHub's new head.
const TOOL_TIMEOUT_SEC: u32 = 3600;

/// `app-server` with Gathr's switches, and its tools at `mcp` when the engine runs a turn.
pub fn args(mcp: Option<&str>) -> Vec<String> {
    let mut args = vec!["app-server".to_string()];
    let mut set = |key: &str, value: String| {
        args.push("-c".into());
        args.push(format!("{key}={value}"));
    };
    for (key, value) in SWITCHES {
        set(key, value.to_string());
    }
    if let Some(url) = mcp {
        let quoted = |s: &str| serde_json::Value::from(s).to_string();
        set("mcp_servers.gathr.url", quoted(url));
        set("mcp_servers.gathr.bearer_token_env_var", quoted(TOKEN_VAR));
        set(
            "mcp_servers.gathr.default_tools_approval_mode",
            quoted("approve"),
        );
        set(
            "mcp_servers.gathr.tool_timeout_sec",
            TOOL_TIMEOUT_SEC.to_string(),
        );
        // A tool's own mode wins over the server's (Codex's `McpServerMetadata::tool_approval_mode`,
        // 0.166.0). `prompt` asks under any policy but Full's `never` with full access, which allows.
        for tool in ASKED_TOOLS {
            set(
                &format!("mcp_servers.gathr.tools.{tool}.approval_mode"),
                quoted("prompt"),
            );
        }
    }
    args
}

/// Each tool on the web (its entry's name and Gathr's relay for it), with the engine's token, asked
/// about as the agent's approvals say. A call may be slow: it waits as long as Gathr's relay does.
pub fn outside(entries: &[(String, String)]) -> Vec<String> {
    let quoted = |s: &str| serde_json::Value::from(s).to_string();
    let wait = crate::web_tools::CALL.as_secs().to_string();
    let mut args = Vec::new();
    for (name, relay) in entries {
        for (key, value) in [
            ("url", quoted(relay)),
            ("bearer_token_env_var", quoted(TOKEN_VAR)),
            ("tool_timeout_sec", wait.clone()),
        ] {
            args.push("-c".into());
            args.push(format!("mcp_servers.{name}.{key}={value}"));
        }
    }
    args
}

/// `codex exec` for one answer to `ask`, with what it reads on its input after it ("If stdin is piped
/// and a prompt is also provided, stdin is appended as a `<stdin>` block", 0.166.0's `--help`): it
/// prints only the final message on stdout (the non-interactive mode page, 2026-11-21). No session
/// kept (`--ephemeral`), no `config.toml` (`--ignore-user-config`, the login still from `CODEX_HOME`)
/// and no rules files (`--ignore-rules`), a read-only sandbox in a folder that isn't a repository,
/// and Gathr's switches as an engine gets them.
pub fn exec(model: Option<&str>, ask: &str, bedrock: bool) -> Vec<String> {
    let mut args: Vec<String> = [
        "exec",
        "--ephemeral",
        "--ignore-user-config",
        "--ignore-rules",
        "--skip-git-repo-check",
        "--sandbox",
        "read-only",
        "--color",
        "never",
    ]
    .map(String::from)
    .into();
    for (key, value) in SWITCHES {
        args.extend(["-c".into(), format!("{key}={value}")]);
    }
    args.extend(self::bedrock(bedrock, model));
    if let Some(model) = model {
        args.push(format!("--model={model}"));
    }
    args.push(ask.to_string());
    args
}

pub use crate::claude::command::{ASKED_TOOLS, PUSH_VAR, TOKEN_VAR};

/// The sandbox and approval policy for an agent's approvals (0029, 0033).
pub fn policy(approvals: Approvals) -> (&'static str, &'static str, &'static str) {
    match approvals {
        Approvals::Ask => ("read-only", "on-request", "user"),
        Approvals::Edits => ("workspace-write", "on-request", "user"),
        Approvals::Auto => ("workspace-write", "on-request", "auto_review"),
        Approvals::Full => ("danger-full-access", "never", "user"),
    }
}

/// The parent's environment without anything that picks a credential or another Codex's
/// folder, plus the account's folder.
pub fn env(
    inherited: impl Iterator<Item = (OsString, OsString)>,
    folder: &Path,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = inherited.filter(|(name, _)| keep(name)).collect();
    env.push(("CODEX_HOME".into(), folder.into()));
    env
}

/// Drops `OPENAI_*` and `CODEX_*` (keys, tokens, base URLs, a parent's `CODEX_HOME`), and Bedrock's bearer token,
/// so a Bedrock account runs on its own key.
fn keep(name: &OsString) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    !(name.starts_with("OPENAI_")
        || name.starts_with("CODEX_")
        || name == "AWS_BEARER_TOKEN_BEDROCK")
}

/// The engine's path: the dev/test override, else Gathr's own copy (0025). Never the person's PATH.
pub fn find(copy: Option<PathBuf>) -> Result<PathBuf, String> {
    let set = std::env::var_os(PATH_VAR).filter(|p| !p.is_empty());
    if let Some(path) = set.map(PathBuf::from) {
        return match path.is_file() {
            true => Ok(path),
            false => Err(format!("Codex's path {} isn't a file", path.display())),
        };
    }
    if let Some(copy) = copy {
        return Ok(copy);
    }
    Err(missing())
}

/// Set while Gathr checks its copy's feed (`gathrd`'s updates), which downloads the first copy.
pub static FETCHING: AtomicBool = AtomicBool::new(false);

/// Why there is no copy: one is downloading only while a check runs.
pub fn missing() -> String {
    match FETCHING.load(Ordering::Relaxed) {
        true => "Codex is downloading".into(),
        false => "Codex isn't installed".into(),
    }
}

/// The oldest Codex the switches and frames above were proven on.
const MIN_VERSION: [u32; 3] = [0, 166, 0];

/// Codex's version from `initialize`'s `userAgent` (`gathr/0.166.0 (…)`), and why Gathr can't run
/// it when it's too old or unreadable.
pub fn usable(user_agent: &str) -> Result<String, String> {
    let version = user_agent
        .split_once('/')
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .unwrap_or_default();
    let parts: Vec<u32> = version
        .split(['.', '-'])
        .take(3)
        .map_while(|p| p.parse().ok())
        .collect();
    match parts.len() == 3 {
        true if parts.as_slice() >= MIN_VERSION.as_slice() => Ok(version.to_string()),
        true => Err(format!(
            "Codex {version} is too old. Needs {}.{}.{} or later.",
            MIN_VERSION[0], MIN_VERSION[1], MIN_VERSION[2]
        )),
        false => Err(format!("Codex's version wasn't read from \"{user_agent}\"")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_config_gets_the_feature_and_keeps_the_rest() {
        let empty = with_features("");
        assert_eq!(
            empty,
            "suppress_unstable_features_warning = true\n\n[features]\nmcp_tool_list_changed = true\n\
             multi_agent = false\ngoals = false\n"
        );
        assert_eq!(with_features(&empty), empty);
        let had = "model = \"x\"\n\n[features]\nother = true\n\n[notice]\nhide = true\n";
        assert_eq!(
            with_features(had),
            "suppress_unstable_features_warning = true\nmodel = \"x\"\n\n[features]\n\
             mcp_tool_list_changed = true\nmulti_agent = false\ngoals = false\nother = true\n\n[notice]\nhide = true\n"
        );
        let commented = "[ features ] # local settings\nother = true\n";
        assert_eq!(
            with_features(commented),
            "suppress_unstable_features_warning = true\n[ features ] # local settings\n\
             mcp_tool_list_changed = true\nmulti_agent = false\ngoals = false\nother = true\n"
        );
        let off = "suppress_unstable_features_warning = false\n[features]\nmcp_tool_list_changed = false\n\
                   multi_agent = true\ngoals = true\n";
        assert_eq!(with_features(off), off);
    }

    #[test]
    fn version_comes_from_the_user_agent_and_old_ones_are_refused() {
        let agent = "gathr/0.166.0 (Windows 10.0.26300; x86_64) xterm-256color (gathr; 0.0.0)";
        assert_eq!(usable(agent), Ok("0.166.0".into()));
        assert_eq!(
            usable("gathr/0.170.0-alpha.2 (Mac OS 26.0.0; arm64)"),
            Ok("0.170.0-alpha.2".into())
        );
        assert!(usable("gathr/0.165.9 (x)").unwrap_err().contains("too old"));
        assert!(usable("nothing").unwrap_err().contains("wasn't read"));
    }

    #[test]
    fn gathrs_tools_are_approved_but_the_adding_ones_ask_as_the_approvals_say() {
        let args = args(Some("http://127.0.0.1:1/mcp")).join(" ");
        assert!(args.contains(r#"mcp_servers.gathr.default_tools_approval_mode="approve""#));
        for tool in ["add_tool", "add_skill"] {
            let own = format!(r#"mcp_servers.gathr.tools.{tool}.approval_mode="prompt""#);
            assert!(args.contains(&own), "{args}");
        }
    }

    #[test]
    fn credentials_and_another_folder_never_reach_the_engine() {
        let parent = [
            ("OPENAI_API_KEY", "k"),
            ("CODEX_HOME", "x"),
            ("Codex_Access_Token", "t"),
            ("AWS_BEARER_TOKEN_BEDROCK", "b"),
            ("PATH", "p"),
        ];
        let env = env(
            parent.iter().map(|(k, v)| (k.into(), v.into())),
            Path::new("acct"),
        );
        let names: Vec<_> = env
            .iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["PATH", "CODEX_HOME"]);
    }
}
