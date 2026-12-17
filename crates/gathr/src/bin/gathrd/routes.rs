//! The chat and engine routes, and the live WebSocket (docs/archive/first-slice.md).

use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Extension, Path, Query, State as Extract};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use gathr::claude::command;
use gathr::event::Event;
use gathr::store;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::api::{State, Trace, failure};
use crate::chats::Cmd;

pub fn routes() -> Router<Arc<State>> {
    Router::new()
        .route("/api/chats", get(list).post(crate::team::create))
        .route("/api/chats/{chat}", get(history).patch(crate::team::change))
        .route("/api/chats/{chat}/messages", post(send))
        .route("/api/chats/{chat}/stop", post(stop))
        .route("/api/chats/{chat}/agents/{agent}/compact", post(compact))
        .route("/api/chats/{chat}/approvals/{request}", post(approve))
        .route("/api/chats/{chat}/turns", get(turns))
        .route("/api/trace/{reference}", get(trace))
        .route("/api/friction", get(friction))
        .route("/api/ui/events", post(ui_event))
        .route("/api/engines/claude", get(engine))
        .route("/api/engines/claude/update", post(update_engine))
        .route("/api/engines/codex", get(codex_engine))
        .route("/api/engines/codex/update", post(update_codex_engine))
        .route("/api/engines/antigravity", get(antigravity_engine))
        .route(
            "/api/engines/antigravity/update",
            post(update_antigravity_engine),
        )
        .route("/api/live", get(live))
}

pub type Answer = Result<Json<Value>, Fail>;

/// A failed answer, kept small; it becomes the API's error JSON with its reference.
pub struct Fail(StatusCode, &'static str, String, String);

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        failure(self.0, self.1, Some(&self.2), &self.3)
    }
}

impl Fail {
    /// Why it failed, as the error JSON's `why` says it.
    pub fn why(&self) -> &str {
        &self.2
    }
}

pub fn fail(status: StatusCode, error: &'static str, why: &str, trace: &str) -> Fail {
    Fail(status, error, why.to_string(), trace.to_string())
}

#[derive(Deserialize)]
struct Listed {
    #[serde(default)]
    archived: bool,
}

async fn list(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    paired: Option<Extension<crate::api::Paired>>,
    Query(q): Query<Listed>,
) -> Answer {
    let listed = db(&s, &t, "Chats failed", move |conn| {
        store::chats(conn, q.archived)
    });
    let Json(mut chats) = listed.await?;
    // A paired computer is told only the chats it may open.
    if paired.is_some() {
        let reachable = crate::paired::reachable(&s).await;
        if let Some(list) = chats.as_array_mut() {
            list.retain(|c| c["id"].as_str().is_some_and(|id| reachable.contains(id)));
        }
    }
    s.chats.states.on_list(&mut chats);
    Ok(Json(chats))
}

async fn history(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(chat): Path<String>,
) -> Answer {
    known(&s, &t, &chat).await?;
    let (approvals, streaming) = s.chats.open(&chat).await;
    let (id, pauses, data) = (chat.clone(), s.chats.pauses(), s.data.path().to_path_buf());
    let Json(mut history) = db(&s, &t, "Chat failed", move |conn| {
        let mut history = store::history(conn, &id)?;
        gathr::pauses::with_run(conn, &pauses, &id, &mut history)?;
        crate::team::with_folders(conn, &data, &id, &mut history)?;
        gathr::context::on_members(conn, &id, &mut history)?;
        gathr::reactions::on_history(conn, &id, &mut history)?;
        history["background"] = json!(gathr::background::in_chat(conn, &id)?);
        history["stays"] = json!(gathr::assistant::stays(conn, &id)?);
        Ok(history)
    })
    .await?;
    history["approvals"] = json!(approvals);
    history["streaming"] = json!(still_streaming(&history, streaming));
    Ok(Json(history))
}

/// The replies still streaming whose text isn't in `history` yet: a block saved between the two
/// reads shows once, as its message.
fn still_streaming(history: &Value, streaming: Vec<Value>) -> Vec<Value> {
    let messages = history["messages"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let replies = |turn: &Value| {
        let of_turn = |m: &&Value| m["turn"] == *turn && m["role"] == "assistant";
        messages.iter().filter(of_turn).count()
    };
    let unsaved = streaming
        .into_iter()
        .filter(|s| s["saved"].as_i64() == Some(replies(&s["turn"]) as i64));
    unsaved
        .map(|mut s| {
            s.as_object_mut().map(|o| o.remove("saved"));
            s
        })
        .collect()
}

#[derive(Deserialize)]
pub struct NewMessage {
    text: String,
    agent: Option<String>,
    #[serde(default)]
    picks: Vec<gathr::picks::Pick>,
    /// The chat's files it carries, by their saved names (`POST /api/chats/{chat}/files`).
    #[serde(default)]
    files: Vec<String>,
    /// The AI app outside Gathr that sent it (`tools::outside`): never from the request's own JSON.
    #[serde(skip)]
    pub app: Option<String>,
}

pub async fn send(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(chat): Path<String>,
    Json(body): Json<NewMessage>,
) -> Answer {
    known(&s, &t, &chat).await?;
    if body.text.trim().is_empty() && body.files.is_empty() {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "Send failed",
            "the message is empty",
            &t.0,
        ));
    }
    if let Some(agent) = &body.agent {
        crate::agents::find(&s, &t, agent, "Send failed").await?;
    }
    let given = !body.picks.is_empty();
    let (chosen, picks) = picked(&s, &t, &chat, &body.text, body.picks).await?;
    // With no pick, the window sends who a message that names nobody goes to: a typed name goes first.
    let sent_to = match given {
        false => chosen.first().cloned().or(body.agent),
        true => body.agent,
    };
    let id = chat.clone();
    let _ = db(&s, &t, "Send failed", move |conn| {
        gathr::archive::refuse_archived(conn, &id).map(|()| Value::Null)
    })
    .await?;
    let lines = crate::files::lines(&s, &t, &chat, &body.files, "Send failed").await?;
    let text = gathr::files::with_lines(&body.text, &lines);
    let (agent, others) = addressee(&s, &t, &chat, sent_to, chosen).await?;
    let (reply, answer) = oneshot::channel();
    let task = s.chats.task(&chat, agent.as_deref());
    let command = Cmd::Send {
        chat: chat.clone(),
        text,
        agent: agent.clone(),
        agents: 1 + others.len(),
        picks,
        app: body.app,
        trace: t.0.clone(),
        reply,
    };
    let _ = task.send(command);
    match answer.await {
        Ok(Ok(mut sent)) => {
            let message = sent["message"].as_str().unwrap_or_default().to_string();
            let to = agent.iter().chain(&others).cloned().collect();
            crate::naming::after_send(&s, &chat, &message, to, &t.0);
            let mut first =
                json!({ "agent": agent, "turn": sent["turn"], "status": sent["status"] });
            if sent["steered"] == true {
                first["steered"] = json!(true);
            }
            let mut turns = vec![first];
            if !others.is_empty() {
                let lines = crate::copies::lines(&s, &message, others).await;
                let lines = lines.map_err(|why| {
                    fail(StatusCode::INTERNAL_SERVER_ERROR, "Send failed", &why, &t.0)
                })?;
                let of = (message.as_str(), gathr::words::Opened::Picked);
                turns.extend(crate::copies::give(&s, &t, &chat, of, lines).await);
            }
            sent["turns"] = json!(turns);
            Ok(Json(sent))
        }
        Ok(Err(failed)) => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Send failed",
            &failed.why,
            &failed.trace,
        )),
        Err(_) => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Send failed",
            "the chat's task ended",
            &t.0,
        )),
    }
}

/// The names picked in `text`, with each `@Name` typed there that the chat's `@` list offers (its team,
/// and in a chat with no project every other agent) counted as picked: their agents in the order they
/// stand, and the picks as kept, each fitting the text and a known agent's. Each gets the message (0028).
async fn picked(
    s: &State,
    t: &Trace,
    chat: &str,
    text: &str,
    picks: Vec<gathr::picks::Pick>,
) -> Result<(Vec<String>, Option<String>), Fail> {
    let refuse = |why: &str| fail(StatusCode::BAD_REQUEST, "Send failed", why, &t.0);
    let (id, words) = (chat.to_string(), text.to_string());
    let known = s.writer.call(move |conn| {
        for p in &picks {
            if gathr::agents::get(conn, &p.agent)?.is_none() {
                return Ok(None);
            }
        }
        let mut offered = gathr::team::members(conn, &id)?;
        offered.extend(gathr::handoffs::outsiders(conn, &id)?);
        Ok::<_, gathr::Error>(Some(gathr::picks::typed(&words, picks, &offered)))
    });
    match known.await {
        Some(Ok(Some(picks))) => {
            let agents = picks.iter().map(|p| p.agent.clone()).collect();
            Ok((agents, gathr::picks::kept(text, picks).map_err(refuse)?))
        }
        Some(Ok(None)) => Err(refuse("Unknown agent picked")),
        Some(Err(e)) => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Send failed",
            &e.to_string(),
            &t.0,
        )),
        None => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Send failed",
            "the database didn't answer",
            &t.0,
        )),
    }
}

/// Compact (compaction plan, K4): the agent's conversation in the chat, after what it's doing.
async fn compact(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path((chat, agent)): Path<(String, String)>,
) -> Answer {
    known(&s, &t, &chat).await?;
    crate::agents::find(&s, &t, &agent, "Compact failed").await?;
    let id = chat.clone();
    let _ = db(&s, &t, "Compact failed", move |conn| {
        gathr::archive::refuse_archived(conn, &id).map(|()| Value::Null)
    })
    .await?;
    let (reply, answer) = oneshot::channel();
    let task = s.chats.task(&chat, Some(&agent));
    let trace = t.0.clone();
    let _ = task.send(Cmd::Compact { chat, trace, reply });
    match answer.await {
        Ok(Ok(compacting)) => Ok(Json(compacting)),
        Ok(Err(failed)) => Err(fail(
            StatusCode::CONFLICT,
            "Compact failed",
            &failed.why,
            &failed.trace,
        )),
        Err(_) => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Compact failed",
            "the agent's task ended",
            &t.0,
        )),
    }
}

/// With an agent, the Browser tab's Stop on a page that agent has: its turns in the chat stop, and the
/// browser tells it the person took back control.
#[derive(Deserialize)]
struct Stopping {
    agent: Option<String>,
}

async fn stop(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(chat): Path<String>,
    body: Option<Json<Stopping>>,
) -> Answer {
    known(&s, &t, &chat).await?;
    let agent = body.and_then(|b| b.0.agent);
    if let Some(agent) = &agent {
        s.chats.browser.took_back(agent, &chat);
    }
    let stopped = s.chats.stop(&chat, agent.as_deref()).await;
    Ok(Json(json!({ "stopped": stopped })))
}

#[derive(Deserialize)]
struct Approval {
    allow: bool,
}

async fn approve(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path((chat, request)): Path<(String, String)>,
    Json(body): Json<Approval>,
) -> Answer {
    match s.chats.approve(&chat, &request, body.allow).await {
        true => Ok(Json(json!({ "answered": true }))),
        false => Err(fail(
            StatusCode::NOT_FOUND,
            "Answer failed",
            "no such question is open",
            &t.0,
        )),
    }
}

/// The chat's turns with their events, for Diagnostics.
async fn turns(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(chat): Path<String>,
) -> Answer {
    known(&s, &t, &chat).await?;
    db(&s, &t, "Diagnostics failed", move |conn| {
        gathr::timeline::turns(conn, &chat)
    })
    .await
}

/// The friction agents reported (0048), newest first, for Settings > Diagnostics.
async fn friction(Extract(s): Extract<Arc<State>>, Extension(t): Extension<Trace>) -> Answer {
    db(&s, &t, "Friction failed", |conn| {
        Ok(json!({ "friction": gathr::friction::list(conn, 0, 200)? }))
    })
    .await
}

/// What `gathr diag trace` shows, for a reference with no turn behind it (a sign-in, a request).
async fn trace(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(reference): Path<String>,
) -> Answer {
    db(&s, &t, "Diagnostics failed", move |conn| {
        gathr::diag::trace(conn, &reference, None)
    })
    .await
}

#[derive(Deserialize)]
struct UiEvent {
    name: String,
    duration_ms: Option<f64>,
    error: Option<String>,
    #[serde(default)]
    attrs: serde_json::Map<String, Value>,
}

/// The window's own errors and timings, into the event record beside the service's (0019).
async fn ui_event(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Json(body): Json<UiEvent>,
) -> Answer {
    if !body.name.starts_with("gathr.ui.") {
        let why = "a window event's name starts with gathr.ui.";
        return Err(fail(StatusCode::BAD_REQUEST, "Report failed", why, &t.0));
    }
    let mut event = Event::point(&body.name).trace(&t.0);
    event = match &body.error {
        Some(error) => event.error(error),
        None => event.ok(),
    };
    event.duration_us = body.duration_ms.map(|ms| (ms * 1000.0).round() as i64);
    event.attrs = body.attrs;
    s.writer.record_now(event).await;
    Ok(Json(json!({ "recorded": true })))
}

/// Claude Code itself, once for every account: where it was found, and Gathr's copy (0025).
async fn engine(Extract(s): Extract<Arc<State>>) -> Json<Value> {
    let found = command::find(s.chats.copy());
    Json(json!({
        "found": found.as_ref().ok().map(|p| p.display().to_string()),
        "why_not_found": found.err(),
        "copy": s.updates.view(),
    }))
}

/// Checks the release feed now (0025); `GET /api/engines/claude` shows how it went.
async fn codex_engine(Extract(s): Extract<Arc<State>>) -> Json<Value> {
    let found = gathr::codex::command::find(gathr::codex::copies::storage(&s.data).program());
    Json(
        json!({"found":found.as_ref().ok().map(|p| p.display().to_string()), "why_not_found":found.err(), "copy":s.codex_updates.view()}),
    )
}

async fn update_codex_engine(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
) -> Answer {
    if !s.codex_updates.check_now() {
        return Err(fail(
            StatusCode::CONFLICT,
            "Update failed",
            "this dev build has no release feed: set GATHR_CODEX_RELEASES",
            &t.0,
        ));
    }
    Ok(Json(json!({"checking":true})))
}

async fn antigravity_engine(Extract(s): Extract<Arc<State>>) -> Json<Value> {
    let copy = gathr::antigravity::copies::storage(&s.data).program();
    let found = gathr::antigravity::command::find(copy);
    let found_at = found.as_ref().ok().map(|p| p.display().to_string());
    let copy = s.antigravity_updates.view();
    Json(json!({"found":found_at, "why_not_found":found.err(), "copy":copy}))
}

async fn update_antigravity_engine(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
) -> Answer {
    if !s.antigravity_updates.check_now() {
        let why = "this dev build has no release feed: set GATHR_ANTIGRAVITY_RELEASES";
        return Err(fail(StatusCode::CONFLICT, "Update failed", why, &t.0));
    }
    Ok(Json(json!({ "checking": true })))
}

async fn update_engine(Extract(s): Extract<Arc<State>>, Extension(t): Extension<Trace>) -> Answer {
    if !s.updates.check_now() {
        let why = "this dev build has no release feed: set GATHR_CLAUDE_RELEASES";
        return Err(fail(StatusCode::CONFLICT, "Update failed", why, &t.0));
    }
    Ok(Json(json!({ "checking": true })))
}

/// Everything live, as JSON messages: deltas, messages, tools, turns and approvals.
async fn live(
    Extract(s): Extract<Arc<State>>,
    paired: Option<Extension<crate::api::Paired>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let events = s.chats.live.subscribe();
    let paired = match paired {
        Some(_) => Some((s.clone(), crate::paired::reachable(&s).await)),
        None => None,
    };
    upgrade.on_upgrade(move |socket| forward(socket, events, paired))
}

/// The live events to a window; to a paired computer's, only those `paired::told` lets through.
async fn forward(
    mut socket: WebSocket,
    mut events: tokio::sync::broadcast::Receiver<Value>,
    mut paired: Option<(Arc<State>, std::collections::HashSet<String>)>,
) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        let next = tokio::select! {
            next = events.recv() => next,
            // Reading is what answers the window's Close (and its pings); it sends nothing else.
            frame = socket.recv() => match frame {
                // The reply to a Close is only queued; the next read sends it and ends the socket.
                Some(Ok(Message::Close(_))) => {
                    let _ = socket.recv().await;
                    return;
                }
                Some(Err(_)) | None => return,
                Some(Ok(_)) => continue,
            },
        };
        let event = match next {
            Ok(event) => event,
            // A client that fell behind is told, and reloads the chat it shows.
            Err(RecvError::Lagged(missed)) => json!({ "type": "lagged", "missed": missed }),
            Err(RecvError::Closed) => return,
        };
        if let Some((s, reachable)) = paired.as_mut()
            && !crate::paired::told(s, &event, reachable).await
        {
            continue;
        }
        if socket
            .send(Message::Text(event.to_string().into()))
            .await
            .is_err()
        {
            return;
        }
    }
}

/// Who the message goes to among the chat's agents (0028), and every other agent picked in it,
/// adding those picked from outside a chat with no project (F8b).
async fn addressee(
    s: &State,
    t: &Trace,
    chat: &str,
    sent_to: Option<String>,
    picked: Vec<String>,
) -> Result<(Option<String>, Vec<String>), Fail> {
    let id = chat.to_string();
    let routed = s
        .writer
        .call(move |conn| gathr::team::route(conn, &id, sent_to.as_deref(), &picked))
        .await;
    let routed = match routed {
        Some(Ok(routed)) => routed,
        Some(Err(e)) => {
            return Err(fail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Send failed",
                &e.to_string(),
                &t.0,
            ));
        }
        None => {
            let why = "the database didn't answer";
            return Err(fail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Send failed",
                why,
                &t.0,
            ));
        }
    };
    let routed = routed.map_err(|why| fail(StatusCode::BAD_REQUEST, "Send failed", why, &t.0))?;
    if let Some(members) = routed.joined {
        crate::team::changed(s, t, chat, members);
    }
    crate::team::stayed(&s.chats, chat, routed.stays);
    Ok((routed.agent, routed.others))
}

pub async fn known(s: &State, t: &Trace, chat: &str) -> Result<(), Fail> {
    let id = chat.to_string();
    match s
        .writer
        .call(move |conn| store::chat_exists(conn, &id))
        .await
    {
        Some(Ok(true)) => Ok(()),
        Some(Ok(false)) => Err(fail(
            StatusCode::NOT_FOUND,
            "Chat failed",
            "no such chat",
            &t.0,
        )),
        _ => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Chat failed",
            "the database didn't answer",
            &t.0,
        )),
    }
}

/// Runs `work` on the database: its answer, a rule's refusal (409), or a failure.
pub async fn db(
    s: &State,
    t: &Trace,
    error: &'static str,
    work: impl FnOnce(&mut rusqlite::Connection) -> Result<Value, gathr::Error> + Send + 'static,
) -> Answer {
    match s.writer.call(work).await {
        Some(Ok(value)) => Ok(Json(value)),
        Some(Err(gathr::Error::Refused(why))) => Err(fail(StatusCode::CONFLICT, error, &why, &t.0)),
        Some(Err(e)) => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            error,
            &e.to_string(),
            &t.0,
        )),
        None => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            error,
            "the database didn't answer",
            &t.0,
        )),
    }
}
