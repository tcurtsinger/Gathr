//! Resolves an installed runtime and a profile without machine-specific defaults.
use super::{
    runtime::MemoryOptions,
    runtime_hardware::{self, Hardware},
    runtime_pool::Launch,
};
use crate::{Error, data::DataDir};
use serde_json::Value;
use std::path::PathBuf;

pub(super) fn identity(
    data: &DataDir,
    files: &[PathBuf],
    bytes: u64,
    metadata: &Value,
    profile: &Value,
) -> String {
    let binary = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let current =
        crate::claude::copies::Copies::for_engine(data, "llama", PathBuf::from(binary)).current();
    serde_json::json!([
        data.path(),
        files,
        bytes,
        metadata,
        profile,
        current,
        std::env::var_os("GATHR_LLAMA_SERVER_PATH").map(PathBuf::from)
    ])
    .to_string()
}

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
        && settings.keys().any(|key| {
            !matches!(
                key.as_str(),
                "context"
                    | "reserve_ram_bytes"
                    | "reserve_vram_bytes"
                    | "cache_type_k"
                    | "cache_type_v"
                    | "kv_on_cpu"
                    | "extra_args"
            )
        })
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
        .or(installed.clone())
        .ok_or_else(|| refused("Install or locate a local runtime"))?
        .canonicalize()?;
    if !executable.is_file() {
        return Err(refused("The local runtime is missing"));
    }
    let runtime_version = installed
        .and_then(|path| path.canonicalize().ok())
        .filter(|path| *path == executable)
        .and_then(|_| super::runtime_copies::storage(data).current())
        .map(|c| c.version);
    let extra_args = super::options::checked(
        &executable,
        profile_launch["extra_args"].as_str().unwrap_or_default(),
    )?;
    let launch_identity = identity(data, model_files, bytes, metadata, profile_launch);
    let mut effective = profile_launch.as_object().cloned().unwrap_or_default();
    if let Some(value) = super::options::value(&extra_args, &["--ctx-size", "-c"]) {
        let context = value
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| refused("Context must be a positive integer"))?;
        effective.insert("context".into(), context.into());
    }
    for (key, names) in [
        ("cache_type_k", &["--cache-type-k", "-ctk"][..]),
        ("cache_type_v", &["--cache-type-v", "-ctv"][..]),
    ] {
        if let Some(value) = super::options::value(&extra_args, names)
            && matches!(value, "f16" | "bf16" | "f32" | "q8_0" | "q4_0")
        {
            effective.insert(key.into(), value.into());
        }
    }
    for arg in &extra_args {
        match arg.as_str() {
            "-nkvo" | "--no-kv-offload" => {
                effective.insert("kv_on_cpu".into(), true.into());
            }
            "-kvo" | "--kv-offload" => {
                effective.insert("kv_on_cpu".into(), false.into());
            }
            _ => {}
        }
    }
    let profile_launch = &Value::Object(effective);
    let hardware = runtime_hardware::detect();
    let devices = runtime_hardware::devices(&executable);
    let architecture = metadata["general.architecture"]
        .as_str()
        .unwrap_or_default();
    let moe = metadata[format!("{architecture}.expert_count")]
        .as_u64()
        .is_some_and(|count| count > 1);
    let cuda_moe = moe && devices.iter().any(|device| device.backend == "cuda");
    let default_cache = if cuda_moe { "q8_0" } else { "f16" };
    let cache_type = |key: &str| -> Result<String, Error> {
        let value = profile_launch
            .get(key)
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| refused("Cache type must be a name"))
            })
            .transpose()?
            .unwrap_or(default_cache);
        if !matches!(value, "f16" | "bf16" | "f32" | "q8_0" | "q4_0") {
            return Err(refused("Unsupported cache type"));
        }
        Ok(value.into())
    };
    let reserve_vram = profile_launch
        .get("reserve_vram_bytes")
        .map(|value| {
            value
                .as_u64()
                .ok_or_else(|| refused("VRAM reserve must be bytes"))
        })
        .transpose()?
        .unwrap_or_else(|| {
            devices
                .iter()
                .filter_map(|device| device.memory_total_bytes)
                .max()
                .unwrap_or(0)
                .div_ceil(8)
                .max(1024 * 1024 * 1024)
        });
    let mut memory = MemoryOptions {
        cache_type_k: cache_type("cache_type_k")?,
        cache_type_v: cache_type("cache_type_v")?,
        kv_on_cpu: profile_launch
            .get("kv_on_cpu")
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| refused("Cache placement must be true or false"))
            })
            .transpose()?
            .unwrap_or(false),
        gpu_reserve_mib: reserve_vram.div_ceil(1024 * 1024),
        cpu_expert_layers: None,
        expert_cache_mib: None,
    };
    let context = match profile_launch.get("context") {
        Some(value) => u32::try_from(
            value
                .as_u64()
                .ok_or_else(|| refused("Context must be a positive integer"))?,
        )
        .ok()
        .filter(|c| *c > 0)
        .ok_or_else(|| refused("Context is out of range"))?,
        None => automatic_context(
            bytes,
            super::gguf::lazy_bytes(
                model_files,
                super::options::value(&extra_args, &["--lazy-mode", "-lzm"]).unwrap_or("auto"),
            )?,
            metadata,
            profile_launch,
            &hardware,
            &devices,
            &mut memory,
        )?,
    };
    if let Some(value) = super::options::value(&extra_args, &["--cache-type-k", "-ctk"]) {
        memory.cache_type_k = value.into();
    }
    if let Some(value) = super::options::value(&extra_args, &["--cache-type-v", "-ctv"]) {
        memory.cache_type_v = value.into();
    }
    if let Some(value) = super::options::value(&extra_args, &["--n-cpu-moe", "-ncmoe"]) {
        memory.cpu_expert_layers = Some(
            value
                .parse()
                .map_err(|_| refused("CPU expert layers must be a number"))?,
        );
    }
    if let Some(value) = super::options::value(&extra_args, &["--moe-cache-mib"]) {
        memory.expert_cache_mib = Some(
            value
                .parse()
                .map_err(|_| refused("Expert cache must be a number"))?,
        );
    }
    Ok(Launch {
        runtime_version,
        estimated_vram_bytes: if extra_args.is_empty() {
            estimated_vram(bytes, metadata, context, &memory, &hardware, &devices)
        } else {
            None
        },
        executable,
        model,
        context,
        identity: Some(launch_identity),
        memory,
        extra_args,
        model_id: None,
    })
}

fn automatic_context(
    bytes: u64,
    lazy_bytes: u64,
    metadata: &Value,
    profile: &Value,
    hardware: &Hardware,
    devices: &[runtime_hardware::Device],
    memory: &mut MemoryOptions,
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
    let layers = field("block_count")?.saturating_sub(
        metadata[format!("{architecture}.nextn_predict_layers")]
            .as_u64()
            .unwrap_or(0),
    );
    let mut cache = cache_bytes(metadata, memory)
        .ok_or_else(|| refused("Model cache layout is unknown or out of range"))?;
    let expert_count = metadata[format!("{architecture}.expert_count")]
        .as_u64()
        .filter(|count| *count > 1);
    let active_weights = expert_count
        .and_then(|count| {
            metadata[format!("{architecture}.expert_used_count")]
                .as_u64()
                .filter(|used| *used > 0 && *used <= count)
                .map(|used| bytes / count * used)
        })
        .unwrap_or(bytes);
    let buffers = active_weights / 10 + 256 * 1024 * 1024;
    let gpu = gpu_budget(hardware, devices, memory);
    let gpu_cache = gpu.saturating_sub(bytes).saturating_sub(buffers);
    if !memory.kv_on_cpu && gpu_cache < cache.saturating_mul(65_536) {
        let mut quantized = memory.clone();
        if profile.get("cache_type_k").is_none() && quantized.cache_type_k == "f16" {
            quantized.cache_type_k = "q8_0".into();
        }
        if profile.get("cache_type_v").is_none() && quantized.cache_type_v == "f16" {
            quantized.cache_type_v = "q8_0".into();
        }
        if let Some(smaller) = cache_bytes(metadata, &quantized)
            && gpu_cache >= smaller.saturating_mul(65_536)
        {
            *memory = quantized;
            cache = smaller;
        }
    }
    let moe = metadata[format!("{architecture}.expert_count")]
        .as_u64()
        .is_some_and(|count| count > 1);
    let budget = if moe && gpu > 0 && bytes > gpu && !memory.kv_on_cpu {
        let expert_cache = devices
            .iter()
            .filter_map(|device| device.memory_total_bytes)
            .max()
            .unwrap_or(0)
            / 16;
        let weight_budget = gpu
            .saturating_sub(buffers)
            .saturating_sub(cache.saturating_mul(65_536))
            .saturating_sub(expert_cache);
        let cpu_weights = bytes.saturating_sub(weight_budget);
        let cpu_layers = layers
            .saturating_mul(cpu_weights)
            .div_ceil(bytes.max(1))
            .min(layers);
        memory.cpu_expert_layers = Some(cpu_layers as u32);
        memory.expert_cache_mib = Some(expert_cache / (1024 * 1024));
        if available.saturating_sub(reserve)
            < cpu_weights
                .saturating_sub(lazy_bytes)
                .saturating_add(buffers)
        {
            return Err(refused(
                "Insufficient RAM for automatic CPU expert placement within the reserve",
            ));
        }
        cache.saturating_mul(65_536)
    } else if !memory.kv_on_cpu && gpu_cache / cache >= 65_536 {
        gpu_cache
    } else {
        if profile.get("kv_on_cpu") == Some(&Value::Bool(false)) && gpu > 0 {
            return Err(refused(
                "Too small for an agent: GPU cache cannot hold 65,536 tokens within its reserve",
            ));
        }
        memory.kv_on_cpu = !hardware.unified_memory;
        let cpu_weights = bytes.saturating_sub(gpu.saturating_sub(buffers));
        available
            .saturating_sub(reserve)
            .saturating_sub(cpu_weights.saturating_sub(lazy_bytes))
            .saturating_sub(buffers)
    };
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
    Ok(65_536)
}
fn refused(message: &str) -> Error {
    Error::Refused(message.into())
}

fn gpu_budget(
    hardware: &Hardware,
    devices: &[runtime_hardware::Device],
    memory: &MemoryOptions,
) -> u64 {
    if hardware.unified_memory {
        return 0;
    }
    devices
        .iter()
        .filter(|device| !device.unified)
        .filter_map(|device| {
            let free = device.memory_available_bytes?;
            Some(
                hardware
                    .gpus
                    .iter()
                    .find(|driver| driver.id == device.id)
                    .and_then(|driver| driver.memory_available_bytes)
                    .map_or(free, |driver| free.min(driver)),
            )
        })
        .max()
        .unwrap_or(0)
        .saturating_sub(memory.gpu_reserve_mib.saturating_mul(1024 * 1024))
}

fn cache_bytes(metadata: &Value, memory: &MemoryOptions) -> Option<u64> {
    let arch = metadata["general.architecture"].as_str()?;
    let field = |suffix: &str| {
        metadata[format!("{arch}.{suffix}")]
            .as_u64()
            .filter(|v| *v > 0)
    };
    let layers = field("block_count")?.checked_sub(
        metadata[format!("{arch}.nextn_predict_layers")]
            .as_u64()
            .unwrap_or(0),
    )?;
    let layers =
        field("full_attention_interval").map_or(layers, |interval| layers.div_ceil(interval));
    let vector = |length: u64, kind: &str| -> Option<u64> {
        match kind {
            "q8_0" => length.div_ceil(32).checked_mul(34),
            "q4_0" => length.div_ceil(32).checked_mul(18),
            "f32" => length.checked_mul(4),
            "f16" | "bf16" => length.checked_mul(2),
            _ => None,
        }
    };
    vector(field("attention.key_length")?, &memory.cache_type_k)?
        .checked_add(vector(
            field("attention.value_length")?,
            &memory.cache_type_v,
        )?)?
        .checked_mul(field("attention.head_count_kv")?)?
        .checked_mul(layers)
        .filter(|n| *n > 0)
}

fn estimated_vram(
    bytes: u64,
    metadata: &Value,
    context: u32,
    memory: &MemoryOptions,
    hardware: &Hardware,
    devices: &[runtime_hardware::Device],
) -> Option<u64> {
    // Automatic fitting may split weights or experts; report unknown unless the complete dense model fits.
    let arch = metadata["general.architecture"].as_str()?;
    if memory.kv_on_cpu
        || memory.cpu_expert_layers.is_some()
        || hardware.unified_memory
        || metadata[format!("{arch}.expert_count")]
            .as_u64()
            .is_some_and(|n| n > 1)
    {
        return None;
    }
    let buffers = bytes.checked_div(10)?.checked_add(256 * 1024 * 1024)?;
    let required = cache_bytes(metadata, memory)?
        .checked_mul(context.into())?
        .checked_add(bytes)?
        .checked_add(buffers)?;
    (required <= gpu_budget(hardware, devices, memory)).then_some(required)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the explicitly selected Qwen4 split GGUF fixture; reads headers only"]
    fn lazy_table_changes_ram_admission_without_changing_reserve_or_placement() {
        let folder =
            PathBuf::from(std::env::var_os("GATHR_TEST_LAZY_MODEL_FOLDER").expect("fixture"));
        let mut files: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("Qwen4-35B-A3B-UD-Q4_K_XL-")
            })
            .collect();
        files.sort();
        let bytes = files.iter().map(|p| p.metadata().unwrap().len()).sum();
        let metadata = super::super::gguf::metadata(&files[0]).unwrap();
        let lazy = super::super::gguf::lazy_bytes(&files, "auto").unwrap();
        assert_eq!(lazy, 11_520_258_048);
        assert_eq!(super::super::gguf::lazy_bytes(&files, "off").unwrap(), 0);
        let device = runtime_hardware::Device {
            id: "CUDA0".into(),
            name: "fixture".into(),
            backend: "cuda".into(),
            memory_total_bytes: Some(16 * 1024_u64.pow(3)),
            memory_available_bytes: Some(14 * 1024_u64.pow(3)),
            unified: false,
        };
        let mut hardware = Hardware {
            os: "windows",
            architecture: "x86_64",
            cpu_threads: Some(32),
            ram_total_bytes: Some(66_240_557_056),
            ram_available_bytes: Some(24 * 1024_u64.pow(3)),
            gpus: vec![device.clone()],
            unified_memory: false,
        };
        let mut before = MemoryOptions {
            cache_type_k: "q8_0".into(),
            cache_type_v: "q8_0".into(),
            gpu_reserve_mib: 2048,
            ..Default::default()
        };
        let mut after = before.clone();
        let profile = serde_json::json!({});
        assert!(
            automatic_context(
                bytes,
                0,
                &metadata,
                &profile,
                &hardware,
                std::slice::from_ref(&device),
                &mut before
            )
            .is_err()
        );
        assert_eq!(
            automatic_context(
                bytes,
                lazy,
                &metadata,
                &profile,
                &hardware,
                std::slice::from_ref(&device),
                &mut after
            )
            .unwrap(),
            65_536
        );
        assert!(before == after);
        hardware.ram_available_bytes = Some(6 * 1024_u64.pow(3));
        assert!(
            automatic_context(
                bytes,
                lazy,
                &metadata,
                &profile,
                &hardware,
                &[device],
                &mut after
            )
            .is_err()
        );
        println!(
            "lazy_bytes={lazy}; 24GiB free: old refused, new accepted; 6GiB free still refused; placement unchanged"
        );
    }
}
