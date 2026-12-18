//! Another agent's message to this one, `@Name` in its words (0081): it wakes the agent at most once.
//! Into the turn the agent runs in the chat, read as the person's message sent into a turn is;
//! else into its turn queued there that hasn't started; else one turn of its own, answering the
//! sender's, which a pause holds as it holds every turn Gathr queues. Never into a turn the team's
//! check opened, running or queued: its last words are its verdict.

use gathr::event::Event;
use gathr::store::Start;
use serde_json::json;

use super::{Ids, Task};
use gathr::words::Opened;

impl Task {
    pub(super) async fn take_message(
        &mut self,
        chat: String,
        ask: String,
        answers: String,
        copy_of: String,
    ) -> &'static str {
        let checks = self.checks(&chat).await;
        let running = self
            .turn
            .as_ref()
            .filter(|t| !t.stopping && t.ids.chat == chat)
            .filter(|t| !self.compactions.contains(&t.ids.turn) && !checks.contains(&t.ids.turn))
            // A local pause lets the turn under way finish, but never with more to do.
            .filter(|_| !self.local_paused());
        if let Some(ids) = running.map(|t| t.ids.clone()) {
            let Ok(mut message) = self.db_message(&ids, "gathr", "text", &ask).await else {
                return "failed";
            };
            self.mark_copy(&ids, &mut message, &copy_of).await;
            if self.write_user(&ask, Some(&ids.turn)).await.is_err() {
                return "failed";
            }
            let id = message["id"].as_str().unwrap_or_default().to_string();
            self.steered(id, ask, Opened::Teammate).await;
            self.publish(&ids.chat, json!({ "type": "message", "message": message }));
            return "in_turn";
        }
        let compactions = &self.compactions;
        let waiting = self.queue.iter_mut().find(|q| {
            q.ids.chat == chat
                && !compactions.contains(&q.ids.turn)
                && !checks.contains(&q.ids.turn)
        });
        if let Some(queued) = waiting {
            queued.text = format!("{}\n\n{ask}", queued.text);
            let ids = queued.ids.clone();
            let Ok(mut message) = self.db_message(&ids, "gathr", "text", &ask).await else {
                return "failed";
            };
            self.mark_copy(&ids, &mut message, &copy_of).await;
            self.publish(&ids.chat, json!({ "type": "message", "message": message }));
            return "joined";
        }
        let Some(agent) = self.agent.clone() else {
            return "failed";
        };
        let (c, text) = (chat.clone(), ask.clone());
        let saved = self
            .chats
            .writer
            .call(move |conn| {
                let on = Some(answers.as_str());
                Start::queue(conn, (&c, &agent), on, Opened::Teammate, text)
            })
            .await;
        let Some(Ok(mut start)) = saved else {
            return "failed";
        };
        let marking = Ids {
            chat: start.chat.clone(),
            turn: start.turn.clone(),
            trace: start.trace.clone(),
            agent: None,
            answers: None,
            person: false,
        };
        self.mark_copy(&marking, &mut start.message, &copy_of).await;
        let ids = Ids {
            chat: start.chat.clone(),
            turn: start.turn.clone(),
            trace: start.trace.clone(),
            agent: Some(start.agent.clone()),
            answers: start.answers.clone(),
            person: false,
        };
        // What holds it, by name: an update, or the pause of the app or the chat (G163).
        let pauses = self.chats.pauses();
        let pause = gathr::pauses::holding(&pauses, &ids.chat);
        let held = match (self.holder(&ids), pause.map(|p| p.scope.as_str())) {
            (Some("update"), _) => "held_update",
            (Some(_), Some("app")) => "held_app",
            (Some(_), _) => "held",
            (None, _) => "queued",
        };
        self.given(start).await;
        held
    }

    /// The turns running or queued in `chat` that the team's check opened: a message never goes into one, as its
    /// last words are its verdict. All of them when that can't be read.
    async fn checks(&self, chat: &str) -> Vec<String> {
        let running = self.turn.as_ref().map(|t| &t.ids);
        let turns: Vec<String> = running
            .into_iter()
            .chain(self.queue.iter().map(|q| &q.ids))
            .filter(|ids| ids.chat == chat)
            .map(|ids| ids.turn.clone())
            .collect();
        let ids = serde_json::to_string(&turns).unwrap_or_default();
        let read = self
            .chats
            .writer
            .call(move |conn| {
                let sql = "SELECT t.id FROM json_each(?1) j JOIN turns t ON t.id = j.value
                           WHERE t.opened_by IN ('check', 'last_word')";
                let mut stmt = conn.prepare_cached(sql)?;
                let rows = stmt.query_map([ids], |r| r.get(0))?;
                rows.collect::<rusqlite::Result<Vec<String>>>()
            })
            .await;
        match read {
            Some(Ok(checks)) => checks,
            _ => turns,
        }
    }

    /// Marks what the agent is told as a copy of the sender's message, saved and as sent live, so
    /// the chat shows the words once, and not as a terminal wake though it lands in that turn.
    /// Only how it's shown: a failure is recorded, never fails delivery.
    async fn mark_copy(&self, ids: &Ids, message: &mut serde_json::Value, copy_of: &str) {
        let (id, of) = (
            message["id"].as_str().unwrap_or_default().to_string(),
            copy_of.to_string(),
        );
        let marked = self
            .chats
            .writer
            .call(move |conn| {
                conn.execute("UPDATE messages SET copy_of = ?2 WHERE id = ?1", [&id, &of])
            })
            .await;
        let why = match marked {
            Some(Ok(_)) => {
                message["copy_of"] = json!(copy_of);
                if let Some(m) = message.as_object_mut() {
                    m.remove("terminal");
                }
                return;
            }
            Some(Err(e)) => e.to_string(),
            None => "the database didn't answer".to_string(),
        };
        self.record(
            Event::point("gathr.message.copy")
                .trace(&ids.trace)
                .chat(&ids.chat)
                .error("sqlite")
                .attr("why", why),
        );
    }
}
