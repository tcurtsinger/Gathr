//! `code_outline`, `code_find` and `code_uses` (`gathr::code`): answers from an index of the
//! caller's own checkout, kept in `<data>/code/<project id>.db`. They only read. `code_edit` changes
//! one symbol in that checkout, and its step lists the file as a file tool's does.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use axum::http::request::Parts;
use gathr::code::{Ask, How};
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
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct Uses {
    /// The name used.
    name: String,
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
                       top-level ones. Cheaper than reading the file."
    )]
    async fn code_outline(
        &self,
        Parameters(ask): Parameters<Outline>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let ask = Ask::Outline {
            path: ask.path,
            from: ask.from,
        };
        self.code(caller_of(&parts)?, "code_outline", ask).await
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
        let ask = Ask::Find {
            name: ask.name,
            kind: ask.kind,
            within: ask.within,
            body: ask.body.unwrap_or(false),
        };
        self.code(caller_of(&parts)?, "code_find", ask).await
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
        let ask = Ask::Uses {
            name: ask.name,
            within: ask.within,
        };
        self.code(caller_of(&parts)?, "code_uses", ask).await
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
        let edited = match self.checkout(&caller).await {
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
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let said = self.answered(&caller, ask).await;
        Ok(self.respond(&caller, tool, started, said).await)
    }

    async fn answered(&self, caller: &Caller, ask: Ask) -> Result<String, String> {
        let (store, dir, files) = match self.checkout(caller).await? {
            Ok(checkout) => checkout,
            Err(said) => return Ok(said),
        };
        tokio::task::spawn_blocking(move || gathr::code::answer(&store, &dir, files, &ask))
            .await
            .map_err(|e| format!("the code index failed: {e}"))?
    }

    /// The caller's project's store, its checkout and the checkout's files, or what to answer when
    /// it isn't a git checkout.
    async fn checkout(&self, caller: &Caller) -> Result<Result<Checkout, String>, String> {
        let chat = caller.chat.clone();
        let project: Option<String> = self
            .chats
            .writer
            .call(move |c| {
                let sql = "SELECT project_id FROM chats WHERE id = ?1";
                c.query_row(sql, [&chat], |r| r.get(0)).optional()
            })
            .await
            .ok_or("the database didn't answer")?
            .map_err(|e| e.to_string())?
            .flatten();
        let project = project.ok_or("this chat has no project, so there is no code index")?;
        let dir = caller.cwd.clone();
        let Some(files) = gathr::code::view(&dir, gathr::code::indexed).await? else {
            let at = dir.display();
            return Ok(Err(format!(
                "{at} isn't a git checkout, so it isn't indexed."
            )));
        };
        let store = gathr::code::place(self.chats.data.path(), &project);
        Ok(Ok((store, dir, files)))
    }
}

/// A project's store, a checkout and its files.
type Checkout = (PathBuf, PathBuf, BTreeMap<String, String>);
