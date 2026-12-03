//! Google's Antigravity CLI (`agy`), driven over the Agent Client Protocol (`agy acp`) and signed in with a Gemini
//! API key that Gathr keeps sealed in the account's row: agy is given it at each start and keeps none itself.

pub mod acp;
pub mod client;
pub mod command;
pub mod copies;
pub mod models;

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
