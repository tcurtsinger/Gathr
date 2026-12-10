//! `wait` and `wait_done` (`gathr::waits`): an agent waits for something that takes time with a check Gathr runs every
//! 2 minutes, and ends its turn; Gathr gives it a turn when the check passes, at the limit, or when the check can't be
//! run. Offered beside the terminal tools; `wait` asks as the agent's Approvals say, as `terminal_run` does
//! (`ASKED_TOOLS`), since its check is a command.

use std::time::Instant;

use axum::http::request::Parts;
use gathr::Error;
use gathr::waits::{self, Asked, How, Look};
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, schemars, tool, tool_router};

use super::server::{Tools, caller_of};

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Waiting {
    /// What you wait for, in a few words the person sees: at most 80 characters.
    #[serde(rename = "for")]
    what: String,
    /// A command, in the shell terminal_run uses (PowerShell on Windows), run in your working folder. The wait is over
    /// when it exits with code 0 and its last line of output is not False (Test-Path prints False and still exits 0).
    check: String,
    /// The limit, in minutes: 1 to 1440.
    minutes: i64,
    /// What you will do when woken: at most 500 characters.
    then: String,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct WaitDone {
    /// The wait's id, as wait answered it.
    id: String,
}

#[tool_router(router = wait_router, vis = "pub(super)")]
impl Tools {
    #[tool(
        description = "Wait for something that takes time (a run, a build, CI) instead of a sleep or a polling loop: \
                       give a check command that succeeds when it is there. It succeeds when it exits with code 0 and \
                       its last line of output is not False (Test-Path prints False and still exits 0). Gathr runs \
                       it now, then every 2 minutes, and gives you a turn when it passes, at the limit, or if it \
                       can't be run. Then end your turn. The check should read something only this run writes \
                       and that you keep until the wait is over. End a wait you no longer need with wait_done."
    )]
    async fn wait(
        &self,
        Parameters(ask): Parameters<Waiting>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let said = self.waited(&caller, ask).await;
        Ok(self.respond(&caller, "wait", started, said).await)
    }

    #[tool(
        description = "End a wait of yours early: when you have its result another way, or you stopped or replaced \
                       what it waits for. It wakes nobody."
    )]
    async fn wait_done(
        &self,
        Parameters(ask): Parameters<WaitDone>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let (chat, agent, id) = (
            caller.chat.clone(),
            caller.agent.clone(),
            ask.id.trim().to_string(),
        );
        let ended = self
            .chats
            .writer
            .call(move |c| {
                let agent =
                    agent.ok_or_else(|| Error::Refused("You're not an agent here.".into()))?;
                match waits::stop(c, &chat, &id, Some(&agent), How::Done)? {
                    true => Ok(format!("Wait {id} ended. Nobody is woken for it.")),
                    false => Err(Error::Refused(format!(
                        "No open wait {id} of yours in this chat."
                    ))),
                }
            })
            .await
            .unwrap_or_else(|| Err(Error::Other("the database didn't answer".into())));
        if ended.is_ok() {
            crate::waiting::publish(&self.chats, &caller.chat).await;
        }
        let said = ended.map_err(|e| e.to_string());
        Ok(self.respond(&caller, "wait_done", started, said).await)
    }
}

impl Tools {
    async fn waited(&self, caller: &super::Caller, ask: Waiting) -> Result<String, String> {
        let agent = caller.agent.clone().ok_or("You're not an agent here.")?;
        let (what, check, then) = (ask.what.trim(), ask.check.trim(), ask.then.trim());
        if what.is_empty() || what.chars().count() > 80 {
            return Err("Give for: what you wait for, in at most 80 characters.".into());
        }
        if check.is_empty() {
            return Err("Give check: a command.".into());
        }
        if !(1..=1440).contains(&ask.minutes) {
            return Err("Give minutes from 1 to 1440.".into());
        }
        if then.is_empty() || then.chars().count() > 500 {
            return Err("Give then: what you will do, in at most 500 characters.".into());
        }
        let vars = gathr::run::fresh().await;
        let last = match waits::look(check, &caller.cwd, &vars, waits::cap()).await {
            Look::Passed(out) => {
                let out = match out.trim() {
                    "" => "(nothing printed)".to_string(),
                    out => gathr::redact::redact(out),
                };
                return Ok(format!(
                    "The check is already true, so nothing was saved. It printed:\n{out}\nIf that is wrong, the \
                     check does not test what you mean."
                ));
            }
            Look::CantRun(why) => {
                return Err(format!(
                    "The check could not be run: {why}. Nothing was saved."
                ));
            }
            Look::Fails(last) => last,
        };
        let (chat, folder) = (caller.chat.clone(), caller.cwd.clone());
        let turn = caller.on().map(|on| on.turn);
        let (what, check, then) = (what.to_string(), check.to_string(), then.to_string());
        let minutes = ask.minutes;
        let (saved, others) = self
            .chats
            .writer
            .call(move |c| {
                let asked = Asked {
                    what: &what,
                    check: &check,
                    minutes,
                    then: &then,
                    folder: &folder,
                };
                let saved = waits::add(c, (&chat, &agent), turn.as_deref(), &asked, &last)?;
                let mut others = waits::mine(c, &chat, &agent)?;
                others.retain(|w| w.id != saved);
                Ok::<_, Error>((saved, waits::lines(&others)))
            })
            .await
            .unwrap_or_else(|| Err(Error::Other("the database didn't answer".into())))
            .map_err(|e: Error| e.to_string())?;
        crate::waiting::publish(&self.chats, &caller.chat).await;
        let mut said = format!(
            "Wait {saved} saved: the check fails for now. Gathr looks every 2 minutes and gives you a turn when the \
             check passes, at the limit, or if the check cannot be run. End your turn now."
        );
        if !others.is_empty() {
            let others = others.join("\n");
            said.push_str(&format!(
                "\n\nYour other open waits:\n{others}\nEnd any you no longer need with wait_done."
            ));
        }
        Ok(said)
    }
}
