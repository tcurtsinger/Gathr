//! Keeps Gathr's copy of each engine current: at start, every 24 hours, and when asked
//! (docs/archive/decisions/0025-engine-copies.md).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gathr::claude::copies::{self, Copies, Updated};
use gathr::data::DataDir;
use gathr::event::Event;
use gathr::ids;
use gathr::writer::Writer;
use serde_json::{Value, json};
use tokio::sync::Notify;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

pub struct Updates {
    engine: &'static str,
    data: DataDir,
    writer: Writer,
    shown: Mutex<Shown>,
    runtime_approved: Mutex<Option<gathr::local::runtime_copies::Plan>>,
    wake: Notify,
    stop: AtomicBool,
}

#[derive(Default)]
struct Shown {
    runtime_plan: Option<gathr::local::runtime_copies::Plan>,
    runtime_cpu: bool,
    checked_us: Option<i64>,
    /// The last check's failure: why, and its reference.
    failed: Option<(String, String)>,
}

impl Updates {
    pub fn new(data: DataDir, writer: Writer) -> Updates {
        Self::for_engine(data, writer, "claude")
    }

    pub fn for_engine(data: DataDir, writer: Writer, engine: &'static str) -> Updates {
        Updates {
            engine,
            data,
            writer,
            shown: Mutex::default(),
            runtime_approved: Mutex::default(),
            wake: Notify::new(),
            stop: AtomicBool::new(false),
        }
    }

    fn feed(&self) -> Option<String> {
        match self.engine {
            "llama" => gathr::local::runtime_copies::feed(),
            "codex" => gathr::codex::copies::feed(),
            "antigravity" => gathr::antigravity::copies::feed(),
            _ => copies::feed(),
        }
    }

    fn copies(&self) -> Copies {
        match self.engine {
            "llama" => gathr::local::runtime_copies::storage(&self.data),
            "codex" => gathr::codex::copies::storage(&self.data),
            "antigravity" => gathr::antigravity::copies::storage(&self.data),
            _ => Copies::new(&self.data),
        }
    }

    /// First llama.cpp setup is explicit; once installed, it receives normal update checks.
    async fn wanted(&self) -> bool {
        if self.engine == "llama" {
            return self
                .runtime_approved
                .lock()
                .expect("approved runtime")
                .is_some()
                || self.copies().program().is_some();
        }
        if self.engine != "antigravity" {
            return true;
        }
        let listed = self.writer.call(|c| gathr::accounts::list(c)).await;
        let listed = listed.and_then(Result::ok).unwrap_or_default();
        listed.iter().any(|a| a.engine == "antigravity")
    }

    fn shown(&self) -> std::sync::MutexGuard<'_, Shown> {
        self.shown
            .lock()
            .expect("the updates lock is never poisoned")
    }

    /// Whether a check runs now: the engine's own, so where it has no copy yet, it says so truly.
    fn checking(&self) -> &'static AtomicBool {
        match self.engine {
            "llama" => &gathr::local::runtime_copies::FETCHING,
            "codex" => &gathr::codex::command::FETCHING,
            "antigravity" => &gathr::antigravity::command::FETCHING,
            _ => &gathr::claude::command::FETCHING,
        }
    }

    /// The copy in use and the last check, for Settings.
    pub fn view(&self) -> Value {
        // The check's state first, the copy after: a check that ends between the two reads then shows as
        // checking with its new copy for one read, never as idle with the copy from before it.
        let (checking, checked, failed) = {
            let shown = self.shown();
            let failed = shown.failed.as_ref();
            (
                self.checking().load(Ordering::Relaxed),
                shown.checked_us.map(ids::utc),
                failed.map(|(why, r)| json!({ "why": why, "ref": r })),
            )
        };
        let current = self.copies().current();
        let state = match (self.feed(), checking) {
            (None, _) => "off",
            (_, true) => "checking",
            _ => "idle",
        };
        json!({
            "version": current.as_ref().map(|c| &c.version),
            "previous": current.as_ref().and_then(|c| c.previous.as_ref()),
            "state": state,
            "checked": checked,
            "failed": failed,
            "preview": self.shown().runtime_plan.as_ref().map(|p| &p.preview),
        })
    }

    pub fn prepare_runtime(&self) -> Result<(), String> {
        let feed = self
            .feed()
            .ok_or("This dev build has no llama.cpp release feed")?;
        let cpu = self.shown().runtime_cpu;
        let plan = gathr::local::runtime_copies::prepare(&self.data, &feed, cpu, &self.stop);
        // A failed preview leaves nothing to approve: the one before may no longer be what installs.
        let mut shown = self.shown();
        match plan {
            Ok(plan) => {
                shown.runtime_plan = Some(plan);
                Ok(())
            }
            Err(e) => {
                shown.runtime_plan = None;
                Err(e.why)
            }
        }
    }

    pub fn approve_runtime(&self, selection: &str) -> Result<(), &'static str> {
        let shown = self.shown();
        let plan = shown
            .runtime_plan
            .as_ref()
            .filter(|p| p.preview["selection"] == selection)
            .ok_or("The runtime selection changed; check its download details again")?;
        if self.checking().swap(true, Ordering::Relaxed) {
            return Err("The runtime is already being installed");
        }
        *self.runtime_approved.lock().expect("approved runtime") = Some(plan.clone());
        self.wake.notify_one();
        Ok(())
    }

    /// Starts a check now; it shows as checking from this moment.
    pub fn check_now(&self) -> bool {
        if self.feed().is_none() {
            return false;
        }
        self.checking().store(true, Ordering::Relaxed);
        self.wake.notify_one();
        true
    }

    /// Ends a download under way, at shutdown.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Checks at start, then every 24 hours or when asked, until the service stops.
pub async fn run(updates: std::sync::Arc<Updates>, chats: std::sync::Arc<crate::chats::Chats>) {
    let Some(feed) = updates.feed() else {
        return;
    };
    let mut changes = chats.local.changes();
    loop {
        changes.borrow_and_update();
        if updates.wanted().await {
            let reservation = if updates.engine == "llama" {
                match chats.local.try_update() {
                    Some(guard) => Some(guard),
                    None => {
                        tokio::select! {
                            _ = changes.changed() => {}
                            _ = updates.wake.notified() => {}
                        }
                        continue;
                    }
                }
            } else {
                None
            };
            updates.checking().store(true, Ordering::Relaxed);
            // A turn held for a first copy says it is downloading now, and after, how that ended.
            chats.retry_waiting();
            if updates.engine == "llama" {
                chats.publish(json!({"type":"local_runtime", "copy":updates.view()}));
            }
            let check = updates.clone();
            let feed = feed.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _reservation = reservation;
                check.check(&feed);
            })
            .await;
            if updates.engine == "llama" {
                chats.publish(json!({"type":"local_runtime", "copy":updates.view()}));
            }
            chats.retry_waiting();
        } else {
            updates.checking().store(false, Ordering::Relaxed);
        }
        tokio::select! {
            _ = tokio::time::sleep(DAY) => {}
            _ = updates.wake.notified() => {}
        }
    }
}

impl Updates {
    /// One check, recorded as one `gathr.engine.update` event.
    fn check(&self, feed: &str) {
        let (trace, began) = (ids::trace_id(), Instant::now());
        let result = match self.engine {
            "llama" => {
                let approved = self
                    .runtime_approved
                    .lock()
                    .expect("approved runtime")
                    .take();
                match approved {
                    Some(plan) => {
                        gathr::local::runtime_copies::install_plan(&self.data, &plan, &self.stop)
                    }
                    None => gathr::local::runtime_copies::update(&self.data, feed, &self.stop),
                }
            }
            "codex" => gathr::codex::copies::update(&self.data, feed, &self.stop),
            "antigravity" => gathr::antigravity::copies::update(&self.data, feed, &self.stop),
            _ => self.copies().update(feed, &self.stop),
        };
        let mut event = Event::point("gathr.engine.update")
            .trace(&trace)
            .attr("engine", self.engine);
        event.duration_us = Some(began.elapsed().as_micros() as i64);
        let failed = match result {
            Ok(Updated::UpToDate(version)) => {
                event = event.ok().attr("version", version).attr("installed", false);
                None
            }
            Ok(Updated::Installed { version, from }) => {
                event = event
                    .ok()
                    .attr("version", version)
                    .attr("from", from)
                    .attr("installed", true);
                None
            }
            Err(failure) => {
                if self.engine == "llama"
                    && failure.kind == "probe"
                    && self.copies().program().is_none()
                {
                    let mut shown = self.shown();
                    shown.runtime_cpu = true;
                    shown.runtime_plan = None;
                }
                event = event.error(failure.kind).attr("why", failure.why.clone());
                Some((failure.why, ids::reference(&trace).to_string()))
            }
        };
        self.writer.record(event);
        let mut shown = self.shown();
        shown.checked_us = Some(ids::now_us());
        shown.failed = failed;
        self.checking().store(false, Ordering::Relaxed);
    }
}
