//! A chat's time limit (`gathr::timer`): the person's route that sets it, and the look on the scheduled look's tick.
//! A limit that is up pauses its chat, ends its running turns as an update does, each with its wrap-up saved first in
//! place of the carry-on, and queues the wrap-ups. Every change is sent live as `timer`, and the pause line as a
//! `message`.

use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::{Extension, Path, State as Extract};
use axum::routing::post;
use axum::{Json, Router};
use gathr::event::Event;
use gathr::timer::{self, Up};
use serde_json::{Value, json};

use crate::api::{State, Trace};
use crate::chats::Chats;
use crate::routes::{Answer, db, known};

pub fn routes() -> Router<Arc<State>> {
    Router::new().route("/api/chats/{chat}/timer", post(set))
}

/// `{"minutes": n}` sets the limit to end n minutes from now; `{"minutes": null}` clears it.
async fn set(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(chat): Path<String>,
    Json(body): Json<Value>,
) -> Answer {
    known(&s, &t, &chat).await?;
    let (id, trace) = (chat.clone(), t.0.clone());
    let Json(shown) = db(&s, &t, "Time limit failed", move |c| {
        timer::set(c, &id, body.get("minutes"), &trace)
    })
    .await?;
    s.chats
        .publish(json!({ "type": "timer", "chat": chat, "timer": shown }));
    Ok(Json(json!({ "timer": shown })))
}

/// Fires each limit that is up, then writes the pause line of each chat whose wrap-ups have all ended.
pub async fn look(chats: &Arc<Chats>) {
    let terminals = chats.terminals.agents_running();
    let trace = gathr::ids::trace_id();
    let found = chats.writer.call(move |c| {
        let ups = timer::fire(c, gathr::ids::now_us(), &terminals, &trace)?;
        Ok::<_, gathr::Error>((ups, timer::lines(c)?))
    });
    match found.await {
        Some(Ok((ups, lines))) => {
            for up in ups {
                tokio::spawn(fired(chats.clone(), up));
            }
            for (chat, line) in lines {
                chats.publish(json!({ "type": "message", "chat": chat, "message": line }));
            }
        }
        Some(Err(e)) => {
            let event = Event::point("gathr.timer.up")
                .trace(&gathr::ids::trace_id())
                .error("sqlite")
                .attr("why", e.to_string());
            chats.writer.record(event);
        }
        None => {}
    }
}

/// The pause is in force before anything is stopped, and the running turns are stopped before the wrap-ups queue: a
/// wrap-up queued first would be held as Stop now holds what is queued.
async fn fired(chats: Arc<Chats>, up: Up) {
    chats.publish(json!({ "type": "timer", "chat": up.chat, "timer": null }));
    if up.held {
        return;
    }
    chats.pauses_changed().await;
    let carried: HashSet<String> = up.ended.into_iter().collect();
    let carried = Some(Arc::new(carried));
    chats.stop_now("chat", &up.chat, timer::BY, carried).await;
    chats.start(up.starts);
    if let Some(line) = up.line {
        chats.publish(json!({ "type": "message", "chat": up.chat, "message": line }));
    }
}
