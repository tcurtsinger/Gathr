//! `find_tools`: a local model's engine starts with none of the person's added tools listed, as every
//! tool's definition goes with every request. It finds the actions it needs and Gathr lists those to
//! that engine alone: the relay tells its Codex the tool's list changed, and Codex lists it again
//! when it next reads its tools, before its next request (`features.mcp_tool_list_changed`,
//! 0.179.0). The action is then a real tool, asked about as any added tool is. Each change makes the
//! model reread its prompt, which starts with the tools: so a few per search, and a cap on all.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use axum::http::request::Parts;
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, Tool};
use rmcp::service::{Peer, RoleServer};
use rmcp::{ErrorData, schemars, tool, tool_router};

use super::server::{Tools, caller_of};

/// At most this many actions listed by one search.
const PER_SEARCH: usize = 5;
/// All the actions an engine has listed, as the JSON of their definitions: about 8,000 tokens.
const MOST_BYTES: usize = 24_000;
/// One action whose definition is larger than this is never listed.
const MOST_ONE: usize = 8_000;

/// What one local engine has found of the added tools, and how to tell its Codex of a change.
#[derive(Default)]
pub struct Found(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    /// By tool id, the actions found, with their definitions as found, and whether the engine has
    /// listed them since.
    loaded: HashMap<String, Vec<(Tool, bool)>>,
    /// By tool id, the engine's connection to it, as it last listed the tool.
    peers: HashMap<String, Peer<RoleServer>>,
}

/// What a search did with its hits.
#[derive(Default)]
struct Sorted<'a> {
    added: Vec<&'a Hit>,
    /// Found before, but not listed by the engine since: told again.
    unlisted: Vec<&'a Hit>,
    had: Vec<String>,
    full: Vec<String>,
    large: Vec<String>,
}

impl Found {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The tool's actions this engine has found, by name.
    pub fn names(&self, id: &str) -> Vec<String> {
        let inner = self.inner();
        let actions = inner.loaded.get(id).into_iter().flatten();
        actions.map(|(a, _)| a.name.to_string()).collect()
    }

    /// Its Codex lists the tool `id` on `peer`: the definitions found, as they were budgeted.
    pub fn listing(&self, id: &str, peer: Peer<RoleServer>) -> Vec<Tool> {
        let mut inner = self.inner();
        inner.peers.insert(id.to_string(), peer);
        let actions = inner.loaded.get_mut(id).into_iter().flatten();
        actions
            .map(|(action, listed)| {
                *listed = true;
                action.clone()
            })
            .collect()
    }

    /// Adds the best hits within the limits, in one lock, so searches at once can't pass them.
    fn add<'a>(&self, hits: &'a [Hit]) -> Sorted<'a> {
        let mut inner = self.inner();
        let mut bytes: usize = inner.loaded.values().flatten().map(|(a, _)| size(a)).sum();
        let mut sorted = Sorted::default();
        for hit in hits {
            let name = format!("{} · {}", hit.tool, hit.action.name);
            let actions = inner.loaded.get(&hit.id).into_iter().flatten();
            match actions.into_iter().find(|(a, _)| a.name == hit.action.name) {
                Some((_, true)) => sorted.had.push(name),
                Some((_, false)) => sorted.unlisted.push(hit),
                None if size(&hit.action) > MOST_ONE => sorted.large.push(name),
                None if sorted.added.len() == PER_SEARCH
                    || bytes + size(&hit.action) > MOST_BYTES =>
                {
                    sorted.full.push(name)
                }
                None => {
                    bytes += size(&hit.action);
                    let actions = inner.loaded.entry(hit.id.clone()).or_default();
                    actions.push((hit.action.clone(), false));
                    sorted.added.push(hit);
                }
            }
        }
        sorted
    }

    /// Tells the engine's Codex the tool's list changed: false when it isn't connected to it.
    async fn changed(&self, id: &str) -> bool {
        let peer = self.inner().peers.get(id).cloned();
        match peer {
            Some(peer) => peer.notify_tool_list_changed().await.is_ok(),
            None => false,
        }
    }
}

/// The first names, and how many more.
fn few(mut names: Vec<String>) -> String {
    let more = names.len().saturating_sub(PER_SEARCH);
    names.truncate(PER_SEARCH);
    match more {
        0 => names.join(", "),
        more => format!("{} and {more} more", names.join(", ")),
    }
}

fn size(action: &Tool) -> usize {
    serde_json::to_string(action).map_or(usize::MAX, |s| s.len())
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct FindTools {
    /// Words for what you need done, or a tool's name.
    query: String,
}

#[tool_router(router = find_router, vis = "pub(super)")]
impl Tools {
    #[tool(
        description = "Find actions of the person's added tools for what you need: the best matches become tools \
                       you can call from your next step. Search again for something else."
    )]
    async fn find_tools(
        &self,
        Parameters(ask): Parameters<FindTools>,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = caller_of(&parts)?;
        let started = Instant::now();
        let found = match caller.found.clone() {
            Some(found) => self.find(&found, &ask.query).await,
            None => Err("your engine lists every added tool already".into()),
        };
        Ok(self.respond(&caller, "find_tools", started, found).await)
    }
}

/// An action and its tool, as a search found it.
struct Hit {
    id: String,
    tool: String,
    action: Tool,
    score: usize,
}

impl Tools {
    async fn find(&self, found: &Found, query: &str) -> Result<String, String> {
        let words: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 1)
            .map(str::to_lowercase)
            .collect();
        if words.is_empty() {
            return Err("say what you need in a few words".into());
        }
        let (hits, starting) = self.search(&words).await?;
        let Sorted {
            added,
            unlisted,
            had,
            full,
            large,
        } = found.add(&hits);
        let mut told: Vec<(&str, bool)> = Vec::new();
        for hit in added.iter().chain(&unlisted) {
            if told.iter().all(|(id, _)| *id != hit.id) {
                told.push((&hit.id, found.changed(&hit.id).await));
            }
        }
        let listed = |id: &str| told.iter().any(|(t, ok)| *t == id && *ok);
        let line = |hit: &&Hit| {
            let said = hit.action.description.as_deref().unwrap_or_default();
            let first = said.lines().next().unwrap_or_default();
            format!("{} · {}: {first}", hit.tool, hit.action.name)
        };
        let mut lines = Vec::new();
        // Codex lists a changed tool again only when it next reads its tools, after this answer
        // (0.179.0, run: nothing in 3 s of waiting here, then listed 8 ms after the answer): so
        // this can't wait to see it listed, and says when it will be.
        let (ready, cut_off): (Vec<_>, Vec<_>) =
            added.iter().chain(&unlisted).partition(|h| listed(&h.id));
        if !ready.is_empty() {
            lines.push("Found, and your engine lists them from your next step:".to_string());
            lines.extend(ready.iter().map(line));
        }
        if !cut_off.is_empty() {
            lines.push("Found, but your engine isn't connected to its tool:".to_string());
            lines.extend(cut_off.iter().map(line));
        }
        if !had.is_empty() {
            lines.push(format!("Already yours: {}", few(had)));
        }
        if !full.is_empty() {
            lines.push(format!("Not added, past the limit: {}", few(full)));
        }
        if !large.is_empty() {
            lines.push(format!("Too large to list: {}", large.join(", ")));
        }
        if !starting.is_empty() {
            lines.push(format!(
                "Still starting, not searched: {}",
                starting.join(", ")
            ));
        }
        if lines.is_empty() {
            lines.push("No added tool matches.".into());
        }
        Ok(lines.join("\n"))
    }

    /// The enabled tools' actions that match any word, best first, and the tools that didn't
    /// answer in time.
    async fn search(&self, words: &[String]) -> Result<(Vec<Hit>, Vec<String>), String> {
        let tools = self
            .chats
            .writer
            .call(|c| gathr::web_tools::list(c))
            .await
            .ok_or("the database didn't answer")?
            .map_err(|e| e.to_string())?;
        let relay = super::relay::Relay(self.state.clone());
        let mut asked = tokio::task::JoinSet::new();
        for tool in tools.into_iter().filter(|t| t.enabled) {
            let relay = relay.clone();
            asked.spawn(async move {
                let actions = relay.actions(&tool.id).await;
                (tool, actions)
            });
        }
        let (mut hits, mut starting) = (Vec::new(), Vec::new());
        while let Some(done) = asked.join_next().await {
            let Ok((tool, actions)) = done else { continue };
            let Ok(actions) = actions else {
                starting.push(tool.name);
                continue;
            };
            let named = tool.name.to_lowercase();
            for action in actions {
                let text = format!(
                    "{} {}",
                    action.name,
                    action.description.as_deref().unwrap_or_default()
                )
                .to_lowercase();
                let score = words
                    .iter()
                    .map(|w| 2 * usize::from(named.contains(w)) + usize::from(text.contains(w)))
                    .sum();
                if score > 0 {
                    let (id, tool) = (tool.id.clone(), tool.name.clone());
                    hits.push(Hit {
                        id,
                        tool,
                        action,
                        score,
                    });
                }
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then(a.action.name.cmp(&b.action.name))
        });
        Ok((hits, starting))
    }
}
