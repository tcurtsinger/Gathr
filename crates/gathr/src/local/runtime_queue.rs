use super::runtime_pool::{Launch, ModelPin, Pool};
use crate::Error;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};
use tokio::sync::watch;

type Key = (String, String);
struct Entry {
    launch: Launch,
    cancel: watch::Sender<bool>,
    result: Option<Result<Arc<ModelPin>, String>>,
}
#[derive(Default)]
pub(super) struct Queue {
    order: VecDeque<Key>,
    entries: HashMap<Key, Entry>,
    worker: bool,
    current: Option<Key>,
}

impl Pool {
    pub(super) fn cancel_pending(&self) {
        let mut queue = self.queue.lock().expect("runtime queue");
        for entry in queue.entries.values() {
            entry.cancel.send_replace(true);
        }
        queue.order.clear();
        queue.entries.clear();
        drop(queue);
        self.notify_change();
    }
    pub fn try_pin(
        self: &Arc<Self>,
        agent: String,
        turn: String,
        launch: Launch,
    ) -> Result<Option<Arc<ModelPin>>, Error> {
        super::runtime::admission(&self.pause_changes().borrow())?;
        if let Some(pin) = self.active(&agent)
            && pin.turn == turn
        {
            self.queue
                .lock()
                .expect("runtime queue")
                .entries
                .remove(&(agent, turn));
            return Ok(Some(pin));
        }
        let key = (agent, turn);
        let mut queue = self.queue.lock().expect("runtime queue");
        if let Some(entry) = queue.entries.get_mut(&key) {
            if entry.launch.identity != launch.identity
                || (entry.launch.identity.is_none() && entry.launch != launch)
            {
                return Err(Error::Refused(
                    "Queued local configuration changed; cancel it before retrying".into(),
                ));
            }
            if let Some(result) = entry.result.take() {
                queue.entries.remove(&key);
                return result.map(Some).map_err(Error::Other);
            }
            return Ok(None);
        }
        queue.entries.insert(
            key.clone(),
            Entry {
                launch,
                cancel: watch::channel(false).0,
                result: None,
            },
        );
        queue.order.push_back(key);
        if !queue.worker {
            queue.worker = true;
            let pool = self.clone();
            tokio::spawn(async move {
                pool.drive().await;
            });
        }
        drop(queue);
        self.notify_change();
        Ok(None)
    }

    pub fn cancel(&self, agent: &str, turn: &str) {
        let key = (agent.to_owned(), turn.to_owned());
        let mut queue = self.queue.lock().expect("runtime queue");
        queue.order.retain(|candidate| *candidate != key);
        if let Some(entry) = queue.entries.remove(&key) {
            let shared = queue.current.as_ref() == Some(&key)
                && queue
                    .order
                    .front()
                    .and_then(|next| queue.entries.get(next))
                    .is_some_and(|next| next.launch == entry.launch);
            if !shared {
                entry.cancel.send_replace(true);
            }
            drop(entry);
        }
        drop(queue);
        self.notify_change();
    }

    pub(super) fn registered(&self, agent: &str, turn: Option<&str>) -> Option<String> {
        self.queue
            .lock()
            .expect("runtime queue")
            .entries
            .keys()
            .find(|(a, t)| a == agent && turn.is_none_or(|expected| expected == t))
            .map(|(_, turn)| turn.clone())
    }

    async fn drive(self: Arc<Self>) {
        loop {
            let next = {
                let mut queue = self.queue.lock().expect("runtime queue");
                match queue.order.front().cloned() {
                    Some(key) => {
                        queue.current = Some(key.clone());
                        queue
                            .entries
                            .get(&key)
                            .map(|entry| (key, entry.launch.clone(), entry.cancel.clone()))
                    }
                    None => {
                        queue.worker = false;
                        queue.current = None;
                        return;
                    }
                }
            };
            let Some((key, launch, keep_alive)) = next else {
                continue;
            };
            let mut cancelled = keep_alive.subscribe();
            let result = tokio::select! {
                biased;
                _ = cancelled.wait_for(|cancelled| *cancelled) => None,
                result = self.pin(key.0.clone(), key.1.clone(), launch) => Some(result.map_err(|e| e.to_string())),
            };
            let mut queue = self.queue.lock().expect("runtime queue");
            queue.order.retain(|candidate| *candidate != key);
            queue.current = None;
            if super::runtime::admission(&self.pause_changes().borrow()).is_err() {
                queue.entries.remove(&key);
            } else if let Some(entry) = queue.entries.get_mut(&key) {
                entry.result = result;
            }
            drop(queue);
            self.notify_change();
        }
    }
}
