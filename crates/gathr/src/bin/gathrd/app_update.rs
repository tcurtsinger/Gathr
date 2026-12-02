//! Gathr updates its own service when the person says (0032). It looks for a newer release at
//! start, every 10 minutes and when asked; installs it beside the copy that runs and checks it, and
//! shows it ready. Update stops what runs as Stop now does, with a carry-on saved for each agent
//! stopped, and hands over (`gathr::launch::hand_over`), which goes back to the copy before if the
//! new one doesn't start. The window updates itself, apart (`gathr-app`'s `update.rs`).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Extension, State as Extract};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use gathr::app::{Copies, STARTING, Started, TRIAL, release};
use gathr::event::Event;
use gathr::fetch::{Failure, failed, parse_version};
use gathr::pauses::{self, Pause};
use gathr::{ids, platform};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::sync::broadcast::error::RecvError;

use crate::api::{State, Trace};
use crate::chats::Chats;
use crate::routes::{Answer, fail};

const EVERY: Duration = Duration::from_secs(10 * 60);
/// How long Update waits for the turns it stopped to end before it hands over anyway: nothing
/// running holds the room's update for long (G194).
const ENDING: Duration = Duration::from_secs(20);
/// How often it looks at what still runs.
const LOOK: Duration = Duration::from_millis(500);

pub struct AppUpdates {
    copies: Copies,
    chats: Arc<Chats>,
    /// The version this service runs as.
    pub running: String,
    shown: Mutex<Shown>,
    wake: Notify,
    stop: AtomicBool,
    /// The version to hand over to, once nothing runs.
    handing_over: Mutex<Option<String>>,
    ready: Notify,
}

#[derive(Default)]
struct Shown {
    checking: bool,
    checked_us: Option<i64>,
    /// The last failure: why, and its reference.
    failed: Option<(String, String)>,
    /// The update checked and ready, and since when.
    ready: Option<(String, i64)>,
    /// Installing now: the version, and what it still waits on to end.
    installing: Option<(String, Value)>,
}

enum Found {
    UpToDate,
    /// Newer, but it failed to start here before.
    Refused(String),
    Ready {
        version: String,
        installed: bool,
    },
}

impl AppUpdates {
    pub fn new(chats: Arc<Chats>) -> AppUpdates {
        let copies = Copies::new(&chats.data);
        AppUpdates {
            running: copies.running_version(),
            copies,
            chats,
            shown: Mutex::default(),
            wake: Notify::new(),
            stop: AtomicBool::new(false),
            handing_over: Mutex::default(),
            ready: Notify::new(),
        }
    }

    fn shown(&self) -> std::sync::MutexGuard<'_, Shown> {
        self.shown.lock().expect("never poisoned")
    }

    /// The version that runs, the one before it, and the last check, for Settings.
    pub fn view(&self) -> Value {
        let current = self.copies.current();
        let shown = self.shown();
        let state = match (&shown.installing, &shown.ready, shown.checking) {
            (Some(_), ..) => "updating",
            (_, Some(_), _) => "ready",
            _ if release::feed().is_none() => "off",
            (.., true) => "checking",
            _ => "idle",
        };
        json!({
            "version": self.running,
            "previous": current.and_then(|c| c.previous).filter(|p| *p != self.running),
            "state": state,
            "checked": shown.checked_us.map(ids::utc),
            "failed": shown.failed.as_ref().map(|(why, r)| json!({ "why": why, "ref": r })),
            "update": shown.ready.as_ref().map(|(v, since)| json!({ "version": v, "since_us": since })),
            "running": shown.installing.as_ref().map(|(_, running)| running),
        })
    }

    /// Update: installs the release that's ready. Before it answers, no new turn starts any more
    /// and a carry-on is saved for everything it will stop; then the switch begins. When a carry-on
    /// can't be saved, nothing is stopped and Update fails (`Refused::Failed`).
    pub async fn install(self: &Arc<Self>, trace: &str) -> Result<Value, Refused> {
        let version = {
            let mut shown = self.shown();
            if shown.installing.is_some() {
                return Err(Refused::Not("Already updating".into()));
            }
            let Some((version, _)) = shown.ready.clone() else {
                return Err(Refused::Not("No update ready".into()));
            };
            // Gone since its check: the hand-over would start the copy that runs again.
            if !self.copies.path(&version).is_file() {
                shown.ready = None;
                drop(shown);
                self.check_now();
                self.publish();
                return Err(Refused::Not("The update is downloading again".into()));
            }
            shown.installing = Some((version.clone(), Value::Null));
            version
        };
        let began = Instant::now();
        self.chats.set_updating(Some(version.clone())).await;
        let by = format!("Gathr's update to {version}");
        let stopper = by.clone();
        let terminals = self.chats.terminals.agents_running();
        let save =
            move |c: &mut rusqlite::Connection| gathr::carry::save_all(c, &stopper, &terminals);
        let saved = match self.chats.writer.call(save).await {
            Some(saved) => saved.map_err(|e| e.to_string()),
            None => Err("the database didn't answer".to_string()),
        };
        let event = Event::point("gathr.app.install").trace(trace);
        let event = event.attr("version", version.clone());
        let carry_ons = match saved {
            Ok(carry_ons) => {
                let event = event.ok().attr("carry_ons", carry_ons.len());
                self.chats.writer.record(event);
                carry_ons
            }
            Err(why) => {
                self.chats.set_updating(None).await;
                self.shown().installing = None;
                let event = event.error("carry_on").attr("why", why.clone());
                self.chats.writer.record(event);
                self.publish();
                let why = format!("Agents' work wasn't saved, so nothing stopped: {why}");
                return Err(Refused::Failed(why));
            }
        };
        self.publish();
        let (app, to, trace) = (self.clone(), version.clone(), trace.to_string());
        tokio::spawn(async move { app.switch(to, by, trace, began, carry_ons).await });
        Ok(json!({ "installing": version }))
    }

    /// Stops what runs and hands over once the turns stopped have ended, or `ENDING` after Update
    /// was accepted with what still ran recorded: the carry-ons are saved, so nothing that runs,
    /// and no engine that won't take the stop, holds the update.
    async fn switch(
        &self,
        version: String,
        by: String,
        trace: String,
        began: Instant,
        carry_ons: Vec<gathr::carry::Saved>,
    ) {
        held_by_a_test().await;
        let deadline = tokio::time::Instant::from_std(began + ENDING);
        let carried: HashSet<String> = carry_ons.iter().filter_map(|c| c.answers.clone()).collect();
        let stopping = self.chats.stop_now("app", "", &by, Some(Arc::new(carried)));
        let _ = tokio::time::timeout_at(deadline, stopping).await;
        let event = Event::point("gathr.app.hold")
            .trace(&trace)
            .attr("version", version.as_str());
        let mut event = loop {
            // Asked under the deadline too: a database that doesn't answer reads as still running.
            let asked = tokio::time::timeout_at(deadline, self.running_now()).await;
            let running = asked.unwrap_or_else(|_| json!({ "turns": ["unknown"] }));
            if running["turns"].as_array().is_none_or(Vec::is_empty) {
                break event.ok();
            }
            if began.elapsed() > ENDING {
                break event.error("busy").attr("running", running);
            }
            let shown = Some((version.clone(), running));
            if std::mem::replace(&mut self.shown().installing, shown.clone()) != shown {
                self.publish();
            }
            tokio::time::sleep(LOOK).await;
        };
        // A turn that ended by itself meanwhile needs no carry-on: it would repeat the work. The
        // hand-over goes on even when that can't be written, as every agent is stopped by now: the
        // failure is recorded with what it leaves, a carry-on that may repeat finished work.
        let carry_ons = Arc::new(carry_ons);
        let mut dropped = Err("the database didn't answer".to_string());
        for _ in 0..3 {
            let saved = carry_ons.clone();
            let drop = move |c: &mut rusqlite::Connection| gathr::carry::drop_unneeded(c, &saved);
            // Two seconds a try: a database that doesn't answer never holds the hand-over.
            let tried = tokio::time::timeout(Duration::from_secs(2), self.chats.writer.call(drop));
            match tried.await {
                Ok(Some(Ok(n))) => dropped = Ok(n),
                Ok(Some(Err(e))) => dropped = Err(e.to_string()),
                Ok(None) | Err(_) => {}
            }
            if dropped.is_ok() {
                break;
            }
            tokio::time::sleep(LOOK).await;
        }
        event = match dropped {
            Ok(n) => event.attr("carry_ons_dropped", n),
            Err(why) => event.error("carry_on_drop").attr("drop_failed", why),
        };
        event.duration_us = Some(began.elapsed().as_micros() as i64);
        self.chats.writer.record(event);
        *self.handing_over.lock().expect("never poisoned") = Some(version);
        self.ready.notify_one();
    }

    fn publish(&self) {
        let mut view = self.view();
        view["type"] = "app".into();
        self.chats.publish(view);
    }

    /// Starts a check now; it shows as checking from this moment.
    pub fn check_now(&self) -> bool {
        if release::feed().is_none() {
            return false;
        }
        self.shown().checking = true;
        self.wake.notify_one();
        true
    }

    /// Ends a download or a hold under way, at shutdown.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Returns once an update may go ahead: its version.
    pub async fn handover(&self) -> String {
        loop {
            if let Some(version) = self.handing_over() {
                return version;
            }
            self.ready.notified().await;
        }
    }

    pub fn handing_over(&self) -> Option<String> {
        self.handing_over.lock().expect("never poisoned").clone()
    }

    /// Where the last hand-over got to: one that stopped before starting its update is an error.
    fn record_hand_over(&self) {
        let Some(hand_over) = self.copies.take_hand_over() else {
            return;
        };
        let event = Event::point("gathr.app.handover");
        let event = match hand_over.step.as_str() {
            STARTING => event.ok(),
            _ => event.trace(&ids::trace_id()).error("stopped"),
        };
        let event = event
            .attr("from", hand_over.from)
            .attr("to", hand_over.to)
            .attr("pid", hand_over.pid)
            .attr("step", hand_over.step)
            .attr("since", ids::utc(hand_over.since_us))
            .attr("left_running", hand_over.left_running);
        self.chats.writer.record(event);
    }

    /// Records what the start found in `current.json` (`Copies::started`, read before the service
    /// said it was up): an update that started, or a rollback from one that didn't; a copy on trial
    /// is watched until it passes.
    pub fn started(self: &Arc<Self>, found: std::io::Result<Started>) {
        self.record_hand_over();
        let started = match found {
            Ok(started) => started,
            Err(e) => {
                let event = Event::point("gathr.app.start").error("disk");
                self.chats.writer.record(event.attr("why", e.to_string()));
                return;
            }
        };
        if let Some(from) = started.switched_from {
            let event = Event::point("gathr.app.switch").ok();
            let event = event.attr("from", from).attr("to", self.running.as_str());
            self.chats.writer.record(event);
        }
        if let Some(back) = started.rolled_back {
            let trace = ids::trace_id();
            let event = Event::point("gathr.app.update")
                .trace(&trace)
                .error("start");
            let event = event.attr("version", back.version.as_str());
            let event = event.attr("back_to", self.running.as_str());
            self.chats
                .writer
                .record(event.attr("why", back.why.as_str()));
            let why = format!("{} start failed: {}", back.version, back.why);
            self.shown().failed = Some((why, ids::reference(&trace).to_string()));
        }
        if started.on_trial {
            tokio::spawn(trial(self.clone()));
        }
    }

    /// A clean stop on trial, so the next start doesn't take it for a death.
    pub fn stopped(&self) {
        if let Err(e) = self.copies.stopped() {
            let event = Event::point("gathr.app.trial").error("disk");
            self.chats.writer.record(event.attr("why", e.to_string()));
        }
    }

    /// One check, recorded as one `gathr.app.update` event: the version ready to switch to.
    fn check(&self, feed: &release::Feed) -> Option<String> {
        let (trace, began) = (ids::trace_id(), Instant::now());
        let found = self.find(feed);
        let event = Event::point("gathr.app.update")
            .trace(&trace)
            .attr("running", self.running.as_str());
        // A check that ends clears the last failure, except at a refused release: what's shown then
        // is why it was refused (its start failed), which still holds.
        let keeps_failure = matches!(found, Ok(Found::Refused(_)));
        let (mut event, ready, failed) = match found {
            Ok(Found::UpToDate) => (event.ok(), None, None),
            Ok(Found::Refused(version)) => (event.ok().attr("refused", version), None, None),
            Ok(Found::Ready { version, installed }) => {
                let event = event.ok().attr("version", version.as_str());
                (event.attr("installed", installed), Some(version), None)
            }
            Err(f) => {
                let failed = (f.why.clone(), ids::reference(&trace).to_string());
                (event.error(f.kind).attr("why", f.why), None, Some(failed))
            }
        };
        event.duration_us = Some(began.elapsed().as_micros() as i64);
        self.chats.writer.record(event);
        let mut shown = self.shown();
        shown.checking = false;
        shown.checked_us = Some(ids::now_us());
        // A check that fails while a release is ready changes nothing shown: Update still installs
        // the one ready, and the next check tries again. Its event keeps why.
        let quiet = failed.is_some() && shown.ready.is_some();
        if !keeps_failure && !quiet {
            shown.failed = failed;
        }
        ready
    }

    fn find(&self, feed: &release::Feed) -> Result<Found, Failure> {
        let target = platform::release_target()
            .ok_or_else(|| failed("platform")("No build for this computer".into()))?;
        let latest = release::latest(feed, target, &self.stop)?;
        if parse_version(&latest.version) <= parse_version(&self.running) {
            return Ok(Found::UpToDate);
        }
        let refused = self.copies.current().unwrap_or_default().refused;
        if refused.contains(&latest.version) {
            return Ok(Found::Refused(latest.version));
        }
        // Installed by an earlier check whose hold gave up.
        let installed = !self.copies.path(&latest.version).is_file();
        if installed {
            release::install(&self.copies, &latest, &feed.key, &self.stop)?;
        }
        Ok(Found::Ready {
            version: latest.version,
            installed,
        })
    }

    /// What runs anywhere now, as the app's pause sees it.
    async fn running_now(&self) -> Value {
        let all = Pause {
            scope: "app".into(),
            target: String::new(),
            since_us: 0,
            quiet_us: None,
            stopped: false,
        };
        let found = self
            .chats
            .writer
            .call(move |c| pauses::running(c, &all).map_err(|e| e.to_string()));
        match found.await {
            Some(Ok(running)) => running,
            // Unknown counts as running: the hold waits, never guesses.
            _ => json!({ "turns": ["unknown"] }),
        }
    }
}

/// The copy on trial passes at its first finished turn or after `TRIAL`, whichever comes first.
async fn trial(app: Arc<AppUpdates>) {
    let mut live = app.chats.live.subscribe();
    let turn = async {
        loop {
            match live.recv().await {
                Ok(e) if e["type"] == "turn" && e["status"] == "done" => return,
                Err(RecvError::Closed) => std::future::pending().await,
                _ => {}
            }
        }
    };
    let by = tokio::select! {
        _ = tokio::time::sleep(TRIAL) => "time",
        () = turn => "turn",
    };
    let event = Event::point("gathr.app.trial").attr("version", app.running.as_str());
    let event = match app.copies.passed() {
        Ok(_) => event.ok().attr("by", by),
        Err(e) => event.error("disk").attr("why", e.to_string()),
    };
    app.chats.writer.record(event);
}

/// Why an Update didn't begin: nothing to do (409), or it failed (500).
pub enum Refused {
    Not(String),
    Failed(String),
}

/// In tests, `GATHR_APP_SWITCH_HOLD` names a file the switch waits for (a minute at most) before
/// it stops anything, so a test reads what was sent meanwhile while the old turns still run.
async fn held_by_a_test() {
    let Some(file) = std::env::var_os("GATHR_APP_SWITCH_HOLD") else {
        return;
    };
    let until = Instant::now() + Duration::from_secs(60);
    while !std::path::Path::new(&file).exists() && Instant::now() < until {
        tokio::time::sleep(LOOK).await;
    }
}

/// Checks at start, then every 10 minutes or when asked, until the service stops: the newest
/// release checked is shown ready until the person updates.
pub async fn run(app: Arc<AppUpdates>) {
    let Some(feed) = release::feed() else {
        return;
    };
    while !app.stop.load(Ordering::Relaxed) {
        app.shown().checking = true;
        let (check, f) = (app.clone(), feed.clone());
        if let Ok(Some(version)) = tokio::task::spawn_blocking(move || check.check(&f)).await {
            app.shown().ready = Some((version, ids::now_us()));
        }
        app.publish();
        tokio::select! {
            _ = tokio::time::sleep(EVERY) => {}
            _ = app.wake.notified() => {}
        }
    }
}

pub fn routes() -> Router<Arc<State>> {
    Router::new()
        .route("/api/app", get(view))
        .route("/api/app/update", post(update))
}

async fn view(Extract(s): Extract<Arc<State>>) -> Json<Value> {
    Json(s.app.view())
}

/// Checks for a release now; with `{"install": true}`, Update: installs what's ready.
/// `GET /api/app` shows how either went.
async fn update(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    body: axum::body::Bytes,
) -> Answer {
    let asked: Value = serde_json::from_slice(&body).unwrap_or_default();
    if asked["install"] == true {
        return s.app.install(&t.0).await.map(Json).map_err(|refused| {
            let (status, why) = match refused {
                Refused::Not(why) => (StatusCode::CONFLICT, why),
                Refused::Failed(why) => (StatusCode::INTERNAL_SERVER_ERROR, why),
            };
            fail(status, "Update failed", &why, &t.0)
        });
    }
    if !s.app.check_now() {
        let why = "this dev build has no release feed: set GATHR_APP_RELEASES";
        return Err(fail(StatusCode::CONFLICT, "Update failed", why, &t.0));
    }
    Ok(Json(json!({ "checking": true })))
}
