//! Settings > General: `/api/settings`, as the person reads and changes it.

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{Extension, State as Extract};
use axum::http::StatusCode;
use axum::routing::get;
use gathr::event::Event;
use gathr::{assistant, folders};
use serde::Deserialize;
use serde_json::json;

use crate::api::{State, Trace};
use crate::routes::{Answer, db, fail};

pub fn routes() -> Router<Arc<State>> {
    Router::new()
        .route("/api/settings", get(settings).patch(change_settings))
        .route("/api/settings/background", get(crate::naming::listed))
}

/// The background model the person picked.
#[derive(Deserialize)]
struct Picked {
    account: String,
    model: String,
}

/// Settings > General: the agent folder (0034), the hand-off limit, Auto-compact, the person's name,
/// their assistant and Keep awake; and for Settings > Connect, what an AI app on this PC runs.
async fn settings(Extract(s): Extract<Arc<State>>, Extension(t): Extension<Trace>) -> Answer {
    let data = s.data.path().to_path_buf();
    let shown = db(&s, &t, "Settings failed", move |c| shown(c, &data)).await?;
    Ok(with_connect(&s, shown))
}

/// The settings with what an AI app on this PC runs to connect to this service (`gathr connect`): Gathr's command line
/// and its arguments, with this data folder when it isn't the system's own (a dev service's). Null when there's no
/// command line to run.
fn with_connect(s: &State, Json(mut shown): Json<serde_json::Value>) -> Json<serde_json::Value> {
    shown["connect"] = json!(gathr::launch::command_line(&s.data).map(|program| {
        let default = gathr::platform::default_data_dir();
        let mut args = Vec::new();
        if gathr::launch::folder_key(s.data.path(), &default).is_some() {
            args.extend(["--data".to_string(), s.data.path().display().to_string()]);
        }
        args.push("connect".to_string());
        json!({ "program": program, "args": args })
    }));
    Json(shown)
}

#[derive(Deserialize, Default)]
struct Change {
    agent_folder: Option<String>,
    /// Set to a number, or `null` for no limit; left out, unchanged.
    #[serde(default, deserialize_with = "present")]
    handoff_limit: Option<Option<i64>>,
    /// Auto-compact (K3): one of 200000 to 500000, or `null` for each engine's own; left out, unchanged.
    #[serde(default, deserialize_with = "present")]
    auto_compact: Option<Option<i64>>,
    /// What agents call the person, or `null` for nothing; left out, unchanged.
    #[serde(default, deserialize_with = "present")]
    person_name: Option<Option<String>>,
    /// The assistant's agent id, never `null`; left out, unchanged.
    #[serde(default, deserialize_with = "not_null")]
    assistant: Option<String>,
    /// The background model, or `null` for Gathr's own pick; left out, unchanged.
    #[serde(default, deserialize_with = "present")]
    background_model: Option<Option<Picked>>,
    /// Keep awake: whether the system stays awake while agents work; left out, unchanged.
    keep_awake: Option<bool>,
    /// Where models download to, or `null` for the data folder's `models`; left out, unchanged.
    #[serde(default, deserialize_with = "present")]
    models_folder: Option<Option<String>>,
    #[serde(default, deserialize_with = "not_null")]
    local_pause_apps: Option<Vec<String>>,
    #[serde(default, deserialize_with = "not_null")]
    local_idle_seconds: Option<u32>,
}

/// A field that, when there, has a value: `null` is refused as a wrong type.
fn not_null<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// A field that's there, `null` included, apart from one that's left out.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

async fn change_settings(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Json(body): Json<Change>,
) -> Answer {
    change(&s, &t, body).await
}

/// `agent` made the assistant, as the Agents screen's Make assistant makes one: from a proposal's card.
pub async fn make_assistant(s: &Arc<State>, t: &Trace, agent: String) -> Answer {
    let body = Change {
        assistant: Some(agent),
        ..Change::default()
    };
    change(s, t, body).await
}

async fn change(s: &Arc<State>, t: &Trace, body: Change) -> Answer {
    let trace = t.0.clone();
    let folder = body
        .agent_folder
        .map(|f| std::path::PathBuf::from(f.trim()));
    if let Some(folder) = folder.clone() {
        let data = s.data.path().to_path_buf();
        let checked = tokio::task::spawn_blocking(move || folders::usable(&folder, &data)).await;
        let refused = checked.unwrap_or_else(|e| Err(format!("the folder wasn't checked: {e}")));
        if let Err(why) = refused {
            let event = Event::point("gathr.settings.change").trace(&trace);
            s.writer
                .record(event.error("refused").attr("why", why.clone()));
            return Err(fail(StatusCode::BAD_REQUEST, "Save failed", &why, &trace));
        }
    }
    let models_folder = body
        .models_folder
        .map(|f| f.map(|f| std::path::PathBuf::from(f.trim())));
    if let Some(Some(folder)) = models_folder.clone() {
        let data = s.data.path().to_path_buf();
        let checked = tokio::task::spawn_blocking(move || folders::usable(&folder, &data)).await;
        let refused = checked.unwrap_or_else(|e| Err(format!("the folder wasn't checked: {e}")));
        if let Err(why) = refused {
            return Err(fail(StatusCode::BAD_REQUEST, "Save failed", &why, &trace));
        }
    }
    let data = s.data.path().to_path_buf();
    let picked = body.assistant.is_some();
    let answer = db(s, t, "Save failed", move |c| {
        let mut saved = Ok(());
        if let Some(limit) = body.handoff_limit {
            saved = gathr::handoffs::set_limit(c, limit);
        }
        if let (Ok(()), Some(at)) = (&saved, body.auto_compact) {
            saved = gathr::context::set_auto_compact(c, at);
        }
        if let (Ok(()), Some(name)) = (&saved, &body.person_name) {
            saved = assistant::set_person_name(c, name.as_deref());
        }
        if let (Ok(()), Some(agent)) = (&saved, &body.assistant) {
            saved = assistant::set_assistant(c, agent);
        }
        if let (Ok(()), Some(picked)) = (&saved, &body.background_model) {
            let picked = picked
                .as_ref()
                .map(|p| (p.account.as_str(), p.model.as_str()));
            saved = gathr::titles::set_model(c, picked);
        }
        if let (Ok(()), Some(on)) = (&saved, body.keep_awake) {
            saved = gathr::awake::set_keep_awake(c, on);
        }
        if let (Ok(()), Some(folder)) = (&saved, &folder) {
            folders::set_root(c, folder)?;
        }
        if let (Ok(()), Some(folder)) = (&saved, &models_folder) {
            gathr::local::models::set_folder(c, folder.as_deref())?;
        }
        if saved.is_ok() && (body.local_pause_apps.is_some() || body.local_idle_seconds.is_some()) {
            gathr::local::running::save(c, body.local_pause_apps, body.local_idle_seconds)?;
        }
        let event = Event::point("gathr.settings.change").trace(&trace);
        let event = match &saved {
            Ok(()) => event.ok(),
            Err(e) => event.error("refused").attr("why", e.to_string()),
        };
        event
            .attr("handoff_limit", gathr::handoffs::limit(c)?)
            .attr("auto_compact", gathr::context::auto_compact(c)?)
            .attr("assistant", assistant::assistant(c)?)
            .attr("keep_awake", gathr::awake::keep_awake(c)?)
            .attr(
                "agent_folder",
                folders::root(c, &data)?.display().to_string(),
            )
            .insert(c)?;
        saved?;
        shown(c, &data)
    })
    .await?;
    if let Some(on) = answer.0["keep_awake"].as_bool() {
        s.chats.states.awake.set_on(on);
    }
    if let Some(seconds) = answer.0["local_idle_seconds"].as_u64() {
        s.chats
            .local
            .set_idle_timeout((seconds > 0).then(|| std::time::Duration::from_secs(seconds)));
    }
    // The new assistant takes its chat over now, and every window shows it.
    if picked {
        crate::team::take_over(s, t).await;
        s.chats.publish(json!({ "type": "agents" }));
    }
    Ok(with_connect(s, answer))
}

fn shown(
    c: &rusqlite::Connection,
    data: &std::path::Path,
) -> Result<serde_json::Value, gathr::Error> {
    let folder = folders::root(c, data)?.display().to_string();
    let handoff_limit = gathr::handoffs::limit(c)?;
    let auto_compact = gathr::context::auto_compact(c)?;
    let local = gathr::local::running::read(c)?;
    Ok(json!({
        "agent_folder": folder,
        "handoff_limit": handoff_limit,
        "auto_compact": auto_compact,
        "local_pause_apps": local.local_pause_apps,
        "local_idle_seconds": local.local_idle_seconds,
        "keep_awake": gathr::awake::keep_awake(c)?,
        "models_folder": gathr::local::models::folder(c, data)?,
        "person_name": assistant::person_name(c)?,
        "assistant": assistant::assistant(c)?,
        "background_model": gathr::titles::model(c)?
            .map(|(account, model)| json!({ "account": account, "model": model })),
    }))
}
