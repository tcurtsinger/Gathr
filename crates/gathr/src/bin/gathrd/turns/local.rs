//! A turn on a local model: a local pause holds it, the person's own message included, and it runs
//! with the model pinned loaded until it ends.

use gathr::pauses;

use super::{Assignment, Ids, Task};

impl Task {
    /// Whether a local pause holds this agent's turns now.
    pub(super) fn local_paused(&self) -> bool {
        self.local && pauses::local_holding(&self.chats.pauses()).is_some()
    }

    /// Loads the turn's model, or shares the one loaded, and keeps it so until the turn ends:
    /// `Ok(false)` when a pause came first.
    pub(super) async fn pin_model(
        &mut self,
        assigned: &Assignment,
        ids: &Ids,
    ) -> Result<bool, String> {
        let Some(agent) = ids.agent.clone() else {
            return Err("a local model runs only for an agent".into());
        };
        let wanted = assigned.model.clone();
        let read = self.chats.writer.call(move |c| match wanted {
            Some(id) => gathr::local::models::get(c, &id),
            None => Ok(gathr::local::models::list(c)?
                .into_iter()
                .find(|m| m.state == "ready")),
        });
        let model = match read.await {
            Some(Ok(Some(model))) if model.state == "ready" => model,
            Some(Ok(_)) => return Err("the agent's local model isn't on this computer".into()),
            Some(Err(e)) => return Err(e.to_string()),
            None => return Err("the database didn't answer".into()),
        };
        let data = self.chats.data.clone();
        let resolved = tokio::task::spawn_blocking(move || {
            gathr::local::runtime_launch::launch(
                &data,
                &model.paths(),
                model.bytes,
                &model.metadata,
                &serde_json::Value::Null,
            )
        });
        let launch = match resolved.await {
            Ok(Ok(launch)) => launch,
            Ok(Err(e)) => return Err(e.to_string()),
            Err(e) => return Err(e.to_string()),
        };
        let pinned = self.chats.local.pin(agent, ids.turn.clone(), launch).await;
        match pinned {
            Ok(pin) => {
                self.pin = Some(pin);
                Ok(true)
            }
            Err(_) if self.local_paused() => Ok(false),
            Err(e) => Err(e.to_string()),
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
            true => Ok(false),
            false => self.pin_model(&assigned, &ids).await,
        };
        match pinned {
            Ok(true) => {
                if let Some(turn) = self.turn.as_mut() {
                    turn._pin = self.pin.take();
                }
            }
            Ok(false) => {
                self.interrupt(&ids.chat).await;
                let ended = gathr::carry::ended(true, 0, &[]);
                self.carry_on(&ids, gathr::carry::said("Pausing local models", &ended))
                    .await;
            }
            Err(why) => {
                self.interrupt(&ids.chat).await;
                self.set_turn(&ids, "failed", Some(&why)).await;
            }
        }
    }
}
