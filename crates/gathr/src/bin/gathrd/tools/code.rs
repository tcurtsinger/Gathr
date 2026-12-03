//! `code_outline`, `code_find` and `code_uses` (`gathr::code`): answers from an index of a git
//! checkout, kept in `<data>/code/<project id>.db`, or `<chat id>.db` in a chat with no project.
//! Where an agent works is its Gathr worktree and each checkout its steps name, newest first
//! (`gathr::in_hand::checkouts`): a full path picks the checkout it is in, wherever that is; else
//! the answer is from the caller's latest, or with `of` a teammate's. They only read, as
//! `code_changes` does, which tells what the chat's agents changed in those checkouts against each
//! one's main line by symbol (with no project, a checkout without `origin/HEAD` from its own HEAD).
//! `code_edit` changes one symbol, and its step lists the file as a file tool's does.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use axum::http::request::Parts;
use gathr::code::{Ask, How};
use gathr::folders::real;
use gathr::in_hand::{full, top};
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, schemars, tool, tool_router};
use rusqlite::OptionalExtension;
use serde_json::json;

use super::Caller;
use super::server::{Tools, caller_of};

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Outline {
    /// A file or folder: a full path picks its checkout; else from your latest checkout.
    path: String,
    /// For a file: only symbols from this line on.
    from: Option<i64>,
    /// A teammate's name: from their latest checkout.
    of: Option<String>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Find {
    /// A symbol's name, or its path such as Timer/fire.
    name: String,
    /// Only this kind: function, method, class, struct, enum, member, interface, trait, impl,
    /// type, field, constant, module, namespace or macro.
    kind: Option<String>,
    /// Only in this folder or file; a full path picks its checkout.
    #[serde(rename = "in")]
    within: Option<String>,
    /// With three matches or fewer, each one's whole text too.
    body: Option<bool>,
    /// A teammate's name: in their latest checkout.
    of: Option<String>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Uses {
    /// The name used.
    name: String,
    /// Only in this folder or file; a full path picks its checkout.
    #[serde(rename = "in")]
    within: Option<String>,
    /// A teammate's name: in their latest checkout.
    of: Option<String>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Changes {
    /// One agent's name, a teammate's or yours: only theirs, in full.
    of: Option<String>,
    /// Only in this folder or file; a full path: only its checkout.
    #[serde(rename = "in")]
    within: Option<String>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Edit {
    Replace,
    Before,
    After,
    Delete,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Change {
    /// A symbol's name, or its path such as Timer/fire.
    symbol: String,
    /// replace, before, after or delete.
    how: Edit,
    /// What goes in, for all but delete.
    text: Option<String>,
    /// Only in this folder or file; a full path picks its checkout.
    #[serde(rename = "in")]
    within: Option<String>,
    /// When several match: any line inside the one meant.
    line: Option<i64>,
}

#[tool_router(router = code_router, vis = "pub(super)")]
impl Tools {
    #[tool(
        description = "A file's symbols, nested, each with its kind, lines and signature; for a folder, each file's \
                       top-level ones, or its map when too large. Cheaper than reading the file. A full path picks \
                       its git checkout; else from your latest."
    )]
    async fn code_outline(
        &self,
        Parameters(ask): Parameters<Outline>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let of = ask.of;
        let ask = Ask::Outline {
            path: ask.path,
            from: ask.from,
        };
        self.code(caller_of(&parts)?, "code_outline", ask, of).await
    }

    #[tool(
        description = "Find symbols by name or path (Timer/fire) in your latest checkout, or the one a full path in \
                       in is in: file, lines and signature, and with body their whole text."
    )]
    async fn code_find(
        &self,
        Parameters(ask): Parameters<Find>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let of = ask.of;
        let ask = Ask::Find {
            name: ask.name,
            kind: ask.kind,
            within: ask.within,
            body: ask.body.unwrap_or(false),
        };
        self.code(caller_of(&parts)?, "code_find", ask, of).await
    }

    #[tool(
        description = "Where code in your latest checkout, or the one a full path in in is in, names something, \
                       by name, grouped by file and the symbol each use is in."
    )]
    async fn code_uses(
        &self,
        Parameters(ask): Parameters<Uses>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let of = ask.of;
        let ask = Ask::Uses {
            name: ask.name,
            within: ask.within,
        };
        self.code(caller_of(&parts)?, "code_uses", ask, of).await
    }

    #[tool(
        description = "What each agent in the chat changed in its git checkouts against each one's main line: files, \
                       lines, and symbols new, changed or gone."
    )]
    async fn code_changes(
        &self,
        Parameters(ask): Parameters<Changes>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let said = self.changes(&caller, ask).await;
        Ok(self.respond(&caller, "code_changes", started, said).await)
    }

    #[tool(
        description = "Change one symbol in your latest checkout, or the one a full path in in is in, without \
                       reading the file: replace it (its doc comment and attributes too, as code_find with body shows \
                       it), add text before or after it, or delete it."
    )]
    async fn code_edit(
        &self,
        Parameters(ask): Parameters<Change>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let symbol = ask.symbol.clone();
        let mut edit = gathr::code::Edit {
            symbol: ask.symbol,
            how: match ask.how {
                Edit::Replace => How::Replace,
                Edit::Before => How::Before,
                Edit::After => How::After,
                Edit::Delete => How::Delete,
            },
            text: ask.text.unwrap_or_default(),
            within: ask.within,
            line: ask.line,
            whole: false,
        };
        let said = match self.checkout(&caller, None, edit.within.as_deref()).await {
            Ok(Ok(picked)) => {
                edit.within = picked.path.clone().or(edit.within);
                edit.whole = !picked.own;
                self.edited(&caller, picked, edit, &symbol).await
            }
            Ok(Err(said)) => Ok(said),
            Err(why) => Err(why),
        };
        Ok(self.respond(&caller, "code_edit", started, said).await)
    }
}

impl Tools {
    async fn code(
        &self,
        caller: Caller,
        tool: &str,
        ask: Ask,
        of: Option<String>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let said = self.answered(&caller, ask, of.as_deref()).await;
        Ok(self.respond(&caller, tool, started, said).await)
    }

    async fn answered(
        &self,
        caller: &Caller,
        mut ask: Ask,
        of: Option<&str>,
    ) -> Result<String, String> {
        let given = path_of(&mut ask).cloned();
        let picked = match self.checkout(caller, of, given.as_deref()).await? {
            Ok(picked) => picked,
            Err(said) => return Ok(said),
        };
        if let (Some(path), Some(full)) = (path_of(&mut ask), picked.path) {
            *path = full;
        }
        let (store, dir, files) = (picked.store, picked.dir, picked.files);
        let said =
            tokio::task::spawn_blocking(move || gathr::code::answer(&store, &dir, files, &ask))
                .await
                .map_err(|e| format!("the code index failed: {e}"))??;
        Ok(first(picked.first, said))
    }

    /// The edit in the checkout `picked`. A write Gathr would ask about from the agent's own file
    /// tools (`gathr::approvals::ask`: outside its folders, and no earlier Allow in the chat covers
    /// it) asks the person the same way, on its turn, and is made once they allow it.
    async fn edited(
        &self,
        caller: &Caller,
        picked: Picked,
        edit: gathr::code::Edit,
        symbol: &str,
    ) -> Result<String, String> {
        let (data, chats) = (self.chats.data.path().to_path_buf(), self.chats.clone());
        let (folders, from_before) = (caller.folders.clone(), caller.from_before);
        let (agent, chat) = (caller.agent.clone(), caller.chat.clone());
        let asks = move |path: &Path| {
            let input = json!({ "file_path": path });
            let why = gathr::approvals::ask("Edit", &input, &folders, &data, from_before);
            why.is_some_and(|_| chats.covering(agent.as_deref(), &chat, path).is_none())
        };
        let (store, dir, files) = (picked.store, picked.dir, picked.files);
        let data = self.chats.data.path().to_path_buf();
        let run = |asks: Box<dyn Fn(&Path) -> bool + Send>| {
            let (store, dir, files, data) =
                (store.clone(), dir.clone(), files.clone(), data.clone());
            let edit = edit.clone();
            let made = move || gathr::code::edit(&store, &dir, files, &data, &edit, asks);
            tokio::task::spawn_blocking(made)
        };
        let failed = |e: tokio::task::JoinError| Err(format!("the edit failed: {e}"));
        let mut edited = run(Box::new(asks)).await.unwrap_or_else(failed)?;
        if let Some(path) = edited.asks.take() {
            let input = json!({ "file_path": path });
            let allowed = tokio::select! {
                allowed = self.chats.ask_service(caller, input, crate::turns::WRITE) => allowed,
                () = self.state.stopped() => false,
            };
            if !allowed {
                let at = path.display();
                return Ok(format!("{at} wasn't allowed, so nothing was written."));
            }
            edited = run(Box::new(|_| false)).await.unwrap_or_else(failed)?;
        }
        if let Some(changed) = edited.changed {
            caller.edited(symbol, changed);
        }
        Ok(first(picked.first, edited.said))
    }

    async fn changes(&self, caller: &Caller, ask: Changes) -> Result<String, String> {
        let team = self.team(caller, None, true).await?;
        let mut agents: Vec<&Agent> = team.agents.iter().collect();
        // The caller first, as "You".
        agents.sort_by_key(|a| caller.agent.as_ref() != Some(&a.id));
        let mut lists = owned(&agents);
        if let Some(of) = ask.of.as_deref() {
            let them = match named(&team.agents, of) {
                Ok(at) => &team.agents[at],
                Err(said) => return Ok(said),
            };
            let at = agents.iter().position(|a| a.id == them.id);
            lists
                .iter_mut()
                .enumerate()
                .for_each(|(i, l)| l.retain(|_| Some(i) == at));
        }
        let whole = ask.within.as_deref().and_then(full);
        let only = match &whole {
            Some(path) => match top(path) {
                Some(top) => Some(top),
                None => return Ok(not_git(path)),
            },
            None => None,
        };
        if let Some(only) = &only {
            lists.iter_mut().for_each(|l| l.retain(|d| d == only));
            // In no agent's folder and named by no step: still the one asked for.
            if lists.iter().all(Vec::is_empty) {
                lists.last_mut().expect("nobody's").push(only.clone());
            }
        }
        let (mut trees, mut left) = (Vec::new(), Vec::new());
        for (i, mut dirs) in lists.into_iter().enumerate() {
            let a = agents.get(i);
            let name = match a {
                Some(a) if caller.agent.as_ref() == Some(&a.id) => "You".to_string(),
                Some(a) => a.name.clone(),
                None => String::new(),
            };
            let tree = a.and_then(|a| a.tree.as_ref());
            let most = gathr::code::CHECKOUTS + usize::from(tree.is_some());
            if dirs.len() > most {
                let whose = if name.is_empty() { "elsewhere" } else { &name };
                left.push(format!("{whose} {}", dirs.len() - most));
                dirs.truncate(most);
            }
            trees.extend(dirs.into_iter().map(|dir| gathr::code::Tree {
                name: name.clone(),
                named: Some(&dir) != tree,
                dir,
            }));
        }
        if trees.is_empty() {
            return Ok(match team.alone {
                true => GIVE_A_PATH.into(),
                false => "No agent in this chat has a git worktree.".into(),
            });
        }
        let within = match &whole {
            Some(path) => Some(real(path).display().to_string()),
            None => ask.within,
        };
        let home = only.unwrap_or_else(|| caller.cwd.clone());
        let project = team.project.as_deref();
        let said =
            gathr::code::changes(&team.store, project, trees, within.as_deref(), &home).await?;
        Ok(match left.is_empty() {
            true => said,
            false => format!(
                "{said}\nOlder checkouts left out: {}. in with a full path gives one.",
                left.join(", ")
            ),
        })
    }

    /// The caller's project and its chat's code index, and the agents in its chat, each with where
    /// it works when `all`, or when it is the caller or the one `of` names.
    async fn team(&self, caller: &Caller, of: Option<&str>, all: bool) -> Result<Team, String> {
        let (chat, data) = (caller.chat.clone(), self.chats.data.path().to_path_buf());
        let me = caller.agent.clone();
        let of = of.map(|o| o.trim().trim_start_matches('@').to_string());
        let (id, project, agents) = self
            .chats
            .writer
            .call(move |c| {
                let sql = "SELECT project_id FROM chats WHERE id = ?1";
                let id: Option<Option<String>> =
                    c.query_row(sql, [&chat], |r| r.get(0)).optional()?;
                let tree = gathr::files::tree(c, &data, &chat)?;
                let mut agents = Vec::new();
                for m in gathr::team::members(c, &chat)? {
                    let mine = (tree.agents.iter()).find(|p| p.agent.as_ref() == Some(&m.agent));
                    let tree = mine
                        .map(|p| p.path.clone())
                        .filter(|p| p.join(".git").exists());
                    let asked = of
                        .as_ref()
                        .is_some_and(|of| m.name.eq_ignore_ascii_case(of));
                    let steps = match all || asked || me.as_ref() == Some(&m.agent) {
                        true => gathr::in_hand::steps(c, &chat, &m.agent)?,
                        false => Vec::new(),
                    };
                    let own = gathr::folders::place(c, &data, &chat, &m.agent)?.agent;
                    agents.push((m.agent, m.name, tree, steps, own));
                }
                let project = tree.project.map(|p| p.path);
                Ok::<_, gathr::Error>((id.flatten(), project, agents))
            })
            .await
            .ok_or("the database didn't answer")?
            .map_err(|e| e.to_string())?;
        let agents = tokio::task::spawn_blocking(move || {
            let agents = agents
                .into_iter()
                .map(|(id, name, tree, steps, own)| Agent {
                    named: gathr::in_hand::checkouts(&steps, top),
                    own: real(&own),
                    id,
                    name,
                    tree,
                });
            agents.collect::<Vec<_>>()
        })
        .await
        .map_err(|e| format!("the steps weren't read: {e}"))?;
        Ok(Team {
            store: gathr::code::place(self.chats.data.path(), id.as_ref().unwrap_or(&caller.chat)),
            alone: id.is_none(),
            project,
            agents,
        })
    }

    /// The checkout to answer from: the one a full `path` is in, else the latest of the agent `of`
    /// names, else the caller's; or what to answer when it isn't a git checkout or `of` names none.
    async fn checkout(
        &self,
        caller: &Caller,
        of: Option<&str>,
        path: Option<&str>,
    ) -> Result<Result<Picked, String>, String> {
        let team = self.team(caller, of, false).await?;
        let mine = (team.agents.iter()).find(|a| caller.agent.as_ref() == Some(&a.id));
        let whole = path.and_then(full);
        let dir = match (&whole, of) {
            (Some(path), _) => match top(path) {
                Some(top) => top,
                None => return Ok(Err(not_git(path))),
            },
            (None, Some(of)) => {
                let them = match named(&team.agents, of) {
                    Ok(at) => &team.agents[at],
                    Err(said) => return Ok(Err(said)),
                };
                match them.named.first().or(them.tree.as_ref()) {
                    Some(dir) => dir.clone(),
                    None => return Ok(Err(format!("{} has no git checkout here.", them.name))),
                }
            }
            (None, None) => (mine.and_then(|m| m.named.first()))
                .cloned()
                .unwrap_or_else(|| caller.cwd.clone()),
        };
        let Some(files) = gathr::code::view(&dir, gathr::code::indexed).await? else {
            // With no project, the agent's own folder is a plain one: a path says where to look.
            return Ok(Err(match (team.alone, &whole, of) {
                (true, None, None) => GIVE_A_PATH.into(),
                _ => not_git(&dir),
            }));
        };
        let own = real(&dir) == real(&caller.cwd);
        let many = mine.is_some_and(|m| m.named.len() > 1);
        Ok(Ok(Picked {
            store: team.store,
            first: (!own || many).then(|| format!("In {}:", dir.display())),
            path: whole.map(|p| real(&p).display().to_string()),
            dir,
            files,
            own,
        }))
    }
}

/// A chat's code index (its project's, or its own when it has none, `alone`), its project's
/// folder, and its agents.
struct Team {
    store: PathBuf,
    alone: bool,
    project: Option<PathBuf>,
    agents: Vec<Agent>,
}

/// An agent of the chat: its id and name, its Gathr worktree when that is a git checkout, the
/// checkouts its steps name, newest first (read only for those `team` was asked about), and its
/// own folder.
struct Agent {
    id: String,
    name: String,
    tree: Option<PathBuf>,
    named: Vec<PathBuf>,
    own: PathBuf,
}

/// Every checkout of the chat (each agent's Gathr worktree and every one any agent's steps name)
/// once, under its owner, as `agents` are ordered, and last those of no agent: the Gathr worktree
/// first, then those its owner's steps name, newest first, then those only others' steps name. A
/// checkout is the agent's whose Gathr worktree it is or whose own folder it is in: looking at
/// one is not changing it.
fn owned(agents: &[&Agent]) -> Vec<Vec<PathBuf>> {
    let owner = |dir: &PathBuf| {
        let tree = agents.iter().position(|a| a.tree.as_ref() == Some(dir));
        tree.or_else(|| agents.iter().position(|a| dir.starts_with(&a.own)))
    };
    let mut lists: Vec<Vec<PathBuf>> = agents
        .iter()
        .map(|a| a.tree.iter().cloned().collect())
        .collect();
    lists.push(Vec::new());
    let named = (agents.iter().enumerate()).flat_map(|(i, a)| a.named.iter().map(move |d| (i, d)));
    let (own, others): (Vec<_>, Vec<_>) = named.partition(|(i, d)| owner(d) == Some(*i));
    for (_, dir) in own.into_iter().chain(others) {
        let list = &mut lists[owner(dir).unwrap_or(agents.len())];
        if !list.contains(dir) {
            list.push(dir.clone());
        }
    }
    lists
}

/// The checkout an answer is from: the chat's store, its folder and files, the full path asked
/// with as the disk names it, whether it is the caller's Gathr worktree, and the answer's first line
/// naming it when it isn't or the caller works in several.
struct Picked {
    store: PathBuf,
    dir: PathBuf,
    files: BTreeMap<String, String>,
    path: Option<String>,
    own: bool,
    first: Option<String>,
}

/// The path an ask names: a file or folder, or where to look.
fn path_of(ask: &mut Ask) -> Option<&mut String> {
    match ask {
        Ask::Outline { path, .. } => Some(path),
        Ask::Find { within, .. } | Ask::Uses { within, .. } => within.as_mut(),
    }
}

fn first(first: Option<String>, said: String) -> String {
    match first {
        Some(first) => format!("{first}\n{said}"),
        None => said,
    }
}

const GIVE_A_PATH: &str =
    "Give a file or folder by its full path: the code tools answer from the git checkout it is in.";

fn not_git(path: &Path) -> String {
    format!(
        "{} isn't a git checkout, so it isn't indexed.",
        path.display()
    )
}

/// The agent named `of`, any case, or a refusal naming those there are.
fn named(agents: &[Agent], of: &str) -> Result<usize, String> {
    let of = of.trim().trim_start_matches('@');
    if let Some(at) = agents.iter().position(|a| a.name.eq_ignore_ascii_case(of)) {
        return Ok(at);
    }
    let names: Vec<&str> = agents.iter().map(|a| a.name.as_str()).collect();
    Err(format!(
        "No agent in this chat is named {of}: give one of {}.",
        names.join(", ")
    ))
}
