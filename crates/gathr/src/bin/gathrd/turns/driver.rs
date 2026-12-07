//! The three protocols at the turn boundary. Process ownership stays shared.
use gathr::antigravity::acp;
use gathr::claude::frames::{self, Frame};
use gathr::codex::rpc::{Opening, Read, Session};
use serde_json::Value;

#[derive(Default)]
pub enum Driver {
    #[default]
    Claude,
    Codex(Box<Session>),
    Antigravity(Box<acp::Session>),
}

impl Driver {
    pub fn codex(opening: Opening) -> (Self, Value) {
        let (session, first) = Session::open(opening);
        (Self::Codex(Box::new(session)), first)
    }
    pub fn antigravity(opening: acp::Opening) -> (Self, Value) {
        let (session, first) = acp::Session::open(opening);
        (Self::Antigravity(Box::new(session)), first)
    }
    pub fn read(&mut self, value: &Value) -> Read {
        match self {
            Self::Claude => Read {
                frames: frames::read(value),
                send: Vec::new(),
            },
            Self::Codex(session) => session.read(value),
            Self::Antigravity(session) => session.read(value),
        }
    }
    pub fn user(&mut self, text: &str) -> Option<Value> {
        match self {
            Self::Claude => Some(frames::user(text)),
            Self::Codex(session) => session.user(text),
            Self::Antigravity(session) => session.user(text),
        }
    }
    /// Compacts the conversation: Claude Code's `/compact`, Codex's own request. Antigravity's is not tried, so
    /// a compaction never reaches it (`cannot_compact`).
    pub fn compact(&mut self) -> Option<Value> {
        match self {
            Self::Claude => Some(frames::user("/compact")),
            Self::Codex(session) => session.compact(),
            Self::Antigravity(_) => None,
        }
    }
    pub fn interrupt(&mut self, id: &str) -> Vec<Value> {
        match self {
            Self::Claude => vec![frames::interrupt(id)],
            Self::Codex(session) => session.interrupt().into_iter().collect(),
            Self::Antigravity(session) => session.interrupt(),
        }
    }
    /// Whether the engine drops the messages sent into a turn that Stop ended: Antigravity's driver does, so Gathr
    /// queues them as turns of their own. Claude Code and Codex are left to read them as they do.
    pub fn dropped_on_stop(&self) -> bool {
        matches!(self, Self::Antigravity(_))
    }
    pub fn approval(&mut self, id: &str, allow: bool, input: &Value) -> Option<Value> {
        match self {
            Self::Claude => Some(frames::approval(id, allow, input)),
            Self::Codex(session) => session.approval(id, allow),
            Self::Antigravity(session) => session.approval(id, allow),
        }
    }
    pub fn needs_recovery(frames: &[Frame]) -> bool {
        frames.iter().any(|f| match f {
            Frame::EngineError { kind, .. } => matches!(
                kind.as_str(),
                "initialize" | "thread" | "engine_version" | "models" | "turn" | "steer"
            ),
            _ => false,
        })
    }
}
