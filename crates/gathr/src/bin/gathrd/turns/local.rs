//! A turn on a local model: a local pause holds it, the person's own message included, and it runs
//! with the model pinned loaded until it ends.

use gathr::local::runtime_pool::ModelRequest;
use gathr::pauses;

use super::{Assignment, Ids, Task};

/// Turns waiting on a local model try again whenever the runtime moves: a load ended, a pin was
/// let go, or a place in its queue was given up.
pub async fn wake_on_local(chats: std::sync::Arc<crate::chats::Chats>) {
    let mut changes = chats.local.changes();
    while changes.changed().await.is_ok() {
        chats.retry_waiting();
    }
}

/// Where a turn's model stands as it starts.
pub(super) enum Pinned {
    Ready,
    /// Queued behind another model or loading: the turn waits in the queue.
    Waiting,
    Paused,
}

impl Task {
    /// Whether a local pause holds this agent's turns now.
    pub(super) fn local_paused(&self) -> bool {
        self.local && pauses::local_holding(&self.chats.pauses()).is_some()
    }

    /// Asks for the turn's model without waiting: the runtime resolves and loads it apart from
    /// this task, so Stop still reaches a turn waiting on it, and a change wakes the turns waiting.
    pub(super) async fn pin_model(
        &mut self,
        assigned: &Assignment,
        ids: &Ids,
    ) -> Result<Pinned, String> {
        let Some(agent) = ids.agent.clone() else {
            return Err("a local model runs only for an agent".into());
        };
        let wanted = assigned.model.clone();
        let read = self.chats.writer.call(move |c| {
            let model = match wanted {
                Some(id) => gathr::local::models::get(c, &id),
                None => Ok(gathr::local::models::list(c)?
                    .into_iter()
                    .find(|m| m.state == "ready")),
            }?;
            let args = model
                .as_ref()
                .map(|m| gathr::local::options::get(c, &m.id))
                .transpose()?;
            Ok::<_, gathr::Error>(model.map(|m| (m, args.unwrap_or_default())))
        });
        let (model, extra_args) = match read.await {
            Some(Ok(Some((model, args)))) if model.state == "ready" => (model, args),
            Some(Ok(_)) => return Err("the agent's local model isn't on this computer".into()),
            Some(Err(e)) => return Err(e.to_string()),
            None => return Err("the database didn't answer".into()),
        };
        if gathr::local::runtime_copies::FETCHING.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(Pinned::Waiting);
        }
        let request = ModelRequest {
            data: self.chats.data.clone(),
            files: model.paths(),
            bytes: model.bytes,
            metadata: model.metadata,
            profile: serde_json::json!({"extra_args":extra_args}),
            model_id: model.id,
        };
        match (self.chats.local).try_pin_model(agent, ids.turn.clone(), request) {
            Ok(Some(pin)) => {
                self.pin = Some(pin);
                Ok(Pinned::Ready)
            }
            Ok(None) => Ok(Pinned::Waiting),
            Err(_) if self.local_paused() => Ok(Pinned::Paused),
            Err(e) => Err(e.to_string()),
        }
    }

    /// A local turn that ends before it ran gives its place in the runtime's queue up, and one
    /// stopped while it ran its model.
    pub(super) fn release_model(&self, ids: &Ids, status: &str) {
        if let (true, Some(agent)) = (self.local, &ids.agent)
            && matches!(status, "stopped" | "failed" | "dropped")
        {
            self.chats.local.cancel(agent, &ids.turn);
        }
    }

    /// A turn the engine began itself (a background command ended) runs on a local model only
    /// pinned, like any other: under a local pause it's stopped at once and carries on at Resume.
    pub(super) async fn admit_engine_turn(&mut self) {
        let (Some(ids), Some(assigned)) = (
            self.turn
                .as_ref()
                .filter(|_| self.local)
                .map(|t| t.ids.clone()),
            self.assigned.clone(),
        ) else {
            return;
        };
        let pinned = match self.local_paused() {
            true => Ok(Pinned::Paused),
            false => self.pin_model(&assigned, &ids).await,
        };
        // It can't wait in the queue as it runs: it ends, and its carry-on waits there.
        let by = match pinned {
            Ok(Pinned::Ready) => {
                if let Some(turn) = self.turn.as_mut() {
                    turn._pin = self.pin.take();
                }
                return;
            }
            Ok(Pinned::Paused) => "Pausing local models",
            Ok(Pinned::Waiting) => "Waiting for the local model",
            Err(why) => {
                self.interrupt(&ids.chat).await;
                self.set_turn(&ids, "failed", Some(&why)).await;
                return;
            }
        };
        self.interrupt(&ids.chat).await;
        let ended = gathr::carry::ended(true, 0, &[]);
        self.carry_on(&ids, gathr::carry::said(by, &ended)).await;
    }
}
