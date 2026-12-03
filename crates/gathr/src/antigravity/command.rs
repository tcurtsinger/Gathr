//! How Gathr starts `agy acp`: its switches, its environment and where it's found.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Stands in for Gathr's copy in dev and tests: the replay engine, the real program, or a missing file for a
/// forced failure.
pub const PATH_VAR: &str = "GATHR_ANTIGRAVITY_PATH";

/// `acp` with every file of the account's in its own folder: `--gemini-dir` takes only an absolute path (agy 1.5.23,
/// run), so the folder is made absolute here.
pub fn args(folder: &Path) -> Vec<String> {
    let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    vec![
        "acp".into(),
        "--gemini-dir".into(),
        folder.display().to_string(),
    ]
}

/// The families that pick a Google login, a key, a project or another agy's settings: none reaches the engine.
const DROPPED: [&str; 5] = ["GEMINI_", "GOOGLE_", "AGY_", "ANTIGRAVITY_", "CLOUDSDK_"];

/// The parent's environment without any Google credential, key or setting, plus what keeps agy to the account's
/// own folder. Without `AGY_CLI_FORCE_FILE_TOKEN_STORAGE` agy reads the person's own Google sign-in from the
/// Windows Credential Manager and uses it (agy 1.5.23, run): the folder alone can't hide that store.
/// `CLOUDSDK_CONFIG` names an empty folder, so the person's gcloud login is never found either.
pub fn env(
    inherited: impl Iterator<Item = (OsString, OsString)>,
    folder: &Path,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = inherited.filter(|(name, _)| keep(name)).collect();
    let gcloud = folder.join("gcloud");
    let _ = std::fs::create_dir_all(&gcloud);
    for (name, value) in [
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", OsString::from("true")),
        ("AGY_CLI_DISABLE_AUTO_UPDATE", "true".into()),
        ("NO_BROWSER", "true".into()),
        ("CLOUDSDK_CONFIG", gcloud.into()),
    ] {
        env.push((name.into(), value));
    }
    env
}

fn keep(name: &OsString) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    !DROPPED.iter().any(|family| name.starts_with(family))
}

/// The engine's path: the dev/test override, else Gathr's own copy. Never the person's PATH.
pub fn find(copy: Option<PathBuf>) -> Result<PathBuf, String> {
    let set = std::env::var_os(PATH_VAR).filter(|p| !p.is_empty());
    if let Some(path) = set.map(PathBuf::from) {
        return match path.is_file() {
            true => Ok(path),
            false => Err(format!(
                "Antigravity's path {} isn't a file",
                path.display()
            )),
        };
    }
    copy.ok_or_else(missing)
}

/// Set while Gathr checks its copy's feed (`gathrd`'s updates), which downloads the first copy.
pub static FETCHING: AtomicBool = AtomicBool::new(false);

/// Why there is no copy: one is downloading only while a check runs.
pub fn missing() -> String {
    match FETCHING.load(Ordering::Relaxed) {
        true => "Antigravity is downloading".into(),
        false => "Antigravity isn't installed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The guard against the person's own Google sign-in: the forced four are there, every family that could pick a
    /// login, a key or a project is gone, whatever its case.
    #[test]
    fn the_engine_never_sees_a_google_login_and_keeps_to_its_folder() {
        let parent = [
            ("GEMINI_API_KEY", "k"),
            ("Google_Application_Credentials", "c"),
            ("GOOGLE_CLOUD_PROJECT", "p"),
            ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "false"),
            ("ANTIGRAVITY_HOME", "h"),
            ("CLOUDSDK_CONFIG", "mine"),
            ("PATH", "p"),
        ];
        let folder = std::env::temp_dir().join(format!("gathr-agy-env-{}", crate::ids::span_id()));
        let env = env(parent.iter().map(|(k, v)| (k.into(), v.into())), &folder);
        let shown: Vec<(String, String)> = env
            .iter()
            .map(|(k, v)| (k.to_string_lossy().into(), v.to_string_lossy().into()))
            .collect();
        let gcloud = folder.join("gcloud").display().to_string();
        let expected = [
            ("PATH", "p"),
            ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "true"),
            ("AGY_CLI_DISABLE_AUTO_UPDATE", "true"),
            ("NO_BROWSER", "true"),
            ("CLOUDSDK_CONFIG", gcloud.as_str()),
        ];
        let expected: Vec<(String, String)> = expected
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        assert_eq!(shown, expected);
        assert!(
            folder.join("gcloud").is_dir(),
            "its gcloud folder is made, empty"
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn its_folder_is_given_whole() {
        let args = args(Path::new("relative"));
        assert_eq!(args[..2], ["acp", "--gemini-dir"]);
        assert!(Path::new(&args[2]).is_absolute(), "{args:?}");
    }
}
