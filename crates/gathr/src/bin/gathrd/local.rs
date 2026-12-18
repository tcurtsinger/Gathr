//! The local provider relay admits only the engine assigned to the pinned turn.
use crate::{api, tools::Caller};
use axum::http::StatusCode;
use axum::{
    Extension, Router,
    extract::{Path, Query, Request, State},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use std::sync::Arc;

pub fn routes() -> Router<Arc<api::State>> {
    Router::new()
        .merge(crate::local_model_runtime::routes())
        .route("/local/{agent}/v1/{*path}", any(relay))
        .route("/api/local/runtime", get(runtime))
        .route(
            "/api/local/runtime/install",
            get(installation).post(install),
        )
        .route("/api/local/hardware", get(hardware))
        .route("/api/local/runtime/unload", post(unload))
}

#[derive(serde::Deserialize)]
struct InstallQuery {
    preview: Option<String>,
}
async fn installation(
    State(s): State<Arc<api::State>>,
    Query(query): Query<InstallQuery>,
) -> Response {
    let view = s.llama_updates.view();
    if query.preview.is_none() || view["state"] == "checking" {
        return axum::Json(view).into_response();
    }
    let updates = s.llama_updates.clone();
    // A preview that failed is refused, never answered with the last one: that may no longer be what Download fetches.
    let why = match tokio::task::spawn_blocking(move || updates.prepare_runtime()).await {
        Ok(Ok(())) => return axum::Json(s.llama_updates.view()).into_response(),
        Ok(Err(why)) => why,
        Err(_) => "Runtime information could not be read".into(),
    };
    (
        StatusCode::BAD_GATEWAY,
        axum::Json(serde_json::json!({"why": why})),
    )
        .into_response()
}

#[derive(serde::Deserialize)]
struct Install {
    selection: String,
}
async fn install(
    State(s): State<Arc<api::State>>,
    axum::Json(body): axum::Json<Install>,
) -> Response {
    match s.llama_updates.approve_runtime(&body.selection) {
        Ok(()) => (StatusCode::ACCEPTED, axum::Json(s.llama_updates.view())).into_response(),
        Err(why) => (
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({"why":why})),
        )
            .into_response(),
    }
}

async fn unload(State(s): State<Arc<api::State>>) -> Response {
    match s.chats.local.unload_idle().await {
        Ok(()) => axum::Json(s.chats.local.snapshot()).into_response(),
        Err(gathr::Error::Refused(message)) => (
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({"error":message})),
        )
            .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn runtime(State(s): State<Arc<api::State>>) -> axum::Json<serde_json::Value> {
    axum::Json(s.chats.local.snapshot())
}
async fn hardware(State(s): State<Arc<api::State>>) -> Response {
    let data = s.data.clone();
    match tokio::task::spawn_blocking(move || gathr::local::runtime_hardware::detect_for(&data))
        .await
    {
        Ok(hardware) => axum::Json(hardware).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
/// The runtime's state to every window, with who waits for the model, whenever either changes.
pub async fn events(chats: Arc<crate::chats::Chats>) {
    let (mut events, mut waits) = (chats.local.events(), chats.local.wait_changes());
    loop {
        events.mark_unchanged();
        waits.mark_unchanged();
        chats.publish(chats.local.snapshot());
        let changed = tokio::select! {
            changed = events.changed() => changed,
            changed = waits.changed() => changed,
        };
        if changed.is_err() {
            break;
        }
    }
}

async fn relay(
    State(s): State<Arc<api::State>>,
    Extension(caller): Extension<Caller>,
    Path((agent, path)): Path<(String, String)>,
    request: Request,
) -> Response {
    if !matches!(
        (request.method().as_str(), path.as_str()),
        ("POST", "responses") | ("GET", "models")
    ) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if caller.agent.as_deref() != Some(agent.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(pin) = s.chats.local.wait_active(&agent).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if caller.on().is_none_or(|on| on.turn != pin.turn) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let turn = pin.turn.clone();
    let running = s
        .writer
        .call(move |c| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE id = ?1 AND status IN ('queued', 'running'))",
                [turn],
                |r| r.get::<_, bool>(0),
            )
        })
        .await;
    if !matches!(running, Some(Ok(true))) {
        return StatusCode::CONFLICT.into_response();
    }
    gathr::local::runtime_relay::forward(s.chats.local.clone(), pin, &format!("/{path}"), request)
        .await
}
