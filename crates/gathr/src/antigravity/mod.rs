//! Google's Antigravity CLI (`agy`), driven over the Agent Client Protocol (`agy acp`). An account signs in with
//! Google, which agy does itself and keeps in the account's folder, or with a Gemini API key that Gathr keeps sealed
//! in the account's row: agy is given it at each start and keeps none itself.

pub mod acp;
pub mod client;
pub mod command;
pub mod copies;
pub mod models;

use std::path::Path;

use serde_json::{Value, json};

use crate::{Error, accounts, seal};

/// What the account's row keeps for `key`. Blocking: sealing may run PowerShell.
pub fn seal_key(id: &str, key: &str) -> Result<Vec<u8>, Error> {
    seal::seal(&accounts::sealed_as(id), &json!({ "key": key }).to_string())
}

/// The key back from the account's row. Blocking, as [`seal_key`].
pub fn key(id: &str, sealed: &[u8]) -> Result<String, Error> {
    let text = seal::unseal(&accounts::sealed_as(id), sealed)?;
    let kept: Value = serde_json::from_str(&text).unwrap_or_default();
    match kept["key"].as_str() {
        Some(key) => Ok(key.to_string()),
        None => Err(Error::Other("The account's key wasn't readable".into())),
    }
}

/// Whether agy keeps a Google sign-in in the account's folder: its note of how the folder last signed in, the one
/// file of agy's Gathr reads. agy 1.5.23 wrote `{"methodId":"gemini-api-key"}` there after a key (run); that a Google
/// sign-in writes `oauth-personal` is not yet seen on a real sign-in.
pub fn signed_in(folder: &Path) -> bool {
    let note = folder.join("antigravity-cli/cache/acp-auth-state.json");
    let note: Value = std::fs::read(note)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    note["methodId"] == "oauth-personal"
}
