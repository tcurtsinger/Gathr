//! `code_outline`, `code_find` and `code_uses` (`gathr::code`): answers from an index of the
//! caller's own checkout, or with `of` a teammate's worktree, kept in `<data>/code/<project id>.db`.
//! They only read, as `code_changes` does, which tells what the chat's agents changed against the
//! main line by symbol. `code_edit` changes one symbol in the caller's checkout, and its step lists
//! the file as a file tool's does.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use axum::http::request::Parts;
use gathr::code::{Ask, How};
use gathr::files::Part;
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, schemars, tool, tool_router};
use rusqlite::OptionalExtension;

use super::Caller;
use super::server::{Tools, caller_of};

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Outline {
    /// A file or folder, from your checkout or as a full path inside it.
    path: String,
    /// For a file: only symbols from this line on.
    from: Option<i64>,
    /// A teammate's name: from their worktree.
    of: Option<String>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Find {
    /// A symbol's name, or its path such as Timer/fire.
    name: String,
    /// Only this kind: function, method, class, struct, enum, member, interface, trait, impl,
    /// type, field, constant, module, namespace or macro.
    kind: Option<String>,
    /// Only in this folder or file.
    #[serde(rename = "in")]
    within: Option<String>,
    /// With three matches or fewer, each one's whole text too.
    body: Option<bool>,
    /// A teammate's name: in their worktree.
    of: Option<String>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Uses {
    /// The name used.
    name: String,
    /// Only in this folder or file.
    #[serde(rename = "in")]
    within: Option<String>,
    /// A teammate's name: in their worktree.
    of: Option<String>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Changes {
    /// One agent's name, a teammate's or yours: only theirs, in full.
    of: Option<String>,
    /// Only in this folder or file.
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
    /// When several match: only in this folder or file.
    #[serde(rename = "in")]
    within: Option<String>,
    /// When several match: any line inside the one meant.
    line: Option<i64>,
}

#[tool_router(router = code_router, vis = "pub(super)")]
impl Tools {
    #[tool(
        description = "A file's symbols, nested, each with its kind, lines and signature; for a folder, each file's \
                       top-level ones, or its map when too large. Cheaper than reading the file."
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
        description = "Find symbols by name or path (Timer/fire) in your checkout: file, lines and signature, and \
                       with body their whole text."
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
        description = "Where code in your checkout names something (calls, types, fields), by name, grouped by file \
                       and the symbol each use is in."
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
        description = "What each agent in the chat changed in its worktree against the main line: files, lines, \
                       and symbols new, changed or gone."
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
        description = "Change one symbol in your checkout without reading the file: replace it (its doc comment \
                       and attributes too, as code_find with body shows it), add text before or after it, or delete it."
    )]
    async fn code_edit(
        &self,
        Parameters(ask): Parameters<Change>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let symbol = ask.symbol.clone();
        let edit = gathr::code::Edit {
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
        };
        let data = self.chats.data.path().to_path_buf();
        let edited = match self.checkout(&caller, None).await {
            Ok(Ok((store, dir, files))) => {
                let made = move || gathr::code::edit(&store, &dir, files, &data, &edit);
                (tokio::task::spawn_blocking(made).await)
                    .unwrap_or_else(|e| Err(format!("the edit failed: {e}")))
            }
            Ok(Err(said)) => Ok(gathr::code::Edited {
                said,
                changed: None,
            }),
            Err(why) => Err(why),
        };
        let said = edited.map(|e| {
            if let Some(changed) = e.changed {
                caller.edited(&symbol, changed);
            }
            e.said
        });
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
        ask: Ask,
        of: Option<&str>,
    ) -> Result<String, String> {
        let (store, dir, files) = match self.checkout(caller, of).await? {
            Ok(checkout) => checkout,
            Err(said) => return Ok(said),
        };
        tokio::task::spawn_blocking(move || gathr::code::answer(&store, &dir, files, &ask))
            .await
            .map_err(|e| format!("the code index failed: {e}"))?
    }

    async fn changes(&self, caller: &Caller, ask: Changes) -> Result<String, String> {
        let mut team = self.team(caller).await?;
        let mut trees: Vec<Part> = match ask.of.as_deref() {
            Some(of) => match named(&team.trees, of) {
                Ok(at) => vec![team.trees.swap_remove(at)],
                Err(said) => return Ok(said),
            },
            None => team.trees,
        };
        // The caller first, as "You".
        trees.sort_by_key(|p| p.agent != caller.agent);
        let (Some(project), false) = (team.project, trees.is_empty()) else {
            return Ok("No agent in this chat has a git worktree.".into());
        };
        let home = match ask.of {
            Some(_) => trees[0].path.clone(),
            None => caller.cwd.clone(),
        };
        let trees = trees.into_iter().map(|p| gathr::code::Tree {
            name: match p.agent == caller.agent {
                true => "You".into(),
                false => p.name,
            },
            dir: p.path,
        });
        let store = gathr::code::place(self.chats.data.path(), &team.id);
        let within = ask.within.as_deref();
        gathr::code::changes(&store, &project, trees.collect(), within, &home).await
    }

    /// The caller's project and the git worktrees of the agents in its chat.
    async fn team(&self, caller: &Caller) -> Result<Team, String> {
        let (chat, data) = (caller.chat.clone(), self.chats.data.path().to_path_buf());
        let (id, tree) = self
            .chats
            .writer
            .call(move |c| {
                let sql = "SELECT project_id FROM chats WHERE id = ?1";
                let id: Option<Option<String>> =
                    c.query_row(sql, [&chat], |r| r.get(0)).optional()?;
                let tree = gathr::files::tree(c, &data, &chat)?;
                Ok::<_, gathr::Error>((id.flatten(), tree))
            })
            .await
            .ok_or("the database didn't answer")?
            .map_err(|e| e.to_string())?;
        let id = id.ok_or("this chat has no project, so there is no code index")?;
        let trees = tree
            .agents
            .into_iter()
            .filter(|p| p.path.join(".git").exists());
        Ok(Team {
            id,
            project: tree.project.map(|p| p.path),
            trees: trees.collect(),
        })
    }

    /// The caller's project's store, the checkout (the caller's own, else that of the agent `of`
    /// names) and its files, or what to answer when it isn't a git checkout or `of` names none.
    async fn checkout(
        &self,
        caller: &Caller,
        of: Option<&str>,
    ) -> Result<Result<Checkout, String>, String> {
        let mut team = self.team(caller).await?;
        let dir = match of {
            Some(of) => match named(&team.trees, of) {
                Ok(at) => team.trees.swap_remove(at).path,
                Err(said) => return Ok(Err(said)),
            },
            None => caller.cwd.clone(),
        };
        let Some(files) = gathr::code::view(&dir, gathr::code::indexed).await? else {
            let at = dir.display();
            return Ok(Err(format!(
                "{at} isn't a git checkout, so it isn't indexed."
            )));
        };
        let store = gathr::code::place(self.chats.data.path(), &team.id);
        Ok(Ok((store, dir, files)))
    }
}

/// A chat's project id and folder, and its agents' git worktrees.
struct Team {
    id: String,
    project: Option<PathBuf>,
    trees: Vec<Part>,
}

/// The worktree of the agent named `of`, any case, or a refusal naming those there are.
fn named(trees: &[Part], of: &str) -> Result<usize, String> {
    let of = of.trim().trim_start_matches('@');
    if let Some(at) = trees.iter().position(|p| p.name.eq_ignore_ascii_case(of)) {
        return Ok(at);
    }
    let names: Vec<&str> = trees.iter().map(|p| p.name.as_str()).collect();
    Err(match names.is_empty() {
        true => format!("{of} has no worktree here: no agent in this chat has one."),
        false => format!(
            "{of} has no worktree here: give one of {}.",
            names.join(", ")
        ),
    })
}

/// A project's store, a checkout and its files.
type Checkout = (PathBuf, PathBuf, BTreeMap<String, String>);
