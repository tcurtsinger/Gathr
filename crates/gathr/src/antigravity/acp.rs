//! `agy acp`'s Agent Client Protocol (JSON-RPC 2.0, one JSON object a line), read into the same `Frame`s Claude
//! Code's output is, as `codex/rpc.rs` reads Codex. A `Session` is one engine's side of the conversation: what
//! it asked and waits for, the session and the prompt under way, and messages held until they can go.

use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};

use crate::agents::Approvals;
use crate::claude::frames::{Frame, TurnEnd, Usage};
pub use crate::codex::rpc::Read;

mod tools;

/// How the session opens once the engine is signed in.
#[derive(Debug, Clone, Default)]
pub struct Opening {
    /// A Gemini account's API key, given in `authenticate` and never recorded (`recorded`); none on a Google sign-in.
    pub key: Option<String>,
    /// The chat's saved session, resumed; a new one when `None`.
    pub resume: Option<String>,
    pub cwd: String,
    /// The `model` config option's value (a family, `gemini-4-neon`); the engine's own when `None`.
    pub model: Option<String>,
    /// The `thought_level` config option's value; the model's own when `None`.
    pub effort: Option<String>,
    pub approvals: Approvals,
    /// What Gathr tells the engine about itself, added to agy's own system prompt.
    pub instructions: Option<String>,
    /// Gathr's tools and the person's, as HTTP MCP servers.
    pub servers: Vec<Value>,
}

/// agy's mode for Gathr's approvals: Edits and Auto both accept edits, as agy's own `auto` needs its sandbox and is
/// refused on a key (1.5.23); Full accepts edits too, and Gathr allows every ask itself.
pub fn mode(approvals: Approvals) -> &'static str {
    match approvals {
        Approvals::Ask => "default",
        _ => "accept-edits",
    }
}

/// An HTTP MCP server as `session/new` takes it, the token in its header.
pub fn server(name: &str, url: &str, token: &str) -> Value {
    let auth = json!({ "name": "Authorization", "value": format!("Bearer {token}") });
    json!({ "type": "http", "name": name, "url": url, "headers": [auth] })
}

/// A line as it is recorded: neither the key `authenticate` carries nor the token in a server's header is kept.
pub fn recorded(line: &Value) -> Value {
    let mut line = line.clone();
    // Read with `get_mut`, never by index: indexing adds what's missing, and every engine's frames come through here.
    let Some(params) = line.get_mut("params").and_then(Value::as_object_mut) else {
        return line;
    };
    if let Some(key) = params.get_mut("_meta").and_then(|m| m.get_mut("apiKey")) {
        *key = "[redacted:named]".into();
    }
    let servers = params
        .get_mut("mcpServers")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten();
    for server in servers {
        let headers = server
            .get_mut("headers")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten();
        for value in headers.filter_map(|h| h.get_mut("value")) {
            *value = "[redacted:header]".into();
        }
    }
    line
}

/// What `initialize` says of Gathr: no files or terminals of its own to lend the engine.
pub fn initialize(id: u64) -> Value {
    let params = json!({ "protocolVersion": 1,
        "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
        "clientInfo": { "name": "gathr", "title": "Gathr", "version": env!("CARGO_PKG_VERSION") } });
    json!({ "jsonrpc": "2.0", "id": id, "method": "initialize", "params": params })
}

/// `authenticate` with a Gemini API key.
pub fn authenticate(id: u64, key: &str) -> Value {
    let params = json!({ "methodId": "gemini-api-key", "_meta": { "apiKey": key } });
    json!({ "jsonrpc": "2.0", "id": id, "method": "authenticate", "params": params })
}

/// A failed model call as agy reports it: a chunk of the agent's own words that opens with this, the turn then
/// ending as usual (agy 1.5.23 on a made-up key, 1.5.24 when Google answered 429). Only a chunk that opens so is
/// one, so an agent that talks about such an error is never taken for one. Its kind and the person's words.
fn failure(text: &str) -> Option<(&'static str, &'static str)> {
    let text = text.trim_start();
    if !text.starts_with("⚠ agent executor error:") {
        return None;
    }
    Some(match () {
        _ if text.contains("API_KEY_INVALID") => {
            ("authentication_failed", "Google refused the API key")
        }
        _ if text.contains("Error 429") || text.contains("RESOURCE_EXHAUSTED") => {
            ("quota_exceeded", "Google quota exceeded")
        }
        _ => ("error", "Google returned an error"),
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Asked {
    Initialize,
    Authenticate,
    Session,
    Setting,
    Prompt,
}

#[derive(Default)]
pub struct Session {
    next: u64,
    asked: HashMap<u64, Asked>,
    opening: Option<Opening>,
    session: Option<String>,
    /// The model, effort and mode still to set, one at a time: a model's levels change with it.
    settings: VecDeque<(&'static str, String)>,
    ready: bool,
    prompting: bool,
    stop_pending: bool,
    /// Messages sent before the session was ready: the turn's own.
    held: Vec<String>,
    /// Messages sent while a prompt ran: the engine reads them as a prompt of their own once it ends, unless it was
    /// stopped. Then they are dropped here, and Gathr queues them as turns of their own (`dropped_on_stop`).
    waiting: Vec<String>,
    /// Stop cancelled the prompt under way.
    cancelled: bool,
    /// Lines to write with the next read: what a Stop owes the asks still open.
    owed: Vec<Value>,
    /// Permission requests the engine waits on, by the id Gathr shows: their JSON-RPC id and options.
    approvals: HashMap<String, (Value, Vec<Value>)>,
    replied: bool,
    /// agy reported a failed model call in this prompt: it ends failed so, whatever agy says of it.
    failure: Option<(&'static str, &'static str)>,
    thinking: bool,
    /// The agent's words since its last whole block, said as one `Text` when something else comes.
    text: String,
    /// Tool calls under way, each as its updates have made it so far.
    tools: HashMap<String, Value>,
    /// The engine's version, once `initialize` answered.
    pub version: Option<String>,
}

impl Session {
    /// A new session and its first line: `initialize`. The key, then the session, follow its answers.
    pub fn open(opening: Opening) -> (Session, Value) {
        let mut session = Session {
            opening: Some(opening),
            ..Session::default()
        };
        session.next = 1;
        session.asked.insert(1, Asked::Initialize);
        (session, initialize(1))
    }

    fn request(&mut self, asked: Asked, method: &str, params: Value) -> Value {
        self.next += 1;
        self.asked.insert(self.next, asked);
        json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params })
    }

    /// A message: a prompt of its own, held until the session is ready or the prompt under way ends.
    pub fn user(&mut self, text: &str) -> Option<Value> {
        if !self.ready {
            self.held.push(text.to_string());
            return None;
        }
        if self.prompting {
            self.waiting.push(text.to_string());
            return None;
        }
        Some(self.prompt(text))
    }

    fn prompt(&mut self, text: &str) -> Value {
        self.prompting = true;
        self.cancelled = false;
        self.replied = false;
        self.failure = None;
        let session = self.session.clone().unwrap_or_default();
        let params = json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] });
        self.request(Asked::Prompt, "session/prompt", params)
    }

    /// Stop: agy's own cancel of the prompt under way, never a kill, and every ask still open answered as
    /// cancelled, as the protocol asks of a client.
    pub fn interrupt(&mut self) -> Vec<Value> {
        let Some(session) = self.session.clone().filter(|_| self.prompting) else {
            self.stop_pending = true;
            return Vec::new();
        };
        self.cancelled = true;
        let cancel = json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session } });
        let asks = std::mem::take(&mut self.approvals).into_values();
        let cancelled = asks.map(|(id, _)| answer(&id, json!({ "outcome": "cancelled" })));
        std::iter::once(cancel).chain(cancelled).collect()
    }

    /// The person's answer to a permission agy asked for: one of the options it offered.
    pub fn approval(&mut self, request_id: &str, allow: bool) -> Option<Value> {
        let (id, options) = self.approvals.remove(request_id)?;
        Some(answer(&id, picked(&options, allow)))
    }

    pub fn read(&mut self, value: &Value) -> Read {
        let mut read = Read {
            send: std::mem::take(&mut self.owed),
            ..Read::default()
        };
        match (value.get("method").and_then(Value::as_str), value.get("id")) {
            (Some(method), Some(id)) => self.asks(method, id, &value["params"], &mut read),
            (Some("session/update"), None) => self.update(&value["params"]["update"], &mut read),
            (Some(method), None) => read.frames.push(Frame::Other(method.to_string())),
            (None, Some(id)) => self.answer(id, value, &mut read),
            (None, None) => read.frames.push(Frame::Other("unknown".into())),
        }
        read
    }

    fn answer(&mut self, id: &Value, value: &Value, read: &mut Read) {
        let asked = id.as_u64().and_then(|id| self.asked.remove(&id));
        let result = &value["result"];
        let error = value.get("error").filter(|e| !e.is_null());
        let said = |e: &Value| e["message"].as_str().unwrap_or("").to_string();
        match (asked, error) {
            (Some(Asked::Initialize), None) => {
                self.version = result["agentInfo"]["version"].as_str().map(String::from);
                read.send.extend(self.signing_in());
            }
            (Some(Asked::Authenticate), None) => read.send.extend(self.open_session()),
            (Some(Asked::Session), None) => self.opened(result, read),
            (Some(Asked::Setting), None) => self.next_setting(read),
            (Some(Asked::Prompt), None) => self.ended(result, read),
            (Some(asked @ (Asked::Authenticate | Asked::Session)), Some(error))
                if asked == Asked::Authenticate || needs_sign_in(error) =>
            {
                // A key agy can't take at all (none, or one it can't read), or no Google sign-in: a sign-in, as
                // Google's refusal is.
                read.frames.push(signed_out(said(error)));
                read.frames
                    .push(Frame::TurnEnd(failed("authentication_failed", said(error))));
            }
            (Some(asked @ (Asked::Initialize | Asked::Session | Asked::Setting)), Some(error)) => {
                // Gathr's kinds for an engine that couldn't open: the turn fails and the engine closes.
                let kind = match asked {
                    Asked::Initialize => "initialize",
                    Asked::Session => "thread",
                    _ => "models",
                };
                read.frames.push(Frame::EngineError {
                    kind: kind.into(),
                    message: said(error),
                });
            }
            (Some(Asked::Prompt), Some(error)) => {
                self.prompting = false;
                self.flush_text(read);
                read.frames.push(Frame::EngineError {
                    kind: "turn".into(),
                    message: said(error),
                });
                read.frames
                    .push(Frame::TurnEnd(failed("error", said(error))));
            }
            _ => read.frames.push(Frame::Other("answer".into())),
        }
    }

    /// What follows `initialize`: a key's `authenticate`, or with none the session at once, as agy signs in at its
    /// start from the Google sign-in it keeps in the account's folder (1.5.23, run).
    fn signing_in(&mut self) -> Option<Value> {
        let Some(key) = self.opening.as_ref().and_then(|o| o.key.clone()) else {
            return self.open_session();
        };
        self.next += 1;
        self.asked.insert(self.next, Asked::Authenticate);
        Some(authenticate(self.next, &key))
    }

    fn open_session(&mut self) -> Option<Value> {
        let o = self.opening.clone()?;
        let mut params = json!({ "cwd": o.cwd, "mcpServers": o.servers });
        // agy says in `initialize` that it takes this (1.5.23); that `session/new` reads it from here is not seen.
        if let Some(instructions) = &o.instructions {
            params["_meta"] =
                json!({ "antigravity": { "systemPrompt": { "append": instructions } } });
        }
        Some(match &o.resume {
            Some(id) => {
                params["sessionId"] = id.clone().into();
                self.request(Asked::Session, "session/resume", params)
            }
            None => self.request(Asked::Session, "session/new", params),
        })
    }

    fn opened(&mut self, result: &Value, read: &mut Read) {
        let o = self.opening.clone().unwrap_or_default();
        let id = result["sessionId"]
            .as_str()
            .map(String::from)
            .or(o.resume.clone());
        let id = id.unwrap_or_default();
        self.session = Some(id.clone());
        let current = |option: &str| {
            let options = result["configOptions"].as_array().into_iter().flatten();
            let found = options.clone().find(|c| c["id"] == option);
            found
                .and_then(|c| c["currentValue"].as_str())
                .map(String::from)
        };
        let mode = mode(o.approvals);
        read.frames.push(Frame::Init {
            session_id: id,
            model: o
                .model
                .clone()
                .or_else(|| current("model"))
                .unwrap_or_default(),
            tools: Vec::new(),
            permission_mode: mode.into(),
        });
        let changed = |option: &str, wanted: Option<String>| {
            wanted.filter(|w| current(option).as_ref() != Some(w))
        };
        let model = changed("model", o.model.clone()).map(|m| ("model", m));
        // A model's levels come with it: its effort is set after it, even when it reads the same.
        let effort = o
            .effort
            .clone()
            .filter(|_| model.is_some())
            .or_else(|| changed("thought_level", o.effort));
        let effort = effort.map(|e| ("thought_level", e));
        let mode = changed("mode", Some(mode.to_string())).map(|m| ("mode", m));
        self.settings = [model, effort, mode].into_iter().flatten().collect();
        if self.stop_pending {
            self.stop_pending = false;
            self.held.clear();
            self.settings.clear();
            read.frames.push(Frame::TurnEnd(ended("interrupted")));
            self.ready = true;
            return;
        }
        self.next_setting(read);
    }

    /// Sets the next of the model, effort and mode, or once all are set, sends what was held.
    fn next_setting(&mut self, read: &mut Read) {
        let session = self.session.clone().unwrap_or_default();
        if let Some((option, value)) = self.settings.pop_front() {
            let params = json!({ "sessionId": session, "configId": option, "value": value });
            read.send
                .push(self.request(Asked::Setting, "session/set_config_option", params));
            return;
        }
        self.ready = true;
        let held = std::mem::take(&mut self.held);
        if !held.is_empty() {
            read.send.push(self.prompt(&held.join("\n")));
        }
    }

    fn ended(&mut self, result: &Value, read: &mut Read) {
        self.prompting = false;
        self.flush_text(read);
        self.thought(read);
        let mut end = match (self.failure, result["stopReason"].as_str()) {
            (Some((kind, why)), _) => failed(kind, why.into()),
            (None, Some("end_turn")) => ended("completed"),
            (None, Some("cancelled")) => ended("interrupted"),
            (None, Some(other)) => failed(other, other.replace('_', " ")),
            (None, None) => failed("error", "agy ended the prompt without saying why".into()),
        };
        // `usage` on the prompt's answer is the protocol's, unstable, and not seen from agy 1.5.23.
        let usage = &result["usage"];
        let n = |key: &str| usage[key].as_i64().unwrap_or(0);
        end.usage = Usage {
            input: n("inputTokens"),
            output: n("outputTokens"),
            cache_read: n("cachedReadTokens"),
            cache_write: n("cachedWriteTokens"),
        };
        self.stop_pending = false;
        read.frames.push(Frame::TurnEnd(end));
        // What came while it ran is read now, as a prompt of its own, said read once it's sent; never after a Stop.
        let waiting = std::mem::take(&mut self.waiting);
        if !waiting.is_empty() && !std::mem::take(&mut self.cancelled) {
            let text = waiting.join("\n");
            read.send.push(self.prompt(&text));
            read.frames.push(Frame::Read(text));
        }
    }

    fn update(&mut self, update: &Value, read: &mut Read) {
        let text = update["content"]["text"].as_str().unwrap_or_default();
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" if failure(text).is_some() => {
                self.failure = failure(text);
                let (kind, _) = self.failure.unwrap_or_default();
                read.frames.push(Frame::EngineError {
                    kind: kind.into(),
                    message: text.into(),
                });
            }
            "agent_message_chunk" => {
                self.thought(read);
                if !std::mem::replace(&mut self.replied, true) {
                    read.frames.push(Frame::Replied);
                }
                self.text.push_str(text);
                read.frames.push(Frame::TextDelta(text.to_string()));
            }
            "agent_thought_chunk" => {
                self.flush_text(read);
                if !std::mem::replace(&mut self.thinking, true) {
                    read.frames.push(Frame::Thinking { tokens: None });
                }
            }
            "tool_call" | "tool_call_update" => {
                self.flush_text(read);
                self.thought(read);
                self.tool(update, read);
            }
            "usage_update" => {
                if let Some(used) = update["used"].as_i64().filter(|&u| u > 0) {
                    read.frames.push(Frame::Fill { used, model: None });
                }
                if let Some(size) = update["size"].as_i64().filter(|&s| s > 0) {
                    read.frames.push(Frame::Windows(vec![(None, size)]));
                }
            }
            other => read.frames.push(Frame::Other(other.to_string())),
        }
    }

    /// The agent's words so far as one whole block, before anything else is said.
    fn flush_text(&mut self, read: &mut Read) {
        let text = std::mem::take(&mut self.text);
        if !text.is_empty() {
            read.frames.push(Frame::Text(text));
        }
    }

    fn thought(&mut self, read: &mut Read) {
        if std::mem::take(&mut self.thinking) {
            read.frames.push(Frame::Thought);
        }
    }

    /// A tool call, started, moved on or ended: its step opens with the first word of it and closes once agy
    /// says it completed or failed.
    fn tool(&mut self, update: &Value, read: &mut Read) {
        let Some(id) = update["toolCallId"].as_str().map(String::from) else {
            let shape = Frame::ToolShape {
                tool: "tool_call".into(),
                field: "toolCallId",
            };
            return read.frames.push(shape);
        };
        let first = !self.tools.contains_key(&id);
        let call = self.tools.entry(id.clone()).or_insert_with(|| json!({}));
        merge(call, update);
        let call = call.clone();
        if first {
            let (name, input) = (tools::name(&call), tools::input(&call));
            read.frames.push(Frame::ToolStart {
                id: id.clone(),
                name,
                input,
            });
        }
        if let Some(status @ ("completed" | "failed")) = call["status"].as_str() {
            self.tools.remove(&id);
            read.frames.push(Frame::ToolEnd {
                id,
                ok: status == "completed",
                input: tools::input(&call),
                result: tools::result(&call),
                told: true,
            });
        }
    }

    /// What agy asks of a client: a permission, answered by the person (or by Gathr on Full). Anything else
    /// is refused, so it never waits: Gathr lends it no files and no terminal.
    fn asks(&mut self, method: &str, id: &Value, params: &Value, read: &mut Read) {
        if method != "session/request_permission" {
            read.send.push(
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601,
                "message": format!("Gathr doesn't answer {method}") } }),
            );
            read.frames.push(Frame::Other(method.to_string()));
            return;
        }
        let options = params["options"].as_array().cloned().unwrap_or_default();
        let full = self
            .opening
            .as_ref()
            .is_some_and(|o| o.approvals == Approvals::Full);
        if full {
            read.send.push(answer(id, picked(&options, true)));
            read.frames.push(Frame::Other(method.to_string()));
            return;
        }
        let call = &params["toolCall"];
        let known = call["toolCallId"]
            .as_str()
            .and_then(|id| self.tools.get(id));
        let call = known.cloned().map_or_else(
            || call.clone(),
            |mut was| {
                merge(&mut was, call);
                was
            },
        );
        let request_id = id.to_string();
        read.frames.push(Frame::ApprovalAsked {
            request_id: request_id.clone(),
            tool: tools::name(&call),
            input: tools::asked(&call),
            why: None,
        });
        self.approvals.insert(request_id, (id.clone(), options));
    }
}

/// An answer to one of agy's own requests.
fn answer(id: &Value, outcome: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": outcome } })
}

/// The option that allows (or refuses) this once, else always; cancelled when agy offered neither.
fn picked(options: &[Value], allow: bool) -> Value {
    let kinds = match allow {
        true => ["allow_once", "allow_always"],
        false => ["reject_once", "reject_always"],
    };
    let found = kinds
        .iter()
        .find_map(|kind| options.iter().find(|o| o["kind"] == *kind));
    match found.and_then(|o| o["optionId"].as_str()) {
        Some(option) => json!({ "outcome": "selected", "optionId": option }),
        None => json!({ "outcome": "cancelled" }),
    }
}

/// An update's fields over what was known: what it gives replaces, what it leaves out stays.
fn merge(was: &mut Value, update: &Value) {
    if let (Some(was), Some(update)) = (was.as_object_mut(), update.as_object()) {
        for (key, value) in update.iter().filter(|(_, v)| !v.is_null()) {
            was.insert(key.clone(), value.clone());
        }
    }
}

/// agy 1.5.23's answer to `session/new` with nobody signed in (run).
fn needs_sign_in(error: &Value) -> bool {
    error["code"] == -32000 && error["message"] == "Authentication required"
}

fn signed_out(message: String) -> Frame {
    Frame::EngineError {
        kind: "authentication_failed".into(),
        message,
    }
}

fn ended(status: &str) -> TurnEnd {
    TurnEnd {
        ok: status == "completed",
        subtype: status.into(),
        reason: Some(status.into()),
        ..TurnEnd::default()
    }
}

fn failed(reason: &str, message: String) -> TurnEnd {
    TurnEnd {
        ok: false,
        subtype: "failed".into(),
        reason: Some(reason.into()),
        message: Some(message),
        ..TurnEnd::default()
    }
}

#[cfg(test)]
mod tests;
