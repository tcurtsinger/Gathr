//! One agent's task: it owns the agent's Claude Code and runs its turns one at a time, across all
//! its chats, each chat in its own session (docs/archive/decisions/0001-engine-interface.md, 0010
//! Sessions). Turns sent to no agent get a task per chat, on the chats' account.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gathr::agents;
use gathr::claude::engine::{Engine, Line};
use gathr::claude::login::{self, Login};
use gathr::event::Event;
use gathr::ids::{now_us, ulid};
use gathr::pauses;
use gathr::store;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::chats::{Chats, Cmd};

mod approvals;
mod compact;
mod context;
mod driver;
mod ended;
mod given;
mod heard;
mod holds;
mod in_hand;
mod liked;
mod local;
mod message;
mod opening;
mod process;
mod pushes;
pub use pushes::RUN;
mod reading;
mod records;
mod send;
mod session;
mod state;
mod stopping;
mod thinking;
mod workspace;

pub use holds::STOP_NOW;
pub use local::wake_on_local;
pub use process::CLOSE_GRACE;

/// How often a turn waiting for sign-in looks at the login again.
const SIGN_IN_POLL: Duration = Duration::from_secs(2);

/// What a turn is: its chat, its id, the trace its reference finds, and the agent it's for.
#[derive(Clone)]
struct Ids {
    chat: String,
    turn: String,
    trace: String,
    agent: Option<String>,
    /// The turn it answers, when Gathr started it.
    answers: Option<String>,
    /// The person wrote its ask: a pause never holds it (0010).
    person: bool,
}

#[derive(Clone)]
struct Queued {
    ids: Ids,
    text: String,
    /// What holds it back: a pause, usage, or the missing engine (`claude` or `codex`).
    held: Option<&'static str>,
}

/// Who the engine runs as and where: the agent, its account's folder, model, effort (0026) and
/// approvals (0029),
/// read when a turn starts so a saved change applies from the agent's next turn, the chat whose
/// session it runs, and that chat's roles, which its briefing names (0028).
#[derive(Clone, PartialEq)]
struct Assignment {
    agent: Option<String>,
    account: String,
    engine: String,
    /// A Codex account on Amazon Bedrock.
    bedrock: bool,
    /// An Antigravity account on a Gemini API key.
    gemini: bool,
    /// A Codex account on a model that runs on this computer.
    local: bool,
    folder: PathBuf,
    model: Option<String>,
    effort: Option<String>,
    approvals: gathr::agents::Approvals,
    chat: String,
    team: Vec<(String, gathr::team::Role)>,
    /// Claude Code with its slash commands, for `/compact` only (K4).
    slash: bool,
    /// The tools and skills an engine is given as it starts, as they are now: once they change, the
    /// agent's next turn starts its engine again, so it can use what was added.
    plugins: String,
}

/// The enabled tools' entries and the skills an engine's briefing lists, as one text.
fn plugins(conn: &rusqlite::Connection, data: &std::path::Path) -> Result<String, gathr::Error> {
    let dir = gathr::skills::folder(conn, data)?;
    let skills = gathr::skills::list(&dir, &gathr::skills::off(conn)?).into_iter();
    let usable: Vec<_> = (skills.filter(|s| s.enabled))
        .filter_map(|s| Some((s.name, s.description?, s.built_in)))
        .collect();
    Ok(format!("{}{usable:?}", gathr::web_tools::given(conn)?))
}

impl Assignment {
    /// What the agent is set to: whose windows give its compaction point (K3).
    fn model_key(&self) -> String {
        gathr::context::model_key(&self.account, &self.engine, self.model.as_deref())
    }
}

/// A tool call under way: its message, its name, when it began, and what it ran (0041), kept so
/// its end writes it back with the status.
struct OpenTool {
    message: String,
    name: String,
    started_us: i64,
    input: Option<gathr::steps::StepInput>,
}

struct Running {
    ids: Ids,
    span: String,
    sent_us: i64,
    /// Text streamed since the last whole block: what a stopped turn keeps.
    partial: String,
    /// `partial`'s length in UTF-16 units, as the window counts it: each delta says where it starts,
    /// so a window that read `partial` in a chat's history skips what that already held.
    partial_units: usize,
    /// How `partial` starts, once known (`room::start`): the bytes of its REPLY or AGREE line,
    /// which are never sent, and the message the words sit under. `partial_units` counts what is sent.
    reply: Option<(usize, Option<String>)>,
    streamed: bool,
    /// It has saved words: an AGREE after them is saved too (`save_reply`).
    worded: bool,
    /// Its newest words were only AGREE: ending on them, its thumbs-up goes on the message it answers.
    agreed: bool,
    /// Tool calls under way.
    tools: HashMap<String, OpenTool>,
    thought: Option<thinking::OpenThought>,
    thought_began: Option<thinking::Began>,
    /// Questions Claude Code asked and nobody has answered: each tool, its input, why it asks, and
    /// the site a browser step is on.
    approvals: HashMap<String, (String, Value, Option<String>, Option<String>)>,
    /// Service-side asks (pushes and commands the person is asked to run): where each answer goes.
    service_approvals: HashMap<String, (&'static str, oneshot::Sender<bool>)>,
    /// The person allowed a command that pushes, and it hasn't ended: its push asks no twice.
    push_allowed: bool,
    stopping: bool,
    /// When the person's Stop was sent: an engine that hasn't ended the turn `stop_wait` later is closed.
    stopped_at: Option<Instant>,
    /// A message of it the database refused: the turn fails with this (audit 2.2.6).
    save_failed: Option<String>,
    signed_out: bool,
    /// Tools it has started: a turn cut off after one never runs again from its ask (F10).
    tools_started: u32,
    /// The engine began it itself, for a notice or a message sent into the last one.
    engine_began: bool,
    /// Begun by the engine while messages sent into the last turn were unread: it answers them, and
    /// they move to it once it says which it read, or as it ends if it never says.
    reading: bool,
    /// The engine compacted the conversation during it.
    compacted: bool,
    /// A restored opening still waits to be written, possibly buffered by Codex's thread open.
    restore_pending: bool,
    /// The engine said the account is out of usage during it.
    limited: bool,
    /// When it last showed progress, and whether it was flagged for showing none.
    progress_at: Instant,
    stalled: bool,
    /// The account's renewal gate, held until the provider first answers (0016).
    gate: login::Hold,
    /// A local model held loaded for it: its end lets the model switch or unload.
    _pin: Option<Arc<gathr::local::runtime_pool::ModelPin>>,
}

impl Running {
    /// What was sent of the words streaming now: never a REPLY or AGREE line, nor what may still
    /// be one.
    fn shown(&self) -> &str {
        self.reply
            .as_ref()
            .map_or("", |(skip, _)| &self.partial[*skip..])
    }
}

struct Task {
    chats: Arc<Chats>,
    /// The agent this task runs; `None` for a chat's turns sent to no agent.
    agent: Option<String>,
    engine: Option<Engine>,
    driver: driver::Driver,
    /// The engine's token for Gathr's tools and its briefing, while it runs.
    pass: Option<crate::tools::Pass>,
    /// The file the engine runs, so an engine on Gathr's copy moves when it updates (0025).
    program: Option<PathBuf>,
    /// What the engine runs as, while it runs.
    assigned: Option<Assignment>,
    /// The approvals the engine's own mode amounts to, as it said when it started.
    running_as: Option<gathr::agents::Approvals>,
    lines: Option<mpsc::UnboundedReceiver<Line>>,
    /// The engine's last stderr line: when it exits mid-turn, that's usually why (0019).
    last_stderr: Option<String>,
    turn: Option<Running>,
    queue: VecDeque<Queued>,
    /// Messages sent into a turn under way that the engine hasn't read yet: their id and text.
    unread: Vec<(String, String, gathr::words::Opened)>,
    /// The model the agent's last main-session call named: whose window its context is in.
    context_model: Option<String>,
    /// The model the running engine's compaction point is for, when it started with one.
    point_model: Option<String>,
    /// The engine named another model than its point was for: it closes before its next turn.
    model_moved: bool,
    /// An engine closed the gentle way that hasn't exited yet; nothing new starts until it has.
    closing: Option<process::Closing>,
    /// Account removals waiting for the closing engine to exit.
    leaving: Vec<oneshot::Sender<()>>,
    /// When the engine last finished a turn or started.
    idle_since: Instant,
    /// The agent was deleted: its engine closes as soon as it's free.
    retired: bool,
    times: process::Times,
    /// When the account's usage hold ends, while the next turn waits on it.
    usage_wait: Option<Instant>,
    usage_until_us: Option<i64>,
    /// Commands the engine runs in the background: it isn't idle while any do.
    background: usize,
    /// The turn of the last background command that ended: the engine's next turn of its own
    /// carries on from it.
    woke_from: Option<String>,
    /// Reply text of ended turns that the database refused, kept until a save works.
    unsaved: Vec<(Ids, String)>,
    /// The turns, queued or running, that compact the conversation (K4).
    compactions: HashSet<String>,
    /// Stream fragments not yet written, with their turn and engine: a run is redacted joined.
    held_raw: Vec<(Option<String>, u32, &'static str, String)>,
    /// The conversation the engine was opened in.
    session: session::Session,
    /// The folder the engine runs in: a changed file's path is shown from it.
    cwd: Option<PathBuf>,
    /// The team's shared folder the engine's briefing names.
    shared: Option<PathBuf>,
    /// Set while a turn starts: the task reads no command until it's done (`Chats::ask_all`).
    starting: watch::Sender<bool>,
    /// Its account runs a local model, as last read: a local pause holds its turns.
    local: bool,
    /// The pin taken for the turn about to open, which takes it.
    pin: Option<Arc<gathr::local::runtime_pool::ModelPin>>,
}

pub async fn run(
    chats: Arc<Chats>,
    agent: Option<String>,
    mut commands: mpsc::UnboundedReceiver<Cmd>,
    starting: watch::Sender<bool>,
) {
    let mut task = Task {
        chats,
        agent,
        starting,
        engine: None,
        driver: Default::default(),
        pass: None,
        program: None,
        assigned: None,
        running_as: None,
        lines: None,
        last_stderr: None,
        turn: None,
        queue: VecDeque::new(),
        unread: Vec::new(),
        context_model: None,
        point_model: None,
        model_moved: false,
        local: false,
        pin: None,
        closing: None,
        leaving: Vec::new(),
        idle_since: Instant::now(),
        retired: false,
        times: process::Times::from_env(),
        usage_wait: None,
        usage_until_us: None,
        background: 0,
        woke_from: None,
        unsaved: Vec::new(),
        compactions: HashSet::new(),
        held_raw: Vec::new(),
        session: Default::default(),
        cwd: None,
        shared: None,
    };
    // An interval, not a sleep in the select: a sleep restarts on every command, so a window
    // asking for the chat more often than this would hold a waiting message forever.
    let mut sign_in_poll = tokio::time::interval(SIGN_IN_POLL);
    sign_in_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut stall_look = tokio::time::interval((task.times.stall / 4).min(Duration::from_secs(30)));
    stall_look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let free = task.turn.is_none() && task.closing.is_none();
        // A usage hold has its own timer: polling it would only ask again.
        let waiting = free && !task.queue.is_empty() && task.usage_wait.is_none();
        let idle = free && task.engine.is_some() && task.queue.is_empty() && task.background == 0;
        let idle_at = match task.retired {
            true => tokio::time::Instant::now(),
            false => tokio::time::Instant::from_std(task.idle_since + task.times.idle_close),
        };
        let idle_why = match task.retired {
            true => "its agent was deleted",
            false => "it was idle",
        };
        let hold_after = task.times.hold_after;
        let usage_at = task.usage_wait.map(tokio::time::Instant::from_std);
        let thought_at = task.thought_due_at();
        let stop_at = task.turn.as_ref().and_then(|t| t.stopped_at);
        let stop_at = stop_at.map(|at| tokio::time::Instant::from_std(at + task.times.stop_wait));
        tokio::select! {
            command = commands.recv() => match command {
                Some(Cmd::Close { done }) => {
                    task.shut_down("the service is stopping", CLOSE_GRACE).await;
                    task.queue.clear();
                    let _ = done.send(());
                    return;
                }
                None => {
                    task.shut_down("the agent's task ended", CLOSE_GRACE).await;
                    task.queue.clear();
                    return;
                }
                Some(command) => task.handle(command).await,
            },
            line = next(&mut task.lines) => match line {
                Some(line) => task.on_line(line).await,
                None => task.on_exit().await,
            },
            closed = process::closing(&mut task.closing, hold_after) => match closed {
                Some(code) => task.on_closed(code).await,
                None => task.on_held(),
            },
            _ = tokio::time::sleep_until(idle_at), if idle => task.close(idle_why).await,
            _ = sign_in_poll.tick(), if waiting => task.try_next().await,
            _ = tokio::time::sleep_until(usage_at.unwrap_or_else(tokio::time::Instant::now)), if usage_at.is_some() => {
                task.usage_wait = None;
                task.mark_holds().await;
                task.try_next().await;
            }
            _ = tokio::time::sleep_until(thought_at.unwrap_or_else(tokio::time::Instant::now)), if thought_at.is_some() => {
                task.thought_due().await;
            }
            _ = tokio::time::sleep_until(stop_at.unwrap_or_else(tokio::time::Instant::now)), if stop_at.is_some() => {
                task.stop_unanswered().await;
            }
            _ = stall_look.tick(), if task.turn.is_some() => task.check_stall(),
        }
    }
}

async fn next(lines: &mut Option<mpsc::UnboundedReceiver<Line>>) -> Option<Line> {
    match lines {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

impl Task {
    async fn handle(&mut self, command: Cmd) {
        match command {
            Cmd::Send {
                chat,
                text,
                agent,
                agents,
                picks,
                app,
                trace,
                reply,
            } => {
                let sent = self
                    .send(chat, (text, picks), (agent, agents), (trace, app))
                    .await;
                let _ = reply.send(sent);
            }
            Cmd::Copy {
                chat,
                of,
                line,
                opened,
                trace,
                reply,
            } => {
                let _ = reply.send(self.copy(chat, (of, line, opened), trace).await);
            }
            Cmd::Stop { chat, agent, reply } => {
                let ours = agent.is_none() || agent == self.agent;
                let stopped = match ours {
                    true => self.stop(&chat).await,
                    false => Vec::new(),
                };
                let _ = reply.send(stopped);
            }
            Cmd::Approve {
                chat,
                request_id,
                allow,
                reply,
            } => {
                let answered = self.approve(&chat, &request_id, allow).await;
                self.approvals_changed().await;
                let _ = reply.send(answered);
            }
            Cmd::Message {
                chat,
                ask,
                answers,
                copy_of,
                reply,
            } => {
                let taken = self.take_message(chat, ask, answers, copy_of).await;
                let _ = reply.send(taken);
            }
            Cmd::AskService {
                kind,
                chat,
                input,
                reply,
            } => self.ask_service(kind, &chat, input, reply).await,
            Cmd::Open { chat, reply } => {
                let _ = reply.send((self.open_approvals(&chat), self.streaming(&chat).await));
            }
            Cmd::Compact { chat, trace, reply } => {
                let _ = reply.send(self.compact(chat, trace).await);
            }
            Cmd::Resume(w) => {
                let ids = Ids {
                    chat: w.chat,
                    turn: w.turn,
                    trace: w.trace,
                    agent: w.agent,
                    answers: w.answers,
                    person: w.person,
                };
                // Only a compaction is saved with no ask (K4).
                let text = match w.text.is_empty() {
                    true => {
                        self.compactions.insert(ids.turn.clone());
                        compact::COMMAND.to_string()
                    }
                    false => w.text,
                };
                self.queue.push_back(Queued {
                    ids,
                    text,
                    held: None,
                });
                self.mark_holds().await;
                self.try_next().await;
            }
            Cmd::Start(start) => self.given(start).await,
            Cmd::Leave { folder, done } => self.leave(&folder, done).await,
            Cmd::Kick => {
                self.mark_holds().await;
                self.try_next().await;
            }
            Cmd::StopNow {
                scope,
                target,
                by,
                carried,
                done,
            } => {
                self.stop_now(scope, target, &by, carried).await;
                let _ = done.send(());
            }
            Cmd::EndChat { chat, close, done } => self.end_chat(&chat, close, done).await,
            Cmd::StopTask { chat, task } => self.stop_task(&chat, &task).await,
            Cmd::Retire => self.retire().await,
            Cmd::Close { .. } => unreachable!("handled in run"),
        }
    }

    /// Starts the turn now, or queues it behind what the agent is doing: its status, or why it
    /// failed.
    async fn enqueue(&mut self, queued: &Queued) -> Result<&'static str, String> {
        let ids = &queued.ids;
        if self.holder(ids).is_some() {
            self.queue.push_back(queued.clone());
            self.mark_holds().await;
            return Ok("held");
        }
        let ahead = self.queue.iter().any(|q| self.holder(&q.ids).is_none());
        if self.turn.is_some() || self.closing.is_some() || ahead {
            self.queue.push_back(queued.clone());
            self.set_turn(ids, "queued", None).await;
            self.trace_hold(ids);
            return Ok("queued");
        }
        let started = self.start(queued).await;
        if let Err(why) = &started {
            self.set_turn(ids, "failed", Some(why)).await;
        }
        started
    }

    /// Starts the turns waiting, in order, while nothing runs or closes.
    async fn try_next(&mut self) {
        self.save_unsaved().await;
        while self.turn.is_none() && self.closing.is_none() {
            // The first turn no pause holds: a paused chat's turns never hold another chat's.
            let Some(next) = self
                .queue
                .iter()
                .find(|q| self.holder(&q.ids).is_none())
                .cloned()
            else {
                return;
            };
            // Compacting closes the engine or works on its conversation: never under its background work.
            if self.background > 0 && self.compactions.contains(&next.ids.turn) {
                return;
            }
            let taken = |q: &Queued| q.ids.turn != next.ids.turn;
            match self.start(&next).await {
                Ok("running" | "dropped") => self.queue.retain(taken),
                Ok(_) => return,
                Err(why) => {
                    self.queue.retain(taken);
                    self.set_turn(&next.ids, "failed", Some(&why)).await;
                }
            }
        }
    }

    /// Sends a turn to the engine, starting it first if needed: `running`; `queued` while
    /// another session's engine closes; `waiting_sign_in`; `dropped` when its task may no longer
    /// start (0010's gate); or why it couldn't. A turn that doesn't run stays first in the queue.
    async fn start(&mut self, next: &Queued) -> Result<&'static str, String> {
        // A start can wait long (the login's renewal, a worktree's fetch): nobody asking about
        // another chat or an approval waits on it, as this task has neither yet.
        self.starting.send_replace(true);
        let started = self.send_turn(next).await;
        self.starting.send_replace(false);
        if !matches!(started, Ok("running")) {
            self.pin = None;
        }
        started
    }

    async fn send_turn(&mut self, next: &Queued) -> Result<&'static str, String> {
        if let Some(why) = self.gate(&next.ids).await {
            return Ok(self.dropped(&next.ids, &why).await);
        }
        if self.closing.is_some() || self.awaiting_read() {
            return Ok(self.hold_back(next, "queued").await);
        }
        // Never under its background commands: their end and the turn it starts would go with it.
        // Until they end, it runs on the copy it started on.
        if self.background == 0
            && let Some(version) = self.copy_moved()
        {
            let why = format!("Gathr's engine copy is now {version}");
            self.close(&why).await;
            return Ok(self.hold_back(next, "queued").await);
        }
        if self.model_moved && self.engine.is_some() && self.background == 0 {
            self.close("its model changed, so its compaction point no longer holds")
                .await;
            return Ok(self.hold_back(next, "queued").await);
        }
        let mut assigned = self.assignment(next).await?;
        self.local = assigned.as_ref().is_some_and(|a| a.local);
        if self.local_paused() {
            self.hold_back(next, "queued").await;
            self.mark_holds().await;
            return Ok("queued");
        }
        // Changed tools or skills never close it under its background commands: their end and the
        // turn it starts would go with it. It starts again once they have ended.
        if let (Some(now), Some(was)) = (&mut assigned, &self.assigned)
            && self.background > 0
        {
            now.plugins.clone_from(&was.plugins);
        }
        if self.engine.is_some() && self.assigned != assigned {
            let why = match (&self.assigned, &assigned) {
                (Some(was), Some(now)) if was.chat != now.chat => {
                    "the next turn is in another chat"
                }
                (Some(was), Some(now)) if was.account != now.account => {
                    "the next turn runs on another account"
                }
                (Some(was), Some(now)) if was.team != now.team => "the chat's roles changed",
                (Some(was), Some(now)) if was.slash != now.slash => match now.slash {
                    true => "it compacts its conversation",
                    false => "it compacted its conversation",
                },
                (Some(was), Some(now)) if was.plugins != now.plugins => {
                    "its tools or skills changed"
                }
                _ => "the next turn runs with another model, effort or approvals",
            };
            self.close(why).await;
            return Ok(self.hold_back(next, "queued").await);
        }
        let kind = if assigned.as_ref().is_some_and(|a| a.engine == "codex") {
            "codex"
        } else {
            "claude"
        };
        let (copy, override_var) = if kind == "codex" {
            (
                gathr::codex::copies::storage(&self.chats.data).program(),
                gathr::codex::command::PATH_VAR,
            )
        } else {
            (self.chats.copy(), gathr::claude::command::PATH_VAR)
        };
        // No copy yet holds the saved turn until one downloads. A dev/test override that is wrong still fails.
        // Antigravity's turn isn't held: `turns.held` takes only claude and codex, so it fails as missing.
        let agy = assigned.as_ref().is_some_and(|a| a.engine == "antigravity");
        if !agy
            && self.engine.is_none()
            && copy.is_none()
            && std::env::var_os(override_var).is_none_or(|p| p.is_empty())
        {
            self.hold_back(next, "queued").await;
            if let Some(queued) = self.queue.iter_mut().find(|q| q.ids.turn == next.ids.turn) {
                queued.held = Some(kind);
            }
            self.save_held(&next.ids, Some(kind)).await;
            return Ok("queued");
        }
        if next.held.is_some_and(|h| matches!(h, "claude" | "codex")) {
            if let Some(queued) = self.queue.iter_mut().find(|q| q.ids.turn == next.ids.turn) {
                queued.held = None;
            }
            self.save_held(&next.ids, None).await;
        }
        // A wrong path fails the send at once, signed in or not (hand check 8).
        let program = match self.engine {
            Some(_) => None,
            None => Some(
                self.find_engine(
                    assigned.as_ref().map_or("claude", |a| a.engine.as_str()),
                    &next.ids.trace,
                )
                .await?,
            ),
        };
        // No account yet waits like a signed-out one: adding one and signing it in sends it.
        let Some(assigned) = assigned else {
            return Ok(self.hold_back(next, "waiting_sign_in").await);
        };
        if self.usage_held(&assigned.account).await {
            self.hold_on_usage(next).await;
            return Ok("queued");
        }
        if self.login(&assigned.folder).await == Login::SignedOut {
            return Ok(self.hold_back(next, "waiting_sign_in").await);
        }
        let gate = self.chats.gate(&assigned.folder).pass().await;
        if assigned.local {
            match self.pin_model(&assigned, &next.ids).await? {
                local::Pinned::Ready => {}
                local::Pinned::Waiting => return Ok(self.hold_back(next, "queued").await),
                local::Pinned::Paused => {
                    self.hold_back(next, "queued").await;
                    self.mark_holds().await;
                    return Ok("queued");
                }
            }
        }
        // Before the spawn: a turn dropped here leaves no engine waiting with nothing sent, whose
        // first frame (Codex's thread opening) would read as a turn it began by itself.
        if let Some(why) = self.gate(&next.ids).await {
            return Ok(self.dropped(&next.ids, &why).await);
        }
        let fresh = program.is_some();
        if let Some(program) = program {
            self.spawn(&program, assigned, &next.ids.trace).await?;
        }
        self.open_turn(next.ids.clone(), gate, next.text.chars().count());
        let compaction = self.compactions.contains(&next.ids.turn);
        let (text, restored) = self.opening(next, fresh, next.text.clone()).await;
        if let Some(turn) = self.turn.as_mut() {
            turn.restore_pending = restored;
        }
        let written = match compaction {
            true => self.write_compact(&next.ids.turn).await,
            false => self.write_user(&text, Some(&next.ids.turn)).await,
        };
        if let Err(e) = written {
            self.turn = None;
            let why = format!("{} didn't take the message: {e}", self.engine_label());
            return match self.refused(&next.ids, &why).await {
                true => Ok("queued"),
                false => Err(why),
            };
        }
        self.set_turn(&next.ids, "running", None).await;
        Ok("running")
    }

    /// Keeps the turn first in the queue, with `status`.
    async fn hold_back(&mut self, next: &Queued, status: &'static str) -> &'static str {
        // A start takes a while (the engine's version, its login): its chat may have been archived
        // meanwhile, its turn stopped. Asked again with the save, so it never comes back to wait
        // there, queued or said live (F1).
        if let Some(why) = self.hold(&next.ids, status).await {
            self.queue.retain(|q| q.ids.turn != next.ids.turn);
            return self.dropped(&next.ids, &why).await;
        }
        let first = !self.queue.iter().any(|q| q.ids.turn == next.ids.turn);
        if first {
            self.queue.push_front(next.clone());
        }
        self.announce_turn(&next.ids, status, None).await;
        if first {
            self.trace_hold(&next.ids);
        }
        status
    }

    /// Whether a message sent into the last turn is still to be read: the engine answers it with
    /// a turn of its own, so it goes before any other turn, and no timer gives up on it.
    fn awaiting_read(&self) -> bool {
        self.engine.is_some() && !self.unread.is_empty()
    }

    /// The messages sent into a turn that the engine just read, taken off `unread`: the one with that
    /// text, else the ones whose whole texts, in order, joined with line breaks, make it up. Claude
    /// Code 2.1.332 read three at once that way; left unread, they held every next turn while its
    /// engine stayed open.
    fn read(&mut self, text: &str) -> Vec<(String, String, gathr::words::Opened)> {
        if let Some(i) = self.unread.iter().position(|(_, t, _)| t == text) {
            return vec![self.unread.remove(i)];
        }
        let (mut rest, mut taken) = (text, Vec::new());
        for (i, (_, t, _)) in self.unread.iter().enumerate() {
            let Some(after) = rest.strip_prefix(t.as_str()).filter(|_| !t.is_empty()) else {
                continue;
            };
            match after.strip_prefix('\n') {
                Some(next) => rest = next,
                None if after.is_empty() => rest = after,
                None => continue,
            }
            taken.push(i);
            if rest.is_empty() {
                break;
            }
        }
        if !rest.is_empty() || taken.is_empty() {
            return Vec::new();
        }
        // In order: each one taken shifts those after it down by one.
        let taken = taken.iter().enumerate();
        taken.map(|(n, &i)| self.unread.remove(i - n)).collect()
    }

    /// Messages sent into a turn that the engine will now never read become the chat's next
    /// turns, first in the queue, so each still gets its answer. Sent before Stop now, they wait for
    /// Resume, as the person's messages queued then do (`stop_now`).
    pub(super) async fn requeue_unread(&mut self) {
        let Some(chat) = self.assigned.as_ref().map(|a| a.chat.clone()) else {
            return;
        };
        let pauses = self.chats.pauses();
        let stopped = pauses::holding(&pauses, &chat).is_some_and(|p| p.stopped);
        let unread = std::mem::take(&mut self.unread);
        let requeued = !unread.is_empty();
        for (at, (message, text, by)) in unread.into_iter().enumerate() {
            let ids = Ids {
                chat: chat.clone(),
                turn: ulid(now_us()),
                trace: gathr::ids::trace_id(),
                agent: self.agent.clone(),
                answers: None,
                person: !stopped,
            };
            let row = ids.clone();
            let saved = self
                .chats
                .writer
                .call(move |conn| {
                    store::add_turn(
                        conn,
                        &row.chat,
                        &row.turn,
                        &row.trace,
                        (row.agent.as_deref(), row.answers.as_deref()),
                        by,
                    )?;
                    store::move_message(conn, &message, &row.turn)
                })
                .await;
            if let Some(Ok(message)) = &saved {
                self.publish(&ids.chat, json!({ "type": "message", "message": message }));
            }
            if let Some(Err(e)) = saved {
                let event = Event::point("gathr.turn.requeue").trace(&ids.trace);
                self.record(event.error("sqlite").attr("why", e.to_string()));
            }
            self.queue.insert(
                at,
                Queued {
                    ids: ids.clone(),
                    text,
                    held: None,
                },
            );
            self.set_turn(&ids, "queued", None).await;
        }
        // Held by a Stop now pause: saved so, so a restart still holds them.
        if requeued && stopped {
            self.mark_holds().await;
        }
    }

    /// The agent was deleted (0069): its waiting turns stop, its running turn stops as Stop stops
    /// it, and its engine closes the gentle way, never killed: it may be renewing its login.
    async fn retire(&mut self) {
        const WHY: &str = gathr::deleting::WHY;
        self.retired = true;
        for queued in std::mem::take(&mut self.queue) {
            self.set_turn(&queued.ids, "stopped", Some(WHY)).await;
        }
        if let Some(chat) = self.turn.as_ref().map(|t| t.ids.chat.clone()) {
            self.interrupt(&chat).await;
        }
        self.close(WHY).await;
        if let Some(running) = self.turn.take() {
            self.set_turn(&running.ids, "stopped", Some(WHY)).await;
        }
    }

    /// What the turn runs as: its agent's account, model and effort as saved now; with no agent,
    /// the chats' account and the engine's defaults. `None` while there's no account.
    async fn assignment(&self, next: &Queued) -> Result<Option<Assignment>, String> {
        let on = |account: gathr::accounts::Account,
                  agent,
                  (model, effort, approvals),
                  team,
                  plugins| Assignment {
            folder: account.folder(&self.chats.data),
            bedrock: account.bedrock(),
            gemini: account.gemini(),
            local: account.local(),
            account: account.id,
            engine: account.engine,
            agent,
            model,
            effort,
            approvals,
            chat: next.ids.chat.clone(),
            team,
            slash: false,
            plugins,
        };
        let data = self.chats.data.path().to_path_buf();
        let Some(id) = next.ids.agent.clone() else {
            let Some(id) = self.chats.account() else {
                return Ok(None);
            };
            let read = move |conn: &mut rusqlite::Connection| {
                Ok::<_, gathr::Error>((
                    gathr::accounts::get(conn, &id)?,
                    plugins(conn, &data).unwrap_or_default(),
                ))
            };
            return match self.chats.writer.call(read).await {
                Some(Ok((account, plugins))) => Ok(account.map(|a| {
                    let given = (None, None, Default::default());
                    on(a, None, given, Vec::new(), plugins)
                })),
                _ => Err("the account wasn't read".into()),
            };
        };
        let chat = next.ids.chat.clone();
        let read = move |conn: &mut rusqlite::Connection| {
            let team = gathr::team::members(conn, &chat)?;
            let team = team.into_iter().map(|m| (m.agent, m.role)).collect();
            let Some(agent) = agents::get(conn, &id)? else {
                return Ok(None);
            };
            let account = gathr::accounts::get(conn, &agent.account)?;
            let plugins = plugins(conn, &data).unwrap_or_default();
            Ok::<_, gathr::Error>(account.map(|account| (agent, account, team, plugins)))
        };
        match self.chats.writer.call(read).await {
            Some(Ok(Some((a, account, team, plugins)))) => {
                let given = (a.model, a.effort, a.approvals);
                let mut assigned = on(account, Some(a.id), given, team, plugins);
                assigned.slash =
                    assigned.engine == "claude" && self.compactions.contains(&next.ids.turn);
                Ok(Some(assigned))
            }
            Some(Ok(None)) => Err(gathr::deleting::WHY.into()),
            Some(Err(e)) => Err(format!("its agent wasn't read: {e}")),
            None => Err("its agent wasn't read: the database didn't answer".into()),
        }
    }

    /// Lets go of an account being removed: its engine closes, a turn under way stops, and
    /// `done` answers once the engine has exited.
    async fn leave(&mut self, folder: &std::path::Path, done: oneshot::Sender<()>) {
        let here = self.assigned.as_ref().map(|a| a.folder.as_path()) == Some(folder);
        if self.engine.is_some() && here {
            self.close("its account is being removed").await;
            if let Some(running) = self.turn.take() {
                self.set_turn(&running.ids, "stopped", None).await;
            }
        }
        match &self.closing {
            Some(closing) if closing.folder == folder => self.leaving.push(done),
            _ => _ = done.send(()),
        }
    }

    fn engine_label(&self) -> &str {
        match self.engine_name() {
            "codex" => "Codex",
            "antigravity" => "Antigravity",
            _ => "Claude Code",
        }
    }

    fn engine_name(&self) -> &str {
        self.assigned
            .as_ref()
            .map_or("claude", |a| a.engine.as_str())
    }

    async fn login(&mut self, folder: &std::path::Path) -> Login {
        if self.chats.refused(folder) {
            return Login::SignedOut;
        }
        self.chats.login_status(folder).await.0
    }

    /// The chat's reply still streaming: the text since its last whole block, which isn't saved yet,
    /// with how many of the turn's messages are. Counted here, where nothing new is saved meanwhile,
    /// so whoever reads the chat after can tell a block saved since from the text still streaming.
    async fn streaming(&self, chat: &str) -> Option<Value> {
        let running = self
            .turn
            .as_ref()
            .filter(|t| t.ids.chat == chat && !t.shown().is_empty());
        let unsaved: Vec<&(Ids, String)> = self
            .unsaved
            .iter()
            .filter(|(ids, _)| ids.chat == chat)
            .collect();
        let Some(turn) = running.filter(|_| unsaved.is_empty()) else {
            // Blocks the database refused, then what's streaming now, as one unsaved text.
            let (ids, _) = unsaved.first()?;
            let mut texts: Vec<&str> = unsaved.iter().map(|(_, text)| text.as_str()).collect();
            texts.extend(running.map(Running::shown));
            let text = texts.join("\n\n");
            return Some(json!({ "turn": ids.turn, "agent": ids.agent, "text": text, "saved": 0 }));
        };
        let (chat, id) = (chat.to_string(), turn.ids.turn.clone());
        let count = move |conn: &mut rusqlite::Connection| store::replies(conn, &chat, &id);
        let saved = self.chats.writer.call(count).await?.ok()?;
        let reply_to = turn.reply.as_ref().and_then(|(_, to)| to.clone());
        Some(
            json!({ "turn": turn.ids.turn, "agent": turn.ids.agent, "text": turn.shown(),
            "reply_to": reply_to, "saved": saved }),
        )
    }
}
