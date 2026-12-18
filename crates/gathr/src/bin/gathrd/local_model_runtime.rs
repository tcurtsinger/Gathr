//! Model-page runtime options, estimates and the latest measured launch/request.
use crate::{
    api::{self, Trace},
    routes::{Answer, Fail, db, fail},
};
use axum::{
    Json, Router,
    extract::{Extension, Path, State},
    http::StatusCode,
    routing::get,
};
use gathr::{
    data::DataDir,
    local::{models, options, runtime_copies},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub fn routes() -> Router<Arc<api::State>> {
    Router::new().route("/api/local/models/{id}/runtime", get(shown).patch(change))
}
async fn read(s: &api::State, t: &Trace, id: String) -> Result<(models::LocalModel, String), Fail> {
    let found = s
        .writer
        .call(move |c| {
            let model = models::get(c, &id)?;
            let args = options::get(c, &id)?;
            Ok::<_, gathr::Error>(model.map(|m| (m, args)))
        })
        .await;
    match found {
        Some(Ok(Some(found))) => Ok(found),
        Some(Ok(None)) => Err(fail(
            StatusCode::NOT_FOUND,
            "Model unavailable",
            "Model not found",
            &t.0,
        )),
        _ => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Model unavailable",
            "Model could not be read",
            &t.0,
        )),
    }
}
fn program(data: &DataDir) -> Option<std::path::PathBuf> {
    std::env::var_os("GATHR_LLAMA_SERVER_PATH")
        .map(Into::into)
        .or_else(|| runtime_copies::storage(data).program())
}
async fn shown(
    State(s): State<Arc<api::State>>,
    Extension(t): Extension<Trace>,
    Path(id): Path<String>,
) -> Answer {
    let (model, extra_args) = read(&s, &t, id.clone()).await?;
    let data = s.data.clone();
    let revision = model.revision.clone();
    let settings = json!({"extra_args":extra_args});
    let estimate = match s
        .chats
        .local
        .resolve(data, model.paths(), model.bytes, model.metadata, settings)
        .await
    {
        Ok(launch) => {
            let custom = !launch.extra_args.is_empty();
            json!({"fits":if custom {Value::Null}else{true.into()},"estimated":true,"context":launch.context,
                "memory":launch.memory,"vram_bytes":launch.estimated_vram_bytes})
        }
        Err(error) => json!({"fits":Value::Null,"why":error.to_string()}),
    };
    let current = runtime_copies::storage(&s.data).current();
    Ok(Json(
        json!({"extra_args":extra_args,"estimate":estimate,"installed_runtime_version":current.map(|c|c.version),
        "model_revision":revision,"latest":s.chats.local.details(&id)}),
    ))
}
#[derive(Deserialize)]
struct Change {
    extra_args: String,
}
async fn change(
    State(s): State<Arc<api::State>>,
    Extension(t): Extension<Trace>,
    Path(id): Path<String>,
    Json(body): Json<Change>,
) -> Answer {
    read(&s, &t, id.clone()).await?;
    let executable = program(&s.data).ok_or_else(|| {
        fail(
            StatusCode::CONFLICT,
            "Save failed",
            "Install llama.cpp first",
            &t.0,
        )
    })?;
    let args = body.extra_args.trim().to_string();
    let checked = args.clone();
    tokio::task::spawn_blocking(move || options::checked(&executable, &checked))
        .await
        .map_err(|e| fail(StatusCode::BAD_REQUEST, "Save failed", &e.to_string(), &t.0))?
        .map_err(|e| fail(StatusCode::BAD_REQUEST, "Save failed", &e.to_string(), &t.0))?;
    let result = db(&s, &t, "Save failed", move |c| {
        if models::get(c, &id)?.is_none() {
            return Err(gathr::Error::Refused("Model not found".into()));
        }
        options::save(c, &id, &args)?;
        Ok(json!({"extra_args":args}))
    })
    .await;
    if result.is_ok() {
        s.chats.publish(json!({"type":"local_models"}));
    }
    result
}
