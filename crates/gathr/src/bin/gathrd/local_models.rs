//! Settings > Local models: the models on this computer, imported from a file where it lies.

use std::sync::Arc;

use axum::extract::{Extension, Path, State as Extract};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};
use gathr::local::models;
use serde::Deserialize;
use serde_json::json;

use crate::api::{State, Trace};
use crate::routes::{Answer, db, fail};

pub fn routes() -> Router<Arc<State>> {
    Router::new()
        .route("/api/local/models", get(list).post(import))
        .route("/api/local/models/{id}", delete(remove))
}

async fn list(Extract(s): Extract<Arc<State>>, Extension(t): Extension<Trace>) -> Answer {
    db(&s, &t, "Models failed", |c| {
        Ok(json!({ "models": models::list(c)? }))
    })
    .await
}

#[derive(Deserialize)]
struct Import {
    path: String,
}

/// Reads the file's header first, off the async threads: a split model's parts are found beside it.
async fn import(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Json(body): Json<Import>,
) -> Answer {
    let path = std::path::PathBuf::from(body.path.trim());
    let found = tokio::task::spawn_blocking(move || models::read(&path)).await;
    let found = match found {
        Ok(Ok(found)) => found,
        Ok(Err(e)) => {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "Import failed",
                &e.to_string(),
                &t.0,
            ));
        }
        Err(e) => {
            return Err(fail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Import failed",
                &e.to_string(),
                &t.0,
            ));
        }
    };
    let answer = db(&s, &t, "Import failed", move |c| {
        Ok(json!(models::import(c, found)?))
    })
    .await;
    s.chats.publish(json!({ "type": "local_models" }));
    answer
}

/// An agent's model is never taken from under it (409); an imported model's files stay.
async fn remove(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(id): Path<String>,
) -> Answer {
    let answer = db(&s, &t, "Remove failed", move |c| {
        let used: Option<String> = rusqlite::OptionalExtension::optional(c.query_row(
            "SELECT name FROM agents WHERE model = ?1 AND removed_ts IS NULL",
            [&id],
            |r| r.get(0),
        ))?;
        if let Some(agent) = used {
            return Err(gathr::Error::Refused(format!("{agent} uses it")));
        }
        Ok(json!({ "removed": models::remove(c, &id)? }))
    })
    .await;
    s.chats.publish(json!({ "type": "local_models" }));
    answer
}
