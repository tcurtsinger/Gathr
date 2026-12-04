//! Short `agy acp` conversations: a copy's probe, an account's models, its Google sign-in and sign-out.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{acp, command};
use crate::claude::engine::{Engine, Line};

/// agy 1.5.23 answered each of these in under 0.2 s; past this it isn't coming.
const WAIT: Duration = Duration::from_secs(30);

pub struct Client {
    pub engine: Engine,
    lines: mpsc::UnboundedReceiver<Line>,
    next: u64,
    pub version: String,
    last_error: String,
}

impl Client {
    /// agy in `folder`, its own and nobody else's, answered `initialize`.
    pub async fn start(program: &Path, folder: &Path) -> Result<Client, String> {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        let env = command::env(std::env::vars_os(), folder);
        let (engine, lines) = Engine::start(program, &command::args(folder), env, folder)
            .map_err(|e| format!("Antigravity didn't start from {}: {e}", program.display()))?;
        let mut client = Client {
            engine,
            lines,
            next: 1,
            version: String::new(),
            last_error: String::new(),
        };
        match client.asked(acp::initialize(1)).await {
            Ok(answer) => {
                client.version = answer["agentInfo"]["version"]
                    .as_str()
                    .unwrap_or_default()
                    .into();
                Ok(client)
            }
            Err(why) => {
                // Nothing of a login is under way: a stuck start is safe to end.
                client.engine.close(Duration::from_secs(10)).await;
                Err(why)
            }
        }
    }

    /// Signs in with the key, never written anywhere but to agy.
    pub async fn authenticate(&mut self, key: &str) -> Result<Value, String> {
        self.next += 1;
        self.asked(acp::authenticate(self.next, key)).await
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.send(method, params).await?;
        self.answered(&id, method).await
    }

    /// Sends a request for [`Self::answer`] to wait on, with no limit: a sign-in takes as long as the person does.
    pub async fn send(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next += 1;
        let line = json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params });
        self.engine.write(&line).await.map_err(|e| e.to_string())?;
        Ok(line["id"].clone())
    }

    async fn asked(&mut self, line: Value) -> Result<Value, String> {
        self.engine.write(&line).await.map_err(|e| e.to_string())?;
        let method = line["method"].as_str().unwrap_or_default();
        self.answered(&line["id"], method).await
    }

    async fn answered(&mut self, id: &Value, method: &str) -> Result<Value, String> {
        tokio::time::timeout(WAIT, self.answer(id, method))
            .await
            .unwrap_or_else(|_| {
                Err(format!(
                    "Antigravity didn't answer {method} in {} s",
                    WAIT.as_secs()
                ))
            })
    }

    /// The answer to request `id`, or why there's none.
    pub async fn answer(&mut self, id: &Value, method: &str) -> Result<Value, String> {
        while let Some(line) = self.lines.recv().await {
            let text = match line {
                Line::Err(text) => {
                    self.last_error = crate::redact::redact(&text);
                    continue;
                }
                Line::Out(text) => text,
            };
            let value: Value = serde_json::from_str(&text).unwrap_or_default();
            if value["id"] != *id || value.get("method").is_some() {
                continue;
            }
            return match value.get("error").filter(|e| !e.is_null()) {
                Some(error) => Err(format!(
                    "{method} failed: {}",
                    error["message"].as_str().unwrap_or_default()
                )),
                None => Ok(value["result"].clone()),
            };
        }
        Err(format!(
            "Antigravity exited without answering: {}",
            self.last_error
        ))
    }
}
