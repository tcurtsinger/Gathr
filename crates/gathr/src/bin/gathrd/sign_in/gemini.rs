//! An Antigravity account's Gemini API key: sealed into the account's row, nothing checked with Google. The first
//! turn finds out whether Google takes it; a refused one holds the turns until a new key comes here.

use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::http::StatusCode;
use gathr::accounts::{self, Account};
use gathr::antigravity;
use serde_json::json;

use super::{failed, record_as};
use crate::api::{State, Trace};
use crate::routes::Answer;

pub async fn key(s: Arc<State>, t: Trace, account: Account, key: String) -> Answer {
    let sign_in = s.sign_ins.get(&account.id);
    let _one = sign_in.starting.lock().await;
    let started = Instant::now();
    let id = account.id.clone();
    let sealed = tokio::task::spawn_blocking(move || antigravity::seal_key(&id, &key)).await;
    let done = match sealed {
        Ok(Ok(sealed)) => keep(&s, &account.id, Some(sealed)).await,
        Ok(Err(e)) => Err(e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    let why = done.err();
    record_as(&s, "sign_in", &account.id, &t.0, why.as_deref(), started).await;
    match why {
        None => {
            s.chats.forgive(&account.folder(&s.data));
            Ok(Json(json!({ "signed_in": true })))
        }
        Some(why) => Err(failed(StatusCode::INTERNAL_SERVER_ERROR, &why, &t.0)),
    }
}

/// Sign-out: the row forgets the key, and so does the Keychain on a Mac.
pub async fn log_out(s: &State, id: &str) -> Result<(), String> {
    keep(s, id, None).await?;
    let id = accounts::sealed_as(id);
    let _ = tokio::task::spawn_blocking(move || gathr::seal::forget(&id)).await;
    Ok(())
}

/// The account's key, unsealed for agy's `authenticate`. No error says it.
pub async fn unsealed(writer: &gathr::writer::Writer, id: &str) -> Result<String, String> {
    let account = id.to_string();
    let sealed = match writer.call(move |c| accounts::sealed(c, &account)).await {
        Some(Ok(Some(sealed))) => sealed,
        Some(Ok(None)) => return Err("the account has no API key".into()),
        Some(Err(e)) => return Err(e.to_string()),
        None => return Err("the database didn't answer".into()),
    };
    let id = id.to_string();
    let key = tokio::task::spawn_blocking(move || antigravity::key(&id, &sealed)).await;
    key.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

async fn keep(s: &State, id: &str, sealed: Option<Vec<u8>>) -> Result<(), String> {
    let id = id.to_string();
    let kept = s
        .writer
        .call(move |conn| accounts::set_sealed(conn, &id, sealed.as_deref()));
    match kept.await {
        Some(Ok(())) => Ok(()),
        Some(Err(e)) => Err(e.to_string()),
        None => Err("the database didn't answer".into()),
    }
}
