//! A chat's agents, roles and project folder through the API (0013, 0028), until F8's screens.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Path, State as Extract};
use axum::http::StatusCode;
use gathr::event::Event;
use gathr::platform::env;
use gathr::team::{self, Role};
use gathr::{agents, store, worktree};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{State, Trace};
use crate::routes::{Answer, Fail, fail};

#[derive(Deserialize)]
pub struct Seat {
    pub agent: String,
    pub role: String,
}

#[derive(Deserialize)]
pub struct NewChat {
    title: Option<String>,
    /// The project it's made in: its folder and team are copied (F8b).
    project: Option<String>,
    members: Option<Vec<Seat>>,
    /// The assistant's own chat, made by its first message; the one there is, if there is.
    #[serde(default)]
    assistant: bool,
}

pub async fn create(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Json(body): Json<NewChat>,
) -> Answer {
    const ERROR: &str = "New chat failed";
    if body.assistant {
        let made = s.writer.call(gathr::assistant::make_chat).await;
        if let Some(Err(gathr::Error::Refused(why))) = &made {
            return Err(fail(StatusCode::CONFLICT, ERROR, why, &t.0));
        }
        let chat = written(&t, made, ERROR)?;
        s.chats
            .publish(json!({ "type": "chat", "chat": chat["id"], "change": "created" }));
        return Ok(Json(chat));
    }
    let in_project = match body.project {
        Some(id) => Some(crate::projects::find(&s, &t, &id, ERROR).await?),
        None => None,
    };
    let seats = match (&in_project, body.members) {
        (Some(p), _) => Some(
            p.members
                .iter()
                .map(|m| (m.agent.clone(), m.role))
                .collect(),
        ),
        (None, Some(seats)) => Some(checked(&s, &t, (seats, &[]), ERROR).await?),
        (None, None) => None,
    };
    let title = body.title.unwrap_or_else(|| store::UNTITLED.into());
    let made = s
        .writer
        .call(move |conn| {
            let at = in_project
                .as_ref()
                .map(|p| (p.id.as_str(), p.folder.as_str()));
            let at = (at.map(|a| a.0), at.map(|a| a.1));
            let chat = store::create_chat(conn, &title, at)?;
            if let Some(seats) = &seats {
                team::set_members(conn, chat["id"].as_str().unwrap_or_default(), seats)?;
            }
            Ok::<_, gathr::Error>((chat, seats))
        })
        .await;
    let (chat, seats) = written(&t, made, ERROR)?;
    if let Some(seats) = seats {
        record(&s, &t, chat["id"].as_str().unwrap_or_default(), &seats);
    }
    // Every window, so one open before it shows the chat in its sidebar.
    s.chats
        .publish(json!({ "type": "chat", "chat": chat["id"], "change": "created" }));
    Ok(Json(chat))
}

#[derive(Deserialize)]
pub struct Change {
    members: Option<Vec<Seat>>,
    project: Option<String>,
    /// The person's rename, which is final: the background model never names the chat after it.
    title: Option<String>,
}

/// Replaces the chat's agents, puts a chat with no messages yet in a project, copying its folder
/// and team, or renames it. Once a chat has messages its folder stays as it was (0013).
pub async fn change(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(chat): Path<String>,
    Json(body): Json<Change>,
) -> Answer {
    const ERROR: &str = "Save failed";
    crate::routes::known(&s, &t, &chat).await?;
    let members = match (body.members, body.project, body.title) {
        (Some(members), None, None) => members,
        (None, Some(project), None) => return put_in(&s, &t, &chat, &project).await,
        (None, None, Some(title)) => return rename(&s, &t, &chat, &title).await,
        _ => return Err(bad(&t, ERROR, "send members, a project or a title")),
    };
    let seats = checked(&s, &t, (members, &[]), ERROR).await?;
    let (id, saved) = (chat.clone(), seats.clone());
    let changed = s
        .writer
        .call(move |conn| {
            team::set_members(conn, &id, &saved)?;
            team::members(conn, &id)
        })
        .await;
    let members = written(&t, changed, ERROR)?;
    changed_to(&s, &t, &chat, &seats, &members);
    Ok(Json(json!({ "chat": chat, "members": members })))
}

/// Not one transaction, but safe to send again: the chat has no turns until it's sent to.
async fn put_in(s: &State, t: &Trace, chat: &str, project: &str) -> Answer {
    const ERROR: &str = "Save failed";
    let p = crate::projects::find(s, t, project, ERROR).await?;
    let seats: Vec<(String, Role)> = p
        .members
        .iter()
        .map(|m| (m.agent.clone(), m.role))
        .collect();
    let (id, saved, at) = (
        chat.to_string(),
        seats.clone(),
        (p.id.clone(), p.folder.clone()),
    );
    let done = s
        .writer
        .call(move |conn| {
            store::put_in_project(conn, &id, (&at.0, &at.1))?;
            team::set_members(conn, &id, &saved)?;
            team::members(conn, &id)
        })
        .await;
    if let Some(Err(gathr::Error::Refused(why))) = &done {
        return Err(fail(StatusCode::CONFLICT, ERROR, why, &t.0));
    }
    let members = written(t, done, ERROR)?;
    changed_to(s, t, chat, &seats, &members);
    Ok(Json(
        json!({ "chat": chat, "project": p.id, "folder": p.folder, "members": members }),
    ))
}

/// An archived chat too. Every window reloads its lists, as after any change to a chat.
async fn rename(s: &State, t: &Trace, chat: &str, title: &str) -> Answer {
    const ERROR: &str = "Rename failed";
    let (id, title) = (chat.to_string(), title.to_string());
    let done = s
        .writer
        .call(move |conn| gathr::titles::rename(conn, &id, &title))
        .await;
    if let Some(Err(gathr::Error::Refused(why))) = &done {
        return Err(fail(StatusCode::CONFLICT, ERROR, why, &t.0));
    }
    let title = written(t, done, ERROR)?;
    let event = Event::point("gathr.chat.rename").trace(&t.0).chat(chat);
    s.writer.record(event.ok());
    s.chats
        .publish(json!({ "type": "chat", "chat": chat, "change": "renamed" }));
    Ok(Json(json!({ "chat": chat, "title": title })))
}

/// A send added an agent: the change is recorded and goes out live.
pub fn changed(s: &State, t: &Trace, chat: &str, members: Vec<team::Member>) {
    let seats: Vec<(String, Role)> = members.iter().map(|m| (m.agent.clone(), m.role)).collect();
    changed_to(s, t, chat, &seats, &members);
}

/// The assistant's chat's new lines, live: an agent joined or left.
pub fn stayed(chats: &crate::chats::Chats, chat: &str, stays: Vec<Value>) {
    for stay in stays {
        chats.publish(json!({ "type": "stay", "chat": chat, "stay": stay }));
    }
}

/// The assistant takes its chat over, after the assistant changed: told live as any team change.
pub async fn take_over(s: &State, t: &Trace) {
    match s.writer.call(gathr::assistant::take_over).await {
        Some(Ok(Some(taken))) => {
            changed(s, t, &taken.chat, taken.members);
            stayed(&s.chats, &taken.chat, taken.stays);
        }
        Some(Err(e)) => {
            let event = Event::point("gathr.chat.members").trace(&t.0);
            s.writer
                .record(event.error("sqlite").attr("why", e.to_string()));
        }
        _ => {}
    }
}

fn changed_to(
    s: &State,
    t: &Trace,
    chat: &str,
    seats: &[(String, Role)],
    members: &[team::Member],
) {
    record(s, t, chat, seats);
    s.chats
        .publish(json!({ "type": "members", "chat": chat, "members": members }));
    // An agent that left has its schedules here disabled.
    s.chats.publish(json!({ "type": "schedules" }));
}

/// Each member's worktree folder, once it has one: as recorded when it was made (0034), else
/// where worktrees were made before.
pub fn with_folders(
    conn: &rusqlite::Connection,
    data: &std::path::Path,
    chat: &str,
    history: &mut Value,
) -> Result<(), gathr::Error> {
    let Some(members) = history["members"].as_array_mut() else {
        return Ok(());
    };
    for member in members {
        let agent = member["agent"].as_str().unwrap_or_default();
        let recorded = gathr::folders::workspace(conn, chat, agent)?;
        let folder = recorded.unwrap_or_else(|| worktree::old_folder(data, chat, agent));
        if folder.join(".git").exists() {
            member["folder"] = json!(folder.display().to_string());
        }
    }
    Ok(())
}

/// The seats as roles, once the rules hold and every agent exists, but those named in `new`: agents still to be added.
pub async fn checked(
    s: &State,
    t: &Trace,
    (seats, new): (Vec<Seat>, &[String]),
    error: &'static str,
) -> Result<Vec<(String, Role)>, Fail> {
    let mut team = Vec::new();
    for seat in seats {
        let Some(role) = Role::named(&seat.role) else {
            let why = format!(
                "{} isn't a role: supervisor (the lead) or member",
                seat.role
            );
            return Err(bad(t, error, &why));
        };
        team.push((seat.agent, role));
    }
    if let Some(why) = team::refused(&team) {
        return Err(bad(t, error, why));
    }
    let ids: Vec<String> = (team.iter().map(|(a, _)| a.clone()))
        .filter(|a| !new.contains(a))
        .collect();
    let missing = s
        .writer
        .call(move |conn| {
            for id in ids {
                if agents::get(conn, &id)?.is_none() {
                    return Ok(Some(id));
                }
            }
            Ok::<_, gathr::Error>(None)
        })
        .await;
    match written(t, missing, error)? {
        Some(id) => Err(bad(t, error, &format!("no agent {id}"))),
        None => Ok(team),
    }
}

/// The project's top folder: it must be a git repository.
pub async fn project(
    t: &Trace,
    dir: &std::path::Path,
    error: &'static str,
) -> Result<String, Fail> {
    top_level(dir).await.map_err(|why| bad(t, error, &why))
}

/// As `project`, but when `init` a folder that isn't there is made, with any missing above it, and one that isn't in a
/// git repository is made one (0028).
pub async fn project_made(
    t: &Trace,
    dir: &std::path::Path,
    init: bool,
    error: &'static str,
) -> Result<String, Fail> {
    if init && dir.is_absolute() {
        if new_folder(dir) {
            std::fs::create_dir_all(dir)
                .map_err(|why| bad(t, error, &format!("the folder wasn't made: {why}")))?;
        }
        let vars = vars().await;
        worktree::init(dir, &vars)
            .await
            .map_err(|why| bad(t, error, &format!("git wasn't set up: {why}")))?;
    }
    project(t, dir, error).await
}

/// Whether `dir` is a folder, and whether it's in a git repository: New project's Folder row.
pub async fn checked_folder(dir: &std::path::Path) -> (bool, bool) {
    if !dir.is_absolute() || !dir.is_dir() {
        return (false, false);
    }
    (true, worktree::in_repo(dir, &vars().await).await)
}

/// Whether `dir` is a full path with nothing there yet: a folder `project_made` makes.
pub fn new_folder(dir: &std::path::Path) -> bool {
    dir.is_absolute() && !dir.exists()
}

/// The person's variables as a new shell has them, for git.
async fn vars() -> env::Vars {
    let fresh = tokio::task::spawn_blocking(|| env::fresh(std::env::vars_os().collect())).await;
    fresh
        .map(|f| f.vars)
        .unwrap_or_else(|_| std::env::vars_os().collect())
}

/// The top folder of the git repository `dir` is in, or why it can't be a project's folder.
pub async fn top_level(dir: &std::path::Path) -> Result<String, String> {
    if !dir.is_absolute() {
        return Err("Use a full path".into());
    }
    let vars = vars().await;
    let top = worktree::top_level(dir, &vars).await?;
    Ok(top.display().to_string())
}

/// Records the chat's new team (0013: a role change is an event).
fn record(s: &State, t: &Trace, chat: &str, seats: &[(String, Role)]) {
    let team: Vec<Value> = seats
        .iter()
        .map(|(agent, role)| json!({ "agent": agent, "role": role }))
        .collect();
    let event = Event::point("gathr.chat.members")
        .trace(&t.0)
        .chat(chat)
        .ok();
    s.writer.record(event.attr("members", Value::Array(team)));
}

pub fn bad(t: &Trace, error: &'static str, why: &str) -> Fail {
    fail(StatusCode::BAD_REQUEST, error, why, &t.0)
}

pub fn written<T>(
    t: &Trace,
    done: Option<Result<T, gathr::Error>>,
    error: &'static str,
) -> Result<T, Fail> {
    match done {
        Some(Ok(value)) => Ok(value),
        Some(Err(e)) => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            error,
            &e.to_string(),
            &t.0,
        )),
        None => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            error,
            "the database didn't answer",
            &t.0,
        )),
    }
}
