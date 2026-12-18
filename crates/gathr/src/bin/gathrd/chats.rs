//! Chats with Claude Code: one task per agent owns its engine and runs its turns, one at a time
//! across its chats ([`crate::turns`], 0010 Sessions). Turns sent to no agent get a task per chat.
//! This keeps the tasks, starts them when a message arrives or the service starts, and asks every
//! task for what concerns a whole chat (stop, approvals) or an account (leave).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use gathr::accounts;
use gathr::claude::copies::Copies;
use gathr::claude::login::{self, Gate, Login};
use gathr::data::DataDir;
use gathr::event::Event;
use gathr::pauses::Pause;
use gathr::store;
use gathr::writer::Writer;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::turns;

pub enum Cmd {
    Send {
        chat: String,
        text: String,
        /// The agent it's sent to; none runs on the chats' account with the engine's defaults.
        agent: Option<String>,
        /// How many agents it goes to: this one, and each other picked agent, which gets Gathr's copy (0028).
        agents: usize,
        /// The names picked from the window's `@` list, as kept (`picks::kept`).
        picks: Option<String>,
        /// The AI app outside Gathr that sent it for the person (`from_app`), by the name it gave.
        app: Option<String>,
        /// The request's trace: the turn's too, so one reference finds both.
        trace: String,
        reply: oneshot::Sender<Result<Value, Failed>>,
    },
    /// Gathr's copy of the message `of`: the person's message to several agents (0028). `line` reaches the agent as a message of the
    /// person's would, into its running turn in the chat or a turn of its own opened by `opened`.
    Copy {
        chat: String,
        of: String,
        line: String,
        opened: gathr::words::Opened,
        trace: String,
        reply: oneshot::Sender<Result<Value, Failed>>,
    },
    /// Stops the chat's turns: the task's queued ones, and its running one if it's the chat's. With
    /// `agent`, only that agent's task stops its turns.
    Stop {
        chat: String,
        agent: Option<String>,
        reply: oneshot::Sender<Vec<String>>,
    },
    Approve {
        chat: String,
        request_id: String,
        allow: bool,
        reply: oneshot::Sender<bool>,
    },
    /// A service action (a push), waiting for its answer (0029).
    AskService {
        kind: &'static str,
        chat: String,
        input: Value,
        reply: oneshot::Sender<bool>,
    },
    /// The chat's approvals still waiting for an answer, and its reply still streaming.
    Open {
        chat: String,
        reply: oneshot::Sender<(Vec<Value>, Option<Value>)>,
    },
    /// Compacts the agent's conversation in the chat, after its running turn and background
    /// commands (K4): the compaction's turn, or why it can't.
    Compact {
        chat: String,
        trace: String,
        reply: oneshot::Sender<Result<Value, Failed>>,
    },
    /// The agent was deleted: its waiting turns fail and its engine closes once it's free.
    Retire,
    /// Takes over a turn left waiting by the last run.
    Resume(store::Waiting),
    /// A turn Gathr starts for the agent: a check, a last word, a carry-on, an answer.
    Start(gathr::store::Start),
    /// Another agent's message to this one (`@Name`, 0081): into the turn it runs in the chat, else into one queued there, else a turn of its own. Answers which it was.
    Message {
        chat: String,
        /// What the agent is told: who wrote, and their words.
        ask: String,
        /// The sender's turn, which a turn of its own answers.
        answers: String,
        /// The sender's message, which what the agent is told is a copy of.
        copy_of: String,
        reply: oneshot::Sender<&'static str>,
    },
    /// Closes the task's engine if it runs in this account folder, answering once it has exited;
    /// the queue stays.
    Leave {
        folder: PathBuf,
        done: oneshot::Sender<()>,
    },
    /// A pause or a usage hold changed: what it held may start, or now waits.
    Kick,
    /// The person's Stop now (0010): the turns in the scope are interrupted, their background
    /// commands ended, and a carry-on per agent waits for Resume.
    StopNow {
        scope: String,
        target: String,
        /// Who stopped it, as the carry-on says: Stop now, an update, or a chat's time limit.
        by: String,
        /// The turns an update saved a carry-on for, before it stopped anything: none is saved
        /// here for those.
        carried: Option<Arc<HashSet<String>>>,
        done: oneshot::Sender<()>,
    },
    /// The person's Stop on one background command in the chat (0084): the engine's own stop.
    StopTask {
        chat: String,
        task: String,
    },
    /// The chat was archived, or with close deleted (F11): its turns and background commands end,
    /// and with close its engines close, answering once each has exited.
    EndChat {
        chat: String,
        close: bool,
        done: oneshot::Sender<()>,
    },
    Close {
        done: oneshot::Sender<()>,
    },
}

/// A send that failed: why, and the trace its reference points to.
pub struct Failed {
    pub why: String,
    pub trace: String,
}

pub struct Chats {
    pub local: Arc<gathr::local::runtime_pool::Pool>,
    pub writer: Writer,
    pub data: DataDir,
    /// The service's port, where engines reach Gathr's tools.
    pub port: u16,
    /// The tokens of the engines running now (0005).
    pub passes: Arc<crate::tools::Passes>,
    /// Everything live, to every client's WebSocket (0004).
    pub live: broadcast::Sender<Value>,
    /// Each chat's state in the chat list, and what the windows were last told of it (0040).
    pub states: Arc<crate::chat_state::States>,
    /// The person's one browser, which agents use too: a turn's end ends its agent's control of a page.
    pub browser: gathr::browser::Browser,
    /// The chats' terminals: the hand-back skips an agent whose command runs in one.
    pub terminals: gathr::terminal::Terminals,
    /// One renewal gate per account folder, for every start on it: chats, sign-ins, model asks.
    gates: Mutex<HashMap<PathBuf, Gate>>,
    /// Each agent's task by `agent:<id>`, and each chat's for turns to no agent by `chat:<id>`.
    tasks: Mutex<HashMap<String, Handle>>,
    /// Agents whose engine hasn't exited 30 s after its close: what each is held on (0010).
    holds: Mutex<HashMap<String, Value>>,
    /// Chats run on the oldest account until agents pick theirs (0026); none until one is added.
    account: Mutex<Option<String>>,
    /// Accounts being removed, never picked even while their rows remain.
    removing: Mutex<HashSet<String>>,
    picking: tokio::sync::Mutex<()>,
    /// The pauses in force, as saved (0010); every queue reads them before it starts a turn.
    pauses: Mutex<Vec<Pause>>,
    /// The version Gathr is updating to: the turns Gathr queued wait while it's set (0032).
    updating: Mutex<Option<String>>,
    /// What each Allow of a write outside the agent's folders, or of a browser step on a site,
    /// covers, by agent and chat: for the rest of that chat, and in memory only, so a restart
    /// forgets it. A Deny remembers nothing; another agent, or the same one in another chat, is
    /// asked again.
    covered: Mutex<HashMap<AgentInChat, Vec<gathr::approvals::Cover>>>,
    /// Each account folder whose login an engine refused, its login file then, and when: held as signed out until
    /// the file changes, so a refused login doesn't start an engine every poll.
    refused: Mutex<HashMap<PathBuf, (Option<SystemTime>, Instant)>>,
}

/// Where the login isn't in a file (macOS), a refused login is tried again after this long.
const REFUSED_RETRY: Duration = Duration::from_secs(60);

/// When the folder's login file last changed; `None` when there's none.
fn login_stamp(folder: &Path) -> Option<SystemTime> {
    let file = match folder.file_name().is_some_and(|n| n == "codex") {
        true => gathr::codex::login::credentials(folder),
        false => login::credentials(folder),
    };
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

/// An Antigravity account's folder, as [`gathr::accounts::folder`] names it.
pub fn antigravity(folder: &Path) -> bool {
    folder.file_name().is_some_and(|n| n == "antigravity")
}

/// An agent (none for a turn sent to no agent) and a chat.
type AgentInChat = (Option<String>, String);

/// A task's commands, and whether it's starting a turn, when it reads none until that's done.
#[derive(Clone)]
struct Handle {
    tx: mpsc::UnboundedSender<Cmd>,
    starting: watch::Receiver<bool>,
}

impl Chats {
    pub fn new(
        writer: Writer,
        data: DataDir,
        port: u16,
        (live, states): (broadcast::Sender<Value>, Arc<crate::chat_state::States>),
    ) -> Arc<Chats> {
        Arc::new(Chats {
            local: gathr::local::runtime_pool::Pool::new(
                Vec::new(),
                Some(Duration::from_secs(300)),
            ),
            browser: gathr::browser::Browser::new(data.path().join("browser"), writer.clone()),
            terminals: gathr::terminal::Terminals::load(data.path().join("terminals")),
            writer,
            data,
            port,
            passes: Arc::default(),
            live,
            states,
            gates: Mutex::default(),
            tasks: Mutex::default(),
            holds: Mutex::default(),
            account: Mutex::default(),
            removing: Mutex::default(),
            picking: tokio::sync::Mutex::default(),
            pauses: Mutex::default(),
            updating: Mutex::default(),
            covered: Mutex::default(),
            refused: Mutex::default(),
        })
    }

    /// An engine refused the folder's login.
    pub fn refuse(&self, folder: &Path) {
        let held = (login_stamp(folder), Instant::now());
        let mut refused = self.refused.lock().expect("never poisoned");
        refused.insert(folder.to_path_buf(), held);
        self.publish(serde_json::json!({ "type": "accounts" }));
    }

    /// Whether the folder's login was refused and its file hasn't changed since.
    pub fn refused(&self, folder: &Path) -> bool {
        let mut refused = self.refused.lock().expect("never poisoned");
        let Some(&(stamp, when)) = refused.get(folder) else {
            return false;
        };
        // An Antigravity key lives in Gathr's database, and agy's Google sign-in is never read: only a new sign-in
        // ([`Self::forgive`]) lets it go.
        let kept = stamp.is_some() || !cfg!(target_os = "macos") || antigravity(folder);
        if login_stamp(folder) == stamp && (kept || when.elapsed() < REFUSED_RETRY) {
            return true;
        }
        refused.remove(folder);
        false
    }

    /// A new login was given for the folder: whatever was refused before is tried again.
    pub fn forgive(&self, folder: &Path) {
        self.refused.lock().expect("never poisoned").remove(folder);
        self.publish(serde_json::json!({ "type": "accounts" }));
    }

    /// Remembers what an Allow covers for `agent` in `chat`.
    pub fn cover(&self, agent: Option<String>, chat: String, cover: gathr::approvals::Cover) {
        let mut covered = self.covered.lock().expect("never poisoned");
        let covers = covered.entry((agent, chat)).or_default();
        if !covers.contains(&cover) {
            covers.push(cover);
        }
    }

    /// The folder an earlier Allow covers a write to `path` with, for `agent` in `chat`.
    pub fn covering(&self, agent: Option<&str>, chat: &str, path: &Path) -> Option<PathBuf> {
        let data = self.data.path();
        let covers = self.covers(agent, chat);
        let found = covers.into_iter().find(|c| c.covers(path, data))?;
        found.folder().map(Path::to_path_buf)
    }

    /// Whether an earlier Allow covers a browser step on `site` for `agent` in `chat`.
    pub fn covers_site(&self, agent: Option<&str>, chat: &str, site: &str) -> bool {
        let site = gathr::approvals::Cover::Site(site.to_string());
        self.covers(agent, chat).contains(&site)
    }

    fn covers(&self, agent: Option<&str>, chat: &str) -> Vec<gathr::approvals::Cover> {
        let key = (agent.map(String::from), chat.to_string());
        let covered = self.covered.lock().expect("never poisoned");
        covered.get(&key).cloned().unwrap_or_default()
    }

    /// The account a turn sent to no agent runs on, if there's one.
    pub fn account(&self) -> Option<String> {
        self.account.lock().expect("never poisoned").clone()
    }

    /// Marks an account as being removed, or kept after all; either way the chats pick again.
    pub async fn removing(&self, id: &str, removing: bool) {
        {
            let mut set = self.removing.lock().expect("never poisoned");
            match removing {
                true => set.insert(id.to_string()),
                false => set.remove(id),
            };
        }
        self.pick_account().await;
    }

    /// The accounts being removed now.
    pub fn being_removed(&self) -> HashSet<String> {
        self.removing.lock().expect("never poisoned").clone()
    }

    /// An account removed: its row is gone, so it needs no mark any more.
    pub fn removed(&self, id: &str) {
        self.removing.lock().expect("never poisoned").remove(id);
    }

    /// Picks the chats' account again: the oldest not being removed.
    pub async fn pick_account(&self) {
        // One pick at a time: one that listed before a removal began must not land after it.
        let _one = self.picking.lock().await;
        let except = self.removing.lock().expect("never poisoned").clone();
        let picked = self
            .writer
            .call(move |conn| {
                let listed = gathr::accounts::list(conn)?;
                let next = listed.into_iter().find(|a| !except.contains(&a.id));
                Ok::<_, gathr::Error>(next.map(|a| a.id))
            })
            .await;
        let Some(Ok(next)) = picked else { return };
        *self.account.lock().expect("never poisoned") = next;
    }

    /// Closes every engine running in `folder` the gentle way, once each has exited; the chats
    /// carry on.
    pub async fn leave(&self, folder: &Path) {
        self.ask_all(true, |done| Cmd::Leave {
            folder: folder.to_path_buf(),
            done,
        })
        .await;
    }

    /// Stops the chat's turns, whichever agents they're for, or only `agent`'s: the turns stopped. An
    /// agent busy starting a turn stops its own once that start returns, not listed here.
    pub async fn stop(&self, chat: &str, agent: Option<&str>) -> Vec<String> {
        let chat = chat.to_string();
        let stopped = self.ask_all(false, |reply| Cmd::Stop {
            chat: chat.clone(),
            agent: agent.map(String::from),
            reply,
        });
        stopped.await.into_iter().flatten().collect()
    }

    /// Answers an approval the chat's running turn asked: false when none is open.
    pub async fn approve(&self, chat: &str, request_id: &str, allow: bool) -> bool {
        let answered = self.ask_all(false, |reply| Cmd::Approve {
            chat: chat.to_string(),
            request_id: request_id.to_string(),
            allow,
            reply,
        });
        answered.await.into_iter().any(|a| a)
    }

    /// The chat's open approvals and its replies still streaming, one per agent at work, for a
    /// window that opens it later.
    pub async fn open(&self, chat: &str) -> (Vec<Value>, Vec<Value>) {
        let open = self.ask_all(false, |reply| Cmd::Open {
            chat: chat.to_string(),
            reply,
        });
        let (approvals, streaming): (Vec<_>, Vec<_>) = open.await.into_iter().unzip();
        let approvals = approvals.into_iter().flatten().collect();
        (approvals, streaming.into_iter().flatten().collect())
    }

    /// Whether a `git push` from the engine of `caller` may go on: its agent's task asks the
    /// person and answers once they have. No task running for it: no.
    pub async fn ask_push(&self, caller: &crate::tools::Caller, input: Value) -> bool {
        self.ask_service(caller, input, "push").await
    }

    /// A service-side action, approved on the engine's active turn before it can be saved/run.
    pub async fn ask_service(
        &self,
        caller: &crate::tools::Caller,
        input: Value,
        kind: &'static str,
    ) -> bool {
        let key = match &caller.agent {
            Some(agent) => format!("agent:{agent}"),
            None => format!("chat:{}", caller.chat),
        };
        let task = self
            .tasks
            .lock()
            .expect("never poisoned")
            .get(&key)
            .map(|h| h.tx.clone());
        let (reply, answer) = oneshot::channel();
        let chat = caller.chat.clone();
        let asked = task.is_some_and(|t| {
            t.send(Cmd::AskService {
                kind,
                chat,
                input,
                reply,
            })
            .is_ok()
        });
        asked && answer.await.unwrap_or(false)
    }

    /// Sends every task a command and waits for every answer; unless `all`, not for that of a task
    /// starting a turn: it has no running turn, so nothing open or streaming, and it reads the
    /// command once its start returns, as it would have anyway.
    async fn ask_all<T>(&self, all: bool, command: impl Fn(oneshot::Sender<T>) -> Cmd) -> Vec<T> {
        let tasks: Vec<_> = self
            .tasks
            .lock()
            .expect("the chats lock is never poisoned")
            .values()
            .cloned()
            .collect();
        let mut waits = Vec::new();
        for task in tasks {
            let (reply, wait) = oneshot::channel();
            if task.tx.send(command(reply)).is_ok() {
                waits.push((wait, task.starting));
            }
        }
        let mut answers = Vec::new();
        for (wait, mut starting) in waits {
            let answer = tokio::select! {
                biased;
                answer = wait => answer.ok(),
                _ = starting.wait_for(|s| *s), if !all => None,
            };
            answers.extend(answer);
        }
        answers
    }

    /// Lets a deleted agent's task go: its engine closes the gentle way, without waiting to idle.
    pub fn retire(&self, agent: &str) {
        let tasks = self.tasks.lock().expect("the chats lock is never poisoned");
        if let Some(task) = tasks.get(&format!("agent:{agent}")) {
            let _ = task.tx.send(Cmd::Retire);
        }
    }

    /// What the agent's engine is held on, or null.
    pub fn hold(&self, agent: &str) -> Value {
        let holds = self.holds.lock().expect("never poisoned");
        holds.get(agent).cloned().unwrap_or(Value::Null)
    }

    pub fn set_hold(&self, agent: &str, hold: Option<Value>) {
        let mut holds = self.holds.lock().expect("never poisoned");
        match hold {
            Some(hold) => holds.insert(agent.to_string(), hold),
            None => holds.remove(agent),
        };
    }

    /// The account folder's renewal gate (0002). The folder is named for its engine.
    pub fn gate(&self, folder: &Path) -> Gate {
        let engine = folder
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("claude");
        let mut gates = self.gates.lock().expect("the gates lock is never poisoned");
        gates
            .entry(folder.to_path_buf())
            .or_insert_with(|| Gate::new(folder, engine))
            .clone()
    }

    /// The task that runs the turn: its agent's, or the chat's for a turn sent to no agent.
    pub fn task(self: &Arc<Self>, chat: &str, agent: Option<&str>) -> mpsc::UnboundedSender<Cmd> {
        let key = match agent {
            Some(agent) => format!("agent:{agent}"),
            None => format!("chat:{chat}"),
        };
        let mut tasks = self.tasks.lock().expect("the chats lock is never poisoned");
        if let Some(task) = tasks.get(&key).filter(|t| !t.tx.is_closed()) {
            return task.tx.clone();
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let (started, starting) = watch::channel(false);
        let agent = agent.map(String::from);
        tokio::spawn(turns::run(self.clone(), agent, rx, started));
        let handle = Handle {
            tx: tx.clone(),
            starting,
        };
        tasks.insert(key, handle);
        tx
    }

    /// Queues the turns Gathr starts, each on its agent's task.
    pub fn start(self: &Arc<Self>, starts: Vec<gathr::store::Start>) {
        for start in starts {
            let task = self.task(&start.chat, Some(&start.agent));
            let _ = task.send(Cmd::Start(start));
        }
    }

    /// Picks up turns left waiting when the service last stopped.
    pub async fn take_over(self: &Arc<Self>) {
        let states = self.states.clone();
        let waiting = self.writer.call(move |conn| {
            let waiting = store::take_over(conn)?;
            states.recover(conn)?;
            Ok::<_, gathr::Error>(waiting)
        });
        let waiting = waiting.await;
        match waiting {
            Some(Ok(waiting)) => {
                for turn in waiting {
                    let task = self.task(&turn.chat, turn.agent.as_deref());
                    let _ = task.send(Cmd::Resume(turn));
                }
            }
            Some(Err(e)) => {
                let event = Event::point("gathr.chats.take_over")
                    .error("sqlite")
                    .attr("why", e.to_string());
                self.writer.record(event);
            }
            None => {}
        }
    }

    /// The pauses in force now.
    pub fn pauses(&self) -> Vec<Pause> {
        self.pauses.lock().expect("never poisoned").clone()
    }

    /// The version Gathr is updating to, while the turns it queued wait for it.
    pub fn updating(&self) -> Option<String> {
        self.updating.lock().expect("never poisoned").clone()
    }

    /// Holds the turns Gathr queued for an update to `version`, or lets them go (`None`).
    pub async fn set_updating(&self, version: Option<String>) {
        *self.updating.lock().expect("never poisoned") = version;
        self.pauses_changed().await;
    }

    /// Reads the pauses again after a change, lets every queue look at what it holds, and says
    /// where things stand.
    pub async fn pauses_changed(&self) {
        if let Some(Ok(saved)) = self.writer.call(|c| gathr::pauses::list(c)).await {
            self.local.set_pauses(saved.clone());
            *self.pauses.lock().expect("never poisoned") = saved;
        }
        self.retry_waiting();
        self.settle_pauses(true).await;
    }

    /// Lets queued turns try again after a pause changes or an engine copy arrives.
    pub fn retry_waiting(&self) {
        let tasks: Vec<_> = self
            .tasks
            .lock()
            .expect("never poisoned")
            .values()
            .map(|h| h.tx.clone())
            .collect();
        for task in tasks {
            let _ = task.send(Cmd::Kick);
        }
    }

    /// A pause in which nothing runs any more becomes `paused`, said once, and one a turn runs in
    /// again is `pausing` (0010). Sends the pauses live when one moved, or when `changed`.
    pub async fn settle_pauses(&self, changed: bool) {
        if self.pauses().is_empty() && !changed {
            return;
        }
        let trace = gathr::ids::trace_id();
        let settled = self.writer.call(move |c| {
            let quiet = gathr::pauses::settle(c, &trace)?;
            Ok::<_, gathr::Error>((
                quiet.len(),
                gathr::pauses::list(c)?,
                gathr::pauses::listed(c)?,
            ))
        });
        let Some(Ok((quiet, saved, mut listed))) = settled.await else {
            return;
        };
        *self.pauses.lock().expect("never poisoned") = saved;
        if quiet > 0 || changed {
            listed["type"] = "pauses".into();
            self.publish(listed);
        }
    }

    /// Stop now in a scope: every agent's queue stops what it runs there; `by` is who did. The
    /// person's answers at once; an update's waits for every agent, each carrying its turn on.
    pub async fn stop_now(
        &self,
        scope: &str,
        target: &str,
        by: &str,
        carried: Option<Arc<HashSet<String>>>,
    ) {
        self.ask_all(by != crate::turns::STOP_NOW, |done| Cmd::StopNow {
            scope: scope.to_string(),
            target: target.to_string(),
            by: by.to_string(),
            carried: carried.clone(),
            done,
        })
        .await;
    }

    /// Ends a chat's work in every agent's queue once it's archived or, with close, being deleted.
    pub async fn end_chat(&self, chat: &str, close: bool) {
        self.ask_all(true, |done| Cmd::EndChat {
            chat: chat.to_string(),
            close,
            done,
        })
        .await;
    }

    /// Closes every engine at shutdown: the gentle way, killed only after the grace period.
    pub async fn close_all(&self) {
        self.ask_all(true, |done| Cmd::Close { done }).await;
        self.tasks.lock().expect("never poisoned").clear();
        let _ = self.local.unload().await;
    }

    /// An account folder's sign-in state and expiry, off the async threads: on macOS it may run
    /// `claude auth status` (0016).
    pub async fn login_status(&self, folder: &Path) -> (Login, Option<i64>) {
        let folder = folder.to_path_buf();
        if folder.file_name().is_some_and(|n| n == "codex") {
            // A local account has no sign-in: its folder's parent is named by its id.
            let id = folder.parent().and_then(Path::file_name);
            let id = id.map(|n| n.to_string_lossy().into_owned());
            let read = self
                .writer
                .call(move |conn| accounts::get(conn, &id.unwrap_or_default()));
            if let Some(Ok(Some(account))) = read.await
                && account.local()
            {
                return (Login::SignedIn, None);
            }
            return (gathr::codex::login::status(&folder), None);
        }
        if antigravity(&folder) {
            // Only the account's kind tells a key, sealed in its row, from a Google sign-in agy keeps in the folder.
            // The folder's parent is named by the account's id.
            let id = folder.parent().and_then(Path::file_name);
            let id = id
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let read = self.writer.call(move |conn| {
                Ok::<_, gathr::Error>((accounts::get(conn, &id)?, accounts::sealed(conn, &id)?))
            });
            let signed_in = match read.await {
                Some(Ok((Some(account), _))) if !account.gemini() => {
                    gathr::antigravity::signed_in(&folder)
                }
                Some(Ok((_, sealed))) => sealed.is_some(),
                _ => return (Login::Unknown, None),
            };
            return match signed_in {
                true => (Login::SignedIn, None),
                false => (Login::SignedOut, None),
            };
        }
        let (copy, now_ms) = (self.copy(), gathr::ids::now_us() / 1000);
        tokio::task::spawn_blocking(move || login::status(&folder, copy, now_ms))
            .await
            .unwrap_or((Login::Unknown, None))
    }

    /// Gathr's own copy of Claude Code, the one every start uses outside dev and tests (0025).
    pub fn copy(&self) -> Option<PathBuf> {
        Copies::new(&self.data).program()
    }

    pub fn publish(&self, event: Value) {
        let _ = self.live.send(event);
    }
}
