//! `propose_project` and `propose_agent`: the person's assistant, in its own chat, proposes a project with its team,
//! the person's agents or new ones, and the brief its lead starts from, or an agent. Nothing is made: the proposal is a
//! block of its turn (`gathr::proposals`), drawn as a card the person makes the project or adds the agent from. What
//! would stop that is refused here.

use std::time::Instant;

use axum::http::request::Parts;
use gathr::Error;
use gathr::accounts::Account;
use gathr::agents::{Approvals, Refused};
use gathr::proposals::{BRIEF_MOST, NewAgent, Proposal, Seat};
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, schemars, tool, tool_router};
use serde_json::{Value, json};

use super::server::{Tools, caller_of};

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct ProposeProject {
    name: String,
    /// The project's folder, a full path. One that isn't there yet is made, and one not in a git repository is made
    /// one, when the person makes the project.
    folder: String,
    /// 1 to 5 agents by name: the person's, or ones in new_agents.
    team: Vec<String>,
    /// The one of them who leads.
    lead: String,
    /// The first chat's name: 2 to 5 words.
    chat: String,
    /// What the lead starts from. At most 4,000 characters.
    brief: String,
    /// Agents to add with the project, each as propose_agent takes one, and each in the team.
    #[serde(default)]
    new_agents: Vec<ProposeAgent>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct ProposeAgent {
    name: String,
    /// What it is for: one line, at most 80 characters.
    description: String,
    /// One of the person's accounts, by name. Yours if not given.
    account: Option<String>,
    /// A model that account lists. Yours if not given.
    model: Option<String>,
    /// An effort that model lists. The engine's default if not given.
    effort: Option<String>,
    /// What it may do without asking: ask, edits, auto or full. auto if not given.
    approvals: Option<String>,
    /// Its face's colour: red, orange, amber, lime, green, teal, sky, blue, violet, plum, pink or grey. Picked at
    /// random if not given, as are shape and eyes.
    colour: Option<String>,
    /// Its face's shape: circle, tile, cloud, flower, hexagon, pebble, shield, drop, star, diamond, bubble or leaf.
    shape: Option<String>,
    /// Its face's eyes: lines, glance, side, squint, dots, rings, ovals, happy, rest, wink, calm or quirk.
    eyes: Option<String>,
}

#[tool_router(router = propose_router, vis = "pub(super)")]
impl Tools {
    #[tool(
        description = "In your own chat as the person's assistant: propose a project, its team and the brief its lead \
                       starts from. Its folder is a full path; one that isn't there yet is made, and one that isn't a \
                       git repository is made one, when the person makes the project. A team member the person doesn't have yet goes in new_agents, and \
                       is added with the project. The person makes it from the card shown; nothing is made or added \
                       before."
    )]
    async fn propose_project(
        &self,
        Parameters(ask): Parameters<ProposeProject>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let folder = folder(std::path::Path::new(ask.folder.trim())).await;
        let (chat, agent) = (caller.chat.clone(), caller.agent.clone());
        let new = match (&folder, caller.on()) {
            (Ok(_), Some(on)) => self.new_agents(&caller, &on, ask.new_agents).await,
            _ => Ok(Vec::new()),
        };
        let proposed = match (folder, caller.on(), new) {
            (Err(why), _, _) | (_, _, Err(why)) => Err(why),
            (_, None, _) => Err("you have no turn running in this chat".into()),
            (Ok(folder), Some(on), Ok(new)) => self
                .chats
                .writer
                .call(move |c| {
                    let ask = (ask.name, ask.team, ask.lead, ask.chat, ask.brief);
                    let proposal = proposal(c, (&chat, agent.as_deref()), ask, (folder, new))?;
                    gathr::store::add_message(
                        c,
                        &chat,
                        &on.turn,
                        "assistant",
                        "block",
                        &proposal.body(),
                    )
                })
                .await
                .unwrap_or_else(|| Err(Error::Other("the database didn't answer".into())))
                .map_err(|e| e.to_string()),
        };
        let said = proposed.map(|message| {
            let live = json!({ "type": "message", "chat": caller.chat, "message": message });
            self.chats.publish(live);
            "The card is shown: the person makes the project with a click.".to_string()
        });
        Ok(self
            .respond(&caller, "propose_project", started, said)
            .await)
    }

    #[tool(
        description = "In your own chat as the person's assistant: propose a new agent, what it is for, the account, \
                       model and effort it runs on, its approvals and its face. The person adds it from the card \
                       shown; nothing is added before."
    )]
    async fn propose_agent(
        &self,
        Parameters(ask): Parameters<ProposeAgent>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let said = match caller.on() {
            None => Err("you have no turn running in this chat".into()),
            Some(on) => {
                self.agent_proposed((&caller.chat, caller.agent.clone()), &on, ask)
                    .await
            }
        };
        let said = said.map(|message| {
            let live = json!({ "type": "message", "chat": caller.chat, "message": message });
            self.chats.publish(live);
            "The card is shown: the person adds the agent with a click.".to_string()
        });
        Ok(self.respond(&caller, "propose_agent", started, said).await)
    }
}

impl Tools {
    /// The agent proposed and kept as a block of the caller's turn: the message, or what would stop it being added.
    async fn agent_proposed(
        &self,
        (chat, caller): (&str, Option<String>),
        on: &super::OnTurn,
        ask: ProposeAgent,
    ) -> Result<Value, String> {
        let proposal = self.checked_agent((chat, caller), on, ask).await?;
        let (chat, turn) = (chat.to_string(), on.turn.clone());
        self.chats
            .writer
            .call(move |c| {
                gathr::store::add_message(c, &chat, &turn, "assistant", "block", &proposal.body())
            })
            .await
            .unwrap_or_else(|| Err(Error::Other("the database didn't answer".into())))
            .map_err(|e| e.to_string())
    }

    /// The new agents proposed with a project or a change to one, each checked as `propose_agent` checks one, the first
    /// refused naming it.
    pub(super) async fn new_agents(
        &self,
        caller: &super::Caller,
        on: &super::OnTurn,
        asks: Vec<ProposeAgent>,
    ) -> Result<Vec<NewAgent>, String> {
        let mut new = Vec::new();
        for ask in asks {
            let name = ask.name.trim().to_string();
            let by = (caller.chat.as_str(), caller.agent.clone());
            let checked = self.checked_agent(by, on, ask).await;
            new.push(checked.map_err(|why| format!("New agent {name}: {why}"))?);
        }
        Ok(new)
    }

    /// The agent as proposed, its model and effort checked against what its account's engine lists; or what would
    /// stop it being added.
    async fn checked_agent(
        &self,
        (chat, caller): (&str, Option<String>),
        on: &super::OnTurn,
        ask: ProposeAgent,
    ) -> Result<NewAgent, String> {
        let writer = &self.chats.writer;
        let id = chat.to_string();
        let asked = (ask.model.clone(), ask.effort.clone());
        let drafted = writer
            .call(move |c| new_agent(c, (&id, caller.as_deref()), ask))
            .await
            .unwrap_or_else(|| Err(Error::Other("the database didn't answer".into())));
        let (mut proposal, account) = drafted.map_err(|e| e.to_string())?;
        engine_set(&self.state, &on.trace, (&mut proposal, &account), asked).await?;
        Ok(proposal)
    }
}

/// Sets on `agent` the model and the effort asked for, as `account`'s engine lists them; or says which it lists. The
/// models are listed only when one of them is asked for.
pub(super) async fn engine_set(
    state: &crate::api::State,
    trace: &str,
    (agent, account): (&mut NewAgent, &Account),
    (model, effort): (Option<String>, Option<String>),
) -> Result<(), String> {
    if model.is_none() && effort.is_none() {
        return Ok(());
    }
    let listed = crate::models::list(state, trace, account)
        .await
        .map_err(|why| format!("The models of {} weren't listed: {why}", account.name))?;
    if let Some(model) = &model {
        agent.model = Some(listed_model(&listed, model, account)?);
    }
    if let Some(effort) = &effort {
        let effort = effort.trim();
        listed_effort(&listed, agent.model.as_deref(), effort)
            .map_err(|why| format!("{why} Leave effort out for the engine's default."))?;
        agent.effort = Some(effort.to_string());
    }
    Ok(())
}

/// Refused unless the caller is the person's assistant in its own chat.
pub(super) fn assistants_own(
    c: &rusqlite::Connection,
    (chat, caller): (&str, Option<&str>),
    what: &str,
) -> Result<(), Error> {
    if !gathr::assistant::is_chat(c, chat)?
        || caller.is_none()
        || gathr::assistant::assistant(c)?.as_deref() != caller
    {
        return Err(Error::Refused(format!(
            "only the person's assistant proposes {what}, in its own chat"
        )));
    }
    Ok(())
}

/// The agent as proposed, on the account asked for or the caller's, with the caller's model there and a face picked
/// as a new agent's is; or what would stop it being added, said so the assistant can fix it.
fn new_agent(
    c: &rusqlite::Connection,
    (chat, caller): (&str, Option<&str>),
    ask: ProposeAgent,
) -> Result<(NewAgent, Account), Error> {
    assistants_own(c, (chat, caller), "an agent")?;
    let me = gathr::agents::get(c, caller.unwrap_or_default())?
        .ok_or_else(|| Error::Refused("you are no longer an agent of the person's".into()))?;
    let mine = (me.account.as_str(), me.model.clone());
    let approvals = match ask.approvals.as_deref() {
        Some(word) => approvals(word).map_err(Error::Refused)?,
        None => Approvals::default(),
    };
    let face = [ask.shape, ask.eyes, ask.colour];
    let (mut proposal, account) = drafted(
        c,
        (&ask.name, &ask.description, ask.account.as_deref()),
        Some(mine),
        face,
    )?;
    proposal.approvals = approvals;
    Ok((proposal, account))
}

/// The approvals a word names, or the four it may be.
pub(super) fn approvals(word: &str) -> Result<Approvals, String> {
    let named = Value::String(word.trim().to_lowercase());
    serde_json::from_value(named).map_err(|_| {
        format!(
            "Approvals are ask, edits, auto or full, not {}.",
            word.trim()
        )
    })
}

/// Nothing, when the account's engine lists `effort` for `model` (`None`, the engine's default) as an agent's Save
/// checks it; else which efforts it lists there.
pub(super) fn listed_effort(
    listed: &Value,
    model: Option<&str>,
    effort: &str,
) -> Result<(), String> {
    crate::models::offered(listed, model, Some(effort)).map_err(|why| {
        let id = model.unwrap_or("default");
        let models = listed["models"].as_array().into_iter().flatten();
        let Some(found) = models.into_iter().find(|m| m["id"] == id) else {
            return format!("{why}.");
        };
        let efforts = found["efforts"].as_array().into_iter().flatten();
        let efforts: Vec<&str> = efforts.filter_map(Value::as_str).collect();
        let named = match model {
            Some(model) => format!("The model {model}"),
            None => "The engine's default model".into(),
        };
        if efforts.is_empty() {
            return format!("{named} takes no effort.");
        }
        format!(
            "{named} has no effort {effort}: it lists {}.",
            efforts.join(", ")
        )
    })
}

/// The project's folder: the top folder of the git repository it is in, or the folder itself when it is in none or
/// isn't there yet, to be made one or made when the person makes the project; or why it can't be, said so the
/// assistant can fix it. Nothing is made here.
async fn folder(path: &std::path::Path) -> Result<String, String> {
    match crate::team::top_level(path).await {
        Ok(top) => Ok(top),
        Err(_) if crate::team::new_folder(path) || crate::team::checked_folder(path).await.0 => {
            Ok(path.display().to_string())
        }
        Err(why) => Err(format!("{why}: give the full path of a folder.")),
    }
}

/// A new agent called `name`, for what `description` says, on the account named `account`, else on `mine`'s account
/// with its model, else on the person's only account; with the face parts in `face` (shape, eyes, colour), each one
/// not given picked as a new agent's is. Or what would stop it being added, said so the caller can fix it.
pub(super) fn drafted(
    c: &rusqlite::Connection,
    (name, description, account): (&str, &str, Option<&str>),
    mine: Option<(&str, Option<String>)>,
    face: [Option<String>; 3],
) -> Result<(NewAgent, Account), Error> {
    let refuse = |why: String| Err(Error::Refused(why));
    let accounts = gathr::accounts::list(c)?;
    let all: Vec<&str> = accounts.iter().map(|a| a.name.as_str()).collect();
    let found = match (account, &mine) {
        (Some(name), _) => {
            let name = name.trim().to_lowercase();
            accounts.iter().find(|a| a.name.to_lowercase() == name)
        }
        (None, Some((id, _))) => accounts.iter().find(|a| a.id == *id),
        (None, None) if accounts.len() == 1 => accounts.first(),
        (None, None) if accounts.is_empty() => {
            return refuse("The person has no account yet: they add one in Settings.".into());
        }
        (None, None) => {
            return refuse(format!(
                "Give an account: the person's accounts are {}.",
                all.join(", ")
            ));
        }
    };
    let Some(account) = found.cloned() else {
        return refuse(format!(
            "The person has no account called {}: their accounts are {}.",
            account.unwrap_or_default().trim(),
            all.join(", ")
        ));
    };
    let description = description.trim().to_string();
    if description.is_empty() {
        return refuse("Say what the agent is for in its description.".into());
    }
    let [shape, eyes, colour] = gathr::agents::shuffled();
    let pick = |asked: Option<String>, picked| asked.map_or(picked, |a| a.trim().to_lowercase());
    let [asked_shape, asked_eyes, asked_colour] = face;
    let (shape, eyes, colour) = (
        pick(asked_shape, shape),
        pick(asked_eyes, eyes),
        pick(asked_colour, colour),
    );
    let model = mine.and_then(|(id, model)| (account.id == id).then_some(model));
    let proposal = NewAgent {
        name: name.trim().to_string(),
        description,
        model: model.flatten(),
        effort: None,
        approvals: Approvals::default(),
        account: account.id.clone(),
        shape,
        eyes,
        colour,
        added: None,
    };
    let why = match gathr::agents::would_refuse(c, &proposal.agent())? {
        None => return Ok((proposal, account)),
        Some(Refused::Taken) => format!(
            "An agent is called {} already: give another name.",
            proposal.name
        ),
        Some(Refused::Name(_)) => "The name must be 1 to 80 characters.".into(),
        Some(Refused::Description) => {
            "The description must be one line of at most 80 characters.".into()
        }
        Some(Refused::Picture) => {
            "Give a colour, shape and eyes from their lists in this tool's description.".into()
        }
        Some(other) => format!("{}.", other.why()),
    };
    refuse(why)
}

/// The id of the model the account's engine lists by `model`'s id or name, ignoring case, an exact model before a
/// family's Latest of the same name; or which exact models it lists.
pub(super) fn listed_model(
    listed: &Value,
    model: &str,
    account: &Account,
) -> Result<String, String> {
    let models = listed["models"].as_array().into_iter().flatten();
    // The exact models first, as the Agents screen offers them.
    let (exact, rest): (Vec<&Value>, Vec<&Value>) =
        models.partition(|m| m["id"] != "default" && m["latest"] != true);
    let wanted = model.trim().to_lowercase();
    let named = |m: &&Value| {
        [&m["id"], &m["name"]]
            .iter()
            .any(|v| v.as_str().is_some_and(|v| v.to_lowercase() == wanted))
    };
    let found = exact.iter().chain(&rest).copied().find(named);
    if let Some(id) = found.and_then(|m| m["id"].as_str()) {
        return Ok(id.to_string());
    }
    let names: Vec<&str> = exact.iter().filter_map(|m| m["name"].as_str()).collect();
    Err(format!(
        "The account {} has no model {}: it lists {}.",
        account.name,
        model.trim(),
        names.join(", ")
    ))
}

/// The proposal as kept, or what would stop the project being made, said so the assistant can fix it.
fn proposal(
    c: &rusqlite::Connection,
    (chat, caller): (&str, Option<&str>),
    (name, team_names, lead, chat_name, brief): (String, Vec<String>, String, String, String),
    (folder, new_agents): (String, Vec<NewAgent>),
) -> Result<Proposal, Error> {
    let refuse = |why: String| Err(Error::Refused(why));
    assistants_own(c, (chat, caller), "a project")?;
    let name = project_name(c, &name)?;
    let chat_name = gathr::titles::checked(&chat_name)
        .map_err(|e| Error::Refused(format!("chat: {e}.")))?
        .to_string();
    let brief = brief.trim();
    let n = brief.chars().count();
    if n == 0 || n > BRIEF_MOST {
        return refuse(format!("The brief is {n} characters: give 1 to 4,000."));
    }
    let team = team(c, &team_names, &lead, &new_agents)?;
    Ok(Proposal {
        name,
        folder,
        team,
        new_agents,
        chat: chat_name,
        brief: brief.to_string(),
        made: None,
    })
}

/// A new project's name as saved, or why it can't be: not a name, or another project's.
pub(super) fn project_name(c: &rusqlite::Connection, name: &str) -> Result<String, Error> {
    let name = gathr::projects::name(name).map_err(|why| Error::Refused(why.into()))?;
    if gathr::projects::taken(c, name)? {
        return Err(Error::Refused(format!(
            "A project is called {name} already: give another name."
        )));
    }
    Ok(name.to_string())
}

/// A project's team from 1 to 5 agents by name, the person's or ones in `new` (its seat named by the new agent's
/// name), `lead` leading and listed first; or what is wrong.
pub(super) fn team(
    c: &rusqlite::Connection,
    names: &[String],
    lead: &str,
    new: &[NewAgent],
) -> Result<Vec<Seat>, Error> {
    let refuse = |why: String| Err(Error::Refused(why));
    if names.is_empty() || names.len() > gathr::team::MOST {
        return refuse(format!("The team is {} agents: give 1 to 5.", names.len()));
    }
    let key = |name: &str| name.trim().trim_start_matches('@').to_lowercase();
    for (i, agent) in new.iter().enumerate() {
        if new[..i].iter().any(|a| key(&a.name) == key(&agent.name)) {
            return refuse(format!(
                "Two new agents are called {}: give each its own name.",
                agent.name
            ));
        }
    }
    let agents = gathr::agents::list(c)?;
    // A seat: the agent's id or new agent's name, the name it's called by, and whether it is new.
    let by_name = |name: &str| {
        let name = key(name);
        let found = agents.iter().find(|a| a.name.to_lowercase() == name);
        let found = found.map(|a| (a.id.as_str(), a.name.as_str(), false));
        found.or_else(|| {
            let fresh = new.iter().find(|a| key(&a.name) == name);
            fresh.map(|a| (a.name.as_str(), a.name.as_str(), true))
        })
    };
    let mut team: Vec<Seat> = Vec::new();
    for name in names {
        let Some((agent, called, fresh)) = by_name(name) else {
            let all: Vec<&str> = agents.iter().map(|a| a.name.as_str()).collect();
            return refuse(format!(
                "The person has no agent called {name}: their agents are {}.",
                all.join(", ")
            ));
        };
        if team.iter().any(|s| s.agent == agent) {
            return refuse(format!("{called} is in the team twice."));
        }
        let leads = by_name(lead).is_some_and(|(l, _, _)| l == agent);
        team.push(Seat {
            agent: agent.to_string(),
            lead: leads,
            new: fresh,
        });
    }
    if let Some(left) = new
        .iter()
        .find(|a| !team.iter().any(|s| s.new && s.agent == a.name))
    {
        return refuse(format!(
            "{} is a new agent but not in the team: put it in the team, or leave it out.",
            left.name
        ));
    }
    if !team.iter().any(|s| s.lead) {
        return refuse(format!("The lead, {lead}, isn't in the team."));
    }
    // The lead first, as a project lists its team.
    team.sort_by_key(|s| !s.lead);
    Ok(team)
}
