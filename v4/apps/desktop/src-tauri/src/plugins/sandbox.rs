//! Sandboxed Lua VM setup, host context snapshots, metric validation, and execution.

use super::manifest::{
    humanize_plugin_id, now_unix_ms, sanitize_file_stem, strip_bom, truncate_string,
};
use super::{
    PluginMetric, MAX_METRICS_PER_PLUGIN, MAX_SCRIPT_MEMORY_BYTES, MAX_TAGS_PER_METRIC,
    PLUGIN_HOOK_GRANULARITY, PLUGIN_TIMEOUT_MS,
};
use mlua::{
    Function, HookTriggers, Lua, LuaOptions, LuaSerdeExt, MultiValue, Nil, StdLib, Value, Variadic,
    VmState,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Safe subset for plugin scripts: no io, os, package, or debug.
/// This is not a security sandbox; plugins are local, user-supplied scripts.
pub(super) fn plugin_stdlib() -> StdLib {
    StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH
}

pub(super) fn create_plugin_lua() -> Result<Lua, String> {
    let lua = Lua::new_with(plugin_stdlib(), LuaOptions::default())
        .map_err(|e| format!("failed to create Lua VM: {e}"))?;
    let globals = lua.globals();
    for name in [
        "load", "loadfile", "dofile", "require", "io", "os", "package", "debug",
    ] {
        globals
            .set(name, Nil)
            .map_err(|e| format!("failed to restrict Lua global {name}: {e}"))?;
    }
    Ok(lua)
}

#[derive(Debug, Deserialize)]
pub(super) struct PluginMetadataInput {
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) version: Option<String>,
    #[serde(default)]
    pub(super) description: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct PluginOutput {
    #[serde(default)]
    pub(super) metrics: Vec<PluginMetricInput>,
}

#[derive(Debug, Deserialize)]
pub(super) struct PluginMetricInput {
    pub(super) name: String,
    #[serde(default)]
    pub(super) label: Option<String>,
    #[serde(default)]
    pub(super) kind: Option<String>,
    pub(super) value: f64,
    #[serde(default)]
    pub(super) unit: Option<String>,
    #[serde(default)]
    pub(super) tags: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct PluginContext {
    pub(super) timestamp_ms: u128,
    pub(super) cpu_usage_percent: f32,
    pub(super) total_memory_bytes: u64,
    pub(super) used_memory_bytes: u64,
    pub(super) free_memory_bytes: u64,
    pub(super) swap_used_mb: u64,
    pub(super) net_rx_bytes_per_sec: u64,
    pub(super) net_tx_bytes_per_sec: u64,
    pub(super) process_count: usize,
    pub(super) top_processes: Vec<PluginProcessContext>,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct PluginProcessContext {
    pub(super) pid: u32,
    pub(super) name: String,
    pub(super) exec_name: String,
    pub(super) cpu_pct: f32,
    pub(super) memory_mb: f64,
    pub(super) net_rx_bytes_per_sec: u64,
    pub(super) net_tx_bytes_per_sec: u64,
}

#[derive(Debug)]
pub(super) struct ValidationResult {
    pub(super) name: String,
    pub(super) description: Option<String>,
    pub(super) version: Option<String>,
    pub(super) metrics: Vec<PluginMetric>,
}

pub(super) fn build_context() -> PluginContext {
    macmon_core::watcher::with_cached_state(build_context_from)
}

pub(super) fn build_context_from(snapshot: &macmon_core::watcher::SystemState) -> PluginContext {
    {
        let process_count = snapshot.cached_process_info.len();
        let mut top_processes: Vec<&macmon_core::watcher::CachedProcessInfo> =
            snapshot.cached_process_info.iter().collect();
        top_processes.sort_by_key(|p| std::cmp::Reverse(p.memory_bytes));
        top_processes.truncate(24);

        PluginContext {
            timestamp_ms: now_unix_ms(),
            cpu_usage_percent: snapshot.cpu_usage_percent,
            total_memory_bytes: snapshot.total_memory_bytes,
            used_memory_bytes: snapshot.used_memory_bytes,
            free_memory_bytes: snapshot.free_memory_bytes,
            swap_used_mb: snapshot.swap_used_mb,
            net_rx_bytes_per_sec: snapshot.net_rx_bytes_per_sec,
            net_tx_bytes_per_sec: snapshot.net_tx_bytes_per_sec,
            process_count,
            top_processes: top_processes
                .into_iter()
                .map(|process| PluginProcessContext {
                    pid: process.pid,
                    name: process.name.clone(),
                    exec_name: process.exec_name.clone(),
                    cpu_pct: process.cpu_pct,
                    memory_mb: (process.memory_bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0,
                    net_rx_bytes_per_sec: process.net_rx_bytes_per_sec,
                    net_tx_bytes_per_sec: process.net_tx_bytes_per_sec,
                })
                .collect(),
        }
    }
}

pub(super) fn validate_metrics(
    metrics: Vec<PluginMetricInput>,
) -> Result<Vec<PluginMetric>, String> {
    if metrics.len() > MAX_METRICS_PER_PLUGIN {
        return Err(format!(
            "plugin returned too many metrics (max {MAX_METRICS_PER_PLUGIN})"
        ));
    }

    metrics
        .into_iter()
        .map(|metric| {
            if !metric.value.is_finite() {
                return Err("plugin metric values must be finite numbers".to_string());
            }

            if metric.tags.len() > MAX_TAGS_PER_METRIC {
                return Err(format!(
                    "metric '{}' has too many tags (max {MAX_TAGS_PER_METRIC})",
                    metric.name
                ));
            }

            let name = truncate_string(Some(metric.name.clone()))
                .ok_or_else(|| "metric name cannot be empty".to_string())?;
            let label = truncate_string(metric.label.clone()).unwrap_or_else(|| name.clone());
            let kind = truncate_string(metric.kind.clone())
                .unwrap_or_else(|| "gauge".to_string())
                .to_ascii_lowercase();

            if !matches!(kind.as_str(), "gauge" | "counter") {
                return Err(format!("metric '{name}' has unsupported kind '{kind}'"));
            }

            let mut tags = BTreeMap::new();
            for (key, value) in metric.tags {
                let safe_key = truncate_string(Some(key))
                    .ok_or_else(|| format!("metric '{name}' contains an empty tag key"))?;
                let safe_value = truncate_string(Some(value))
                    .ok_or_else(|| format!("metric '{name}' contains an empty tag value"))?;
                tags.insert(safe_key, safe_value);
            }

            Ok(PluginMetric {
                name,
                label,
                kind,
                value: (metric.value * 100.0).round() / 100.0,
                unit: truncate_string(metric.unit),
                tags,
            })
        })
        .collect()
}

/// `pcall`/`xpcall`/`coroutine.resume` shims for the execution timeout (#301).
///
/// A Lua `pcall` around an infinite loop catches the hook's error, and Lua
/// resets the instruction hook counter when entering the protected call, so
/// `while true do pcall(spin) end` could swallow the timeout forever. These
/// shims behave like the originals for ordinary errors, but once the shared
/// `timed_out` flag is set they re-raise the timeout as an unrecoverable
/// error that propagates out of every nested protected call.
pub(super) fn install_timeout_guards(lua: &Lua, timed_out: Arc<AtomicBool>) -> Result<(), String> {
    let globals = lua.globals();

    let flag = Arc::clone(&timed_out);
    let pcall_shim = lua
        .create_function(move |lua, args: Variadic<Value>| {
            let mut iter = args.into_iter();
            let Some(Value::Function(func)) = iter.next() else {
                return Ok(Variadic::from_iter([
                    Value::Boolean(false),
                    Value::String(lua.create_string("attempt to call a non-function value")?),
                ]));
            };
            match func.call::<MultiValue>(iter.collect::<Variadic<Value>>()) {
                Ok(values) => {
                    let mut out = vec![Value::Boolean(true)];
                    out.extend(values);
                    Ok(Variadic::from_iter(out))
                }
                Err(err) => {
                    if flag.load(Ordering::SeqCst) {
                        Err(mlua::Error::RuntimeError(
                            "plugin execution exceeded the time budget".to_string(),
                        ))
                    } else {
                        Ok(Variadic::from_iter([
                            Value::Boolean(false),
                            Value::String(lua.create_string(err.to_string())?),
                        ]))
                    }
                }
            }
        })
        .map_err(|err| err.to_string())?;
    globals
        .set("pcall", pcall_shim)
        .map_err(|err| err.to_string())?;

    let flag = Arc::clone(&timed_out);
    let xpcall_shim = lua
        .create_function(move |lua, args: Variadic<Value>| {
            let mut iter = args.into_iter();
            let func = iter.next();
            let msgh = iter.next();
            let Some(Value::Function(func)) = func else {
                return Ok(Variadic::from_iter([
                    Value::Boolean(false),
                    Value::String(lua.create_string("attempt to call a non-function value")?),
                ]));
            };
            match func.call::<MultiValue>(iter.collect::<Variadic<Value>>()) {
                Ok(values) => {
                    let mut out = vec![Value::Boolean(true)];
                    out.extend(values);
                    Ok(Variadic::from_iter(out))
                }
                Err(err) => {
                    if flag.load(Ordering::SeqCst) {
                        return Err(mlua::Error::RuntimeError(
                            "plugin execution exceeded the time budget".to_string(),
                        ));
                    }
                    let message = match msgh {
                        Some(Value::Function(handler)) => {
                            let err_value = Value::String(lua.create_string(err.to_string())?);
                            handler.call::<Value>(err_value).unwrap_or_else(|_| {
                                Value::String(lua.create_string("error in error handling").unwrap())
                            })
                        }
                        _ => Value::String(lua.create_string(err.to_string())?),
                    };
                    Ok(Variadic::from_iter([Value::Boolean(false), message]))
                }
            }
        })
        .map_err(|err| err.to_string())?;
    globals
        .set("xpcall", xpcall_shim)
        .map_err(|err| err.to_string())?;

    // Same bypass class via coroutine.resume: it reports errors as return
    // values instead of raising, so a resume loop could swallow the timeout.
    if let Ok(coroutine) = globals.get::<mlua::Table>("coroutine") {
        let flag = Arc::clone(&timed_out);
        let resume_shim = lua
            .create_function(move |lua, args: Variadic<Value>| {
                let mut iter = args.into_iter();
                let Some(Value::Thread(thread)) = iter.next() else {
                    return Ok(Variadic::from_iter([
                        Value::Boolean(false),
                        Value::String(lua.create_string("cannot resume a non-coroutine value")?),
                    ]));
                };
                match thread.resume::<MultiValue>(iter.collect::<Variadic<Value>>()) {
                    Ok(values) => {
                        let mut out = vec![Value::Boolean(true)];
                        out.extend(values);
                        Ok(Variadic::from_iter(out))
                    }
                    Err(err) => {
                        if flag.load(Ordering::SeqCst) {
                            Err(mlua::Error::RuntimeError(
                                "plugin execution exceeded the time budget".to_string(),
                            ))
                        } else {
                            Ok(Variadic::from_iter([
                                Value::Boolean(false),
                                Value::String(lua.create_string(err.to_string())?),
                            ]))
                        }
                    }
                }
            })
            .map_err(|err| err.to_string())?;
        coroutine
            .set("resume", resume_shim)
            .map_err(|err| err.to_string())?;
    }

    Ok(())
}

pub(super) fn run_plugin_source(file_name: &str, source: &str) -> Result<ValidationResult, String> {
    let lua = create_plugin_lua()?;
    lua.set_memory_limit(MAX_SCRIPT_MEMORY_BYTES)
        .map_err(|e| format!("failed to set Lua memory limit: {e}"))?;

    let timed_out = Arc::new(AtomicBool::new(false));
    install_timeout_guards(&lua, Arc::clone(&timed_out))?;

    let start = Instant::now();
    let hook_flag = Arc::clone(&timed_out);
    // Global (not per-thread) hook (#301): a per-thread hook is copied by
    // lua_newthread into coroutines without a registry entry, and mlua then
    // silently uninstalls it on first fire: coroutines escaped the budget.
    lua.set_global_hook(
        HookTriggers::new().every_nth_instruction(PLUGIN_HOOK_GRANULARITY),
        move |_, _| {
            if start.elapsed() > Duration::from_millis(PLUGIN_TIMEOUT_MS) {
                hook_flag.store(true, Ordering::SeqCst);
                return Err(mlua::Error::RuntimeError(
                    "plugin execution exceeded the time budget".to_string(),
                ));
            }
            Ok(VmState::Continue)
        },
    )
    .map_err(|err| err.to_string())?;

    lua.load(strip_bom(source))
        .set_name(file_name)
        .exec()
        .map_err(|err| err.to_string())?;

    let globals = lua.globals();
    let collect: Function = globals
        .get("collect")
        .map_err(|_| "plugin must export a collect(ctx) function".to_string())?;

    let metadata = globals
        .get::<Option<Function>>("manifest")
        .map_err(|err| err.to_string())?
        .map(|function| {
            function
                .call::<mlua::Value>(())
                .map_err(|err| err.to_string())
        })
        .transpose()?
        .map(|value| {
            lua.from_value::<PluginMetadataInput>(value)
                .map_err(|err| err.to_string())
        })
        .transpose()?
        .unwrap_or(PluginMetadataInput {
            name: None,
            version: None,
            description: None,
        });

    let context = lua
        .to_value(&build_context())
        .map_err(|err| err.to_string())?;
    let output_value = collect
        .call::<mlua::Value>(context)
        .map_err(|err| err.to_string())?;
    let output: PluginOutput = lua
        .from_value(output_value)
        .map_err(|err| err.to_string())?;
    let metrics = validate_metrics(output.metrics)?;

    let fallback_name = humanize_plugin_id(&sanitize_file_stem(file_name)?);
    Ok(ValidationResult {
        name: truncate_string(metadata.name).unwrap_or(fallback_name),
        description: truncate_string(metadata.description),
        version: truncate_string(metadata.version),
        metrics,
    })
}
