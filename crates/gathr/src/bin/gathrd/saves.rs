//! Save, from the card of a change the assistant proposed to an agent or a project (`propose_agent_change`,
//! `propose_project_change`), or of another agent as the assistant (`propose_assistant`): saved as the person's own
//! change on the agent's page, in the project's settings or with the Agents screen's Make assistant, and the proposal
//! marked saved; once only.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Extension, Path, State as Extract};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use gathr::proposals::{self, AgentChange, AssistantPick, ProjectChange};
use serde_json::{Value, json};

use crate::api::{State, Trace};
use crate::routes::{Answer, Fail, fail};
use crate::team::{Seat, written};

const ERROR: &str = "Save failed";

pub fn routes() -> Router<Arc<State>> {
    Router::new().route("/api/proposals/{message}/save", post(save))
}

enum Proposed {
    Agent(Box<AgentChange>),
    Project(ProjectChange),
    Assistant(AssistantPick),
}

async fn save(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(message): Path<String>,
) -> Answer {
    let id = message.clone();
    let found = s
        .writer
        .call(move |c| {
            if let Some(change) = proposals::find_agent_change(c, &id)? {
                return Ok(Some(Proposed::Agent(Box::new(change))));
            }
            if let Some(pick) = proposals::find_assistant(c, &id)? {
                return Ok(Some(Proposed::Assistant(pick)));
            }
            Ok(proposals::find_project_change(c, &id)?.map(Proposed::Project))
        })
        .await;
    let Some(proposed) = written(&t, found, ERROR)? else {
        return Err(fail(StatusCode::NOT_FOUND, ERROR, "no such proposal", &t.0));
    };
    let body = match proposed {
        Proposed::Agent(mut p) => {
            refuse_saved(&t, p.saved, "This change was saved already.")?;
            let _ = crate::agents::change_as(&s, &t, &p.agent, p.change()).await?;
            p.saved = true;
            p.body()
        }
        Proposed::Project(p) => return project(&s, &t, message, p).await,
        Proposed::Assistant(mut p) => {
            let why = "This agent was made the assistant already.";
            refuse_saved(&t, p.made, why)?;
            let _ = crate::settings::make_assistant(&s, &t, p.agent.clone()).await?;
            p.made = true;
            p.body()
        }
    };
    let marked = s
        .writer
        .call(move |c| proposals::mark_saved(c, &message, &body))
        .await;
    let (block, chat): (Value, String) = written(&t, marked, ERROR)?;
    s.chats
        .publish(json!({ "type": "message", "chat": chat, "message": block }));
    Ok(Json(json!({ "message": block })))
}

/// A project change saved as the project's settings save one, with the new agents still on its team added as Make
/// project adds them, and the proposal marked saved: all at once, or nothing.
async fn project(s: &Arc<State>, t: &Trace, message: String, p: ProjectChange) -> Answer {
    refuse_saved(t, p.saved, "This change was saved already.")?;
    crate::projects::find(s, t, &p.project, ERROR).await?;
    let (name, folder, team) = p.change();
    let members = team.map(|team| {
        let seats = team.into_iter();
        seats
            .map(|(agent, role)| Seat {
                agent,
                role: role.as_str().to_string(),
            })
            .collect()
    });
    let settings = crate::projects::Settings {
        name,
        folder: folder.map(PathBuf::from),
        members,
    };
    // A new agent's seat names it, as proposed: it is added as the change is saved.
    let new: Vec<String> = p.new_agents.iter().map(|a| a.name.clone()).collect();
    let change = crate::projects::checked_change(s, t, settings, &new, ERROR).await?;
    let seated = |a: &&gathr::proposals::NewAgent| {
        let team = change.team.iter().flatten();
        team.into_iter().any(|(seat, _)| *seat == a.name)
    };
    for agent in p.new_agents.iter().filter(seated) {
        crate::agents::engine_offers(s, t, ERROR, &agent.agent()).await?;
    }
    let event = crate::projects::change_event(t, &p.project, &change);
    let chats = s.chats.clone();
    let saved = s
        .writer
        .call(move |c| {
            let removing = chats.being_removed();
            proposals::save_project_change(c, &message, change, &removing)
        })
        .await;
    if let Some(Err(gathr::Error::Refused(why))) = &saved {
        return Err(fail(StatusCode::CONFLICT, ERROR, why, &t.0));
    }
    let saved = written(t, saved, ERROR)?;
    for agent in &saved.agents {
        crate::agents::record(s, t, "add", agent);
    }
    crate::projects::changed(s, &p.project, event);
    for (chat, members) in saved.joined {
        crate::team::changed(s, t, &chat, members);
    }
    s.chats
        .publish(json!({ "type": "message", "chat": saved.proposed_in, "message": saved.block }));
    Ok(Json(json!({ "message": saved.block })))
}

fn refuse_saved(t: &Trace, saved: bool, why: &str) -> Result<(), Fail> {
    if saved {
        return Err(fail(StatusCode::CONFLICT, ERROR, why, &t.0));
    }
    Ok(())
}
