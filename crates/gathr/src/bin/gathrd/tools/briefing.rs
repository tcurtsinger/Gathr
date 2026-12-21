//! Each engine's briefing (docs/archive/decisions/0021-no-prompting-needed.md, 0020-context-per-turn.md):
//! who the agent is, where, its role and the chat's other agents, its own folder, the rules tools
//! can't carry, Gathr's tools and what's turned off (G21). Written once per engine, so it stays the
//! same every turn of its session and the provider's cache keeps it.

use std::path::PathBuf;

use gathr::claude::command::DENIED_TOOLS;
use gathr::team::{self, Role};
use rusqlite::{Connection, OptionalExtension};

pub(crate) mod memory;

/// What the briefing says about the chat: its title, the agent's name and role, the other agents
/// (the chat's team, or with none, those who have run turns in it), and the agent's worktree.
pub struct Facts {
    title: String,
    name: Option<String>,
    /// The description the person wrote for the agent.
    job: Option<String>,
    /// Named in a chat of two or more only.
    role: Option<Role>,
    others: Vec<String>,
    team: bool,
    /// The agent's folder and the project it's a worktree of.
    worktree: Option<(PathBuf, String)>,
    /// The agent's own folder and its project's Shared (0034).
    own: Option<(PathBuf, PathBuf)>,
    /// Its project's part of Designs, where a design for the person goes.
    designs: Option<PathBuf>,
    /// In a project chat, the project's folder in the agent folder and the project's own.
    read: Vec<PathBuf>,
    /// What the person asked to be called.
    person: Option<String>,
    /// Whether this agent is the person's assistant.
    assistant: bool,
    /// In the assistant's own chat: the assistant, or a guest it brought in.
    standing: Option<Standing>,
    /// In a chat with no project, the person's other agents, each with its description.
    agents: Vec<String>,
    /// The Skills folder and its enabled skills that have a description.
    skills: Option<(PathBuf, Vec<gathr::skills::Skill>)>,
    /// What it knows from Memory, each place with notes: its name, its file and its notes.
    known: Vec<gathr::memory::Known>,
}

/// Who an agent is in the assistant's own chat.
enum Standing {
    Assistant,
    /// A guest, with the assistant's name.
    Guest(String),
}

/// The agent's worktree, its own folder and Shared, its Designs, what it may read, the Skills folder
/// and the Memory folder.
type Folders = (
    Option<(PathBuf, String)>,
    Option<(PathBuf, PathBuf)>,
    Option<PathBuf>,
    Vec<PathBuf>,
    Option<PathBuf>,
    Option<PathBuf>,
);

pub fn facts(
    conn: &Connection,
    chat: &str,
    agent: Option<&str>,
    (worktree, own, designs, read, skills, memory): Folders,
) -> Result<Facts, gathr::Error> {
    let title: String = conn
        .query_row("SELECT title FROM chats WHERE id = ?1", [chat], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or_default();
    let (name, job) = match agent {
        Some(id) => conn
            .query_row(
                "SELECT name, description FROM agents WHERE id = ?1",
                [id],
                |r| Ok((Some(r.get(0)?), r.get(1)?)),
            )
            .optional()?
            .unwrap_or_default(),
        None => (None, None),
    };
    // A chat of one with no project is briefed as it was before it kept a list (0028).
    let members = match team::alone(conn, chat)? {
        true => Vec::new(),
        false => team::members(conn, chat)?,
    };
    // The assistant's own chat has no lead in words: the assistant and its guests.
    let standing_chat = gathr::assistant::is_chat(conn, chat)?;
    let role = members
        .iter()
        .find(|m| Some(m.agent.as_str()) == agent)
        .map(|m| m.role)
        .filter(|_| !standing_chat);
    // Each teammate with what the person wrote it is for, so the lead can hand work to who fits.
    let others = match members.is_empty() {
        true => worked_here(conn, chat, agent)?,
        false => {
            let mut described =
                conn.prepare_cached("SELECT description FROM agents WHERE id = ?1")?;
            let mut others = Vec::new();
            for m in members.iter().filter(|m| Some(m.agent.as_str()) != agent) {
                let what: Option<String> = described
                    .query_row([&m.agent], |r| r.get(0))
                    .optional()?
                    .flatten();
                let role = title_of(m.role).filter(|_| !standing_chat);
                others.push(match (role, what) {
                    (Some(role), Some(what)) => format!("{} ({role}: {what})", m.name),
                    (Some(role), None) => format!("{} ({role})", m.name),
                    (None, Some(what)) => format!("{} ({what})", m.name),
                    (None, None) => m.name.clone(),
                });
            }
            others
        }
    };
    let plain: bool = conn
        .query_row(
            "SELECT project IS NULL FROM chats WHERE id = ?1",
            [chat],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let agents = match plain {
        true => gathr::agents::list(conn)?
            .into_iter()
            .filter(|a| Some(a.id.as_str()) != agent)
            .map(|a| match a.description {
                Some(what) => format!("{} ({what})", a.name),
                None => a.name,
            })
            .collect(),
        false => Vec::new(),
    };
    let assistant = gathr::assistant::assistant(conn)?;
    let standing = match (standing_chat, agent) {
        (true, Some(a)) if assistant.as_deref() == Some(a) => Some(Standing::Assistant),
        (true, Some(_)) => {
            let sql = "SELECT name FROM agents WHERE id = ?1";
            let name = conn.query_row(sql, [&assistant], |r| r.get(0)).optional()?;
            Some(Standing::Guest(
                name.unwrap_or_else(|| "The assistant".into()),
            ))
        }
        _ => None,
    };
    let off = gathr::skills::off(conn)?;
    let skills = skills.map(|dir| {
        let listed = gathr::skills::list(&dir, &off).into_iter();
        let usable = listed.filter(|s| s.enabled && s.description.is_some());
        (dir, usable.collect::<Vec<_>>())
    });
    let known = match memory.as_deref().and_then(std::path::Path::parent) {
        Some(root) => gathr::memory::known(conn, root, chat, agent)?,
        None => Vec::new(),
    };
    Ok(Facts {
        title,
        name,
        job,
        role: role.filter(|_| members.len() > 1),
        others,
        team: !members.is_empty(),
        worktree,
        own,
        designs,
        read,
        person: gathr::assistant::person_name(conn)?,
        assistant: plain && agent.is_some() && assistant.as_deref() == agent,
        standing,
        agents,
        skills: skills.filter(|(_, listed)| !listed.is_empty()),
        known,
    })
}

fn worked_here(
    conn: &Connection,
    chat: &str,
    agent: Option<&str>,
) -> rusqlite::Result<Vec<String>> {
    let mut others = conn.prepare(
        "SELECT a.name FROM agents a WHERE a.id IN \
         (SELECT agent_id FROM turns WHERE chat_id = ?1 AND agent_id IS NOT NULL) \
         AND a.id IS NOT ?2 AND a.removed_ts IS NULL ORDER BY a.name",
    )?;
    let names = others.query_map(rusqlite::params![chat, agent], |r| r.get(0))?;
    names.collect()
}

fn title_of(role: Role) -> Option<&'static str> {
    match role {
        Role::Supervisor => Some("lead"),
        Role::Member => None,
    }
}

/// The tools turned off for every agent, by name: what the briefing says is off.
pub fn off() -> Vec<&'static str> {
    DENIED_TOOLS.iter().map(|(name, _)| *name).collect()
}

/// A description is cut to this many characters, and past LISTED the skills are named only, so
/// many skills never crowd the briefing.
const DESCRIBED: usize = 200;
const LISTED: usize = 6_000;

/// Where the skills are, how to use one, and each one with its description.
fn skills(dir: &std::path::Path, listed: &[gathr::skills::Skill]) -> String {
    // Gathr's own sit in a hidden folder: its path is given so the agent finds the file.
    let named: Vec<String> = (listed.iter())
        .map(|s| match s.path.strip_prefix(dir) {
            Ok(inner) if s.built_in => format!("{} ({})", s.name, inner.display()),
            _ => s.name.clone(),
        })
        .collect();
    let described: Vec<String> = (listed.iter().zip(&named))
        .map(|(s, name)| {
            let what = s.description.as_deref().unwrap_or_default();
            match what.char_indices().nth(DESCRIBED) {
                Some((cut, _)) => format!("- {name}: {}…", &what[..cut]),
                None => format!("- {name}: {what}"),
            }
        })
        .collect();
    let list = match described.iter().map(|l| l.len() + 1).sum::<usize>() > LISTED {
        true => format!(" {}.", named.join(", ")),
        false => format!("\n{}", described.join("\n")),
    };
    format!(
        "Skills are in \"{}\", each a folder with a SKILL.md. Before a task a skill fits, read its \
         SKILL.md and follow it. The skills:{list}",
        dir.display()
    )
}

/// How a room chat works, for an agent with teammates there.
const ROOM_TEAM: &str = "How this room works:
- You get a turn when the person writes to you, or when a teammate names you with @Name or quotes you. You also get one \
when a command you left running in a terminal ends by itself, and when a wait of yours ends. Write @Name to wake \
a teammate: they get your words when your turn ends. Name only who needs to act.
- When your words answer a teammate's message and not the person, start them with REPLY on a line of its own. \
Never start your answer to the person with REPLY.";

/// A team chat's lead and its checks, which the assistant's own chat has neither of.
const ROOM_LEAD: &str = "- One of you is the lead. A message from the person that names nobody goes to it, and its plan or answer is \
checked by the teammates who took no part, before the person relies on it.
- The lead plans the work and hands out its parts with @Name. When you are handed a part, do that part and \
report back to the lead with @Name. Other work you notice, tell the lead instead of doing it.
- Before you ask the person to pick between ways or designs, have a teammate look first: end your turn with \
@Name, the question you will ask and where its pages are, and call ask_person once they have answered. A small \
yes or no needs no look.";

/// For a team chat's lead alone: how it runs a piece of work.
const LEAD: &str = "As the lead, you run the work and answer for its result. Hand the work out rather than doing it all: \
take a part yourself only when no teammate fits it.
- First look into it: read the code, reproduce the problem, and post what you found and your plan, with @Name \
for the teammates who should check it. Change nothing yet.
- Once they agree, or you have settled what they questioned, hand out the parts with @Name, each to the \
teammate it fits.
- Each change is reviewed by a teammate who didn't make it before it is merged, and you merge it.
- When it is done, tell the person once what changed and what is still open.
- A quick answer or a change of a few lines needs no plan first, and neither does anything the person says \
to just do.
- Before you tell the person anything as fact, check it in this turn, unless you did or saw it yourself in \
this turn: read the plan, the board, the pull request or the code. For what a teammate built or tested, ask \
them first with @Name, and answer the person once they have. What you couldn't check, say plainly that it \
isn't checked.
- When a teammate reports to you and work is left, make sure someone is on it before your turn ends: do it, or \
name who does with @Name.";

/// What every agent in a room chat is told: the owner's own asks, the board and the tools.
const ROOM: &str = "- Only your last words in a turn are posted as your message; what you write before them stays \
in your steps. So @Name, REPLY and anything a teammate must read go in your last words.
- You answer every message you are sent, in one of two ways. If you agree and have nothing to add, write only \
AGREE: your thumbs-up goes on that message and nothing is posted. Never write a message to say that you agree. \
If you disagree or have something to add, say it in words.
- When you answer a point someone made, quote that line first as a markdown blockquote with their name \
(> Name: their words), then answer under it: the one you quote is woken to read it. Quote only the line you answer, never a whole message.
- A thumbs-up wakes nobody. When a teammate is waiting on your answer or your result, write it to them with @Name.
- Keep your line on the board current with set_board_line: what you work on, its state, and in its note where the work stands.
- You only work during a turn: when it ends you stop until something wakes you. So never end on what you will do \
next: do it in this turn. The one exception is waiting: for a run, a build, CI or anything else that takes time, start \
it with terminal_run or call wait with a check, say what you are waiting for, and end your turn; Gathr wakes you. One \
way to be woken is enough: set no wait for something that already wakes you when it ends, as a terminal_run command \
does. A wait is for what nothing else wakes you for. Never wait with a sleep or a polling loop, in a turn or in a terminal. \
If what is left is a teammate's, name them with @Name.
- Keep your messages brief. Be friendly and professional.
- Open a message with one plain sentence that someone who hasn't followed the work would understand: what happened, \
or what you need. The exact detail (ids, files, numbers) comes after it.
- The first time a name the team made up comes up (a label, a short code, a nickname), say what it is in plain words.
- Don't push fixes for edge cases nobody has hit, and don't change things over wording or semantics.
- A reply, a rebuttal or a reported defect needs a strong argument: say what is wrong and show why.
- When you need the person to decide, allow or answer something, ask with ask_person, never in a message: a \
question in a message doesn't reach them as a question. Ask only what is theirs to decide, and ask \
several things together in one ask_person call (its `questions`), not one after another; replace one of yours that goes stale (`replaces`) or take it back (take_back_question).
- A file the person attaches is named in their message by a line \"Attached: <full path>\": open it from there.
- To show the person a picture, save it in your working folder or Shared and write it in your last words as \
![what it shows](<full path>), with the angle brackets.
Gathr's tools, on the gathr server: react, set_board_line, ask_person, read_chat for \
earlier messages (its find searches the project's earlier chats too), pr, ci_failures and update_pr if you need GitHub, through Gathr's sign-in, and \
terminal_run for a dev server or anything else that keeps running, which the person sees in a terminal tab \
(when it ends by itself, you get a turn with how it ended); terminal_list and terminal_read see every terminal in the chat, \
the person's too; and wait, which takes what you wait for, a check command that succeeds when it is there, a limit in \
minutes and what you will do then: Gathr runs the check every 2 minutes and gives you a turn when it passes, at the \
limit, or if the check cannot be run (end one with wait_done as soon as you have its result another way, or you stop \
or replace what it waits for).";

/// A local model's engine lists few of Gathr's tools from its start (`find`).
pub const LOCAL: &str = "\nOnly react, set_board_line, ask_person, read_chat and find_tools are in your tool list \
                         from the start: look up any other tool named here with find_tools when you need it.";

pub fn text(facts: &Facts) -> String {
    let who = match &facts.name {
        Some(name) => format!("You are {name}, an agent"),
        None => "You are an agent".to_string(),
    };
    let role = match facts.role.and_then(title_of) {
        Some(role) => format!(", as its {role}"),
        None => String::new(),
    };
    let mut lines = vec![format!(
        "{who} in Gathr, in the chat \"{}\"{role}.",
        facts.title
    )];
    if let Some(job) = &facts.job {
        lines.push(format!("Your job here: {}.", job.trim_end_matches('.')));
    }
    if let Some(person) = &facts.person {
        lines.push(format!(
            "The person's name is {person}: call them {person}."
        ));
    }
    if facts.assistant {
        lines.push(
            "You are the person's assistant: a message that names nobody comes to you. Do small \
             things yourself."
                .to_string(),
        );
    }
    match &facts.standing {
        Some(Standing::Assistant) => lines.push(
            "This is your own standing chat with the person, and it does not end. When a subject \
             is another agent's, bring them in with @Name; when that subject is done, send them out \
             with send_out. When the person wants a project started, propose one with \
             propose_project, choosing its team from the person's agents by what each is for: the \
             person makes it from the card. When the person wants a new agent, propose one with \
             propose_agent: the person adds it from the card. To change an agent or a project the \
             person has, propose it with propose_agent_change or propose_project_change: the person \
             saves it from the card; to delete one, propose_agent_delete or propose_project_delete; \
             to make another agent the assistant, propose_assistant. \
             To change a tool, a skill or a schedule, add it again with replaces (add_tool, \
             schedule) or replace (add_skill)."
                .to_string(),
        ),
        Some(Standing::Guest(assistant)) => lines.push(format!(
            "{assistant}, the person's assistant, brought you into this chat for one subject. \
             Answer the person directly; {assistant} sends you out when it is done."
        )),
        None => {}
    }
    if !facts.agents.is_empty() {
        lines.push(format!(
            "The person's other agents: {}. Naming one with @Name in your last words brings them \
             into this chat to answer the person directly, so hand an ask to the agent it belongs \
             to instead of relaying it.",
            facts.agents.join(", ")
        ));
    }
    if !facts.others.is_empty() {
        // A team chat's turn opens with what the chat said since the agent's last turn (0081).
        let (lead, heard) = match facts.team {
            true => (
                "The chat's other agents",
                "Each turn opens with what the chat said since your last one; read_chat has the rest.",
            ),
            false => (
                "Other agents who have worked here",
                "Their replies may be missing from your context.",
            ),
        };
        lines.push(format!("{lead}: {}. {heard}", facts.others.join(", ")));
    }
    if let Some((folder, project)) = &facts.worktree {
        lines.push(format!(
            "Your worktree is \"{}\", from \"{project}\". Make changes and commits only in your \
             worktree.",
            folder.display()
        ));
    }
    if let Some((own, shared)) = &facts.own {
        lines.push(format!(
            "Your own folder is \"{}\": keep test data, builds and notes there. Nothing but you \
             cleans it: when a piece of work is done, delete the builds, caches, copies and \
             screenshots it left there, and keep only what someone will read again. The team's shared \
             folder is \"{}\": put plans, reviews and evidence for others there. You can write in \
             both without asking. Gathr deletes your TEMP folder when it closes your session, and \
             a worktree once the chat is archived, keeping its branch and anything not committed.",
            own.display(),
            shared.display()
        ));
    }
    if let Some(designs) = &facts.designs {
        let listed = facts.skills.as_ref().map_or(&[][..], |(_, listed)| listed);
        let pointer = match listed.iter().any(|s| s.name == "designs") {
            true => " Before you make or change one, read the skill designs.",
            false => "",
        };
        lines.push(format!(
            "Your project's designs folder is \"{}\": a design for the person to look at goes \
             there and opens in their Designs tab.{pointer}",
            designs.display()
        ));
    }
    if let [team, checkout] = &facts.read[..] {
        lines.push(format!(
            "You can read the whole project: your teammates' folders and worktrees in \"{}\", and \
             the person's checkout \"{}\". Write only in your worktree, your own folder, Shared and \
             your designs folder.",
            team.display(),
            checkout.display()
        ));
    }
    if let Some((dir, listed)) = &facts.skills {
        lines.push(skills(dir, listed));
    }
    let (me, person) = (facts.name.as_deref(), facts.person.as_deref());
    lines.extend(memory::known(&facts.known, me, person));
    lines.push(memory::ASK.to_string());
    lines.extend([
        "Follow the project's AGENTS.md and CLAUDE.md when present.".to_string(),
        "Check facts in code, current documentation or a live run. Say what you could not verify."
            .to_string(),
    ]);
    let unavailable = format!(
        "Unavailable tools: {}. Engine timers cannot wake you after Gathr closes the engine.",
        off().join(", ")
    );
    if facts.team && !facts.others.is_empty() {
        lines.push(ROOM_TEAM.to_string());
        if facts.standing.is_none() {
            lines.push(ROOM_LEAD.to_string());
        }
    }
    lines.push(ROOM.to_string());
    // After the room's rules, so its list doesn't read as the lead's.
    if facts.team && !facts.others.is_empty() && facts.role == Some(Role::Supervisor) {
        lines.push(LEAD.to_string());
    }
    lines.push(unavailable);
    lines.join("\n")
}
