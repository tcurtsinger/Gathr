//! The exact argv used by the owned server; diagnostics replace its private key.
use super::runtime::MemoryOptions;
use std::path::Path;

pub fn arguments(
    model: &Path,
    context: u32,
    memory: &MemoryOptions,
    extra: &[String],
    port: u16,
    token: &str,
) -> Vec<String> {
    let mut args = vec![
        "--model".into(),
        model.display().to_string(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        "--api-key".into(),
        token.into(),
        "--parallel".into(),
        "1".into(),
        "--ctx-size".into(),
        context.to_string(),
        "--cache-type-k".into(),
        memory.cache_type_k.clone(),
        "--cache-type-v".into(),
        memory.cache_type_v.clone(),
        "--gpu-layers".into(),
        if memory.cpu_expert_layers.is_some() {
            "all"
        } else {
            "auto"
        }
        .into(),
        "--fit".into(),
        if memory.cpu_expert_layers.is_some() {
            "off"
        } else {
            "on"
        }
        .into(),
        "--fit-target".into(),
        memory.gpu_reserve_mib.to_string(),
    ];
    if memory.kv_on_cpu {
        args.push("--no-kv-offload".into());
    }
    if let Some(n) = memory.cpu_expert_layers {
        args.extend(["--n-cpu-moe".into(), n.to_string()]);
    }
    if let Some(n) = memory.expert_cache_mib {
        args.extend(["--moe-cache-mib".into(), n.to_string()]);
    }
    if memory.cache_type_k.starts_with('q') || memory.cache_type_v.starts_with('q') {
        args.extend(["--flash-attn".into(), "on".into()]);
    }
    args.extend_from_slice(extra);
    args
}

pub fn command(program: &Path, args: &[String]) -> String {
    let command = std::iter::once(program.display().to_string())
        .chain(args.iter().cloned())
        .map(|arg| {
            let arg = if cfg!(windows) {
                arg.strip_prefix(r"\\?\UNC\")
                    .map(|p| format!(r"\\{p}"))
                    .or_else(|| arg.strip_prefix(r"\\?\").map(str::to_string))
                    .unwrap_or(arg)
            } else {
                arg
            };
            if !arg.is_empty()
                && arg.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || "-_.:/=,".contains(c)
                        || (cfg!(windows) && c == '\\')
                })
            {
                return arg;
            }
            if cfg!(windows) {
                format!("'{}'", arg.replace('\'', "''"))
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if cfg!(windows) {
        format!("& {command}")
    } else {
        command
    }
}
