use super::runtime_pool::{Launch, ModelPin, Pool};
use crate::{Error, data::DataDir};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::watch;

type Key = (String, String);
#[derive(Clone)]
pub struct ModelRequest {
    pub data: DataDir,
    pub files: Vec<PathBuf>,
    pub bytes: u64,
    pub metadata: serde_json::Value,
    pub profile: serde_json::Value,
    pub model_id: String,
}
#[derive(Clone)]
enum Preparation {
    Launch(Launch),
    Model(ModelRequest),
}
struct Entry {
    revoked: Arc<AtomicBool>,
    number: u64,
    configuration: String,
    prepare: Preparation,
    result: Option<Result<Arc<ModelPin>, String>>,
}
struct Current {
    number: u64,
    configuration: String,
    cancel: watch::Sender<bool>,
}
#[derive(Default)]
pub(super) struct Queue {
    order: VecDeque<(Key, u64)>,
    entries: HashMap<Key, Entry>,
    worker: bool,
    current: Option<Current>,
    next: u64,
}

impl Queue {
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Pool {
    /// Each turn still waiting for a pin, in order: its agent, whether it waits for its own model
    /// to load (the one being prepared, or the model now `loading` with its configuration), and
    /// the agent ahead of it in the queue.
    pub(super) fn queued(&self, loading: bool) -> Vec<(String, bool, Option<String>)> {
        let queue = self.queue.lock().expect("runtime queue");
        let front = queue.order.front().map(|((agent, _), _)| agent.clone());
        queue
            .order
            .iter()
            .filter_map(|(key, number)| {
                let entry = queue.entries.get(key)?;
                (entry.number == *number && entry.result.is_none()).then_some((key, entry))
            })
            .map(|((agent, _), entry)| {
                let loads = queue.current.as_ref().is_some_and(|c| {
                    c.number == entry.number || (loading && c.configuration == entry.configuration)
                });
                let ahead = front.clone().filter(|f| f != agent);
                (agent.clone(), loads, ahead)
            })
            .collect()
    }
}

impl Pool {
    pub(super) fn cancel_pending(&self) {
        let mut queue = self.queue.lock().expect("runtime queue");
        if let Some(current) = &queue.current {
            current.cancel.send_replace(true);
        }
        for entry in queue.entries.values() {
            entry.revoked.store(true, Ordering::Release);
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
        self.register(agent, turn, Preparation::Launch(launch))
    }
    /// Both hardware resolution and loading stay outside the turn command loop.
    pub fn try_pin_model(
        self: &Arc<Self>,
        agent: String,
        turn: String,
        request: ModelRequest,
    ) -> Result<Option<Arc<ModelPin>>, Error> {
        self.register(agent, turn, Preparation::Model(request))
    }
    fn register(
        self: &Arc<Self>,
        agent: String,
        turn: String,
        prepare: Preparation,
    ) -> Result<Option<Arc<ModelPin>>, Error> {
        super::runtime::admission(&self.pause_changes().borrow())?;
        let key = (agent, turn);
        let mut queue = self.queue.lock().expect("runtime queue");
        if self.updating.load(Ordering::Acquire) {
            return Ok(None);
        }
        // A turn keeps its first reservation's configuration; edits apply to a later turn.
        if let Some(entry) = queue.entries.get_mut(&key) {
            if let Some(result) = entry.result.take() {
                queue.entries.remove(&key);
                return result.map(Some).map_err(Error::Other);
            }
            return Ok(None);
        }
        // Runtime activation and registration share this lock; don't cache an old runtime identity.
        let configuration = match &prepare {
            Preparation::Launch(launch) => launch
                .identity
                .clone()
                .unwrap_or_else(|| serde_json::to_string(launch).expect("launch")),
            Preparation::Model(request) => super::runtime_launch::identity(
                &request.data,
                &request.files,
                request.bytes,
                &request.metadata,
                &request.profile,
            ),
        };
        if let Some(pin) = self.active(&key.0)
            && pin.turn == key.1
        {
            return Ok(Some(pin));
        }
        // An agent holds the model for one turn at a time: its other turn waits outside the queue,
        // and tries again when that one lets the model go.
        let busy = |(agent, turn): &Key| *agent == key.0 && *turn != key.1;
        if self.active(&key.0).is_some() || queue.entries.keys().any(busy) {
            return Ok(None);
        }
        queue.next = queue.next.wrapping_add(1);
        let number = queue.next;
        queue.entries.insert(
            key.clone(),
            Entry {
                revoked: Arc::new(AtomicBool::new(false)),
                number,
                configuration,
                prepare,
                result: None,
            },
        );
        queue.order.push_back((key, number));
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
        if let Some(pin) = self.active(agent)
            && pin.turn == turn
        {
            pin.revoke();
        }
        let key = (agent.to_owned(), turn.to_owned());
        let mut queue = self.queue.lock().expect("runtime queue");
        queue.order.retain(|(candidate, _)| *candidate != key);
        if let Some(entry) = queue.entries.remove(&key) {
            entry.revoked.store(true, Ordering::Release);
        }
        if let Some(current) = &queue.current {
            let original_waits = queue
                .entries
                .values()
                .any(|entry| entry.number == current.number);
            let next_shares = queue
                .order
                .front()
                .and_then(|(key, _)| queue.entries.get(key))
                .is_some_and(|entry| entry.configuration == current.configuration);
            if !original_waits && !next_shares {
                current.cancel.send_replace(true);
            }
        }
        drop(queue);
        self.notify_change();
    }
    pub(super) fn registered(
        &self,
        agent: &str,
        expected: Option<&(String, u64)>,
    ) -> Option<(String, u64)> {
        self.queue
            .lock()
            .expect("runtime queue")
            .entries
            .iter()
            .find(|((a, t), entry)| {
                a == agent
                    && expected.is_none_or(|(turn, number)| turn == t && *number == entry.number)
            })
            .map(|((_, turn), entry)| (turn.clone(), entry.number))
    }
    async fn drive(self: Arc<Self>) {
        loop {
            let next = {
                let mut queue = self.queue.lock().expect("runtime queue");
                match queue.order.front().cloned() {
                    Some((key, number)) => {
                        let item = queue
                            .entries
                            .get(&key)
                            .filter(|entry| entry.number == number)
                            .map(|entry| {
                                (
                                    entry.configuration.clone(),
                                    entry.prepare.clone(),
                                    entry.revoked.clone(),
                                )
                            });
                        if let Some((configuration, prepare, revoked)) = item {
                            let cancel = watch::channel(false).0;
                            queue.current = Some(Current {
                                number,
                                configuration,
                                cancel: cancel.clone(),
                            });
                            Some((key, number, prepare, cancel, revoked))
                        } else {
                            queue.order.pop_front();
                            None
                        }
                    }
                    None => {
                        queue.worker = false;
                        queue.current = None;
                        return;
                    }
                }
            };
            let Some((key, number, prepare, keep_alive, revoked)) = next else {
                continue;
            };
            let mut cancelled = keep_alive.subscribe();
            let load = async {
                let launch = match prepare {
                    Preparation::Launch(launch) => launch,
                    Preparation::Model(request) => {
                        self.release_replaced(&request).await?;
                        let mut launch = self
                            .resolve(
                                request.data,
                                request.files,
                                request.bytes,
                                request.metadata,
                                request.profile,
                            )
                            .await?;
                        launch.model_id = Some(request.model_id);
                        launch
                    }
                };
                self.pin_attempt(
                    key.0.clone(),
                    key.1.clone(),
                    launch,
                    Some((number, revoked)),
                )
                .await
            };
            let result = tokio::select! {
                biased;
                _ = cancelled.wait_for(|cancelled| *cancelled) => None,
                result = load => Some(result.map_err(|error| error.to_string())),
            };
            let mut queue = self.queue.lock().expect("runtime queue");
            queue
                .order
                .retain(|(candidate, attempt)| *candidate != key || *attempt != number);
            queue.current = None;
            if queue
                .entries
                .get(&key)
                .is_some_and(|entry| entry.number == number)
            {
                if super::runtime::admission(&self.pause_changes().borrow()).is_err() {
                    queue.entries.remove(&key);
                } else if let Some(entry) = queue.entries.get_mut(&key) {
                    entry.result = result;
                }
            }
            drop(queue);
            self.notify_change();
        }
    }
}

#[cfg(test)]
mod update_tests {
    use super::*;
    use crate::claude::copies::Current;

    #[tokio::test]
    async fn a_queued_turn_keeps_its_configuration_and_position_after_settings_change() {
        let pool = Pool::new(Vec::new(), None);
        pool.queue.lock().unwrap().worker = true;
        let mut request = ModelRequest {
            data: DataDir::new(std::env::temp_dir()),
            files: Vec::new(),
            bytes: 0,
            metadata: serde_json::Value::Null,
            profile: serde_json::json!({"extra_args":"--threads 4"}),
            model_id: "fixture".into(),
        };
        pool.try_pin_model("agent".into(), "turn".into(), request.clone())
            .unwrap();
        pool.try_pin_model("other".into(), "next".into(), request.clone())
            .unwrap();
        request.profile = serde_json::json!({"extra_args":"--threads 6"});
        assert!(
            pool.try_pin_model("agent".into(), "turn".into(), request)
                .unwrap()
                .is_none()
        );
        let queue = pool.queue.lock().unwrap();
        assert_eq!(
            queue.order.front().unwrap().0,
            ("agent".into(), "turn".into())
        );
        let Preparation::Model(original) = &queue
            .entries
            .get(&("agent".into(), "turn".into()))
            .unwrap()
            .prepare
        else {
            panic!("model reservation")
        };
        assert_eq!(original.profile["extra_args"], "--threads 4");
    }

    #[tokio::test]
    async fn a_turn_waiting_on_an_update_registers_only_the_activated_runtime() {
        let root =
            std::env::temp_dir().join(format!("runtime-admission-{}", crate::ids::span_id()));
        let data = DataDir::new(&root);
        let storage = super::super::runtime_copies::storage(&data);
        std::fs::create_dir_all(storage.root()).unwrap();
        let activate = |version: &str| {
            storage
                .activate(Current {
                    version: version.into(),
                    sha256: "a".repeat(64),
                    previous: None,
                })
                .unwrap()
        };
        activate("b1-cpu");
        let pool = Pool::new(Vec::new(), None);
        let update = pool.try_update().unwrap();
        let request = ModelRequest {
            data: data.clone(),
            files: Vec::new(),
            bytes: 0,
            metadata: serde_json::Value::Null,
            profile: serde_json::Value::Null,
            model_id: "fixture".into(),
        };
        assert!(
            pool.try_pin_model("agent".into(), "turn".into(), request.clone())
                .unwrap()
                .is_none()
        );
        assert!(pool.registered("agent", None).is_none());
        activate("b2-cpu");
        drop(update);
        assert!(
            pool.try_pin_model("agent".into(), "turn".into(), request.clone())
                .unwrap()
                .is_none()
        );
        assert!(pool.registered("agent", None).is_some());
        assert!(
            pool.try_pin_model("agent".into(), "turn".into(), request)
                .unwrap()
                .is_none()
        );
        assert!(pool.try_update().is_none());
        pool.cancel("agent", "turn");
        std::fs::remove_dir_all(root).unwrap();
    }
}
