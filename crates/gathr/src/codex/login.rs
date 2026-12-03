//! A Codex account's login state, read from its folder without starting Codex (0002, 0033).
//! Codex renews its own tokens and guards the file itself (`auth.lock`), so only presence is read.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::claude::login::Login;

/// `auth.json` as Codex keeps it with `cli_auth_credentials_store="file"`. Only whether each
/// credential is there is kept: the values are dropped as they're read.
#[derive(Deserialize)]
struct File {
    #[serde(rename = "OPENAI_API_KEY", default)]
    key: Present,
    tokens: Option<Tokens>,
    /// Amazon Bedrock's API key, from Codex's own `amazonBedrock` login.
    bedrock_api_key: Option<Bedrock>,
}

#[derive(Deserialize)]
struct Bedrock {
    #[serde(default)]
    api_key: Present,
    region: Option<String>,
}

#[derive(Deserialize)]
struct Tokens {
    #[serde(default)]
    refresh_token: Present,
}

#[derive(Default)]
struct Present(bool);

impl<'de> Deserialize<'de> for Present {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Option::<String>::deserialize(d)?;
        Ok(Present(value.is_some_and(|v| !v.is_empty())))
    }
}

/// The login file in an account's Codex folder (its `CODEX_HOME`).
pub fn credentials(folder: &Path) -> PathBuf {
    folder.join("auth.json")
}

/// The Region a Bedrock key was saved with: a new key for the account keeps it.
pub fn region(folder: &Path) -> Option<String> {
    let text = std::fs::read_to_string(credentials(folder)).ok()?;
    let file = serde_json::from_str::<File>(&text).ok()?;
    file.bedrock_api_key?.region
}

/// Signed in when the file holds a refresh token or a key, OpenAI's or Bedrock's; signed out when it's missing.
pub fn status(folder: &Path) -> Login {
    let text = match std::fs::read_to_string(credentials(folder)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Login::SignedOut,
        Err(_) => return Login::Unknown,
    };
    match serde_json::from_str::<File>(&text) {
        Ok(file)
            if file.key.0
                || file.tokens.as_ref().is_some_and(|t| t.refresh_token.0)
                || file.bedrock_api_key.as_ref().is_some_and(|b| b.api_key.0) =>
        {
            Login::SignedIn
        }
        Ok(_) => Login::SignedOut,
        Err(_) => Login::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(text: Option<&str>) -> Login {
        let dir = std::env::temp_dir().join(format!("gathr-codex-login-{}", crate::ids::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(text) = text {
            std::fs::write(credentials(&dir), text).unwrap();
        }
        let login = status(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        login
    }

    #[test]
    fn signed_in_needs_a_refresh_token_or_a_key() {
        assert_eq!(with(None), Login::SignedOut);
        let chatgpt = r#"{"OPENAI_API_KEY":null,"tokens":{"id_token":"a","access_token":"b","refresh_token":"c"}}"#;
        assert_eq!(with(Some(chatgpt)), Login::SignedIn);
        assert_eq!(with(Some(r#"{"OPENAI_API_KEY":"sk-x"}"#)), Login::SignedIn);
        assert_eq!(
            with(Some(r#"{"OPENAI_API_KEY":null,"tokens":null}"#)),
            Login::SignedOut
        );
        assert_eq!(with(Some("{\"OPENAI_API")), Login::Unknown);
    }

    #[test]
    fn a_bedrock_key_is_signed_in_and_an_empty_one_is_not() {
        let bedrock = |key: &str| {
            format!(
                r#"{{"auth_mode":"bedrockApiKey","OPENAI_API_KEY":null,"bedrock_api_key":{{"api_key":"{key}","region":"us-west-2"}}}}"#
            )
        };
        assert_eq!(with(Some(&bedrock("made-up"))), Login::SignedIn);
        assert_eq!(with(Some(&bedrock(""))), Login::SignedOut);
        let dir = std::env::temp_dir().join(format!("gathr-codex-login-{}", crate::ids::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(region(&dir), None);
        std::fs::write(credentials(&dir), bedrock("made-up")).unwrap();
        assert_eq!(region(&dir).as_deref(), Some("us-west-2"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
