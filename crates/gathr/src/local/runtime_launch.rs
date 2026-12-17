//! Resolves an installed runtime and a profile without machine-specific defaults.
use super::{
    runtime_hardware::{self, Hardware},
    runtime_pool::Launch,
};
use crate::{Error, data::DataDir};
use serde_json::Value;
use std::path::PathBuf;

/// Call on a blocking thread. GGUF metadata uses its original keys; the primary model file
/// precedes split companions. An explicit profile context overrides automatic sizing.
pub fn launch(
    data: &DataDir,
    model_files: &[PathBuf],
    bytes: u64,
    metadata: &Value,
    profile_launch: &Value,
) -> Result<Launch, Error> {
    if let Some(settings) = profile_launch.as_object()
        && settings
            .keys()
            .any(|key| !matches!(key.as_str(), "context" | "reserve_ram_bytes"))
    {
        return Err(refused(
            "This runtime profile contains unsupported launch settings",
        ));
    }
    if profile_launch
        .get("reserve_ram_bytes")
        .is_some_and(|value| value.as_u64().is_none())
    {
        return Err(refused("RAM reserve must be bytes"));
    }
    let model = model_files
        .first()
        .ok_or_else(|| refused("No model file selected"))?
        .canonicalize()?;
    for file in model_files {
        if !file.is_file() {
            return Err(refused("A model file is missing"));
        }
    }
    let binary = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let installed =
        crate::claude::copies::Copies::for_engine(data, "llama", PathBuf::from(binary)).program();
    let executable = std::env::var_os("GATHR_LLAMA_SERVER_PATH")
        .map(PathBuf::from)
        .or(installed)
        .ok_or_else(|| refused("Install or locate a local runtime"))?
        .canonicalize()?;
    if !executable.is_file() {
        return Err(refused("The local runtime is missing"));
    }
    let context = match profile_launch.get("context") {
        Some(value) => u32::try_from(
            value
                .as_u64()
                .ok_or_else(|| refused("Context must be a positive integer"))?,
        )
        .ok()
        .filter(|c| *c > 0)
        .ok_or_else(|| refused("Context is out of range"))?,
        None => automatic_context(bytes, metadata, profile_launch, &runtime_hardware::detect())?,
    };
    Ok(Launch {
        executable,
        model,
        context,
    })
}

fn automatic_context(
    bytes: u64,
    metadata: &Value,
    profile: &Value,
    hardware: &Hardware,
) -> Result<u32, Error> {
    let available = hardware
        .ram_available_bytes
        .ok_or_else(|| refused("Available memory is unknown; set a context size"))?;
    let total = hardware
        .ram_total_bytes
        .ok_or_else(|| refused("System memory is unknown; set a context size"))?;
    let reserve = profile
        .get("reserve_ram_bytes")
        .map(|v| {
            v.as_u64()
                .ok_or_else(|| refused("RAM reserve must be bytes"))
        })
        .transpose()?
        .unwrap_or((total / 10).max(1024 * 1024 * 1024));
    let architecture = metadata["general.architecture"]
        .as_str()
        .ok_or_else(|| refused("Model architecture is unknown; set a context size"))?;
    let field = |suffix: &str| {
        metadata[format!("{architecture}.{suffix}")]
            .as_u64()
            .filter(|v| *v > 0)
            .ok_or_else(|| refused("Model cache layout is unknown; set a context size"))
    };
    let layers = field("block_count")?;
    let heads = field("attention.head_count_kv")?;
    let key = field("attention.key_length")?;
    let value = field("attention.value_length")?;
    // CPU RAM estimate: f16 K/V, one request, with estimated compute buffers. GPU memory is
    // not added to RAM, avoiding double-counting unified memory or claiming GPU fit.
    let cache = layers
        .checked_mul(heads)
        .and_then(|n| key.checked_add(value).and_then(|d| n.checked_mul(d)))
        .and_then(|n| n.checked_mul(2))
        .filter(|n| *n > 0)
        .ok_or_else(|| refused("Model cache layout is out of range"))?;
    let buffers = bytes / 10 + 256 * 1024 * 1024;
    let budget = available
        .saturating_sub(reserve)
        .saturating_sub(bytes)
        .saturating_sub(buffers);
    let limit = field("context_length")?;
    if limit < 65_536 {
        return Err(refused(
            "Too small for an agent: the model's context limit is below 65,536 tokens",
        ));
    }
    let context = (budget / cache).min(limit).min(u32::MAX as u64) / 256 * 256;
    if context < 65_536 {
        return Err(refused(
            "Too small for an agent: RAM cannot hold the weights, cache and reserve at 65,536 tokens",
        ));
    }
    Ok(context as u32)
}
fn refused(message: &str) -> Error {
    Error::Refused(message.into())
}
