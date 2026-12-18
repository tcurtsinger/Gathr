//! Settings > Local models: the models on this computer, imported from a file where it lies or
//! downloaded from a public Hugging Face repo into the Models folder.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Extension, Path, Query, State as Extract};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use gathr::event::Event;
use gathr::local::downloads::{self, Listed};
use gathr::local::models::{self, LocalModel};
use serde::Deserialize;
use serde_json::json;

use crate::api::{State, Trace};
use crate::routes::{Answer, Fail, db, fail};

/// Each download under way by its model's id, and each model being removed: while its entry is
/// here, no download of it starts.
pub type Downloads = Mutex<HashMap<String, Arc<Run>>>;

pub struct Run {
    /// What its curl watches.
    stop: Arc<AtomicBool>,
    /// Set by Remove, which then takes the entry out once the files and the row are gone.
    removing: AtomicBool,
    /// True once the download has stopped writing.
    ended: tokio::sync::watch::Sender<bool>,
}

impl Run {
    fn new(ended: bool) -> Arc<Run> {
        Arc::new(Run {
            stop: Arc::new(AtomicBool::new(false)),
            removing: AtomicBool::new(false),
            ended: tokio::sync::watch::Sender::new(ended),
        })
    }
}

pub fn routes() -> Router<Arc<State>> {
    Router::new()
        .route("/api/local/models", get(list).post(import))
        .route("/api/local/models/{id}", delete(remove))
        .route("/api/local/models/{id}/download", post(retry))
        .route("/api/local/models/download", post(download))
        .route("/api/local/repo", get(repo))
}

/// A downloading model also says how many of its bytes are here.
async fn list(Extract(s): Extract<Arc<State>>, Extension(t): Extension<Trace>) -> Answer {
    db(&s, &t, "Models failed", |c| {
        let shown: Vec<_> = models::list(c)?
            .into_iter()
            .map(|m| {
                let done = (m.state == "downloading").then(|| downloads::done(&m));
                let mut row = json!(m);
                row["done"] = json!(done);
                row
            })
            .collect();
        Ok(json!({ "models": shown }))
    })
    .await
}

#[derive(Deserialize)]
struct Import {
    path: String,
}

/// Reads the file's header first, off the async threads: a split model's parts are found beside it.
async fn import(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Json(body): Json<Import>,
) -> Answer {
    let path = std::path::PathBuf::from(body.path.trim());
    let found = tokio::task::spawn_blocking(move || models::read(&path)).await;
    let found = match found {
        Ok(Ok(found)) => found,
        Ok(Err(e)) => {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "Import failed",
                &e.to_string(),
                &t.0,
            ));
        }
        Err(e) => {
            return Err(fail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Import failed",
                &e.to_string(),
                &t.0,
            ));
        }
    };
    let answer = db(&s, &t, "Import failed", move |c| {
        Ok(json!(models::import(c, found)?))
    })
    .await;
    s.chats.publish(json!({ "type": "local_models" }));
    answer
}

#[derive(Deserialize)]
struct Repo {
    repo: String,
}

/// A pasted repo's GGUF models at its latest commit, with where they'd go: what the confirm shows.
async fn repo(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Query(q): Query<Repo>,
) -> Answer {
    let repo = downloads::repo_name(&q.repo).map_err(|e| refused("List failed", e, &t))?;
    let listed = listed(&s, &t, repo, None).await?;
    Ok(Json(json!(listed)))
}

async fn listed(
    s: &Arc<State>,
    t: &Trace,
    repo: String,
    revision: Option<String>,
) -> Result<Listed, Fail> {
    let data = s.data.path().to_path_buf();
    let folder = db(s, t, "List failed", move |c| {
        Ok(json!(models::folder(c, &data)?))
    })
    .await?;
    let folder = std::path::PathBuf::from(folder.0.as_str().unwrap_or_default());
    let listed = tokio::task::spawn_blocking(move || {
        downloads::list(&repo, revision.as_deref(), &folder, &AtomicBool::new(false))
    })
    .await;
    match listed {
        Ok(Ok(listed)) => Ok(listed),
        Ok(Err(e)) => Err(refused("List failed", e, t)),
        Err(e) => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "List failed",
            &e.to_string(),
            &t.0,
        )),
    }
}

/// A refusal is the person's to fix (400); anything else is Gathr's or the network's (502).
fn refused(error: &'static str, e: gathr::Error, t: &Trace) -> Fail {
    let code = match e {
        gathr::Error::Refused(_) => StatusCode::BAD_REQUEST,
        _ => StatusCode::BAD_GATEWAY,
    };
    fail(code, error, &e.to_string(), &t.0)
}

#[derive(Deserialize)]
struct Download {
    repo: String,
    /// The commit the confirm named: the files are listed again at it, never at a newer one.
    revision: String,
    /// The model's first file, as the list named it.
    file: String,
    /// Where the confirm said it would go.
    folder: String,
}

async fn download(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Json(body): Json<Download>,
) -> Answer {
    let repo = downloads::repo_name(&body.repo).map_err(|e| refused("Download failed", e, &t))?;
    if body.revision.len() != 40 || !body.revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        let why = "Revision must be a full commit hash";
        return Err(fail(StatusCode::BAD_REQUEST, "Download failed", why, &t.0));
    }
    let listed = listed(&s, &t, repo, Some(body.revision)).await?;
    let Some(choice) = listed.files.iter().find(|c| c.file == body.file).cloned() else {
        let why = format!("Not in {}: {}", listed.repo, body.file);
        return Err(fail(StatusCode::BAD_REQUEST, "Download failed", &why, &t.0));
    };
    if listed.folder != std::path::Path::new(&body.folder) {
        let why = "Models folder changed: confirm again";
        return Err(fail(StatusCode::CONFLICT, "Download failed", why, &t.0));
    }
    let answer = db(&s, &t, "Download failed", move |c| {
        Ok(json!(downloads::begin(c, &listed, &choice)?))
    })
    .await?;
    if let Ok(model) = serde_json::from_value::<Started>(answer.0.clone()) {
        start(&s, model.id);
    }
    s.chats.publish(json!({ "type": "local_models" }));
    Ok(answer)
}

#[derive(Deserialize)]
struct Started {
    id: String,
}

/// A failed download tried again, from where it stopped.
async fn retry(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(id): Path<String>,
) -> Answer {
    let again = id.clone();
    let answer = db(&s, &t, "Download failed", move |c| {
        match models::get(c, &again)? {
            Some(m) if m.source == "hf" && m.state != "ready" => {
                downloads::set_state(c, &again, "downloading")?;
                Ok(json!(models::get(c, &again)?))
            }
            Some(m) => Err(gathr::Error::Refused(format!(
                "Not a failed download: {}",
                m.name
            ))),
            None => Err(gathr::Error::Refused("No such model".into())),
        }
    })
    .await?;
    start(&s, id);
    s.chats.publish(json!({ "type": "local_models" }));
    Ok(answer)
}

/// The downloads left under way when the service last stopped, carried on.
pub async fn resume(s: Arc<State>) {
    let left = s.writer.call(|c| models::list(c)).await;
    for model in left.and_then(Result::ok).unwrap_or_default() {
        if model.state == "downloading" {
            start(&s, model.id);
        }
    }
}

/// Downloads the model on a blocking thread, telling every window its progress each second.
/// Shutdown stops it with the model left downloading, to carry on at the next start; Remove
/// stops it and deletes its files once it has ended.
fn start(s: &Arc<State>, id: String) {
    let run = Run::new(false);
    {
        let mut running = s.downloads.lock().unwrap_or_else(|e| e.into_inner());
        if running.contains_key(&id) {
            return;
        }
        running.insert(id.clone(), run.clone());
    }
    let s = s.clone();
    tokio::spawn(async move {
        let event = downloaded(&s, &id, &run.stop).await;
        run.ended.send_replace(true);
        let mut running = s.downloads.lock().unwrap_or_else(|e| e.into_inner());
        if !run.removing.load(Ordering::Relaxed) {
            running.remove(&id);
        }
        drop(running);
        if let Some(event) = event {
            s.writer.record(event);
        }
        s.chats.publish(json!({ "type": "local_models" }));
    });
}

/// The download run to its end, and the model saved ready or failed; its event.
async fn downloaded(s: &State, id: &str, stop: &Arc<AtomicBool>) -> Option<Event> {
    let read = id.to_string();
    let model = s.writer.call(move |c| models::get(c, &read)).await;
    let Some(Ok(Some(model))) = model else {
        return None;
    };
    let ended = fetched(s, &model, stop).await;
    let id = id.to_string();
    let event = Event::point("gathr.local.download")
        .attr("model", id.as_str())
        .attr("bytes", model.bytes);
    let event = match ended {
        Ok(metadata) => {
            let done = id.clone();
            let saved = s
                .writer
                .call(move |c| downloads::finish(c, &done, &metadata))
                .await;
            match saved {
                Some(Ok(_)) => event.ok(),
                _ => event.error("not_saved"),
            }
        }
        Err(_) if stop.load(Ordering::Relaxed) => event.error("stopped"),
        Err(why) => {
            let failed = id.clone();
            let _ = s
                .writer
                .call(move |c| downloads::set_state(c, &failed, "failed"))
                .await;
            event.error("failed").attr("why", why)
        }
    };
    Some(event)
}

/// The files downloaded and checked, then their header read; or why not.
async fn fetched(
    s: &State,
    model: &LocalModel,
    stop: &Arc<AtomicBool>,
) -> Result<serde_json::Value, String> {
    let (work, flag) = (model.clone(), stop.clone());
    let work = tokio::task::spawn_blocking(move || {
        downloads::download(&work, &flag)?;
        let first = work.paths().into_iter().next().ok_or("it has no files")?;
        gathr::local::gguf::metadata(&first).map_err(|e| e.to_string())
    });
    tokio::pin!(work);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut stopping = false;
    loop {
        tokio::select! {
            ended = &mut work => return ended.unwrap_or_else(|e| Err(e.to_string())),
            _ = tick.tick() => {
                let done = downloads::done(model);
                s.chats.publish(json!({
                    "type": "local_download", "id": model.id, "done": done, "bytes": model.bytes,
                }));
            }
            () = s.stopped(), if !stopping => {
                stopping = true;
                stop.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// An agent's model is never taken from under it (409). A model Gathr downloaded goes with its
/// files, a download under way stopped first; an imported model's files stay.
async fn remove(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(id): Path<String>,
) -> Answer {
    let read = id.clone();
    let _: Json<serde_json::Value> = db(&s, &t, "Remove failed", move |c| {
        let used: Option<String> = rusqlite::OptionalExtension::optional(c.query_row(
            "SELECT name FROM agents WHERE model = ?1 AND removed_ts IS NULL",
            [&read],
            |r| r.get(0),
        ))?;
        if let Some(agent) = used {
            return Err(gathr::Error::Refused(format!("{agent} uses it")));
        }
        Ok(serde_json::Value::Null)
    })
    .await?;
    // The model stays listed, and no download of it starts, until its files are gone: a new
    // download of the same file never meets this one's cleanup.
    let run = {
        let mut running = s.downloads.lock().unwrap_or_else(|e| e.into_inner());
        let run = running.entry(id.clone()).or_insert_with(|| Run::new(true));
        run.removing.store(true, Ordering::Relaxed);
        run.stop.store(true, Ordering::Relaxed);
        run.clone()
    };
    let _ = run.ended.subscribe().wait_for(|ended| *ended).await;
    let read = id.clone();
    let found = s.writer.call(move |c| models::get(c, &read)).await;
    if let Some(Ok(Some(model))) = found {
        let _ = tokio::task::spawn_blocking(move || downloads::delete_files(&model)).await;
    }
    let gone = id.clone();
    let answer = db(&s, &t, "Remove failed", move |c| {
        Ok(json!({ "removed": models::remove(c, &gone)? }))
    })
    .await;
    s.downloads
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
    s.chats.publish(json!({ "type": "local_models" }));
    answer
}
