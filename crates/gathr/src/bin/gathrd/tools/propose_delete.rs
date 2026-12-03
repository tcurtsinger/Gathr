//! `propose_agent_delete` and `propose_project_delete`: the person's assistant, in its own chat, proposes deleting one
//! of the person's agents or projects. Nothing is deleted, stopped or retired: the proposal is a block of its turn
//! (`gathr::proposals`), drawn as a card whose Delete is the window's own delete.

use std::time::Instant;

use axum::http::request::Parts;
use gathr::Error;
use gathr::proposals::{AgentDelete, ProjectDelete};
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, schemars, tool, tool_router};
use rusqlite::Connection;
use serde_json::json;

use super::Caller;
use super::propose::assistants_own;
use super::propose_change::{named_agent, named_project};
use super::server::{Tools, caller_of};

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct ProposeAgentDelete {
    /// The agent to delete, by name.
    agent: String,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct ProposeProjectDelete {
    /// The project to delete, by name.
    project: String,
}

#[tool_router(router = propose_delete_router, vis = "pub(super)")]
impl Tools {
    #[tool(
        description = "In your own chat as the person's assistant: propose deleting one of the person's agents. The \
                       person deletes it from the card shown, which says what goes with it; nothing is deleted before."
    )]
    async fn propose_agent_delete(
        &self,
        Parameters(ask): Parameters<ProposeAgentDelete>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let said = self
            .propose_delete(&caller, move |c, from| {
                assistants_own(c, from, "deleting an agent")?;
                let agents = gathr::agents::list(c)?;
                Ok(AgentDelete::of(named_agent(&agents, &ask.agent)?).body())
            })
            .await;
        Ok(self
            .respond(&caller, "propose_agent_delete", started, said)
            .await)
    }

    #[tool(
        description = "In your own chat as the person's assistant: propose deleting one of the person's projects, with \
                       its chats. The person deletes it from the card shown, which says what goes with it; nothing is \
                       deleted before."
    )]
    async fn propose_project_delete(
        &self,
        Parameters(ask): Parameters<ProposeProjectDelete>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let said = self
            .propose_delete(&caller, move |c, from| {
                assistants_own(c, from, "deleting a project")?;
                let projects = gathr::projects::list(c)?;
                Ok(ProjectDelete::of(named_project(&projects, &ask.project)?).body())
            })
            .await;
        Ok(self
            .respond(&caller, "propose_project_delete", started, said)
            .await)
    }
}

impl Tools {
    /// Keeps the block `drafted` gives as one of the caller's turn and sends it live; or what stops it.
    async fn propose_delete(
        &self,
        caller: &Caller,
        drafted: impl FnOnce(&Connection, (&str, Option<&str>)) -> Result<String, Error>
        + Send
        + 'static,
    ) -> Result<String, String> {
        let on = caller.on().ok_or("you have no turn running in this chat")?;
        let (chat, agent) = (caller.chat.clone(), caller.agent.clone());
        let body = self
            .chats
            .writer
            .call(move |c| drafted(c, (&chat, agent.as_deref())))
            .await
            .unwrap_or_else(|| Err(Error::Other("the database didn't answer".into())))
            .map_err(|e| e.to_string())?;
        let message = self.keep(&caller.chat, &on.turn, body).await?;
        let live = json!({ "type": "message", "chat": caller.chat, "message": message });
        self.chats.publish(live);
        Ok("The card is shown: the person deletes it with a click.".into())
    }
}
