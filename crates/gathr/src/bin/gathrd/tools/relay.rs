//! The gateway to the tools on the web (`gathr::web_tools`) and on this PC (`gathr::pc_tools`): each
//! enabled tool is an MCP server of its own at `/mcp/tools/<id>`, admitted with a running engine's
//! token as `/mcp` is. Gathr relays the tool's list of actions and each call, adding the tool's key
//! on the way out, or to the running copy of a tool on this PC; the engine never sees the key, the
//! link, the program or its variables. Nothing else of MCP is relayed: no resources, prompts or
//! completions, and nothing the tool would ask the engine (sampling, elicitation, roots).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::http::request::Parts;
use gathr::web_tools::{self, Problem, Remote};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ListToolsResult, PaginatedRequestParams,
    ServerCapabilities, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, ServerHandler};

use crate::api::State;

/// What an agent's call to a tool whose sign-in has ended is told.
const SIGN_IN_AGAIN: &str = "This tool needs to be signed in again, in Gathr's Plugins.";
/// What an agent's call to an action of an app switched off is told.
const APP_OFF: &str = "This app is disabled";
const DISABLED: &str = "This tool is disabled";

/// Where each tool is served, `{id}` its id.
pub const PATH: &str = "/mcp/tools/{id}";

/// Each tool connected since it last changed, by id.
static REMOTES: Mutex<Option<HashMap<String, Arc<Remote>>>> = Mutex::new(None);
/// Counts the connections dropped, so one that opened while its tool changed isn't kept.
static DROPS: AtomicU64 = AtomicU64::new(0);

/// The service for `PATH`, set up as Gathr's own `/mcp`.
pub fn service(state: Arc<State>) -> StreamableHttpService<Relay, LocalSessionManager> {
    let config = StreamableHttpServerConfig::default()
        .with_json_response(true)
        .with_sse_keep_alive(None);
    let relay = move || Ok(Relay(state.clone()));
    StreamableHttpService::new(relay, Default::default(), config)
}

/// Drops the tool's connection, or stops the copy of one on this PC: it reconnects, or starts, with
/// what's saved at its next use.
pub fn forget(id: &str) {
    disconnect(id);
    crate::pc_tools::stop(id);
}

fn disconnect(id: &str) {
    let mut remotes = REMOTES.lock().unwrap_or_else(|e| e.into_inner());
    DROPS.fetch_add(1, Ordering::SeqCst);
    if let Some(remotes) = remotes.as_mut() {
        remotes.remove(id);
    }
}

/// What a local model's engine calling an action it hasn't found is told.
const NOT_FOUND_YET: &str = "Call find_tools for this tool first";

/// A local model's engine's list of what it has found: none for any other engine.
fn found_by(context: &RequestContext<RoleServer>) -> Option<Arc<crate::tools::find::Found>> {
    let parts = context.extensions.get::<Parts>()?;
    parts
        .extensions
        .get::<crate::tools::Caller>()?
        .found
        .clone()
}

/// The id of the tool the request's path names.
fn tool_id(context: &RequestContext<RoleServer>) -> &str {
    let parts = context.extensions.get::<Parts>();
    let path = parts.map(|p| p.uri.path()).unwrap_or_default();
    path.rsplit('/').next().unwrap_or_default()
}

/// Whether the action belongs to one of the apps switched off.
fn off(action: &str, apps_off: &[String]) -> bool {
    gathr::apps::app_of(action).is_some_and(|app| apps_off.iter().any(|a| a == app))
}

#[derive(Clone)]
pub struct Relay(pub(super) Arc<State>);

impl Relay {
    /// The apps switched off in the tool: read at each request, as is whether the tool is
    /// enabled, so a switch counts at once.
    async fn apps_off(&self, id: &str) -> Result<Vec<String>, ErrorData> {
        let id = id.to_string();
        let read = self.0.writer.call(move |conn| {
            Ok::<_, gathr::Error>((
                web_tools::get(conn, &id)?.enabled,
                web_tools::apps_off(conn, &id)?,
            ))
        });
        match read.await {
            Some(Ok((false, _))) => Err(ErrorData::invalid_request(DISABLED, None)),
            Some(Ok((true, off))) => Ok(off),
            _ => Err(ErrorData::invalid_request("There's no such tool", None)),
        }
    }

    /// The tool, connected.
    async fn remote(&self, id: &str) -> Result<Arc<Remote>, ErrorData> {
        let id = id.to_string();
        let known = {
            let remotes = REMOTES.lock().unwrap_or_else(|e| e.into_inner());
            remotes.as_ref().and_then(|r| r.get(&id)).cloned()
        };
        if let Some(remote) = known {
            return Ok(remote);
        }
        let drops = DROPS.load(Ordering::SeqCst);
        let find = id.clone();
        let saved = self
            .0
            .writer
            .call(move |conn| {
                let tool = web_tools::get(conn, &find)?;
                Ok::<_, gathr::Error>((tool, web_tools::sealed(conn, &find)))
            })
            .await;
        let (tool, sealed) = match saved {
            Some(Ok(saved)) => saved,
            _ => return Err(ErrorData::invalid_request("There's no such tool", None)),
        };
        let access = match sealed {
            Ok(sealed) => web_tools::access(&id, sealed, &self.0.writer).await,
            Err(e) => Err(e),
        };
        if !tool.enabled {
            return Err(ErrorData::invalid_request(DISABLED, None));
        }
        if tool.kind == "pc" {
            return crate::pc_tools::remote(&self.0, &id).await;
        }
        let connected = match &access {
            Ok(access) => web_tools::connect(&tool.link, access, web_tools::CONNECT).await,
            Err(_) if tool.signed_in => Err(Problem::SignIn),
            Err(_) => Err(Problem::KeyRefused),
        };
        let remote = connected.map_err(|problem| match problem {
            Problem::SignIn => ErrorData::invalid_request(SIGN_IN_AGAIN, None),
            _ => ErrorData::internal_error(web_tools::UNREACHABLE, None),
        })?;
        let remote = Arc::new(remote);
        let mut known = REMOTES.lock().unwrap_or_else(|e| e.into_inner());
        if DROPS.load(Ordering::SeqCst) == drops {
            known
                .get_or_insert_with(HashMap::new)
                .insert(id, remote.clone());
        }
        Ok(remote)
    }
}

/// A failure drops a web tool's connection, so the next call makes a new one. A tool on this PC keeps
/// running: its copy is started again only once it has ended.
fn kept<T>(
    context: &RequestContext<RoleServer>,
    done: Result<T, ErrorData>,
) -> Result<T, ErrorData> {
    if done.is_err() {
        disconnect(tool_id(context));
    }
    done
}

impl Relay {
    /// Every action the tool offers, apps switched off left out: `find_tools` searches them.
    pub(super) async fn actions(&self, id: &str) -> Result<Vec<rmcp::model::Tool>, ErrorData> {
        let apps_off = self.apps_off(id).await?;
        let remote = self.remote(id).await?;
        let (mut all, mut cursor) = (Vec::new(), None);
        loop {
            let request = cursor.map(|c| PaginatedRequestParams::default().with_cursor(Some(c)));
            let page = web_tools::list_page(&remote, request).await?;
            all.extend(page.tools.into_iter().filter(|a| !off(&a.name, &apps_off)));
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(all),
            }
        }
    }
}

impl ServerHandler for Relay {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    /// To a local model's engine, only the actions it has found (`find_tools`), all on one page:
    /// none, and the tool not even started, until it has.
    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let id = tool_id(&context);
        let apps_off = self.apps_off(id).await?;
        if let Some(found) = found_by(&context) {
            found.listed(id, context.peer.clone());
            let names = found.names(id);
            if names.is_empty() {
                return Ok(ListToolsResult::default());
            }
            let mut all = kept(&context, self.actions(id).await)?;
            all.retain(|action| names.contains(&action.name.to_string()));
            return Ok(ListToolsResult::with_all_items(all));
        }
        let remote = self.remote(id).await?;
        let mut page = kept(&context, web_tools::list_page(&remote, request).await)?;
        page.tools.retain(|action| !off(&action.name, &apps_off));
        Ok(page)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let id = tool_id(&context);
        if off(&request.name, &self.apps_off(id).await?) {
            return Err(ErrorData::invalid_request(APP_OFF, None));
        }
        let unlisted =
            |f: &crate::tools::find::Found| !f.names(id).contains(&request.name.to_string());
        if found_by(&context).is_some_and(|f| unlisted(&f)) {
            return Err(ErrorData::invalid_request(NOT_FOUND_YET, None));
        }
        let remote = self.remote(id).await?;
        let parts = context.extensions.get::<Parts>();
        let called = match tool_id(&context) {
            gathr::computer::ID => {
                let caller = parts.and_then(|p| p.extensions.get::<crate::tools::Caller>());
                crate::computer::call(&self.0, caller, &remote, request).await
            }
            _ => web_tools::call(&remote, request).await,
        };
        let called = kept(&context, called);
        // A sign-in that ended during this connection is found by connecting again, to say so.
        match called {
            Err(e) if e.message == web_tools::UNREACHABLE => match self.remote(id).await {
                Err(again) if again.message == SIGN_IN_AGAIN => Err(again),
                _ => Err(e),
            },
            called => called,
        }
    }
}
