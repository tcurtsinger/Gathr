//! Owned llama-server process. The service holds one of these across managed connections.

use std::net::TcpListener;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use process_wrap::tokio::ChildWrapper;
use tokio::process::Command;
use tokio::time::{Instant, sleep};

pub use super::runtime_launch::launch;

#[derive(Clone, PartialEq, Eq, serde::Serialize)]
pub struct MemoryOptions {
    pub cache_type_k: String,
    pub cache_type_v: String,
    pub kv_on_cpu: bool,
    pub gpu_reserve_mib: u64,
    pub cpu_expert_layers: Option<u32>,
    pub expert_cache_mib: Option<u64>,
}
impl Default for MemoryOptions {
    fn default() -> Self {
        Self {
            cache_type_k: "f16".into(),
            cache_type_v: "f16".into(),
            kv_on_cpu: false,
            gpu_reserve_mib: 1024,
            cpu_expert_layers: None,
            expert_cache_mib: None,
        }
    }
}
use crate::{Error, pauses::Pause};

/// Shared by queued dispatch and steering, before either can wake inference.
pub fn admission(pauses: &[Pause]) -> Result<(), Error> {
    if crate::pauses::local_holding(pauses).is_some() {
        return Err(Error::Refused("Local models are paused".into()));
    }
    Ok(())
}

/// Dropping an interrupted startup also ends the process and its children.
pub struct Server {
    child: Box<dyn ChildWrapper>,
    port: u16,
    token: String,
}

impl Server {
    /// Arguments are arrays; binding and authentication cannot be supplied by a profile.
    /// The caller serializes startup and rechecks admission before dispatching any request.
    pub async fn start(
        executable: &Path,
        model: &Path,
        context: u32,
        startup_timeout: Duration,
        memory: &MemoryOptions,
    ) -> Result<Self, Error> {
        if context == 0 {
            return Err(Error::Refused("Context must be greater than zero".into()));
        }
        let executable = executable.canonicalize()?;
        let model = model.canonicalize()?;
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let token = crate::ids::token();
        let mut command = Command::new(executable);
        let environment = tokio::task::spawn_blocking(|| {
            crate::platform::env::fresh(std::env::vars_os().collect()).vars
        })
        .await
        .map_err(|e| Error::Other(e.to_string()))?;
        command
            .env_clear()
            .envs(environment.into_iter().filter(|(key, _)| {
                let key = key.to_string_lossy().to_ascii_uppercase();
                !key.starts_with("LLAMA_")
                    && !key.starts_with("OPENAI_")
                    && !key.starts_with("CODEX_")
            }));
        command
            .arg("--model")
            .arg(model)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--api-key", &token, "--parallel", "1"])
            .args(["--ctx-size", &context.to_string()])
            .args([
                "--cache-type-k",
                &memory.cache_type_k,
                "--cache-type-v",
                &memory.cache_type_v,
            ])
            .args([
                "--gpu-layers",
                if memory.cpu_expert_layers.is_some() {
                    "all"
                } else {
                    "auto"
                },
                "--fit",
                if memory.cpu_expert_layers.is_some() {
                    "off"
                } else {
                    "on"
                },
                "--fit-target",
                &memory.gpu_reserve_mib.to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if memory.kv_on_cpu {
            command.arg("--no-kv-offload");
        }
        if let Some(layers) = memory.cpu_expert_layers {
            // llama.cpp fitting aborts when CPU expert overrides are set; placement is explicit.
            command.args(["--n-cpu-moe", &layers.to_string()]);
        }
        if let Some(cache) = memory.expert_cache_mib {
            command.args(["--moe-cache-mib", &cache.to_string()]);
        }
        if memory.cache_type_k.starts_with('q') || memory.cache_type_v.starts_with('q') {
            command.args(["--flash-attn", "on"]);
        }
        let mut wrapped = crate::platform::ending_together(command);
        wrapped.wrap(process_wrap::tokio::KillOnDrop);
        // llama-server cannot inherit the socket. Authentication prevents requests to another
        // process if something else claims this port before the server binds it.
        drop(listener);
        let child = wrapped.spawn()?;
        let mut server = Self { child, port, token };
        let deadline = Instant::now() + startup_timeout;
        loop {
            if let Some(status) = server.child.try_wait()? {
                return Err(Error::Other(format!("Local runtime exited: {status}")));
            }
            let port = server.port;
            let token = server.token.clone();
            let health = tokio::task::spawn_blocking(move || {
                let bearer = format!("Bearer {token}");
                crate::http::request(port, "GET", "/v1/models", &[("Authorization", &bearer)])
            });
            let ready = tokio::time::timeout_at(deadline, health).await;
            if matches!(ready, Ok(Ok(Ok(response))) if response.status == 200) {
                return Ok(server);
            }
            if Instant::now() >= deadline {
                server.stop().await?;
                return Err(Error::Other("Local runtime startup timed out".into()));
            }
            sleep(Duration::from_millis(200)).await;
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    /// Pass directly into the isolated provider configuration; never diagnostics.
    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    pub fn exited(&mut self) -> Result<bool, Error> {
        Ok(self.child.try_wait()?.is_some())
    }

    pub async fn stop(&mut self) -> Result<(), Error> {
        if self.child.try_wait()?.is_none() {
            self.child.start_kill()?;
        }
        self.child.wait().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "needs an explicitly selected local runtime and model"]
    async fn owned_server_authentication_and_cleanup() {
        let executable = std::env::var_os("GATHR_TEST_LOCAL_RUNTIME").expect("runtime path");
        let model = std::env::var_os("GATHR_TEST_LOCAL_MODEL").expect("model path");
        let mut server = Server::start(
            Path::new(&executable),
            Path::new(&model),
            512,
            Duration::from_secs(120),
            &MemoryOptions::default(),
        )
        .await
        .unwrap();
        let port = server.port;
        assert!(server.pid().is_some());
        let response = tokio::task::spawn_blocking(move || {
            crate::http::request(port, "GET", "/v1/models", &[]).unwrap()
        })
        .await
        .unwrap();
        assert_eq!(response.status, 401);
        server.stop().await.unwrap();
        assert!(server.exited().unwrap());
        assert!(std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).is_err());
    }
}
