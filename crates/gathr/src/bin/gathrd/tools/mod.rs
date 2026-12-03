//! Gathr's tools for agents: one MCP server at `/mcp` (docs/archive/decisions/0005-mcp-server.md). Each
//! running engine gets a token of its own, so a tool knows which agent calls it and in which
//! chat, and the token ends when the engine exits.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

mod add;
mod board;
pub mod briefing;
mod browser;
mod code;
mod github;
mod hook;
mod note;
mod outside;
mod person;
mod propose;
mod propose_change;
mod propose_delete;
mod react;
pub mod relay;
mod schedule;
mod send_out;
mod server;
mod show;
mod terminal;
mod wait;
mod work;

pub use hook::{HOOK_PATH, PUSH_PATH, routes as hook_routes};
pub use outside::{PATH as OUTSIDE_PATH, service as outside_service};
pub use server::{names, service};

/// Who a tool call comes from: the engine's agent and chat, and the trace of the turn it's on.
#[derive(Clone)]
pub struct Caller {
    pub agent: Option<String>,
    pub chat: String,
    /// The folder the engine runs in: its worktree in a project's chat.
    pub cwd: PathBuf,
    /// Where it writes without asking: `cwd`, its own folder and its project's Shared (0029,
    /// 0034). Gathr asks before a write anywhere else.
    pub folders: Vec<PathBuf>,
    /// Its temporary files' folder (TEMP), while it runs.
    pub scratch: Option<PathBuf>,
    /// `cwd` is where Gathr put its work in the data folder before the agent folder (0034).
    pub from_before: bool,
    turn: Arc<Mutex<Option<OnTurn>>>,
    edits: Edits,
}

/// The files `code_edit` changed, each by the symbol its step names, until its step ends and takes
/// the change: an engine reports what its own file tools change, and nothing of a Gathr tool's.
type Edits = Arc<Mutex<Vec<(String, gathr::steps::Changed)>>>;

/// The engine's turn: its trace and its id.
#[derive(Clone)]
pub struct OnTurn {
    pub trace: String,
    pub turn: String,
}

impl Caller {
    /// The trace of the engine's turn, or of the last one it ran.
    pub fn trace(&self) -> Option<String> {
        self.on().map(|on| on.trace)
    }

    /// The engine's turn, or the last one it ran.
    pub fn on(&self) -> Option<OnTurn> {
        self.turn.lock().expect("never poisoned").clone()
    }

    /// `code_edit` of `symbol` changed a file, as its step will show.
    pub fn edited(&self, symbol: &str, changed: gathr::steps::Changed) {
        let named = gathr::steps::input(symbol, None).map(|s| s.text);
        let mut edits = self.edits.lock().expect("never poisoned");
        edits.push((named.unwrap_or_default(), changed));
    }
}

/// The tokens of the engines running now.
#[derive(Default)]
pub struct Passes(Mutex<HashMap<String, Caller>>);

impl Passes {
    pub fn caller(&self, token: &str) -> Option<Caller> {
        self.0.lock().expect("never poisoned").get(token).cloned()
    }

    /// Whether a running engine works in `folder` or has its temporary files there, or in a
    /// folder that holds it: it isn't removed then (0034).
    pub fn using(&self, folder: &Path) -> bool {
        let all = self.0.lock().expect("never poisoned");
        let mut used = all
            .values()
            .flat_map(|c| std::iter::once(&c.cwd).chain(&c.scratch));
        used.any(|p| p.starts_with(folder) || folder.starts_with(p))
    }
}

/// Where an engine works: the folder it runs in, where it writes without asking, its temporary
/// files' folder.
pub struct Place {
    pub cwd: PathBuf,
    pub folders: Vec<PathBuf>,
    pub scratch: Option<PathBuf>,
    pub from_before: bool,
}

/// What one engine was given: its token and its briefing's file. Both end when it's dropped,
/// which is when the engine has exited.
pub struct Pass {
    pub token: String,
    pub briefing: PathBuf,
    pub briefing_chars: usize,
    turn: Arc<Mutex<Option<OnTurn>>>,
    edits: Edits,
    passes: Arc<Passes>,
}

impl Pass {
    /// A new token for an engine about to start as `agent` in `chat` at `place`, with its
    /// briefing written where the engine reads it and the agent's own tools don't look: the data
    /// folder.
    pub fn new(
        passes: &Arc<Passes>,
        folder: PathBuf,
        (agent, chat, place): (Option<String>, &str, Place),
        briefing: &str,
    ) -> std::io::Result<Pass> {
        std::fs::create_dir_all(&folder)?;
        let token = gathr::ids::token();
        let file = folder.join(format!("{}.md", gathr::ids::uuid()));
        std::fs::write(&file, briefing)?;
        let turn = Arc::new(Mutex::new(None));
        let edits = Edits::default();
        let caller = Caller {
            agent,
            chat: chat.to_string(),
            cwd: place.cwd,
            folders: place.folders,
            scratch: place.scratch,
            from_before: place.from_before,
            turn: turn.clone(),
            edits: edits.clone(),
        };
        let mut all = passes.0.lock().expect("never poisoned");
        all.insert(token.clone(), caller);
        Ok(Pass {
            token,
            briefing: file,
            briefing_chars: briefing.chars().count(),
            turn,
            edits,
            passes: passes.clone(),
        })
    }

    /// The engine's turn from now, so its tool calls are recorded on that turn's trace.
    pub fn on_turn(&self, on: OnTurn) {
        *self.turn.lock().expect("never poisoned") = Some(on);
    }

    /// The file the `code_edit` step that names `symbol` changed, taken: the first such edit.
    pub fn edit(&self, symbol: &str) -> Option<gathr::steps::Changed> {
        let mut edits = self.edits.lock().expect("never poisoned");
        let at = edits.iter().position(|(named, _)| named == symbol)?;
        Some(edits.remove(at).1)
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        self.passes
            .0
            .lock()
            .expect("never poisoned")
            .remove(&self.token);
        let _ = std::fs::remove_file(&self.briefing);
    }
}

/// An older revision's session holds a `GET /mcp` stream open (Codex's does), carrying only what
/// the server sends unasked, which Gathr never does; rmcp ends it after 300 idle seconds. A stop
/// waited that long for it (G162), so it ends as the service starts stopping. Calls answer on their
/// own requests, which finish as they would.
pub fn until_stop(
    response: axum::response::Response,
    stopping: tokio::sync::watch::Receiver<bool>,
) -> axum::response::Response {
    let (parts, body) = response.into_parts();
    let stopped = Box::pin(async move {
        let mut stopping = stopping;
        let _ = stopping.wait_for(|stop| *stop).await;
    });
    axum::response::Response::from_parts(parts, axum::body::Body::new(UntilStop { body, stopped }))
}

struct UntilStop {
    body: axum::body::Body,
    stopped: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
}

impl axum::body::HttpBody for UntilStop {
    type Data = axum::body::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        if self.stopped.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(None);
        }
        std::pin::Pin::new(&mut self.body).poll_frame(cx)
    }
}
