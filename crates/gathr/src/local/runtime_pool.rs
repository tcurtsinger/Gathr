//! Service-wide model pins and independent inference slots.
use super::runtime::{Server, admission};
use crate::{Error, pauses::Pause};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as SyncMutex, Weak};
use std::time::Duration;
use tokio::sync::{Mutex, OwnedRwLockReadGuard, OwnedSemaphorePermit, RwLock, Semaphore, watch};

#[derive(Clone, PartialEq, Eq)]
pub struct Launch {
    pub executable: PathBuf,
    pub model: PathBuf,
    pub context: u32,
}
struct Loaded {
    launch: Launch,
    server: Server,
}
pub struct Pool {
    loaded: Arc<RwLock<Option<Loaded>>>,
    arrivals: Mutex<()>,
    slots: Arc<Semaphore>,
    pins: SyncMutex<HashMap<String, Weak<ModelPin>>>,
    pauses: watch::Sender<Vec<Pause>>,
    idle_timeout: Option<Duration>,
    idle_generation: AtomicU64,
    pin_ready: tokio::sync::Notify,
    events: watch::Sender<serde_json::Value>,
}
impl Pool {
    pub fn new(pauses: Vec<Pause>, idle_timeout: Option<Duration>) -> Arc<Self> {
        Arc::new(Self {
            loaded: Arc::new(RwLock::new(None)),
            arrivals: Mutex::new(()),
            slots: Arc::new(Semaphore::new(1)),
            pins: SyncMutex::new(HashMap::new()),
            pauses: watch::channel(pauses).0,
            idle_timeout,
            idle_generation: AtomicU64::new(0),
            pin_ready: tokio::sync::Notify::new(),
            events: watch::channel(
                serde_json::json!({"type":"local", "state":"stopped", "paused":[]}),
            )
            .0,
        })
    }
    pub fn set_pauses(self: &Arc<Self>, pauses: Vec<Pause>) {
        let stopped = strict(&pauses);
        self.pauses.send_replace(pauses);
        let paused: Vec<_> = self
            .pauses
            .borrow()
            .iter()
            .filter(|p| p.scope == "local")
            .map(|p| serde_json::json!({"reason":p.target, "stopped":p.stopped}))
            .collect();
        self.events
            .send_modify(|event| event["paused"] = paused.into());
        if stopped {
            let pool = self.clone();
            tokio::spawn(async move {
                let mut loaded = pool.loaded.write().await;
                if !strict(&pool.pauses.borrow()) {
                    return;
                }
                if let Some(model) = loaded.as_mut() {
                    let _ = model.server.stop().await;
                }
                *loaded = None;
                pool.state("stopped");
            });
        }
    }
    pub fn pause_changes(&self) -> watch::Receiver<Vec<Pause>> {
        self.pauses.subscribe()
    }
    pub fn events(&self) -> watch::Receiver<serde_json::Value> {
        self.events.subscribe()
    }
    pub fn snapshot(&self) -> serde_json::Value {
        self.events.borrow().clone()
    }
    fn state(&self, state: &str) {
        self.events.send_modify(|event| {
            event["state"] = state.into();
            if matches!(state, "stopped" | "sleeping" | "failed") {
                event["pid"] = serde_json::Value::Null;
            }
        });
    }
    pub fn active(&self, agent: &str) -> Option<Arc<ModelPin>> {
        self.pins.lock().expect("pins lock").get(agent)?.upgrade()
    }
    pub async fn wait_active(&self, agent: &str) -> Option<Arc<ModelPin>> {
        if let Some(pin) = self.active(agent) {
            return Some(pin);
        }
        let mut pauses = self.pause_changes();
        let wait = async {
            loop {
                let notice = self.pin_ready.notified();
                tokio::pin!(notice);
                notice.as_mut().enable();
                if let Some(pin) = self.active(agent) {
                    return Some(pin);
                }
                notice.await;
            }
        };
        tokio::select! {
            biased;
            _ = pauses.wait_for(|p| admission(p).is_err()) => None,
            pin = tokio::time::timeout(Duration::from_secs(3), wait) => pin.ok().flatten(),
        }
    }
    pub async fn pin(
        self: &Arc<Self>,
        agent: String,
        turn: String,
        launch: Launch,
    ) -> Result<Arc<ModelPin>, Error> {
        let pauses = self.pauses.subscribe();
        admission(&pauses.borrow())?;
        let prepare = async {
            // A queued switch holds arrivals, preventing new pins from bypassing it.
            let _arrival = self.arrivals.lock().await;
            if self.active(&agent).is_some() {
                return Err(Error::Refused("Agent already has a local turn".into()));
            }
            let mut loaded = self.loaded.clone().read_owned().await;
            if loaded.as_ref().is_none_or(|m| m.launch != launch) {
                drop(loaded);
                let mut write = self.loaded.clone().write_owned().await;
                if let Some(old) = write.as_mut() {
                    old.server.stop().await?;
                }
                *write = None;
                self.events.send_modify(|event| {
                    event["state"] = "loading".into();
                    event["model_path"] = launch.model.to_string_lossy().as_ref().into();
                    event["context"] = launch.context.into();
                });
                let server = match Server::start(
                    &launch.executable,
                    &launch.model,
                    launch.context,
                    Duration::from_secs(120),
                )
                .await
                {
                    Ok(server) => server,
                    Err(error) => {
                        self.state("failed");
                        return Err(error);
                    }
                };
                self.events.send_modify(|event| {
                    event["state"] = "ready".into();
                    event["pid"] = server.pid().into();
                });
                *write = Some(Loaded { launch, server });
                loaded = tokio::sync::OwnedRwLockWriteGuard::downgrade(write);
            }
            admission(&pauses.borrow())?;
            let pin = Arc::new(ModelPin {
                loaded,
                pool: Arc::downgrade(self),
                agent: agent.clone(),
                turn,
            });
            self.pins
                .lock()
                .expect("pins lock")
                .insert(agent, Arc::downgrade(&pin));
            self.pin_ready.notify_waiters();
            Ok(pin)
        };
        let mut changed = self.pauses.subscribe();
        tokio::select! {
            biased;
            _ = changed.wait_for(|p| admission(p).is_err()) => {
                self.events.send_modify(|event| {
                    if event["state"] == "loading" {
                        event["state"] = "stopped".into();
                        event["pid"] = serde_json::Value::Null;
                    }
                });
                Err(Error::Refused("Local models are paused".into()))
            },
            result = prepare => result,
        }
    }
    pub async fn unload(&self) -> Result<(), Error> {
        let mut loaded = self.loaded.write().await;
        if let Some(model) = loaded.as_mut() {
            model.server.stop().await?;
        }
        *loaded = None;
        self.state("stopped");
        Ok(())
    }
    pub async fn unload_idle(&self) -> Result<(), Error> {
        let mut loaded = self
            .loaded
            .try_write()
            .map_err(|_| Error::Refused("Local model is in use".into()))?;
        if let Some(model) = loaded.as_mut() {
            model.server.stop().await?;
        }
        *loaded = None;
        self.state("stopped");
        Ok(())
    }
    /// Only pinned turns reach this method. Finish-current-work leaves them eligible.
    pub async fn request_slot(self: &Arc<Self>) -> Result<RequestSlot, Error> {
        let mut pauses = self.pauses.subscribe();
        if strict(&pauses.borrow()) {
            return Err(Error::Refused("Local models are stopped".into()));
        }
        let permit = tokio::select! {
            biased;
            _ = pauses.wait_for(|p| strict(p)) => return Err(Error::Refused("Local models are stopped".into())),
            permit = self.slots.clone().acquire_owned() => permit.map_err(|e| Error::Other(e.to_string()))?,
        };
        if strict(&pauses.borrow()) {
            return Err(Error::Refused("Local models are stopped".into()));
        }
        self.state("generating");
        Ok(RequestSlot {
            permit: Some(permit),
            pool: Arc::downgrade(self),
        })
    }
}
pub struct RequestSlot {
    permit: Option<OwnedSemaphorePermit>,
    pool: Weak<Pool>,
}
impl Drop for RequestSlot {
    fn drop(&mut self) {
        self.permit.take();
        if let Some(pool) = self.pool.upgrade() {
            pool.events.send_modify(|event| {
                if event["state"] == "generating" {
                    event["state"] = "ready".into();
                }
            });
        }
    }
}
pub fn strict(pauses: &[Pause]) -> bool {
    pauses.iter().any(|p| p.scope == "local" && p.stopped)
}
pub struct ModelPin {
    loaded: OwnedRwLockReadGuard<Option<Loaded>>,
    pool: Weak<Pool>,
    pub agent: String,
    pub turn: String,
}
impl ModelPin {
    pub fn context(&self) -> u32 {
        self.loaded.as_ref().expect("pinned model").launch.context
    }
    pub fn server(&self) -> &Server {
        &self.loaded.as_ref().expect("pinned model").server
    }
}
impl Drop for ModelPin {
    fn drop(&mut self) {
        let Some(pool) = self.pool.upgrade() else {
            return;
        };
        let Some(timeout) = pool.idle_timeout else {
            return;
        };
        let generation = pool
            .idle_generation
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        let weak = Arc::downgrade(&pool);
        tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
            let Some(pool) = weak.upgrade() else { return };
            if pool.idle_generation.load(Ordering::SeqCst) != generation {
                return;
            }
            let Ok(mut loaded) = pool.loaded.try_write() else {
                return;
            };
            if let Some(model) = loaded.as_mut()
                && model.server.stop().await.is_err()
            {
                return;
            }
            *loaded = None;
            pool.state("sleeping");
        });
    }
}
