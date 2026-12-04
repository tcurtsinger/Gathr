//! What the person's assistant proposes in its own chat, each a block (0078's `block` messages) the person acts on from
//! its card, once. A project (`propose_project`), its body `{kind: "project", project: {name, folder, team,
//! new_agents?, chat, brief, made?}}`: the person adds its new agents and makes the project, its first chat and the
//! brief as that chat's first message, drawn as the person's, which starts the lead's turn as their message would. An
//! agent (`propose_agent`), its body `{kind: "agent", agent: {name, description, account, model, effort, approvals,
//! shape, eyes, colour, added?}}`: the person adds it. The block then records what was made or added. A change to an
//! agent or a project the person has (`propose_agent_change`, `propose_project_change`) is kept the same way, with what
//! it was and what it becomes (a project's with any new agents it adds), and saved from its card, as is another agent
//! as the assistant (`propose_assistant`). A delete of one (`propose_agent_delete`, `propose_project_delete`) keeps only
//! what it names: its card calls the agent's or project's own delete, and shows it deleted once it is gone.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Error;
use crate::agents::{self, Agent, Approvals, Refused};
use crate::ids::{now_us, trace_id, ulid};
use crate::store::{self, Start};
use crate::team::{self, Role};
use crate::words::Opened;

/// The most a brief may be.
pub const BRIEF_MOST: usize = 4_000;

/// What the assistant proposed; once made, what was made.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proposal {
    pub name: String,
    pub folder: String,
    /// The lead first.
    pub team: Vec<Seat>,
    /// Agents proposed with it, each in a seat of `team`; added when the project is made, and then only those added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_agents: Vec<NewAgent>,
    /// The first chat's name.
    pub chat: String,
    pub brief: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub made: Option<Made>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seat {
    /// An agent's id; with `new`, the name of one of the proposal's `new_agents`, until the project is made.
    pub agent: String,
    #[serde(default)]
    pub lead: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new: bool,
}

/// The project made from it, its first chat and the brief there.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Made {
    pub project: String,
    pub chat: String,
    pub message: String,
}

impl Proposal {
    /// Its team as roles: the lead leads.
    pub fn seats(&self) -> Vec<(String, Role)> {
        let role = |lead| if lead { Role::Supervisor } else { Role::Member };
        self.team
            .iter()
            .map(|s| (s.agent.clone(), role(s.lead)))
            .collect()
    }

    /// The block's body as kept.
    pub fn body(&self) -> String {
        json!({ "kind": "project", "project": self }).to_string()
    }
}

/// The project proposed in `message`, if it is one.
pub fn find(conn: &Connection, message: &str) -> Result<Option<Proposal>, Error> {
    proposed(conn, message, "project")
}

/// The proposal of `kind` kept in `message`, if it is one.
fn proposed<T: DeserializeOwned>(
    conn: &Connection,
    message: &str,
    kind: &str,
) -> Result<Option<T>, Error> {
    let sql = "SELECT body FROM messages WHERE id = ?1 AND kind = 'block'";
    let body: Option<String> = conn.query_row(sql, [message], |r| r.get(0)).optional()?;
    let block: Option<Value> = body.and_then(|b| serde_json::from_str(&b).ok());
    Ok(block
        .filter(|b| b["kind"] == kind)
        .and_then(|b| serde_json::from_value(b[kind].clone()).ok()))
}

/// The chat a proposal's message is in.
fn proposed_in(conn: &Connection, message: &str) -> Result<String, Error> {
    let sql = "SELECT chat_id FROM messages WHERE id = ?1";
    Ok(conn.query_row(sql, [message], |r| r.get(0))?)
}

/// What making it did: the agents added, the project's id, its chat, the proposal's block as it is now and the chat it
/// is in, and the lead's turn.
pub struct Making {
    pub agents: Vec<Agent>,
    pub project: String,
    pub chat: Value,
    pub block: Value,
    pub proposed_in: String,
    pub start: Start,
}

/// Makes the project proposed in `message` with `name`, `folder` and `team` (checked already), in one transaction:
/// the new agents in `team`, named there as proposed, added as `agents::add` adds one; the project, its first chat with
/// that team, and the brief as the person's message there, its lead's turn queued. Refused for a proposal that isn't
/// there or was made already, or a new agent that can't be added, and then nothing is.
pub fn make(
    conn: &mut Connection,
    message: &str,
    (name, folder): (&str, &str),
    team: &[(String, Role)],
    removing: &HashSet<String>,
) -> Result<Making, Error> {
    let tx = conn.transaction()?;
    let mut p =
        find(&tx, message)?.ok_or_else(|| Error::Refused("There's no such proposal.".into()))?;
    if p.made.is_some() {
        return Err(Error::Refused("This project was made already.".into()));
    }
    let mut team = team.to_vec();
    let (added, kept) = add_new(&tx, &p.new_agents, &mut team, (removing, "made"))?;
    let team = &team[..];
    let project = crate::projects::add(&tx, name, folder, team)?;
    let chat = store::create_chat(&tx, &p.chat, (Some(&project), Some(folder)))?;
    let id = chat["id"].as_str().unwrap_or_default().to_string();
    team::replace(&tx, &id, team)?;
    let lead = team
        .iter()
        .find(|(_, r)| *r == Role::Supervisor)
        .or(team.first());
    let lead = lead.map(|(a, _)| a.clone()).unwrap_or_default();
    let (turn, trace) = (ulid(now_us()), trace_id());
    store::add_turn(&tx, &id, &turn, &trace, (Some(&lead), None), Opened::Brief)?;
    let saved = store::add_person_message(&tx, &id, &turn, &p.brief, None)?;
    let brief = saved["id"].as_str().unwrap_or_default().to_string();
    p.name = name.to_string();
    p.folder = folder.to_string();
    p.team = seats_of(team);
    p.new_agents = kept;
    p.made = Some(Made {
        project: project.clone(),
        chat: id.clone(),
        message: brief.clone(),
    });
    store::set_message_body(&tx, message, &p.body())?;
    let start = Start {
        chat: id,
        agent: lead,
        answers: None,
        text: crate::replies::read_as(&tx, &brief, &p.brief)?,
        turn,
        trace,
        message: store::message(&tx, &brief)?,
    };
    let block = store::message(&tx, message)?;
    let proposed_in = proposed_in(&tx, message)?;
    tx.commit()?;
    Ok(Making {
        agents: added,
        project,
        chat,
        block,
        proposed_in,
        start,
    })
}

/// Adds each of `new` whose name seats in `team`, as `agents::add` adds one, the seat then naming the agent's id: the
/// agents added, and what each proposed one records once added. Refused, naming the agent, when one can't be: `done`
/// is the word for what then didn't happen, made or saved.
fn add_new(
    tx: &Connection,
    new: &[NewAgent],
    team: &mut [(String, Role)],
    (removing, done): (&HashSet<String>, &str),
) -> Result<(Vec<Agent>, Vec<NewAgent>), Error> {
    let (mut added, mut kept) = (Vec::new(), Vec::new());
    for (seat, _) in team {
        let Some(new) = new.iter().find(|a| a.name == *seat) else {
            continue;
        };
        let agent = match agents::add(tx, &new.agent(), removing)? {
            Ok(agent) => agent,
            Err(Refused::Taken) => {
                let why = format!(
                    "An agent is called {} already, so nothing was {done}.",
                    new.name
                );
                return Err(Error::Refused(why));
            }
            Err(why) => {
                let why = format!("{} can't be added: {}", new.name, why.why());
                return Err(Error::Refused(why));
            }
        };
        seat.clone_from(&agent.id);
        kept.push(new.as_added(&agent));
        added.push(agent);
    }
    Ok((added, kept))
}

/// A team as its seats, each agent by id.
fn seats_of(team: &[(String, Role)]) -> Vec<Seat> {
    let seat = |(agent, role): &(String, Role)| Seat {
        agent: agent.clone(),
        lead: *role == Role::Supervisor,
        new: false,
    };
    team.iter().map(seat).collect()
}

/// Where a brief's message is: the proposal's block whose made message it is. Only a block that holds the id is read
/// as JSON, and only a project's counts: a table an agent showed can hold any words, a message's id too.
pub const BRIEF_OF: &str = "b.kind = 'block' AND instr(b.body, m.id) > 0
     AND CASE WHEN json_valid(b.body) THEN json_extract(b.body, '$.kind') = 'project'
              AND json_extract(b.body, '$.project.made.message') = m.id END";

/// Gathr's line before a brief's words, for the lead: who wrote it, and that the person agreed to it.
pub fn line(conn: &Connection, message: &str) -> Result<Option<String>, Error> {
    let sql = format!(
        "SELECT a.name FROM messages m JOIN turns t ON t.id = m.turn_id AND t.opened_by = 'brief'
         JOIN messages b ON {BRIEF_OF} LEFT JOIN turns bt ON bt.id = b.turn_id LEFT JOIN agents a ON a.id = bt.agent_id
         WHERE m.id = ?1 AND m.role = 'user'"
    );
    let found: Option<Option<String>> = conn
        .prepare_cached(&sql)?
        .query_row([message], |r| r.get(0))
        .optional()?;
    Ok(found.map(|name| {
        let who = match name {
            Some(name) => format!("{name}, the person's assistant,"),
            None => "The person's assistant".into(),
        };
        format!(
            "{who} wrote this brief for the person, and the person agreed to it when they made this project."
        )
    }))
}

/// An agent the assistant proposed; once added, the agent as it was added.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewAgent {
    pub name: String,
    pub description: String,
    /// The account's id.
    pub account: String,
    /// `None` is the engine's own default.
    #[serde(default)]
    pub model: Option<String>,
    /// `None` is the engine's own default. A proposal kept before effort and approvals were proposed reads as a new
    /// agent's.
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub approvals: Approvals,
    /// Its face, picked as it was proposed, so the card shows the face it is added with.
    pub shape: String,
    pub eyes: String,
    pub colour: String,
    /// The agent's id, once added.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<String>,
}

impl NewAgent {
    /// The block's body as kept.
    pub fn body(&self) -> String {
        json!({ "kind": "agent", "agent": self }).to_string()
    }

    /// What it records once added as `agent`.
    fn as_added(&self, agent: &Agent) -> NewAgent {
        NewAgent {
            name: agent.name.clone(),
            description: agent.description.clone().unwrap_or_default(),
            account: agent.account.clone(),
            model: agent.model.clone(),
            effort: agent.effort.clone(),
            approvals: agent.approvals,
            shape: agent.shape.clone().unwrap_or_else(|| self.shape.clone()),
            eyes: agent.eyes.clone().unwrap_or_else(|| self.eyes.clone()),
            colour: agent.colour.clone().unwrap_or_else(|| self.colour.clone()),
            added: Some(agent.id.clone()),
        }
    }

    /// The agent to add: what was proposed, and for the rest what a new agent gets.
    pub fn agent(&self) -> Agent {
        Agent {
            id: String::new(),
            name: self.name.clone(),
            account: self.account.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            approvals: self.approvals,
            shape: Some(self.shape.clone()),
            eyes: Some(self.eyes.clone()),
            colour: Some(self.colour.clone()),
            description: Some(self.description.clone()),
        }
    }
}

/// The agent proposed in `message`, if it is one.
pub fn find_agent(conn: &Connection, message: &str) -> Result<Option<NewAgent>, Error> {
    proposed(conn, message, "agent")
}

/// What adding it did: the agent, the proposal's block as it is now, and the chat it is in.
pub struct Adding {
    pub agent: Agent,
    pub block: Value,
    pub proposed_in: String,
}

/// Adds `agent` (its model and effort checked already) for the proposal in `message`, as `agents::add` adds one, and
/// marks the proposal added with it, in one transaction. Refused for a proposal that isn't there or was added already.
pub fn add_agent(
    conn: &mut Connection,
    message: &str,
    agent: &Agent,
    removing: &HashSet<String>,
) -> Result<Result<Adding, Refused>, Error> {
    let tx = conn.transaction()?;
    let mut p = find_agent(&tx, message)?
        .ok_or_else(|| Error::Refused("There's no such proposal.".into()))?;
    if p.added.is_some() {
        return Err(Error::Refused("This agent was added already.".into()));
    }
    let agent = match agents::add(&tx, agent, removing)? {
        Ok(agent) => agent,
        Err(refused) => return Ok(Err(refused)),
    };
    p = p.as_added(&agent);
    store::set_message_body(&tx, message, &p.body())?;
    let block = store::message(&tx, message)?;
    let proposed_in = proposed_in(&tx, message)?;
    tx.commit()?;
    Ok(Ok(Adding {
        agent,
        block,
        proposed_in,
    }))
}

/// A change to one of the person's agents the assistant proposed (`propose_agent_change`), its body
/// `{kind: "agent_change", agent_change: {agent, was, to, saved?}}`: the person saves it from its card, once. `was` is
/// the agent when it was proposed, so the card shows what changes; saving sets only what differs from it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentChange {
    /// The agent's id.
    pub agent: String,
    pub was: AgentSet,
    pub to: AgentSet,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub saved: bool,
}

/// What `propose_agent` sets on an agent: what `propose_agent_change` may change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSet {
    pub name: String,
    pub description: String,
    /// The account's id.
    pub account: String,
    /// `None` is the engine's own default.
    #[serde(default)]
    pub model: Option<String>,
    /// `None` is the engine's own default. A change kept before effort and approvals were proposed has neither in
    /// `was` or `to`, so it changes neither.
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub approvals: Approvals,
    /// Its face's shape, eyes and colour: none picked, the window works each out from its id.
    #[serde(default)]
    pub shape: Option<String>,
    #[serde(default)]
    pub eyes: Option<String>,
    #[serde(default)]
    pub colour: Option<String>,
}

impl AgentSet {
    pub fn of(agent: &Agent) -> AgentSet {
        AgentSet {
            name: agent.name.clone(),
            description: agent.description.clone().unwrap_or_default(),
            account: agent.account.clone(),
            model: agent.model.clone(),
            effort: agent.effort.clone(),
            approvals: agent.approvals,
            shape: agent.shape.clone(),
            eyes: agent.eyes.clone(),
            colour: agent.colour.clone(),
        }
    }
}

impl AgentChange {
    /// The block's body as kept.
    pub fn body(&self) -> String {
        json!({ "kind": "agent_change", "agent_change": self }).to_string()
    }

    /// The change to save: what differs from `was`. A new account always sets the model, since the old one came
    /// from the other engine; its effort is cleared unless `to` sets one.
    pub fn change(&self) -> agents::Change {
        let (was, to) = (&self.was, &self.to);
        let differs = |a: &String, b: &String| (a != b).then(|| b.clone());
        let account = differs(&was.account, &to.account);
        agents::Change {
            name: differs(&was.name, &to.name),
            description: differs(&was.description, &to.description).map(Some),
            model: (account.is_some() || was.model != to.model).then(|| to.model.clone()),
            effort: (was.effort != to.effort).then(|| to.effort.clone()),
            approvals: (was.approvals != to.approvals).then_some(to.approvals),
            account,
            shape: (was.shape != to.shape).then(|| to.shape.clone()),
            eyes: (was.eyes != to.eyes).then(|| to.eyes.clone()),
            colour: (was.colour != to.colour).then(|| to.colour.clone()),
        }
    }
}

/// A team as roles, each agent by id.
pub type Team = Vec<(String, Role)>;

/// A change to one of the person's projects the assistant proposed (`propose_project_change`), its body
/// `{kind: "project_change", project_change: {project, was, to, new_agents?, saved?}}`: the person saves it from its
/// card, once.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectChange {
    /// The project's id.
    pub project: String,
    pub was: ProjectSet,
    pub to: ProjectSet,
    /// Agents proposed with it, each in a seat of `to`'s team; added when it is saved, and then only those added. A
    /// change kept before new agents were proposed has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_agents: Vec<NewAgent>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub saved: bool,
}

/// What a project is: its name, folder and team, the lead first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSet {
    pub name: String,
    pub folder: String,
    pub team: Vec<Seat>,
}

impl ProjectSet {
    pub fn of(project: &crate::projects::Project) -> ProjectSet {
        let mut team: Vec<Seat> = (project.members.iter())
            .map(|m| Seat {
                agent: m.agent.clone(),
                lead: m.role == Role::Supervisor,
                new: false,
            })
            .collect();
        team.sort_by_key(|s| !s.lead);
        ProjectSet {
            name: project.name.clone(),
            folder: project.folder.clone(),
            team,
        }
    }
}

impl ProjectChange {
    /// The block's body as kept.
    pub fn body(&self) -> String {
        json!({ "kind": "project_change", "project_change": self }).to_string()
    }

    /// What differs from `was`: a name, a folder, a team as roles.
    pub fn change(&self) -> (Option<String>, Option<String>, Option<Team>) {
        let (was, to) = (&self.was, &self.to);
        let role = |lead| if lead { Role::Supervisor } else { Role::Member };
        let team = (was.team != to.team).then(|| {
            let seats = to.team.iter();
            seats.map(|s| (s.agent.clone(), role(s.lead))).collect()
        });
        (
            (was.name != to.name).then(|| to.name.clone()),
            (was.folder != to.folder).then(|| to.folder.clone()),
            team,
        )
    }
}

/// The agent change proposed in `message`, if it is one.
pub fn find_agent_change(conn: &Connection, message: &str) -> Result<Option<AgentChange>, Error> {
    proposed(conn, message, "agent_change")
}

/// The project change proposed in `message`, if it is one.
pub fn find_project_change(
    conn: &Connection,
    message: &str,
) -> Result<Option<ProjectChange>, Error> {
    proposed(conn, message, "project_change")
}

/// What saving a project change did: the agents added, the proposal's block as it is now, the chat it is in, and the
/// project's chats its new teammates joined.
pub struct Saving {
    pub agents: Vec<Agent>,
    pub block: Value,
    pub proposed_in: String,
    pub joined: crate::projects::Joined,
}

/// Saves the project change proposed in `message` as `change` says (checked already, a new agent's seat named by its
/// name), in one transaction: the new agents still on its team added as `make` adds them, the project changed as
/// `projects::update` changes it, and the proposal marked saved. Refused for a proposal that isn't there or was saved
/// already, a project that is gone, or a new agent that can't be added, and then nothing is.
pub fn save_project_change(
    conn: &mut Connection,
    message: &str,
    mut change: crate::projects::Change,
    removing: &HashSet<String>,
) -> Result<Saving, Error> {
    let tx = conn.transaction()?;
    let mut p = find_project_change(&tx, message)?
        .ok_or_else(|| Error::Refused("There's no such proposal.".into()))?;
    if p.saved {
        return Err(Error::Refused("This change was saved already.".into()));
    }
    let mut added = Vec::new();
    if let Some(team) = &mut change.team {
        let kept;
        (added, kept) = add_new(&tx, &p.new_agents, team, (removing, "saved"))?;
        p.to.team = seats_of(team);
        p.new_agents = kept;
    }
    let Some(joined) = crate::projects::apply(&tx, &p.project, &change)? else {
        return Err(Error::Refused("The project is gone.".into()));
    };
    p.saved = true;
    store::set_message_body(&tx, message, &p.body())?;
    let block = store::message(&tx, message)?;
    let proposed_in = proposed_in(&tx, message)?;
    tx.commit()?;
    Ok(Saving {
        agents: added,
        block,
        proposed_in,
        joined,
    })
}

/// Another of the person's agents as their assistant, proposed by the assistant (`propose_assistant`), its body
/// `{kind: "assistant", assistant: {agent, name, shape, eyes, colour, made?}}`: the person makes it the assistant from
/// its card, once, as the Agents screen's Make assistant does. Its name and face are kept so the card draws it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssistantPick {
    /// The agent's id.
    pub agent: String,
    pub name: String,
    #[serde(default)]
    pub shape: Option<String>,
    #[serde(default)]
    pub eyes: Option<String>,
    #[serde(default)]
    pub colour: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub made: bool,
}

impl AssistantPick {
    pub fn of(agent: &Agent) -> AssistantPick {
        AssistantPick {
            agent: agent.id.clone(),
            name: agent.name.clone(),
            shape: agent.shape.clone(),
            eyes: agent.eyes.clone(),
            colour: agent.colour.clone(),
            made: false,
        }
    }

    /// The block's body as kept.
    pub fn body(&self) -> String {
        json!({ "kind": "assistant", "assistant": self }).to_string()
    }
}

/// The assistant proposed in `message`, if it is one.
pub fn find_assistant(conn: &Connection, message: &str) -> Result<Option<AssistantPick>, Error> {
    proposed(conn, message, "assistant")
}

/// A delete of one of the person's agents the assistant proposed (`propose_agent_delete`), its body
/// `{kind: "agent_delete", agent_delete: {agent, name, shape, eyes, colour}}`: the person deletes it from its card with
/// the agent's own delete. Its name and face are kept so the card still names and draws it once it is gone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDelete {
    /// The agent's id.
    pub agent: String,
    pub name: String,
    #[serde(default)]
    pub shape: Option<String>,
    #[serde(default)]
    pub eyes: Option<String>,
    #[serde(default)]
    pub colour: Option<String>,
}

impl AgentDelete {
    pub fn of(agent: &Agent) -> AgentDelete {
        AgentDelete {
            agent: agent.id.clone(),
            name: agent.name.clone(),
            shape: agent.shape.clone(),
            eyes: agent.eyes.clone(),
            colour: agent.colour.clone(),
        }
    }

    /// The block's body as kept.
    pub fn body(&self) -> String {
        json!({ "kind": "agent_delete", "agent_delete": self }).to_string()
    }
}

/// A delete of one of the person's projects the assistant proposed (`propose_project_delete`), its body
/// `{kind: "project_delete", project_delete: {project, name, folder}}`: the person deletes it from its card with the
/// project's own delete.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectDelete {
    /// The project's id.
    pub project: String,
    pub name: String,
    pub folder: String,
}

impl ProjectDelete {
    pub fn of(project: &crate::projects::Project) -> ProjectDelete {
        ProjectDelete {
            project: project.id.clone(),
            name: project.name.clone(),
            folder: project.folder.clone(),
        }
    }

    /// The block's body as kept.
    pub fn body(&self) -> String {
        json!({ "kind": "project_delete", "project_delete": self }).to_string()
    }
}

/// Keeps `body` as the proposal's block once its change is saved: the block as it is now, and the chat it is in.
pub fn mark_saved(conn: &Connection, message: &str, body: &str) -> Result<(Value, String), Error> {
    store::set_message_body(conn, message, body)?;
    Ok((store::message(conn, message)?, proposed_in(conn, message)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A proposed agent kept as a block of a turn: its message's id.
    fn kept(conn: &Connection, agent: Value) -> String {
        let chat = store::create_chat(conn, "Assistant", (None, None)).unwrap();
        let chat = chat["id"].as_str().unwrap().to_string();
        let turn = ulid(now_us());
        store::add_turn(
            conn,
            &chat,
            &turn,
            &trace_id(),
            (None, None),
            Opened::Picked,
        )
        .unwrap();
        let body = json!({ "kind": "agent", "agent": agent }).to_string();
        let message = store::add_message(conn, &chat, &turn, "assistant", "block", &body).unwrap();
        message["id"].as_str().unwrap().to_string()
    }

    #[test]
    fn a_proposed_agent_is_added_with_its_effort_and_approvals_and_an_older_proposal_as_a_new_agent()
     {
        let dir = std::env::temp_dir().join(format!("gathr-proposals-{}", crate::ids::span_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut conn = crate::db::open(&dir.join("gathr.db")).unwrap();
        let account = crate::accounts::add(&conn, "claude", "Work", None)
            .unwrap()
            .unwrap();
        let face = json!({ "account": account.id, "model": null, "shape": "leaf", "eyes": "dots", "colour": "teal" });
        let with = |more: Value| {
            let mut agent = face.clone();
            agent
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            agent
        };
        // Kept before effort and approvals were proposed: it reads, and adds as a new agent would be.
        let old = kept(
            &conn,
            with(json!({ "name": "Kit", "description": "Tends the beds" })),
        );
        let new = json!({ "name": "Ivy", "description": "Waters", "effort": "high", "approvals": "edits" });
        let new = kept(&conn, with(new));
        for (message, effort, approvals) in [
            (old, None, Approvals::Auto),
            (new, Some("high"), Approvals::Edits),
        ] {
            let proposed = find_agent(&conn, &message).unwrap().expect("it reads");
            let added = add_agent(&mut conn, &message, &proposed.agent(), &HashSet::new())
                .unwrap()
                .unwrap();
            let saved = agents::get(&conn, &added.agent.id).unwrap().unwrap();
            assert_eq!(
                (saved.effort.as_deref(), saved.approvals),
                (effort, approvals)
            );
            let block = find_agent(&conn, &message).unwrap().unwrap();
            assert_eq!(
                (block.effort.as_deref(), block.approvals),
                (effort, approvals)
            );
            assert_eq!(block.added.as_deref(), Some(saved.id.as_str()));
        }
    }
}
