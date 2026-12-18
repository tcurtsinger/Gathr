//! Service-wide model pins and independent inference slots.
use super::runtime::{Server, admission};
use crate::{Error, pauses::Pause};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as SyncMutex, Weak};
use std::time::Duration;
use tokio::sync::{
    Mutex, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, OwnedSemaphorePermit, RwLock, Semaphore,
    watch,
};

pub use super::runtime_queue::ModelRequest;

#[derive(Clone, PartialEq, Eq, serde::Serialize)]
pub struct Launch {
    pub executable: PathBuf,
    pub runtime_version: Option<String>,
    pub estimated_vram_bytes: Option<u64>,
    pub model: PathBuf,
    pub context: u32,
    pub identity: Option<String>,
    pub memory: super::runtime::MemoryOptions,
    pub extra_args: Vec<String>,
    pub model_id: Option<String>,
}
struct Loaded {
    launch: Launch,
    server: Server,
}
pub struct Pool {
    loaded: Arc<RwLock<Option<Loaded>>>,
    details: SyncMutex<HashMap<String, serde_json::Value>>,
    arrivals: Mutex<()>,
    pub(super) updating: AtomicBool,
    slots: Arc<Semaphore>,
    pins: SyncMutex<HashMap<String, Weak<ModelPin>>>,
    pauses: watch::Sender<Vec<Pause>>,
    idle_timeout_ms: AtomicU64,
    idle_generation: AtomicU64,
    pin_ready: tokio::sync::Notify,
    events: watch::Sender<serde_json::Value>,
    pub(super) queue: SyncMutex<super::runtime_queue::Queue>,
    changes: watch::Sender<u64>,
    /// Who generates now, and who waits for that: one request runs at a time.
    slot: SyncMutex<Slot>,
    /// Bumped whenever who waits, or on what, may have changed.
    waits: watch::Sender<u64>,
}
#[derive(Default)]
struct Slot {
    holder: Option<String>,
    waiting: Vec<String>,
}
impl Pool {
    /// Only the queue worker calls this: a replacement is estimated after the old model frees memory.
    pub(super) async fn release_replaced(&self, request: &ModelRequest) -> Result<(), Error> {
        let identity = super::runtime_launch::identity(
            &request.data,
            &request.files,
            request.bytes,
            &request.metadata,
            &request.profile,
        );
        let loaded = self.loaded.read().await;
        if loaded
            .as_ref()
            .is_none_or(|m| m.launch.identity.as_deref() == Some(&identity))
        {
            return Ok(());
        }
        drop(loaded);
        let mut loaded = self.loaded.write().await;
        if loaded
            .as_ref()
            .is_some_and(|m| m.launch.identity.as_deref() != Some(&identity))
        {
            let mut old = loaded.take().expect("old model");
            self.idle_generation.fetch_add(1, Ordering::SeqCst);
            self.state("stopped");
            old.server.stop().await?;
        }
        Ok(())
    }
    /// Reuse the effective loaded configuration before sampling available memory again.
    pub async fn resolve(
        &self,
        data: crate::data::DataDir,
        files: Vec<PathBuf>,
        bytes: u64,
        metadata: serde_json::Value,
        profile: serde_json::Value,
    ) -> Result<Launch, Error> {
        let key = super::runtime_launch::identity(&data, &files, bytes, &metadata, &profile);
        let loaded = self.loaded.read().await;
        if let Some(model) = loaded.as_ref()
            && model.launch.identity.as_deref() == Some(&key)
        {
            return Ok(model.launch.clone());
        }
        // Hold the read guard during the probe so an overlapping load cannot consume RAM
        // halfway through this estimate. Pool::pin also compares configuration identity.
        let result = tokio::task::spawn_blocking(move || {
            super::runtime_launch::launch(&data, &files, bytes, &metadata, &profile)
        })
        .await
        .map_err(|error| Error::Other(error.to_string()))?;
        drop(loaded);
        result
    }
    pub fn new(pauses: Vec<Pause>, idle_timeout: Option<Duration>) -> Arc<Self> {
        Arc::new(Self {
            loaded: Arc::new(RwLock::new(None)),
            details: SyncMutex::default(),
            arrivals: Mutex::new(()),
            updating: AtomicBool::new(false),
            slots: Arc::new(Semaphore::new(1)),
            pins: SyncMutex::new(HashMap::new()),
            pauses: watch::channel(pauses).0,
            idle_timeout_ms: AtomicU64::new(
                idle_timeout.map_or(0, |d| d.as_millis().try_into().unwrap_or(u64::MAX)),
            ),
            idle_generation: AtomicU64::new(0),
            pin_ready: tokio::sync::Notify::new(),
            queue: SyncMutex::default(),
            changes: watch::channel(0).0,
            slot: SyncMutex::default(),
            waits: watch::channel(0).0,
            events: watch::channel(
                serde_json::json!({"type":"local", "state":"stopped", "paused":[]}),
            )
            .0,
        })
    }
    pub fn set_pauses(self: &Arc<Self>, pauses: Vec<Pause>) {
        let stopped = strict(&pauses);
        self.pauses.send_replace(pauses);
        if admission(&self.pauses.borrow()).is_err() {
            self.cancel_pending();
        }
        self.notify_change();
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
    /// The runtime's state, with `waiting`: each agent whose turn waits for the model, and why.
    pub fn snapshot(&self) -> serde_json::Value {
        let mut snapshot = self.events.borrow().clone();
        snapshot["waiting"] = self.waiting().into();
        snapshot
    }
    pub fn wait_changes(&self) -> watch::Receiver<u64> {
        self.waits.subscribe()
    }
    fn waits_changed(&self) {
        self.waits.send_modify(|n| *n = n.wrapping_add(1));
    }
    /// `{agent, behind, loading}`: `behind` the agent it waits for (generating, holding another
    /// model, or ahead in the queue), `loading` when it waits for its own model to load.
    fn waiting(&self) -> Vec<serde_json::Value> {
        let slot = self.slot.lock().expect("slot lock");
        let mut waiting: Vec<_> = slot
            .waiting
            .iter()
            .map(|agent| serde_json::json!({"agent": agent, "behind": slot.holder, "loading": false}))
            .collect();
        drop(slot);
        let pinned: Vec<String> = self
            .pins
            .lock()
            .expect("pins lock")
            .iter()
            .filter(|(_, pin)| {
                pin.upgrade()
                    .is_some_and(|p| !p.revoked.load(Ordering::Acquire))
            })
            .map(|(agent, _)| agent.clone())
            .collect();
        let loading = self.events.borrow()["state"] == "loading";
        for (agent, loads, ahead) in self.queued(loading) {
            // A turn behind another in the queue waits for that one; the first waits for an agent
            // holding another model, or for its own to load.
            let holder = pinned.iter().find(|a| **a != agent).cloned();
            let loads = loads && (loading || holder.is_none());
            let behind = if loads { None } else { ahead.or(holder) };
            waiting.push(serde_json::json!({"agent": agent, "behind": behind, "loading": loads}));
        }
        waiting
    }
    /// Exclusively reserve the runtime files only while no load or turn holds the model.
    pub fn try_update(self: &Arc<Self>) -> Option<RuntimeUpdate> {
        let queue = self.queue.lock().expect("runtime queue");
        if self.updating.load(Ordering::Acquire) || !queue.is_empty() {
            return None;
        }
        let loaded = self.loaded.clone().try_write_owned().ok()?;
        self.updating.store(true, Ordering::Release);
        Some(RuntimeUpdate {
            loaded: Some(loaded),
            pool: self.clone(),
        })
    }
    pub fn details(&self, model: &str) -> serde_json::Value {
        self.details
            .lock()
            .expect("model details")
            .get(model)
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}))
    }
    pub fn set_idle_timeout(self: &Arc<Self>, timeout: Option<Duration>) {
        let millis = timeout.map_or(0, |d| d.as_millis().try_into().unwrap_or(u64::MAX));
        if self.idle_timeout_ms.swap(millis, Ordering::SeqCst) != millis {
            self.idle_generation.fetch_add(1, Ordering::SeqCst);
            self.arm_idle();
        }
    }
    fn arm_idle(self: &Arc<Self>) {
        let millis = self.idle_timeout_ms.load(Ordering::SeqCst);
        if millis == 0 {
            return;
        }
        let generation = self
            .idle_generation
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(millis)).await;
            let Some(pool) = weak.upgrade() else {
                return;
            };
            if pool.idle_generation.load(Ordering::SeqCst) != generation
                || pool.idle_timeout_ms.load(Ordering::SeqCst) != millis
            {
                return;
            }
            let mut loaded = pool.loaded.write().await;
            // An update or pin may outlive the deadline. Never and newer idle periods
            // invalidate this timer even while it is waiting for that guard.
            if pool.idle_generation.load(Ordering::SeqCst) != generation
                || pool.idle_timeout_ms.load(Ordering::SeqCst) != millis
            {
                return;
            }
            if loaded.is_none() {
                return;
            }
            if let Some(model) = loaded.as_mut()
                && model.server.stop().await.is_err()
            {
                return;
            }
            *loaded = None;
            pool.state("sleeping");
        });
    }
    pub(super) fn record_detail(&self, model: &str, key: &str, value: serde_json::Value) {
        let mut details = self.details.lock().expect("model details");
        details
            .entry(model.into())
            .or_insert_with(|| serde_json::json!({}))[key] = value;
        self.events.send_modify(|event| {
            event["model_details"] = serde_json::to_value(&*details).expect("model details JSON")
        });
    }
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }
    pub(super) fn notify_change(&self) {
        self.changes
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        self.waits_changed();
        self.pin_ready.notify_waiters();
    }
    fn state(&self, state: &str) {
        self.waits_changed();
        self.events.send_modify(|event| {
            event["state"] = state.into();
            if matches!(state, "stopped" | "sleeping" | "failed") {
                event["pid"] = serde_json::Value::Null;
            }
        });
    }
    pub fn active(&self, agent: &str) -> Option<Arc<ModelPin>> {
        self.pins
            .lock()
            .expect("pins lock")
            .get(agent)?
            .upgrade()
            .filter(|pin| !pin.revoked.load(Ordering::Acquire))
    }
    pub async fn wait_active(&self, agent: &str) -> Option<Arc<ModelPin>> {
        if let Some(pin) = self.active(agent) {
            return Some(pin);
        }
        let mut pauses = self.pause_changes();
        let wait = async {
            let mut registered = None;
            let mut deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            loop {
                let notice = self.pin_ready.notified();
                tokio::pin!(notice);
                notice.as_mut().enable();
                if let Some(pin) = self.active(agent) {
                    return registered
                        .as_ref()
                        .is_none_or(|(turn, attempt)| {
                            *turn == pin.turn && pin.attempt == Some(*attempt)
                        })
                        .then_some(pin);
                }
                if let Some(turn) = self.registered(agent, registered.as_ref()) {
                    if registered.is_none() {
                        deadline = tokio::time::Instant::now() + Duration::from_secs(120);
                        registered = Some(turn);
                    }
                } else if registered.is_some() {
                    return None;
                }
                if tokio::time::timeout_at(deadline, notice).await.is_err() {
                    return None;
                }
            }
        };
        tokio::select! {
            biased;
            _ = pauses.wait_for(|p| admission(p).is_err()) => None,
            pin = wait => pin,
        }
    }
    pub async fn pin(
        self: &Arc<Self>,
        agent: String,
        turn: String,
        launch: Launch,
    ) -> Result<Arc<ModelPin>, Error> {
        self.pin_attempt(agent, turn, launch, None).await
    }
    pub(super) async fn pin_attempt(
        self: &Arc<Self>,
        agent: String,
        turn: String,
        launch: Launch,
        attempt: Option<(u64, Arc<AtomicBool>)>,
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
            if loaded.as_ref().is_none_or(|m| {
                !(m.launch.identity.is_some() && m.launch.identity == launch.identity)
                    && m.launch != launch
            }) {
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
                    event["memory"] = serde_json::to_value(&launch.memory).expect("memory options");
                    event["model_id"] = launch.model_id.clone().into();
                });
                let _loading = Loading(self.events.clone());
                let server = match Server::start(
                    &launch.executable,
                    &launch.model,
                    launch.context,
                    Duration::from_secs(120),
                    &launch.memory,
                    &launch.extra_args,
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
                if let Some(id) = &launch.model_id {
                    self.record_detail(id,"launch",serde_json::json!({"command":server.command,"executable":launch.executable,
                        "runtime_version":launch.runtime_version,"context":launch.context,"memory":launch.memory,
                        "pid":server.pid(),"recorded":crate::ids::utc(crate::ids::now_us())}));
                }
                *write = Some(Loaded { launch, server });
                loaded = tokio::sync::OwnedRwLockWriteGuard::downgrade(write);
            }
            admission(&pauses.borrow())?;
            let pin = Arc::new(ModelPin {
                loaded: Some(loaded),
                pool: Arc::downgrade(self),
                agent: agent.clone(),
                turn,
                attempt: attempt.as_ref().map(|(number, _)| *number),
                revoked: attempt
                    .map(|(_, revoked)| revoked)
                    .unwrap_or_else(|| Arc::new(AtomicBool::new(false))),
            });
            self.pins
                .lock()
                .expect("pins lock")
                .insert(agent, Arc::downgrade(&pin));
            self.pin_ready.notify_waiters();
            self.notify_change();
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
        self.idle_generation.fetch_add(1, Ordering::SeqCst);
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
        self.idle_generation.fetch_add(1, Ordering::SeqCst);
        self.state("stopped");
        Ok(())
    }
    /// Only pinned turns reach this method. Finish-current-work leaves them eligible.
    pub async fn request_slot(self: &Arc<Self>, agent: &str) -> Result<RequestSlot, Error> {
        let _waits = SlotWait::new(self, agent);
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
        self.slot.lock().expect("slot lock").holder = Some(agent.to_string());
        self.state("generating");
        Ok(RequestSlot {
            permit: Some(permit),
            pool: Arc::downgrade(self),
        })
    }
}
pub struct RuntimeUpdate {
    loaded: Option<OwnedRwLockWriteGuard<Option<Loaded>>>,
    pool: Arc<Pool>,
}
impl Drop for RuntimeUpdate {
    fn drop(&mut self) {
        self.loaded.take();
        self.pool.updating.store(false, Ordering::Release);
        self.pool.notify_change();
    }
}

struct Loading(watch::Sender<serde_json::Value>);
impl Drop for Loading {
    fn drop(&mut self) {
        self.0.send_modify(|event| {
            if event["state"] == "loading" {
                event["state"] = "stopped".into();
                event["pid"] = serde_json::Value::Null;
            }
        });
    }
}
/// An agent counted as waiting for the slot until it has it, or stops asking.
struct SlotWait<'a>(&'a Pool, String);
impl<'a> SlotWait<'a> {
    fn new(pool: &'a Pool, agent: &str) -> Self {
        pool.slot
            .lock()
            .expect("slot lock")
            .waiting
            .push(agent.to_string());
        pool.waits_changed();
        SlotWait(pool, agent.to_string())
    }
}
impl Drop for SlotWait<'_> {
    fn drop(&mut self) {
        let mut slot = self.0.slot.lock().expect("slot lock");
        if let Some(i) = slot.waiting.iter().position(|a| *a == self.1) {
            slot.waiting.remove(i);
        }
        drop(slot);
        self.0.waits_changed();
    }
}
pub struct RequestSlot {
    permit: Option<OwnedSemaphorePermit>,
    pool: Weak<Pool>,
}
impl Drop for RequestSlot {
    /// This request's status is cleared before the slot is let go, so the next request's
    /// `generating` and holder are never overwritten.
    fn drop(&mut self) {
        if let Some(pool) = self.pool.upgrade() {
            pool.slot.lock().expect("slot lock").holder = None;
            pool.events.send_modify(|event| {
                if event["state"] == "generating" {
                    event["state"] = "ready".into();
                }
            });
            self.permit.take();
            pool.waits_changed();
        }
    }
}
pub fn strict(pauses: &[Pause]) -> bool {
    pauses.iter().any(|p| p.scope == "local" && p.stopped)
}
pub struct ModelPin {
    revoked: Arc<AtomicBool>,
    attempt: Option<u64>,
    loaded: Option<OwnedRwLockReadGuard<Option<Loaded>>>,
    pool: Weak<Pool>,
    pub agent: String,
    pub turn: String,
}
impl ModelPin {
    pub(super) fn revocation(&self) -> Arc<AtomicBool> {
        self.revoked.clone()
    }
    pub(super) fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }
    pub fn model_id(&self) -> Option<&str> {
        self.loaded
            .as_deref()
            .and_then(Option::as_ref)
            .and_then(|m| m.launch.model_id.as_deref())
    }
    pub fn context(&self) -> u32 {
        self.loaded
            .as_deref()
            .and_then(Option::as_ref)
            .expect("pinned model")
            .launch
            .context
    }
    pub fn server(&self) -> &Server {
        &self
            .loaded
            .as_deref()
            .and_then(Option::as_ref)
            .expect("pinned model")
            .server
    }
}
impl Drop for ModelPin {
    fn drop(&mut self) {
        self.loaded.take();
        let Some(pool) = self.pool.upgrade() else {
            return;
        };
        pool.notify_change();
        pool.arm_idle();
    }
}

#[cfg(test)]
mod update_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "needs an explicitly selected CPU runtime and model"]
    async fn idle_deadline_survives_update_lock_and_never_cancels_it() {
        let launch = Launch {
            executable: std::env::var_os("GATHR_TEST_LOCAL_RUNTIME")
                .expect("runtime")
                .into(),
            model: std::env::var_os("GATHR_TEST_LOCAL_MODEL")
                .expect("model")
                .into(),
            runtime_version: None,
            estimated_vram_bytes: None,
            context: 512,
            identity: None,
            memory: Default::default(),
            extra_args: Vec::new(),
            model_id: None,
        };
        let pool = Pool::new(Vec::new(), Some(Duration::from_millis(100)));
        let pin = pool
            .pin("idle".into(), "idle-turn".into(), launch)
            .await
            .unwrap();
        drop(pin);
        let update = pool.try_update().unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        pool.set_idle_timeout(None);
        drop(update);
        assert!(pool.loaded.read().await.is_some());
        let update = pool.try_update().unwrap();
        pool.set_idle_timeout(Some(Duration::from_millis(100)));
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(update);
        let mut events = pool.events();
        tokio::time::timeout(
            Duration::from_secs(10),
            events.wait_for(|e| e["state"] == "sleeping"),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(pool.loaded.read().await.is_none());
    }

    #[tokio::test]
    async fn updates_wait_for_pins_and_startup_and_exclude_new_loads() {
        let pool = Pool::new(Vec::new(), None);
        let pin = ModelPin {
            loaded: Some(pool.loaded.clone().read_owned().await),
            pool: Arc::downgrade(&pool),
            agent: "fixture".into(),
            turn: "fixture-turn".into(),
            attempt: None,
            revoked: Arc::new(AtomicBool::new(false)),
        };
        let changes = pool.changes();
        assert!(pool.try_update().is_none());
        drop(pin);
        assert!(changes.has_changed().unwrap());
        let update = pool.try_update().expect("pin released before notification");
        assert!(pool.loaded.try_read().is_err());
        drop(update);
        let startup = pool.loaded.write().await;
        assert!(pool.try_update().is_none());
        drop(startup);
        assert!(pool.try_update().is_some());
    }
}
