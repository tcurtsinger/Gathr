//! Turns Gathr starts for an agent (0010): a check, a last word, a carry-on, the person's answer to
//! a question, a scheduled run. Its ask is Gathr's message, or a scheduled run's words drawn as the
//! person's, and it queues behind what the agent
//! is doing, never steered into a turn under way. Every start passes the gate. Both are saved
//! already, with the change that called for them.

use gathr::event::Event;
use gathr::store::Start;
use serde_json::json;

use super::{Ids, Queued, Task};

impl Task {
    pub(super) async fn given(&mut self, start: Start) {
        let ids = Ids {
            chat: start.chat,
            turn: start.turn,
            trace: start.trace,
            agent: Some(start.agent),
            answers: start.answers,
            // A scheduled run too: nobody sent it just now, so a pause holds it. A wrap-up runs in the pause its
            // chat's time limit set.
            person: gathr::timer::is_wrap_up(&start.text),
        };
        self.queue_given(ids, start.text, start.message).await;
    }

    /// Queues a turn Gathr saved, with its message, as `given` does: for an agent, or none.
    pub(super) async fn queue_given(&mut self, ids: Ids, text: String, message: serde_json::Value) {
        let event = Event::point("gathr.chat.give")
            .trace(&ids.trace)
            .chat(&ids.chat);
        // The turn, as saved, goes out before its message.
        let saved = json!({ "type": "turn", "turn": ids.turn, "status": "queued",
            "agent": ids.agent, "answers": ids.answers });
        self.publish_turn(&ids, saved).await;
        self.publish(&ids.chat, json!({ "type": "message", "message": message }));
        self.record(
            event
                .ok()
                .attr("gathr.turn.id", ids.turn.clone())
                .attr("gen_ai.agent.id", ids.agent.clone())
                .attr("gathr.message.chars", text.chars().count()),
        );
        let queued = Queued {
            ids,
            text,
            held: None,
        };
        let _ = self.enqueue(&queued).await;
    }

    /// Why a turn may not start now (0010's gate), or `None`: its chat is archived or deleted
    /// (F11), or its agent left the chat. Pauses and usage holds keep it queued instead (`holds`).
    pub(super) async fn gate(&self, ids: &Ids) -> Option<String> {
        let (chat, agent) = (ids.chat.clone(), ids.agent.clone());
        let asked = self
            .chats
            .writer
            .call(move |conn| {
                if let Some(why) = why_not(conn, &chat)? {
                    return Ok(Some(why));
                }
                let left = match &agent {
                    Some(agent) => !gathr::team::has(conn, &chat, agent)?,
                    None => false,
                };
                Ok(left.then(|| "its agent left the chat".to_string()))
            })
            .await;
        unread(asked)
    }

    /// Drops a turn its gate refuses, wherever it's asked: it ends `stopped` with why, live.
    pub(super) async fn dropped(&self, ids: &Ids, why: &str) -> &'static str {
        self.set_turn(ids, "stopped", Some(why)).await;
        "dropped"
    }

    /// Saves the turn as waiting (`queued`, `waiting_sign_in`) in the same call that asks the gate,
    /// so archiving can't fall between them (F1): `None` once saved, else why it may not wait,
    /// and the turn isn't touched. A turn that ended meanwhile keeps its end.
    pub(super) async fn hold(&self, ids: &Ids, status: &'static str) -> Option<String> {
        let (chat, turn) = (ids.chat.clone(), ids.turn.clone());
        let asked = self
            .chats
            .writer
            .call(move |conn| {
                if let Some(why) = why_not(conn, &chat)? {
                    return Ok(Some(why));
                }
                let saved = gathr::store::set_turn(conn, &turn, status, None)?;
                Ok((!saved).then(|| "it ended meanwhile".to_string()))
            })
            .await;
        unread(asked)
    }
}

fn why_not(conn: &mut rusqlite::Connection, chat: &str) -> Result<Option<String>, gathr::Error> {
    match gathr::archive::archived(conn, chat) {
        Ok(Some(_)) => Ok(Some("its chat is archived".to_string())),
        Err(gathr::Error::Refused(_)) => Ok(Some("its chat was deleted".into())),
        Err(e) => Err(e),
        Ok(None) => Ok(None),
    }
}

fn unread(asked: Option<Result<Option<String>, gathr::Error>>) -> Option<String> {
    match asked {
        Some(Ok(read)) => read,
        Some(Err(e)) => Some(format!("its chat wasn't read: {e}")),
        None => Some("its chat wasn't read: the database didn't answer".into()),
    }
}
