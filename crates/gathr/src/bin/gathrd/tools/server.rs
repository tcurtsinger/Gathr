//! The MCP server and its tools (0005), on rmcp's Streamable HTTP service. The API's guard has
//! already checked the engine's token and put its [`Caller`] on the request.

use std::sync::Arc;
use std::time::Instant;

use axum::http::request::Parts;
use gathr::event::Event;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, ServerHandler, schemars, tool, tool_handler, tool_router};
use rusqlite::{Connection, OptionalExtension};

use super::Caller;
use crate::api::State;
use crate::chats::Chats;

const DEFAULT_LIMIT: u32 = 20;
const MOST: u32 = 100;

/// The service to mount at `/mcp`. Answers are plain JSON where the call allows it, and the old
/// revisions with sessions still work (0005).
pub fn service(state: Arc<State>) -> StreamableHttpService<Tools, LocalSessionManager> {
    let config = StreamableHttpServerConfig::default()
        .with_json_response(true)
        .with_sse_keep_alive(None);
    let tools = move || {
        Ok(Tools {
            chats: state.chats.clone(),
            state: state.clone(),
            tool_router: Tools::every_router(),
        })
    };
    StreamableHttpService::new(tools, Default::default(), config)
}

/// Every tool's name, for an engine's own allow list.
pub fn names() -> Vec<String> {
    let tools = Tools::every_router().list_all();
    tools.into_iter().map(|t| t.name.to_string()).collect()
}

#[derive(Clone)]
pub struct Tools {
    pub(super) chats: Arc<Chats>,
    /// The service's: adding a tool goes the way the person's Add does.
    pub(super) state: Arc<State>,
    tool_router: ToolRouter<Self>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct ReadChat {
    /// Only messages older than this message id: to page back.
    before: Option<String>,
    /// How many messages, the newest last: 20 unless set, at most 100.
    limit: Option<u32>,
    /// One message, whole, by its id: for one that came back cut.
    message: Option<String>,
}

impl Tools {
    fn every_router() -> ToolRouter<Self> {
        Tools::tool_router()
            + Tools::person_router()
            + Tools::react_router()
            + Tools::board_router()
            + Tools::note_router()
            + Tools::github_router()
            + Tools::add_router()
            + Tools::show_router()
            + Tools::schedule_router()
            + Tools::send_out_router()
            + Tools::propose_router()
            + Tools::propose_change_router()
            + Tools::terminal_router()
            + Tools::wait_router()
            + Tools::ask_run_router()
            + Tools::browser_router()
            + Tools::code_router()
    }
}

#[tool_router]
impl Tools {
    #[tool(
        description = "Read chat history and other agents' replies, oldest first, with ids and authors. \
                       Long messages are truncated; request a message id for its full text."
    )]
    async fn read_chat(
        &self,
        Parameters(ask): Parameters<ReadChat>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let chat = caller.chat.clone();
        let read = self
            .chats
            .writer
            .call(move |conn| read(conn, &chat, &ask))
            .await
            .unwrap_or_else(|| Err("the database didn't answer".into()));
        Ok(self.respond(&caller, "read_chat", started, read).await)
    }
}

/// The engine calling, as the API's guard found it.
pub(super) fn caller_of(parts: &Parts) -> Result<Caller, ErrorData> {
    let caller = parts.extensions.get::<Caller>().cloned();
    caller.ok_or_else(|| ErrorData::internal_error("no caller", None))
}

impl Tools {
    /// A tool's answer, with its call recorded on the turn's trace; a failure says why and gives
    /// the reference that finds it, recorded before the answer goes out (0019).
    pub(super) async fn respond(
        &self,
        caller: &Caller,
        tool: &str,
        started: Instant,
        result: Result<String, String>,
    ) -> CallToolResult {
        let trace = caller.trace().unwrap_or_else(gathr::ids::trace_id);
        let mut event = Event::point("gathr.tool.call")
            .trace(&trace)
            .chat(&caller.chat)
            .attr("gen_ai.tool.name", tool)
            .attr("gen_ai.agent.id", caller.agent.clone());
        event.duration_us = Some(started.elapsed().as_micros() as i64);
        match result {
            Ok(text) => {
                let event = event
                    .ok()
                    .attr("gathr.tool.result.chars", text.chars().count());
                self.chats.writer.record(event);
                CallToolResult::success(vec![ContentBlock::text(text)])
            }
            Err(why) => {
                let mut event = event.error(tool);
                // A browser tool's failure can carry the page's words (what covers a control, a
                // script's error): nothing of a page is recorded.
                if !tool.starts_with("browser_") {
                    event = event.attr("why", why.clone());
                }
                self.chats.writer.record_now(event).await;
                let reference = gathr::ids::reference(&trace);
                let said = format!("{tool} failed: {why} (ref {reference})");
                CallToolResult::error(vec![ContentBlock::text(said)])
            }
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
}

struct Row {
    id: String,
    author: String,
    body: String,
}

fn read(conn: &Connection, chat: &str, ask: &ReadChat) -> Result<String, String> {
    let missing = |id: &str| format!("no message {id} in this chat");
    if let Some(id) = &ask.message {
        let one = rows(
            conn,
            "AND m.id = ?2",
            vec![chat.to_string().into(), id.clone().into()],
            1,
        )?;
        let row = one.first().ok_or_else(|| missing(id))?;
        return Ok(format!("{} {}: {}", row.id, row.author, row.body));
    }
    let limit = ask.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MOST) as usize;
    let mut found = match &ask.before {
        Some(id) => {
            let at: Option<i64> = conn
                .query_row(
                    "SELECT ts FROM messages WHERE id = ?1 AND chat_id = ?2",
                    [id, chat],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let at = at.ok_or_else(|| missing(id))?;
            let params = vec![chat.to_string().into(), at.into(), id.clone().into()];
            rows(conn, "AND (m.ts, m.id) < (?2, ?3)", params, limit + 1)?
        }
        None => rows(conn, "", vec![chat.to_string().into()], limit + 1)?,
    };
    let more = found.len() > limit;
    found.truncate(limit);
    found.reverse();
    let mut lines = vec![match (found.first(), more) {
        (None, _) => "No messages.".to_string(),
        (Some(first), true) => format!("Older messages: before {}.", first.id),
        (Some(_), false) => "From the start of the chat.".to_string(),
    }];
    for row in found {
        let body = gathr::text::kept(&row.body, &row.id);
        lines.push(format!("{} {}: {}", row.id, row.author, body));
    }
    Ok(lines.join("\n"))
}

/// The chat's text messages and shown blocks that pass `filter`, newest first, with who wrote each: an
/// agent's working notes aren't among them, and a block reads as its one line.
fn rows(
    conn: &Connection,
    filter: &str,
    params: Vec<rusqlite::types::Value>,
    limit: usize,
) -> Result<Vec<Row>, String> {
    let said = gathr::room::SAID;
    let query = format!(
        "SELECT m.id, m.role, a.name, m.body, m.kind, f.app, r.message_id IS NOT NULL FROM messages m \
         LEFT JOIN turns t ON t.id = m.turn_id LEFT JOIN agents a ON a.id = t.agent_id \
         LEFT JOIN from_app f ON f.message_id = m.id LEFT JOIN schedule_runs r ON r.message_id = m.id \
         WHERE m.chat_id = ?1 AND (m.kind = 'block' OR (m.kind = 'text' AND {said})) {filter} \
         ORDER BY m.ts DESC, m.id DESC LIMIT {limit}"
    );
    let row = |r: &rusqlite::Row| {
        let role: String = r.get(1)?;
        let name: Option<String> = r.get(2)?;
        let app: Option<String> = r.get(5)?;
        let scheduled: bool = r.get(6)?;
        let author = match (role.as_str(), app) {
            ("user", Some(app)) => gathr::from_app::speaker(&app),
            ("user", None) if scheduled => gathr::schedules::speaker(name.as_deref()),
            ("user", None) => "person".to_string(),
            ("gathr", _) => "Gathr".to_string(),
            _ => name.unwrap_or_else(|| "agent".to_string()),
        };
        let (body, kind): (String, String) = (r.get(3)?, r.get(4)?);
        Ok(Row {
            id: r.get(0)?,
            author,
            body: if kind == "block" {
                super::show::line(&body)
            } else {
                body
            },
        })
    };
    let run = || {
        let mut statement = conn.prepare(&query)?;
        let found = statement.query_map(rusqlite::params_from_iter(params), row)?;
        found.collect::<rusqlite::Result<Vec<Row>>>()
    };
    run().map_err(|e| e.to_string())
}
