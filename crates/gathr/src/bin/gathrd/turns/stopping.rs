//! The person's Stop: a chat's queued turns end, its running turn is interrupted, and an engine that
//! hasn't ended that turn `stop_wait` later (10 s) is closed as shutdown closes one, so the agent's
//! next turn starts a new engine on the same conversation. The owner's pick, 2026-11-30: "Close the
//! engine". A turn that is only silent is never stopped (`check_stall`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gathr::claude::frames::TurnEnd;
use gathr::event::Event;
use gathr::ids::span_id;
use serde_json::json;

use super::{Queued, Task};

/// How long an engine has to end a turn after the person's Stop before it's closed.
pub const STOP_WAIT: Duration = Duration::from_secs(10);

impl Task {
    /// Stops the chat's queued turns, and its running one if it's this task's: their ids.
    pub(super) async fn stop(&mut self, chat: &str) -> Vec<String> {
        let (theirs, others): (VecDeque<Queued>, _) = std::mem::take(&mut self.queue)
            .into_iter()
            .partition(|q| q.ids.chat == chat);
        self.queue = others;
        let mut stopped = Vec::new();
        for queued in theirs {
            self.set_turn(&queued.ids, "stopped", None).await;
            stopped.push(queued.ids.turn);
        }
        stopped.extend(self.interrupt(chat).await);
        stopped
    }

    /// Interrupts the chat's turn if it's this task's running one: its id.
    pub(super) async fn interrupt(&mut self, chat: &str) -> Option<String> {
        let running = self
            .turn
            .as_mut()
            .filter(|t| !t.stopping && t.ids.chat == chat)?;
        running.stopping = true;
        running.stopped_at = Some(Instant::now());
        let ids = running.ids.clone();
        let end = gathr::ends::word("stopped", None);
        // Shown at once; the turn's row and end event follow when the engine says it ended.
        let update = json!({ "type": "turn", "turn": ids.turn, "status": "stopped",
            "agent": ids.agent, "end": end });
        self.publish_turn(&ids, update).await;
        let event = Event::point("gathr.turn.stop").trace(&ids.trace);
        self.record(event.chat(&ids.chat).ok());
        for request in self.driver.interrupt(&format!("stop-{}", span_id())) {
            if let Err(e) = self.write(&request, Some(&ids.turn)).await {
                let event = Event::point("gathr.turn.stop")
                    .trace(&ids.trace)
                    .chat(&ids.chat)
                    .error("engine_write")
                    .attr("why", e.to_string());
                self.record(event);
            }
        }
        Some(ids.turn)
    }

    /// The engine didn't end the stopped turn in time: it's ended at once, its output no longer
    /// read, so an end that comes as the wait runs out is never recorded a second time. The turn
    /// then ends `stopped` as any stopped turn does, and what is queued starts on a new engine.
    pub(super) async fn stop_unanswered(&mut self) {
        if self.turn.as_ref().is_none_or(|t| t.stopped_at.is_none()) {
            return;
        }
        let chat = self.assigned.as_ref().map(|a| a.chat.clone());
        let why = format!(
            "it didn't end its turn {} s after Stop",
            STOP_WAIT.as_secs()
        );
        // With its input closed it gets as long again to exit on its own before it's killed: it may be
        // renewing its login.
        self.shut_down(&why, self.times.stop_wait).await;
        self.engine_gone(chat.unwrap_or_default()).await;
        let end = TurnEnd {
            subtype: "stopped".into(),
            ..TurnEnd::default()
        };
        self.turn_ended(end).await;
    }
}
