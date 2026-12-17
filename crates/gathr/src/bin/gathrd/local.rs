//! The local provider relay admits only the engine assigned to the pinned turn.
use crate::{api, tools::Caller};
use axum::http::StatusCode;
use axum::{
    Extension, Router,
    extract::{Path, Request, State},
    response::{IntoResponse, Response},
    routing::any,
};
use std::sync::Arc;

pub fn routes() -> Router<Arc<api::State>> {
    Router::new().route("/local/{agent}/v1/{*path}", any(relay))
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
    gathr::local::runtime_relay::forward(
        s.chats.local.clone(),
        &agent,
        &format!("/{path}"),
        request,
    )
    .await
}
