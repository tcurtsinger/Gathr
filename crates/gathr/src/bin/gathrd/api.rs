//! The HTTP API and who may call it (docs/archive/decisions/0004-service-process.md).

use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Request, State as Extract};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use gathr::data::DataDir;
use gathr::event::Event;
use gathr::ids::{self, same};
use gathr::writer::Writer;
use gathr::{VERSION, db};
use serde_json::json;

use crate::tools::relay;

pub struct State {
    pub writer: Writer,
    pub token: String,
    pub port: u16,
    pub pid: u32,
    pub started_us: i64,
    pub data: DataDir,
    pub stop: tokio::sync::Notify,
    pub chats: Arc<crate::chats::Chats>,
    pub updates: Arc<crate::updates::Updates>,
    pub llama_updates: Arc<crate::updates::Updates>,
    pub codex_updates: Arc<crate::updates::Updates>,
    pub antigravity_updates: Arc<crate::updates::Updates>,
    pub app: Arc<crate::app_update::AppUpdates>,
    pub sign_ins: Arc<crate::sign_in::SignIns>,
    pub terminals: gathr::terminal::Terminals,
    pub remote: Arc<crate::remote::Remote>,
    pub models: crate::models::Models,
    /// Model downloads under way, each with its stop.
    pub downloads: crate::local_models::Downloads,
    /// Set once shutdown starts, before the server waits on its requests: a request waiting on
    /// an engine ends at once instead of holding the stop.
    pub stopping: tokio::sync::watch::Sender<bool>,
    /// The built UI's folder.
    pub ui: std::path::PathBuf,
    /// The cookie's value: a browser's stand-in for the token, new at each start.
    pub session: String,
    /// One-time codes not yet swapped for the cookie, with when each was made.
    pub once_codes: std::sync::Mutex<Vec<(String, Instant)>>,
}

impl State {
    pub async fn stopped(&self) {
        let _ = self.stopping.subscribe().wait_for(|stop| *stop).await;
    }
}

/// The request's trace id, for handlers: a failure's reference and its events share it.
#[derive(Clone)]
pub struct Trace(pub String);

/// A request from a paired computer, over its own stream (`remote`): its endpoint id.
#[derive(Clone)]
pub struct Paired(pub String);

pub fn router(state: Arc<State>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/shutdown", post(shutdown))
        .merge(crate::routes::routes())
        .merge(crate::likes::routes())
        .merge(crate::local::routes())
        .merge(crate::local_models::routes())
        .merge(crate::background::routes())
        .merge(crate::board::routes())
        .merge(crate::questions::routes())
        .merge(crate::files::routes())
        .merge(crate::documents::routes())
        .merge(crate::view::routes())
        .merge(crate::archive::routes())
        .merge(crate::settings::routes())
        .merge(crate::skills::routes())
        .merge(crate::memory::routes())
        .merge(crate::scheduled::routes())
        .merge(crate::timer::routes())
        .merge(crate::web_tools::routes())
        .merge(crate::pc_tools::routes())
        .merge(crate::tool_sign_in::routes())
        .merge(crate::pauses::routes())
        .merge(crate::projects::routes())
        .merge(crate::saves::routes())
        .merge(crate::deletes::routes())
        .merge(crate::search::routes())
        .merge(crate::accounts::routes())
        .merge(crate::agents::routes())
        .merge(crate::sign_in::routes())
        .merge(crate::models::routes())
        .merge(crate::startup::routes())
        .merge(crate::app_update::routes())
        .merge(crate::browser::routes())
        .merge(crate::terminals::routes())
        .merge(crate::computer::routes())
        .merge(crate::remote::routes())
        .nest_service("/mcp", crate::tools::service(state.clone()))
        // An AI app outside Gathr, through `gathr connect`: guarded as the rest of `/api` is.
        .nest_service(
            crate::tools::OUTSIDE_PATH,
            crate::tools::outside_service(state.clone()),
        )
        .route_service(relay::PATH, relay::service(state.clone()))
        .merge(crate::tools::hook_routes())
        .merge(crate::ui::routes())
        .fallback(crate::ui::page)
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

async fn health(Extract(s): Extract<Arc<State>>) -> Json<serde_json::Value> {
    let size = std::fs::metadata(s.data.db()).map(|m| m.len()).unwrap_or(0);
    Json(json!({
        "status": "ok",
        "version": s.app.running,
        "build": VERSION,
        "pid": s.pid,
        "port": s.port,
        "data_folder": s.data.path(),
        "database_bytes": size,
        "schema_version": db::SCHEMA_VERSION,
        "started": ids::utc(s.started_us),
    }))
}

async fn shutdown(Extract(s): Extract<Arc<State>>) -> impl IntoResponse {
    s.stop.notify_one();
    (StatusCode::ACCEPTED, Json(json!({ "stopping": true })))
}

/// Checks Host, Origin and the token on every request, and records every failed request
/// before answering, so its reference can be traced as soon as it's shown.
async fn guard(Extract(s): Extract<Arc<State>>, mut req: Request, next: Next) -> Response {
    let started = Instant::now();
    let trace = traceparent(req.headers()).unwrap_or_else(ids::trace_id);
    let (method, path) = (req.method().to_string(), req.uri().path().to_string());
    let paired = req.extensions().get::<Paired>().map(|p| p.0.clone());
    let admitted = match (admit(&s, &req), &paired) {
        (Ok(caller), Some(_)) => crate::paired::reaches(&s, req.method(), &path)
            .await
            .map(|()| caller),
        (admitted, _) => admitted,
    };
    req.extensions_mut().insert(Trace(trace.clone()));
    let mut response = match admitted {
        Err((status, why)) => failure(status, "Request failed", Some(why), &trace),
        Ok(caller) => {
            if let Some(caller) = caller {
                req.extensions_mut().insert(caller);
            }
            next.run(req).await
        }
    };
    let stream = method == "GET" && (path == "/mcp" || path.starts_with("/mcp/tools/"));
    if stream {
        response = crate::tools::until_stop(response, s.stopping.subscribe());
    }
    let status = response.status();
    // rmcp ends a tools session idle for 300 seconds, and an engine asking for that session's
    // stream again is told 404, as the protocol says for a session that ended: not a failure.
    // Recorded, these were most of the error log.
    let ended = stream && status == StatusCode::NOT_FOUND;
    if !ended && (status.is_client_error() || status.is_server_error()) {
        let mut event = Event::point("gathr.api.request")
            .trace(&trace)
            .error(&status.as_u16().to_string())
            .attr("http.request.method", method)
            .attr("url.path", path)
            .attr("http.response.status_code", status.as_u16());
        if let Some(computer) = paired {
            event = event.attr("gathr.remote.computer", computer);
        }
        event.duration_us = Some(started.elapsed().as_micros() as i64);
        if let Some(Said(error, why)) = response.extensions().get::<Said>().cloned() {
            event = event.attr("error", error).attr("reason", why);
        }
        s.writer.record_now(event).await;
    }
    if let Ok(value) = ids::reference(&trace).parse() {
        response.headers_mut().insert("x-gathr-ref", value);
    }
    response
}

/// Whether a request may go on: refused for a foreign Host or Origin (403), or no valid token or
/// cookie (401). The UI's own files need neither: they hold nothing secret. Gathr's tools and its
/// hook take only a running engine's own token, never the service's or the cookie: the engine
/// they admit is the caller they act for (0005, 0029). A paired computer's request is let in as the
/// cookie lets one in (`by_paired`).
fn admit(
    s: &State,
    req: &Request,
) -> Result<Option<crate::tools::Caller>, (StatusCode, &'static str)> {
    let (headers, uri, path) = (req.headers(), req.uri(), req.uri().path());
    let hook = [crate::tools::HOOK_PATH, crate::tools::PUSH_PATH].contains(&path);
    let tools = path == "/mcp" || path.starts_with("/mcp/") || hook || path.starts_with("/local/");
    if req.extensions().get::<Paired>().is_some() {
        if let Some(answer) = by_paired(req.method(), path, tools) {
            return answer;
        }
    } else if let Some(refused) = refusal(s.port, headers, path) {
        return Err(refused);
    }
    if !tools && !path.starts_with("/api/") && path != "/health" {
        return Ok(None);
    }
    if !tools {
        return signed_in(s.port, (&s.token, &s.session), headers, uri).map(|()| None);
    }
    match token(headers, uri) {
        None => Err((StatusCode::UNAUTHORIZED, "token missing")),
        Some(t) => match s.chats.passes.caller(t) {
            Some(caller) => Ok(Some(caller)),
            None => Err((StatusCode::UNAUTHORIZED, "not a running engine's token")),
        },
    }
}

/// A paired computer's request: the iroh handshake proved who calls, so no Host, Origin, token or cookie is asked;
/// what it reaches is `paired::reaches`, never pairing and unpairing, which stay this computer's. Gathr's tools still take only an
/// engine's token (none here: go on to it).
fn by_paired(
    method: &Method,
    path: &str,
    tools: bool,
) -> Option<Result<Option<crate::tools::Caller>, (StatusCode, &'static str)>> {
    let pairing =
        *method == Method::POST && ["/api/remote/code", "/api/remote/pair"].contains(&path);
    if pairing || (*method == Method::DELETE && path.starts_with("/api/remote/")) {
        return Some(Err((StatusCode::FORBIDDEN, "only this computer pairs")));
    }
    (!tools).then_some(Ok(None))
}

/// Whether a request carries the cookie of the service on `port` or its token: `(token, session)`.
pub fn signed_in(
    port: u16,
    (token_is, session): (&str, &str),
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<(), (StatusCode, &'static str)> {
    if cookie(headers, &crate::ui::cookie_name(port))
        .is_some_and(|c| same(c.as_bytes(), session.as_bytes()))
    {
        return Ok(());
    }
    match token(headers, uri) {
        None => Err((StatusCode::UNAUTHORIZED, "token missing")),
        Some(t) if !same(t.as_bytes(), token_is.as_bytes()) => {
            Err((StatusCode::UNAUTHORIZED, "token wrong"))
        }
        Some(_) => Ok(()),
    }
}

fn token<'a>(headers: &'a HeaderMap, uri: &'a Uri) -> Option<&'a str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .or_else(|| live_token(uri))
}

/// Why a request to `port` is refused before its token is looked at: a foreign Host or Origin. A sealed
/// page's own requests under `/view/` say `Origin: null`, and its key is their permission.
pub fn refusal(port: u16, headers: &HeaderMap, path: &str) -> Option<(StatusCode, &'static str)> {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}") {
        return Some((StatusCode::FORBIDDEN, "host not allowed"));
    }
    if let Some(origin) = headers
        .get(header::ORIGIN)
        .filter(|_| !path.starts_with("/view/"))
    {
        let own = [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
        ];
        let window = ["http://tauri.localhost", "tauri://localhost"];
        let origin = origin.to_str().unwrap_or("");
        if !own.iter().any(|o| o == origin) && !window.contains(&origin) {
            return Some((StatusCode::FORBIDDEN, "origin not allowed"));
        }
    }
    None
}

/// A cookie's value by name, from every `Cookie` header.
fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='))
}

/// A browser can't set headers on a WebSocket, so the live socket and the Browser tab's may carry
/// the token in their query.
fn live_token(uri: &Uri) -> Option<&str> {
    let path = uri.path();
    let terminals = path.starts_with("/api/chats/") && path.ends_with(crate::terminals::END);
    if path != "/api/live" && path != crate::browser::PATH && !terminals {
        return None;
    }
    uri.query()?
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="))
}

/// The trace id of a W3C `traceparent` header: `00-<32 hex>-<16 hex>-<2 hex>`.
fn traceparent(headers: &HeaderMap) -> Option<String> {
    let value = headers.get("traceparent")?.to_str().ok()?;
    let parts: Vec<&str> = value.split('-').collect();
    let hex =
        |s: &str, n: usize| s.len() == n && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    let valid = parts.len() == 4
        && hex(parts[0], 2)
        && hex(parts[1], 32)
        && hex(parts[2], 16)
        && hex(parts[3], 2);
    (valid && parts[1] != "0".repeat(32)).then(|| parts[1].to_string())
}

/// An error answer: "… failed", why, and the reference the person can trace.
pub fn failure(status: StatusCode, error: &str, why: Option<&str>, trace: &str) -> Response {
    let body = json!({ "error": error, "why": why, "ref": ids::reference(trace) });
    let mut response = (status, Json(body)).into_response();
    let said = Said(error.to_string(), why.map(String::from));
    response.extensions_mut().insert(said);
    response
}

/// What an error answer said, so the request's event records it and its reference finds why.
#[derive(Clone)]
struct Said(String, Option<String>);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paired_computer_needs_no_token_but_cannot_pair_or_unpair() {
        let answer = |method: Method, path: &str, tools: bool| by_paired(&method, path, tools);
        for path in [
            "/api/chats",
            "/api/live",
            "/api/remote",
            "/api/remote/shared",
            "/health",
            "/",
        ] {
            assert!(
                matches!(answer(Method::GET, path, false), Some(Ok(None))),
                "{path}"
            );
        }
        assert!(matches!(
            answer(Method::POST, "/api/chats/c1/remote", false),
            Some(Ok(None))
        ));
        assert!(
            answer(Method::POST, "/mcp", true).is_none(),
            "a tool still takes an engine's token"
        );
        for (method, path) in [
            (Method::POST, "/api/remote/code"),
            (Method::POST, "/api/remote/pair"),
            (Method::DELETE, "/api/remote/4f1c2a7e"),
        ] {
            let refused = answer(method, path, false);
            assert!(
                matches!(refused, Some(Err((StatusCode::FORBIDDEN, _)))),
                "{path}"
            );
        }
    }
}
