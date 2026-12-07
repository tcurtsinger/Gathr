//! What a paired computer reaches (the owner's pick, 2026-12-07): the chats whose Remote control switch is on, with
//! their terminals, and what its page reads to draw one. Anything else is refused, and the live socket carries only
//! those chats' events. The Browser tab's one browser serves every chat, so it stays this computer's.

use std::collections::HashSet;

use axum::http::{Method, StatusCode};
use serde_json::Value;

use crate::api::State;

/// What the framed chat's page reads before it draws: lists that name no chat, and the live socket (filtered).
const READ: [&str; 10] = [
    "/health",
    "/api/app",
    "/api/settings",
    "/api/agents",
    "/api/accounts",
    "/api/projects",
    "/api/pauses",
    "/api/remote",
    "/api/remote/shared",
    "/api/live",
];

/// The events the live socket sends a paired computer that name no chat: those its page reads `READ` again on.
const TOLD: [&str; 7] = [
    "app", "accounts", "agents", "project", "pauses", "remote", "lagged",
];

const REFUSED: (StatusCode, &str) = (
    StatusCode::FORBIDDEN,
    "not a chat shared with this computer",
);

/// What a paired computer's request needs, to go on.
#[derive(Debug, PartialEq)]
enum Needs {
    Nothing,
    Chat(String),
    QuestionOf(i64),
    Refused,
}

/// The page's files and a sealed page under `/view/` are no one's to keep; `GET /api/chats` answers it with the
/// shared chats only.
fn needs(method: &Method, path: &str) -> Needs {
    if !path.starts_with("/api/") && path != "/health" {
        return Needs::Nothing;
    }
    let get = *method == Method::GET;
    if (get && (READ.contains(&path) || path == "/api/chats"))
        || (*method == Method::POST && path == "/api/ui/events")
    {
        return Needs::Nothing;
    }
    let parts: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
    match parts[..] {
        // The switch stays this computer's.
        ["chats", _, "remote", ..] => Needs::Refused,
        ["chats", chat, ..] if !chat.is_empty() => Needs::Chat(chat.to_string()),
        ["questions", id, ..] => id.parse().map_or(Needs::Refused, Needs::QuestionOf),
        _ => Needs::Refused,
    }
}

/// Whether a paired computer's request reaches what it asks for (`needs`).
pub async fn reaches(
    s: &State,
    method: &Method,
    path: &str,
) -> Result<(), (StatusCode, &'static str)> {
    let chat = match needs(method, path) {
        Needs::Nothing => return Ok(()),
        Needs::Refused => return Err(REFUSED),
        Needs::Chat(chat) => Some(chat),
        Needs::QuestionOf(id) => {
            let of = move |c: &mut rusqlite::Connection| {
                c.query_row("SELECT chat_id FROM questions WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
            };
            s.writer.call(of).await.and_then(Result::ok)
        }
    };
    match chat {
        Some(chat) if reachable(s).await.contains(&chat) => Ok(()),
        _ => Err(REFUSED),
    }
}

/// The chats a paired computer may open now.
pub async fn reachable(s: &State) -> HashSet<String> {
    let read = s.writer.call(|c| gathr::remote::reachable(c)).await;
    read.and_then(Result::ok).unwrap_or_default()
}

/// Whether the live socket tells a paired computer this event: one of a chat it may open, or one its page reads
/// again on. A change to a switch or an archive reads the chats again first.
pub async fn told(s: &State, event: &Value, reachable: &mut HashSet<String>) -> bool {
    let kind = event["type"].as_str().unwrap_or_default();
    if ["chat", "chat_remote"].contains(&kind) {
        *reachable = self::reachable(s).await;
    }
    match event["chat"].as_str() {
        Some(chat) => reachable.contains(chat),
        None => TOLD.contains(&kind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paired_computer_reaches_only_a_chat_and_what_draws_it() {
        let (get, post) = (Method::GET, Method::POST);
        for path in [
            "/",
            "/assets/a.js",
            "/view/k/index.html",
            "/health",
            "/api/agents",
            "/api/chats",
            "/api/live",
        ] {
            assert_eq!(needs(&get, path), Needs::Nothing, "{path}");
        }
        assert_eq!(needs(&post, "/api/ui/events"), Needs::Nothing);
        assert_eq!(needs(&get, "/api/chats/c1"), Needs::Chat("c1".into()));
        assert_eq!(
            needs(&post, "/api/chats/c1/messages"),
            Needs::Chat("c1".into())
        );
        assert_eq!(
            needs(&get, "/api/chats/c1/terminals"),
            Needs::Chat("c1".into())
        );
        assert_eq!(
            needs(&post, "/api/questions/7/answer"),
            Needs::QuestionOf(7)
        );
        for (method, path) in [
            (&post, "/api/chats/c1/remote"),
            (&post, "/api/chats"),
            (&post, "/api/agents"),
            (&get, "/api/browser"),
            (&get, "/api/designs"),
            (&get, "/api/schedules"),
            (&get, "/api/memory"),
            (&post, "/api/pauses/stop"),
            (&post, "/api/remote/code"),
            (&post, "/api/questions/x/answer"),
        ] {
            assert_eq!(needs(method, path), Needs::Refused, "{path}");
        }
    }
}
