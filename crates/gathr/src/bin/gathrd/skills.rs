//! Skills for the Plugins screen (`gathr::skills`): read from the Skills folder each time they're
//! asked for, and changed there. Each change is sent live as `skills`.

use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Path, Query, State as Extract};
use axum::routing::{get, post};
use axum::{Json, Router};
use gathr::{Error, files, skills};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{State, Trace};
use crate::routes::{Answer, db};

pub fn routes() -> Router<Arc<State>> {
    let most = DefaultBodyLimit::max(files::MOST);
    Router::new()
        .route("/api/skills", get(list).post(add).layer(most))
        .route("/api/skills/{name}", get(one).patch(change).delete(remove))
        .route("/api/skills/{name}/files", post(add_file).layer(most))
        .route("/api/skills/{name}/open", post(open))
}

/// The Skills folder and every skill in it.
fn listed(conn: &Connection, dir: &FilePath) -> Result<Value, Error> {
    Ok(json!({ "folder": dir, "skills": every(conn, dir)? }))
}

/// Every skill, each with the AI app outside Gathr that added it, if one did.
fn every(conn: &Connection, dir: &FilePath) -> Result<Vec<Value>, Error> {
    let found = skills::list(dir, &skills::off(conn)?);
    found.iter().map(|skill| with_app(conn, skill)).collect()
}

fn with_app(conn: &Connection, skill: &skills::Skill) -> Result<Value, Error> {
    let mut shown = json!(skill);
    shown["added_by"] = json!(gathr::added_by::of(conn, "skill", &skill.name)?);
    Ok(shown)
}

/// One skill, Gathr's own included, with its SKILL.md's text after the front matter.
fn shown(conn: &Connection, dir: &FilePath, name: &str) -> Result<Value, Error> {
    let listed = skills::list(dir, &skills::off(conn)?);
    let Some(skill) = listed.iter().find(|s| s.name == name) else {
        return Err(Error::Refused(format!("There's no skill {name}")));
    };
    let mut shown = with_app(conn, skill)?;
    shown["text"] = json!(skills::text(&skill.path));
    Ok(shown)
}

/// Runs `work` on the Skills folder: on success, an open window is told.
async fn on_skills(
    s: &Arc<State>,
    t: &Trace,
    error: &'static str,
    change: bool,
    work: impl FnOnce(&Connection, &FilePath) -> Result<Value, Error> + Send + 'static,
) -> Answer {
    let data = s.data.path().to_path_buf();
    let answer = db(s, t, error, move |conn| {
        work(conn, &skills::folder(conn, &data)?)
    })
    .await;
    if change && answer.is_ok() {
        let _ = s.chats.live.send(json!({ "type": "skills" }));
    }
    answer
}

/// The Skills folder, for work done off the writer's thread.
async fn folder(s: &State) -> Result<PathBuf, Error> {
    let data = s.data.path().to_path_buf();
    let dir = s.writer.call(move |c| skills::folder(c, &data)).await;
    dir.unwrap_or_else(|| Err(Error::Other("the database didn't answer".into())))
}

async fn list(Extract(s): Extract<Arc<State>>, Extension(t): Extension<Trace>) -> Answer {
    on_skills(&s, &t, "Skills failed", false, listed).await
}

async fn one(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(name): Path<String>,
) -> Answer {
    on_skills(&s, &t, "Skill failed", false, move |c, dir| {
        shown(c, dir, &name)
    })
    .await
}

#[derive(Deserialize)]
struct FromFile {
    /// A single Markdown file's name, its text the body; without it or `zip`, the body is a `New`.
    file: Option<String>,
    /// A zipped skill's file name, the zip the body.
    zip: Option<String>,
}

#[derive(Deserialize)]
struct New {
    name: String,
    description: String,
    text: String,
}

/// A new skill: written from a name, a description and its text, from one Markdown file, or
/// unpacked from a zip.
async fn add(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Query(q): Query<FromFile>,
    body: Bytes,
) -> Answer {
    let dir = folder(&s).await;
    // Unpacking a zip is no work for the writer's thread: the skill is written off it, then shown.
    let written = tokio::task::spawn_blocking(move || {
        let dir = dir?;
        Ok::<_, Error>(match (q.file, q.zip) {
            (Some(file), _) => skills::add_single(&dir, &file, &body)?,
            (None, Some(zip)) => skills::add_zip(&dir, &zip, &body)?,
            (None, None) => {
                let new: New = serde_json::from_slice(&body)?;
                skills::create(&dir, &new.name, &new.description, &new.text)?;
                new.name
            }
        })
    });
    let written = written
        .await
        .unwrap_or_else(|e| Err(Error::Other(e.to_string())));
    on_skills(&s, &t, "Add failed", true, move |c, dir| {
        shown(c, dir, &written?)
    })
    .await
}

#[derive(Deserialize)]
struct Change {
    enabled: bool,
}

async fn change(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(name): Path<String>,
    Json(body): Json<Change>,
) -> Answer {
    on_skills(&s, &t, "Save failed", true, move |c, dir| {
        shown(c, dir, &name)?;
        skills::set_enabled(c, &name, body.enabled)?;
        shown(c, dir, &name)
    })
    .await
}

/// Deletes the skill's folder; a skill of that name added later starts enabled.
async fn remove(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(name): Path<String>,
) -> Answer {
    on_skills(&s, &t, "Remove failed", true, move |c, dir| {
        skills::remove(dir, &name)?;
        skills::set_enabled(c, &name, true)?;
        gathr::added_by::forget(c, "skill", &name)?;
        listed(c, dir)
    })
    .await
}

#[derive(Deserialize)]
struct File {
    /// Its path inside the skill.
    path: String,
    /// The first of a new skill's files: its folder is made, and refused if it's there.
    #[serde(default)]
    new: bool,
}

/// One file of a skill added from a folder, the window sending them one by one.
async fn add_file(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(name): Path<String>,
    Query(q): Query<File>,
    body: Bytes,
) -> Answer {
    let dir = folder(&s).await;
    // The file is written off the writer's thread.
    let written = tokio::task::spawn_blocking(move || {
        skills::add_file(&dir?, &name, &q.path, &body, q.new)?;
        Ok::<_, Error>(name)
    });
    let written = written
        .await
        .unwrap_or_else(|e| Err(Error::Other(e.to_string())));
    on_skills(&s, &t, "Add failed", true, move |_, _| {
        Ok(json!({ "name": written? }))
    })
    .await
}

/// Opens the skill's folder in the system's file manager, for the desktop window.
async fn open(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(name): Path<String>,
) -> Answer {
    on_skills(&s, &t, "Open failed", false, move |_, dir| {
        let path = skills::path(dir, &name)?;
        gathr::platform::open_folder(&path).map_err(Error::Other)?;
        Ok(json!({ "opened": path }))
    })
    .await
}
