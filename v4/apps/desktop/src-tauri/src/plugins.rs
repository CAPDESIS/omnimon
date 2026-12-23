use mlua::{
    Function, HookTriggers, Lua, LuaOptions, LuaSerdeExt, MultiValue, Nil, StdLib, Value, Variadic,
    VmState,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::AppHandle;

const MAX_PLUGINS: usize = 32;
const MAX_SCRIPT_BYTES: usize = 256 * 1024;
const MAX_SCRIPT_MEMORY_BYTES: usize = 1024 * 1024;
const MAX_METRICS_PER_PLUGIN: usize = 64;
const MAX_TAGS_PER_METRIC: usize = 12;
const MAX_TEXT_FIELD_BYTES: usize = 120;
const PLUGIN_LOOP_SECS: u64 = 4;
const PLUGIN_TIMEOUT_MS: u64 = 150;
const PLUGIN_HOOK_GRANULARITY: u32 = 10_000;
const MANIFEST_FILENAME: &str = "index.json";

/// Safe subset for plugin scripts: no io, os, package, or debug.
/// This is not a security sandbox; plugins are local, user-supplied scripts.
fn plugin_stdlib() -> StdLib {
    StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH
}

fn create_plugin_lua() -> Result<Lua, String> {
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

static ENGINE: OnceLock<Arc<PluginEngine>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PluginManifest {
    #[serde(default = "default_manifest_schema")]
    schema_version: u32,
    #[serde(default)]
    plugins: Vec<StoredPlugin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredPlugin {
    id: String,
    name: String,
    file_name: String,
    script_path: String,
    enabled: bool,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PluginRunState {
    status: String,
    #[serde(default)]
    last_error: Option<String>,
    #[serde(default)]
    last_run_ms: Option<u128>,
    #[serde(default)]
    last_duration_ms: Option<u64>,
    #[serde(default)]
    metrics: Vec<PluginMetric>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct EngineState {
    plugins: Vec<StoredPlugin>,
    runtime: HashMap<String, PluginRunState>,
}

#[derive(Debug)]
struct PluginEngine {
    scripts_dir: PathBuf,
    manifest_path: PathBuf,
    state: Arc<RwLock<EngineState>>,
    /// Set when `index.json` was written by a newer schema. The file is left
    /// untouched (so an upgrade picks it back up) and every write is refused.
    read_only_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginDescriptor {
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub enabled: bool,
    pub description: Option<String>,
    pub version: Option<String>,
    pub status: String,
    pub last_error: Option<String>,
    pub last_run_ms: Option<u128>,
    pub last_duration_ms: Option<u64>,
    pub metrics: Vec<PluginMetric>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginMetric {
    pub name: String,
    pub label: String,
    pub kind: String,
    pub value: f64,
    pub unit: Option<String>,
    pub tags: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct PluginMetadataInput {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct PluginOutput {
    #[serde(default)]
    metrics: Vec<PluginMetricInput>,
}

#[derive(Debug, Deserialize)]
struct PluginMetricInput {
    name: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    value: f64,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
struct PluginContext {
    timestamp_ms: u128,
    cpu_usage_percent: f32,
    total_memory_bytes: u64,
    used_memory_bytes: u64,
    free_memory_bytes: u64,
    swap_used_mb: u64,
    net_rx_bytes_per_sec: u64,
    net_tx_bytes_per_sec: u64,
    process_count: usize,
    top_processes: Vec<PluginProcessContext>,
}

#[derive(Debug, Clone, Serialize)]
struct PluginProcessContext {
    pid: u32,
    name: String,
    exec_name: String,
    cpu_pct: f32,
    memory_mb: f64,
    net_rx_bytes_per_sec: u64,
    net_tx_bytes_per_sec: u64,
}

#[derive(Debug)]
struct ValidationResult {
    name: String,
    description: Option<String>,
    version: Option<String>,
    metrics: Vec<PluginMetric>,
}

fn default_manifest_schema() -> u32 {
    1
}

fn now_unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

fn read_lock_or_recover<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| {
        tracing::error!("[plugins] lock poisoned on read; recovering");
        poisoned.into_inner()
    })
}

fn write_lock_or_recover<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|poisoned| {
        tracing::error!("[plugins] lock poisoned on write; recovering");
        poisoned.into_inner()
    })
}

fn plugin_root() -> Result<PathBuf, String> {
    // Centralized resolver (#150): same directory as Tauri's app_data_dir on
    // every OS, instead of a second independent resolution.
    let data_dir = macmon_core::settings::omnimon_data_dir();
    let root = data_dir.join("plugins");
    let scripts = root.join("scripts");
    fs::create_dir_all(&scripts).map_err(|err| err.to_string())?;
    // Private dirs (#149): tighten the app-owned tree to 0700 even when a
    // looser directory already existed (e.g. created by the store plugin). A
    // filesystem without permissions must not take the plugins away.
    for dir in [&data_dir, &root, &scripts] {
        if let Err(err) = macmon_core::secure_fs::ensure_private_dir(dir) {
            tracing::warn!(error = %err, "plugin directory could not be made private");
        }
    }
    Ok(root)
}

/// Apply the same bounds the installer enforces: safe ids, no duplicates
/// (first entry wins, matching the installer which replaces in place), at
/// most `MAX_PLUGINS` entries.
fn normalize_manifest(mut manifest: PluginManifest) -> PluginManifest {
    let before = manifest.plugins.len();
    let mut seen = std::collections::HashSet::new();
    manifest
        .plugins
        .retain(|plugin| is_safe_plugin_id(&plugin.id) && seen.insert(plugin.id.clone()));
    manifest.plugins.truncate(MAX_PLUGINS);
    if manifest.plugins.len() != before {
        tracing::warn!(
            kept = manifest.plugins.len(),
            dropped = before - manifest.plugins.len(),
            "plugin manifest had unsafe, duplicate or excess entries; ignoring them"
        );
    }
    manifest
}

struct LoadedManifest {
    manifest: PluginManifest,
    /// `Some` when the manifest belongs to a newer schema: nothing is loaded
    /// and the engine must not write the file.
    read_only_reason: Option<String>,
}

fn load_manifest(path: &Path) -> LoadedManifest {
    let manifest = match fs::read_to_string(path) {
        Ok(contents) => match serde_json::from_str::<PluginManifest>(&contents) {
            Ok(manifest) if manifest.schema_version > default_manifest_schema() => {
                // A newer Omnimon wrote this file (downgrade). Saving it as v1
                // would drop its unknown fields, and moving it aside would hide
                // it from the next upgrade: leave it in place and go read-only.
                let reason = format!(
                    "plugin manifest schema_version {} is newer than supported {}; \
                     update Omnimon to manage plugins",
                    manifest.schema_version,
                    default_manifest_schema()
                );
                tracing::warn!(path = %path.display(), "{reason}");
                return LoadedManifest {
                    manifest: PluginManifest::default(),
                    read_only_reason: Some(reason),
                };
            }
            Ok(manifest) => normalize_manifest(manifest),
            Err(err) => {
                // Never silently drop the inventory: keep the bytes aside.
                let backup = macmon_core::secure_fs::quarantine_corrupt(path);
                tracing::warn!(
                    path = %path.display(),
                    backup = ?backup.ok(),
                    error = %err,
                    "plugin manifest is corrupt; moved aside and starting empty"
                );
                PluginManifest::default()
            }
        },
        Err(_) => PluginManifest::default(),
    };
    LoadedManifest {
        manifest,
        read_only_reason: None,
    }
}

/// Strip a leading UTF-8 BOM so Lua does not choke on `\u{FEFF}` and report
/// a confusing syntax error on line 1.
fn strip_bom(source: &str) -> &str {
    source.strip_prefix('\u{FEFF}').unwrap_or(source)
}

/// A plugin id is only ever `[a-z0-9-]` (see `sanitize_file_stem`). Anything
/// else in a persisted manifest is treated as tampering.
fn is_safe_plugin_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Resolve the on-disk script for a stored plugin. The persisted
/// `script_path` is never trusted: the path is always rebuilt as
/// `<scripts_dir>/<id>.lua` and symlinks are rejected, so a manipulated
/// `index.json` cannot read or delete files outside `scripts/`.
fn resolve_script_path(scripts_dir: &Path, plugin_id: &str) -> Result<PathBuf, String> {
    if !is_safe_plugin_id(plugin_id) {
        return Err(format!("plugin id '{plugin_id}' is not valid"));
    }
    let path = scripts_dir.join(format!("{plugin_id}.lua"));
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            return Err("plugin script must not be a symlink".to_string());
        }
    }
    Ok(path)
}

fn save_manifest(path: &Path, plugins: &[StoredPlugin]) -> Result<(), String> {
    let manifest = PluginManifest {
        schema_version: default_manifest_schema(),
        plugins: plugins.to_vec(),
    };
    let contents = serde_json::to_string_pretty(&manifest).map_err(|err| err.to_string())?;
    macmon_core::secure_fs::write_atomic(path, contents.as_bytes()).map_err(|err| err.to_string())
}

fn humanize_plugin_id(id: &str) -> String {
    id.split('-')
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            let mut chars = segment.chars();
            match chars.next() {
                Some(first) => format!(
                    "{}{}",
                    first.to_ascii_uppercase(),
                    chars.as_str().to_ascii_lowercase()
                ),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn sanitize_file_stem(file_name: &str) -> Result<String, String> {
    let path = Path::new(file_name);
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "plugins must use the .lua extension".to_string())?;
    if !extension.eq_ignore_ascii_case("lua") {
        return Err("plugins must use the .lua extension".to_string());
    }

    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "invalid plugin file name".to_string())?;

    let mut sanitized = String::with_capacity(stem.len());
    let mut last_dash = false;
    for ch in stem.chars() {
        let normalized = if ch.is_ascii_alphanumeric() {
            Some(ch.to_ascii_lowercase())
        } else if matches!(ch, '-' | '_' | ' ') {
            Some('-')
        } else {
            None
        };

        match normalized {
            Some('-') if !last_dash => {
                sanitized.push('-');
                last_dash = true;
            }
            Some('-') => {}
            Some(value) => {
                sanitized.push(value);
                last_dash = false;
            }
            None => {}
        }
    }

    let trimmed = sanitized.trim_matches('-').to_string();
    if trimmed.is_empty() {
        return Err("plugin file name must contain ASCII letters or numbers".to_string());
    }
    Ok(trimmed)
}

fn truncate_string(value: Option<String>) -> Option<String> {
    value.and_then(|raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        let mut result = String::new();
        for ch in trimmed.chars().take(MAX_TEXT_FIELD_BYTES) {
            if ch.is_ascii_graphic() || ch == ' ' {
                result.push(ch);
            }
        }

        if result.is_empty() {
            None
        } else {
            Some(result)
        }
    })
}

fn build_context() -> PluginContext {
    macmon_core::watcher::with_cached_state(build_context_from)
}

fn build_context_from(snapshot: &macmon_core::watcher::SystemState) -> PluginContext {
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

fn validate_metrics(metrics: Vec<PluginMetricInput>) -> Result<Vec<PluginMetric>, String> {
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
fn install_timeout_guards(lua: &Lua, timed_out: Arc<AtomicBool>) -> Result<(), String> {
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

fn run_plugin_source(file_name: &str, source: &str) -> Result<ValidationResult, String> {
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

fn descriptor_from(plugin: &StoredPlugin, runtime: Option<&PluginRunState>) -> PluginDescriptor {
    let runtime = runtime.cloned().unwrap_or_else(|| PluginRunState {
        status: if plugin.enabled {
            "idle".to_string()
        } else {
            "disabled".to_string()
        },
        ..PluginRunState::default()
    });

    PluginDescriptor {
        id: plugin.id.clone(),
        name: plugin.name.clone(),
        file_name: plugin.file_name.clone(),
        enabled: plugin.enabled,
        description: plugin.description.clone(),
        version: plugin.version.clone(),
        status: runtime.status,
        last_error: runtime.last_error,
        last_run_ms: runtime.last_run_ms,
        last_duration_ms: runtime.last_duration_ms,
        metrics: runtime.metrics,
    }
}

impl PluginEngine {
    fn new() -> Result<Self, String> {
        let root_dir = plugin_root()?;
        Self::from_root(root_dir)
    }

    /// Build an engine rooted at an arbitrary directory (used by unit tests).
    fn from_root(root_dir: PathBuf) -> Result<Self, String> {
        let scripts_dir = root_dir.join("scripts");
        fs::create_dir_all(&scripts_dir).map_err(|err| err.to_string())?;
        let manifest_path = root_dir.join(MANIFEST_FILENAME);
        let loaded = load_manifest(&manifest_path);

        Ok(Self {
            scripts_dir,
            manifest_path,
            state: Arc::new(RwLock::new(EngineState {
                plugins: loaded.manifest.plugins,
                runtime: HashMap::new(),
            })),
            read_only_reason: loaded.read_only_reason,
        })
    }

    fn ensure_writable(&self) -> Result<(), String> {
        match &self.read_only_reason {
            Some(reason) => Err(reason.clone()),
            None => Ok(()),
        }
    }

    fn list_plugins(&self) -> Vec<PluginDescriptor> {
        let state = read_lock_or_recover(&self.state);
        let mut plugins = state
            .plugins
            .iter()
            .map(|plugin| descriptor_from(plugin, state.runtime.get(&plugin.id)))
            .collect::<Vec<_>>();
        plugins.sort_by(|left, right| left.name.cmp(&right.name));
        plugins
    }

    fn persist(&self, plugins: &[StoredPlugin]) -> Result<(), String> {
        save_manifest(&self.manifest_path, plugins)
    }

    fn install_plugin(
        &self,
        file_name: String,
        source: String,
    ) -> Result<PluginDescriptor, String> {
        self.ensure_writable()?;
        if source.trim().is_empty() {
            return Err("plugin source cannot be empty".to_string());
        }
        if source.len() > MAX_SCRIPT_BYTES {
            return Err(format!("plugin source exceeds {MAX_SCRIPT_BYTES} bytes"));
        }

        let id = sanitize_file_stem(&file_name)?;
        let validation = run_plugin_source(&file_name, &source)?;
        let script_path = resolve_script_path(&self.scripts_dir, &id)?;

        let mut state = write_lock_or_recover(&self.state);
        let exists = state.plugins.iter().any(|plugin| plugin.id == id);
        if !exists && state.plugins.len() >= MAX_PLUGINS {
            return Err(format!("plugin registry is full (max {MAX_PLUGINS})"));
        }

        macmon_core::secure_fs::write_atomic(&script_path, source.as_bytes())
            .map_err(|err| err.to_string())?;

        let plugin = StoredPlugin {
            id: id.clone(),
            name: validation.name,
            file_name,
            script_path: script_path.to_string_lossy().into_owned(),
            enabled: true,
            description: validation.description,
            version: validation.version,
        };

        let mut plugins = state.plugins.clone();
        if let Some(existing) = plugins.iter_mut().find(|existing| existing.id == id) {
            *existing = plugin.clone();
        } else {
            plugins.push(plugin.clone());
        }

        // The registry only changes once the manifest is on disk: a plugin
        // whose install failed must not stay listed and running until restart.
        if let Err(err) = self.persist(&plugins) {
            // Without a manifest entry a brand-new plugin would leave an orphan
            // `.lua` behind (#160). On reinstall the new script already
            // replaced the old one, so it stays.
            if !exists {
                if let Err(cleanup) = fs::remove_file(&script_path) {
                    tracing::warn!(error = %cleanup, "could not remove the script of a failed plugin install");
                }
            }
            return Err(err);
        }
        state.plugins = plugins;
        state.runtime.insert(
            id.clone(),
            PluginRunState {
                status: "ok".to_string(),
                last_error: None,
                last_run_ms: Some(now_unix_ms()),
                last_duration_ms: Some(0),
                metrics: validation.metrics,
            },
        );

        Ok(descriptor_from(&plugin, state.runtime.get(&id)))
    }

    fn set_enabled(&self, plugin_id: &str, enabled: bool) -> Result<PluginDescriptor, String> {
        self.ensure_writable()?;
        let mut state = write_lock_or_recover(&self.state);
        let plugin = state
            .plugins
            .iter_mut()
            .find(|plugin| plugin.id == plugin_id)
            .ok_or_else(|| format!("plugin '{plugin_id}' was not found"))?;
        plugin.enabled = enabled;
        let plugin_id = plugin.id.clone();
        let plugin_snapshot = plugin.clone();

        let runtime = state.runtime.entry(plugin_id.clone()).or_default();
        runtime.status = if enabled {
            "idle".to_string()
        } else {
            "disabled".to_string()
        };
        if !enabled {
            runtime.last_error = None;
        }
        let runtime_snapshot = runtime.clone();

        self.persist(&state.plugins)?;
        Ok(descriptor_from(&plugin_snapshot, Some(&runtime_snapshot)))
    }

    fn remove_plugin(&self, plugin_id: &str) -> Result<(), String> {
        self.ensure_writable()?;
        let mut state = write_lock_or_recover(&self.state);
        let index = state
            .plugins
            .iter()
            .position(|plugin| plugin.id == plugin_id)
            .ok_or_else(|| format!("plugin '{plugin_id}' was not found"))?;

        let plugin = state.plugins.remove(index);
        state.runtime.remove(plugin_id);
        if let Ok(path) = resolve_script_path(&self.scripts_dir, &plugin.id) {
            let _ = fs::remove_file(path);
        }
        self.persist(&state.plugins)
    }

    fn poll_once(&self) {
        let plugins = {
            let state = read_lock_or_recover(&self.state);
            state.plugins.clone()
        };

        for plugin in plugins {
            if !plugin.enabled {
                let mut state = write_lock_or_recover(&self.state);
                record_poll_outcome(&mut state, &plugin, PollOutcome::Disabled);
                continue;
            }

            let started = Instant::now();
            let result = resolve_script_path(&self.scripts_dir, &plugin.id)
                .and_then(|path| fs::read_to_string(path).map_err(|err| err.to_string()))
                .and_then(|source| run_plugin_source(&plugin.file_name, &source));
            let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

            let mut state = write_lock_or_recover(&self.state);
            record_poll_outcome(
                &mut state,
                &plugin,
                PollOutcome::Ran(result.map(|output| output.metrics), duration_ms),
            );
        }
    }
}

/// Outcome of one poll iteration for one plugin snapshot, recorded back
/// into shared state by [`record_poll_outcome`] under the write lock.
enum PollOutcome {
    /// Snapshot was disabled when cloned.
    Disabled,
    /// Script ran (or failed to load/run) against the snapshot.
    Ran(Result<Vec<PluginMetric>, String>, u64),
}

/// Writes a poll outcome only if the snapshot is still current (#309).
///
/// `poll_once` clones the plugin list and drops the lock while Lua runs;
/// by the time it records the result the plugin may have been removed,
/// disabled, re-enabled or reinstalled. Stale outcomes are dropped:
/// removed plugins never regain a runtime entry, a disable that landed
/// mid-run is never overwritten by ok/error, and a reinstall (different
/// `file_name` under the same id) is not stamped with the old snapshot's
/// result.
fn record_poll_outcome(state: &mut EngineState, snapshot: &StoredPlugin, outcome: PollOutcome) {
    let (still_enabled, same_file) = match state.plugins.iter().find(|p| p.id == snapshot.id) {
        Some(current) => (current.enabled, current.file_name == snapshot.file_name),
        None => return,
    };
    match outcome {
        PollOutcome::Disabled => {
            if still_enabled {
                return;
            }
            state.runtime.entry(snapshot.id.clone()).or_default().status = "disabled".to_string();
        }
        PollOutcome::Ran(result, duration_ms) => {
            if !still_enabled || !same_file {
                return;
            }
            let runtime = state.runtime.entry(snapshot.id.clone()).or_default();
            runtime.last_run_ms = Some(now_unix_ms());
            runtime.last_duration_ms = Some(duration_ms);
            match result {
                Ok(metrics) => {
                    runtime.status = "ok".to_string();
                    runtime.last_error = None;
                    runtime.metrics = metrics;
                }
                Err(error) => {
                    runtime.status = "error".to_string();
                    runtime.last_error = Some(error);
                    runtime.metrics.clear();
                }
            }
        }
    }
}

/// Returns the cell's value, initializing it with `init` when unset (#309).
///
/// `OnceLock::set` returns `Err(rejected_value)` on a lost race: the value
/// just built, NOT the stored one, so the loser must re-read the cell to
/// land on the single shared instance instead of operating on an orphan
/// with its own independent state.
fn init_once_arc<T: Clone>(cell: &OnceLock<T>, init: impl FnOnce() -> T) -> T {
    if let Some(value) = cell.get() {
        return value.clone();
    }
    let value = init();
    match cell.set(value.clone()) {
        Ok(()) => value,
        Err(_) => cell
            .get()
            .expect("OnceLock initialized by racing thread")
            .clone(),
    }
}

fn engine(_app: &AppHandle) -> Result<Arc<PluginEngine>, String> {
    if let Some(engine) = ENGINE.get() {
        return Ok(Arc::clone(engine));
    }

    let engine = Arc::new(PluginEngine::new()?);
    Ok(init_once_arc(&ENGINE, || engine))
}

static ENGINE_STARTED: AtomicBool = AtomicBool::new(false);

/// Claims the single polling-thread slot (#309). Returns true only for the
/// first caller; concurrent or repeated starts are no-ops.
fn claim_engine_start(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::SeqCst)
}

/// Ejecuta un poll bajo catch_unwind: un panic dentro de `poll_once`
/// (p. ej. en el runtime Lua de un plugin) no debe matar el hilo del
/// worker: con ENGINE_STARTED ya en true, un hilo muerto dejaría los
/// plugins muertos en silencio para siempre (#333; mismo patrón que
/// zombie_killer/automations).
fn run_guarded_poll(poll: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(poll)).is_err() {
        tracing::error!("[plugins] panic in poll_once; skipping this cycle");
    }
}

pub fn start_engine(app: AppHandle) -> Result<(), String> {
    if !claim_engine_start(&ENGINE_STARTED) {
        return Ok(());
    }
    let engine = match engine(&app) {
        Ok(engine) => engine,
        Err(err) => {
            ENGINE_STARTED.store(false, Ordering::SeqCst);
            return Err(err);
        }
    };
    let worker = Arc::clone(&engine);
    macmon_core::shutdown::spawn_worker(move || loop {
        run_guarded_poll(|| worker.poll_once());
        if macmon_core::shutdown::sleep_interruptible(Duration::from_secs(PLUGIN_LOOP_SECS)) {
            break;
        }
    });
    Ok(())
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn list_plugins(app: AppHandle) -> Result<Vec<PluginDescriptor>, String> {
    Ok(engine(&app)?.list_plugins())
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub async fn install_plugin(
    app: AppHandle,
    file_name: String,
    source: String,
) -> Result<PluginDescriptor, String> {
    macmon_core::rate_limit::check_rate_limit(
        "install_plugin",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    let engine = engine(&app)?;
    // Script evaluation runs on a blocking thread so a slow or stuck plugin
    // cannot stall the Tauri IPC dispatcher (#301).
    tauri::async_runtime::spawn_blocking(move || engine.install_plugin(file_name, source))
        .await
        .map_err(|err| format!("plugin install task failed: {err}"))?
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn set_plugin_enabled(
    app: AppHandle,
    plugin_id: String,
    enabled: bool,
) -> Result<PluginDescriptor, String> {
    macmon_core::rate_limit::check_rate_limit(
        "set_plugin_enabled",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    engine(&app)?.set_enabled(&plugin_id, enabled)
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn remove_plugin(app: AppHandle, plugin_id: String) -> Result<(), String> {
    macmon_core::rate_limit::check_rate_limit(
        "remove_plugin",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    engine(&app)?.remove_plugin(&plugin_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- sanitize_file_stem ---

    #[test]
    fn sanitize_valid_lua_file() {
        assert_eq!(sanitize_file_stem("my-plugin.lua").unwrap(), "my-plugin");
    }

    #[test]
    fn sanitize_uppercase_extension() {
        assert_eq!(sanitize_file_stem("Hello.LUA").unwrap(), "hello");
    }

    #[test]
    fn sanitize_special_chars_replaced() {
        assert_eq!(
            sanitize_file_stem("my cool_plugin!@#.lua").unwrap(),
            "my-cool-plugin"
        );
    }

    #[test]
    fn sanitize_consecutive_dashes_collapsed() {
        assert_eq!(sanitize_file_stem("a---b___c   d.lua").unwrap(), "a-b-c-d");
    }

    #[test]
    fn sanitize_leading_trailing_dashes_trimmed() {
        assert_eq!(sanitize_file_stem("--name--.lua").unwrap(), "name");
    }

    #[test]
    fn sanitize_rejects_non_lua_extension() {
        let err = sanitize_file_stem("script.py").unwrap_err();
        assert!(err.contains(".lua"));
    }

    #[test]
    fn sanitize_rejects_no_extension() {
        let err = sanitize_file_stem("noext").unwrap_err();
        assert!(err.contains(".lua"));
    }

    #[test]
    fn sanitize_rejects_empty_stem() {
        let err = sanitize_file_stem("!@#.lua").unwrap_err();
        assert!(err.contains("ASCII"));
    }

    // --- humanize_plugin_id ---

    #[test]
    fn humanize_simple_id() {
        assert_eq!(humanize_plugin_id("my-plugin"), "My Plugin");
    }

    #[test]
    fn humanize_single_word() {
        assert_eq!(humanize_plugin_id("monitor"), "Monitor");
    }

    #[test]
    fn humanize_empty_string() {
        assert_eq!(humanize_plugin_id(""), "");
    }

    #[test]
    fn humanize_skips_empty_segments() {
        assert_eq!(humanize_plugin_id("a--b"), "A B");
    }

    #[test]
    fn humanize_lowercases_rest() {
        assert_eq!(humanize_plugin_id("CPU-MONITOR"), "Cpu Monitor");
    }

    // --- truncate_string ---

    #[test]
    fn truncate_none_returns_none() {
        assert_eq!(truncate_string(None), None);
    }

    #[test]
    fn truncate_empty_returns_none() {
        assert_eq!(truncate_string(Some("".to_string())), None);
    }

    #[test]
    fn truncate_whitespace_only_returns_none() {
        assert_eq!(truncate_string(Some("   ".to_string())), None);
    }

    #[test]
    fn truncate_normal_string() {
        assert_eq!(
            truncate_string(Some("hello world".to_string())),
            Some("hello world".to_string())
        );
    }

    #[test]
    fn truncate_strips_non_printable() {
        assert_eq!(
            truncate_string(Some("abc\x00def\x01ghi".to_string())),
            Some("abcdefghi".to_string())
        );
    }

    #[test]
    fn truncate_respects_max_length() {
        let long = "a".repeat(200);
        let result = truncate_string(Some(long)).unwrap();
        assert!(result.len() <= MAX_TEXT_FIELD_BYTES);
    }

    // --- validate_metrics ---

    fn make_metric_input(name: &str, value: f64) -> PluginMetricInput {
        PluginMetricInput {
            name: name.to_string(),
            label: None,
            kind: None,
            value,
            unit: None,
            tags: BTreeMap::new(),
        }
    }

    #[test]
    fn validate_empty_metrics() {
        let result = validate_metrics(vec![]);
        assert!(result.is_ok());
        assert!(result.unwrap().is_empty());
    }

    #[test]
    fn validate_valid_metric() {
        let metrics = validate_metrics(vec![make_metric_input("cpu_load", 42.5)]).unwrap();
        assert_eq!(metrics.len(), 1);
        assert_eq!(metrics[0].name, "cpu_load");
        assert_eq!(metrics[0].value, 42.5);
        assert_eq!(metrics[0].kind, "gauge"); // default kind
    }

    #[test]
    fn validate_rejects_nan() {
        let result = validate_metrics(vec![make_metric_input("bad", f64::NAN)]);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("finite"));
    }

    #[test]
    fn validate_rejects_infinity() {
        let result = validate_metrics(vec![make_metric_input("bad", f64::INFINITY)]);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("finite"));
    }

    #[test]
    fn validate_rejects_too_many_metrics() {
        let metrics: Vec<_> = (0..MAX_METRICS_PER_PLUGIN + 1)
            .map(|i| make_metric_input(&format!("m{i}"), i as f64))
            .collect();
        let result = validate_metrics(metrics);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("too many"));
    }

    #[test]
    fn validate_rejects_too_many_tags() {
        let mut tags = BTreeMap::new();
        for i in 0..MAX_TAGS_PER_METRIC + 1 {
            tags.insert(format!("k{i}"), format!("v{i}"));
        }
        let input = PluginMetricInput {
            name: "tagged".to_string(),
            label: None,
            kind: None,
            value: 1.0,
            unit: None,
            tags,
        };
        let result = validate_metrics(vec![input]);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("too many tags"));
    }

    #[test]
    fn validate_rejects_unsupported_kind() {
        let input = PluginMetricInput {
            name: "test".to_string(),
            label: None,
            kind: Some("histogram".to_string()),
            value: 1.0,
            unit: None,
            tags: BTreeMap::new(),
        };
        let result = validate_metrics(vec![input]);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("unsupported kind"));
    }

    #[test]
    fn validate_accepts_counter_kind() {
        let input = PluginMetricInput {
            name: "requests".to_string(),
            label: None,
            kind: Some("counter".to_string()),
            value: 100.0,
            unit: None,
            tags: BTreeMap::new(),
        };
        let metrics = validate_metrics(vec![input]).unwrap();
        assert_eq!(metrics[0].kind, "counter");
    }

    #[test]
    fn validate_rounds_value_to_two_decimals() {
        let metrics = validate_metrics(vec![make_metric_input("precise", 4.56789)]).unwrap();
        assert!((metrics[0].value - 4.57).abs() < 0.01);
    }

    #[test]
    fn validate_rejects_empty_metric_name() {
        let input = PluginMetricInput {
            name: "   ".to_string(),
            label: None,
            kind: None,
            value: 1.0,
            unit: None,
            tags: BTreeMap::new(),
        };
        let result = validate_metrics(vec![input]);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("empty"));
    }

    // --- descriptor_from ---

    fn make_stored_plugin(id: &str) -> StoredPlugin {
        StoredPlugin {
            id: id.to_string(),
            name: format!("Plugin {id}"),
            file_name: format!("{id}.lua"),
            script_path: format!("/tmp/{id}.lua"),
            enabled: true,
            description: Some("A test plugin".to_string()),
            version: Some("1.0.0".to_string()),
        }
    }

    #[test]
    fn descriptor_from_with_runtime() {
        let plugin = make_stored_plugin("cpu-monitor");
        let runtime = PluginRunState {
            status: "ok".to_string(),
            last_error: None,
            last_run_ms: Some(12345),
            last_duration_ms: Some(50),
            metrics: vec![],
        };
        let desc = descriptor_from(&plugin, Some(&runtime));
        assert_eq!(desc.id, "cpu-monitor");
        assert_eq!(desc.status, "ok");
        assert!(desc.enabled);
        assert_eq!(desc.last_run_ms, Some(12345));
    }

    #[test]
    fn descriptor_from_without_runtime_enabled() {
        let plugin = make_stored_plugin("test");
        let desc = descriptor_from(&plugin, None);
        assert_eq!(desc.status, "idle");
        assert!(desc.last_error.is_none());
    }

    #[test]
    fn descriptor_from_without_runtime_disabled() {
        let mut plugin = make_stored_plugin("test");
        plugin.enabled = false;
        let desc = descriptor_from(&plugin, None);
        assert_eq!(desc.status, "disabled");
    }

    // --- manifest persistence ---

    #[test]
    fn manifest_roundtrip() {
        let dir = std::env::temp_dir().join("omnimon_test_manifest");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("test_index.json");

        let plugins = vec![make_stored_plugin("alpha"), make_stored_plugin("beta")];
        save_manifest(&path, &plugins).unwrap();

        let loaded = load_manifest(&path).manifest;
        assert_eq!(loaded.plugins.len(), 2);
        assert_eq!(loaded.plugins[0].id, "alpha");
        assert_eq!(loaded.plugins[1].id, "beta");
        assert_eq!(loaded.schema_version, 1);

        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn load_missing_manifest_returns_default() {
        let manifest = load_manifest(Path::new("/tmp/nonexistent_manifest_xyz.json")).manifest;
        assert!(manifest.plugins.is_empty());
        // default_manifest_schema() returns 1 but PluginManifest::default() uses
        // serde's Default for u32 which is 0
        assert_eq!(manifest.schema_version, 0);
    }

    #[test]
    fn future_schema_manifest_is_left_intact_and_engine_is_read_only() {
        let root =
            std::env::temp_dir().join(format!("omnimon_future_manifest_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join(MANIFEST_FILENAME);
        let original = r#"{"schema_version":2,"plugins":[{"id":"alpha","name":"A","file_name":"alpha.lua","script_path":"x","enabled":true,"new_field":7}]}"#;
        fs::write(&path, original).unwrap();

        let loaded = load_manifest(&path);
        assert!(loaded.manifest.plugins.is_empty());
        assert!(loaded.read_only_reason.is_some());

        let engine = PluginEngine::from_root(root.clone()).unwrap();
        assert!(engine.list_plugins().is_empty());
        let err = engine
            .install_plugin("beta.lua".into(), OK_SCRIPT.into())
            .unwrap_err();
        assert!(err.contains("newer than supported"), "{err}");
        assert!(engine.set_enabled("alpha", false).is_err());
        assert!(engine.remove_plugin("alpha").is_err());

        // Same file, same bytes, no backup sibling and no new script: an
        // upgrade back to the newer schema finds the inventory unchanged.
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        let names: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!names.iter().any(|n| n.contains(".corrupt-")), "{names:?}");
        assert!(!root.join("scripts").join("beta.lua").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_install_leaves_no_plugin_and_no_script() {
        let root =
            std::env::temp_dir().join(format!("omnimon_failed_install_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("scripts")).unwrap();
        let engine = PluginEngine::from_root(root.clone()).unwrap();
        // A directory in the manifest's place makes the atomic rename fail.
        fs::create_dir_all(root.join(MANIFEST_FILENAME).join("blocker")).unwrap();

        assert!(engine
            .install_plugin("beta.lua".into(), OK_SCRIPT.into())
            .is_err());
        assert!(engine.list_plugins().is_empty());
        assert!(!root.join("scripts").join("beta.lua").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn load_manifest_caps_dedupes_and_drops_unsafe_ids() {
        let dir =
            std::env::temp_dir().join(format!("omnimon_hostile_manifest_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("index.json");
        let mut plugins: Vec<StoredPlugin> = (0..100)
            .map(|i| make_stored_plugin(&format!("p{i}")))
            .collect();
        // A duplicate inside the cap, so truncation alone cannot hide it.
        let mut dup = make_stored_plugin("p0");
        dup.enabled = false;
        plugins.insert(2, dup);
        plugins.insert(0, make_stored_plugin("../evil"));
        let manifest = PluginManifest {
            schema_version: 1,
            plugins,
        };
        fs::write(&path, serde_json::to_string(&manifest).unwrap()).unwrap();
        let loaded = load_manifest(&path).manifest;
        assert_eq!(loaded.plugins.len(), MAX_PLUGINS);
        assert_eq!(
            loaded.plugins[0].id, "p0",
            "unsafe entry dropped, order kept"
        );
        assert!(
            loaded.plugins[0].enabled,
            "first occurrence of a duplicate wins"
        );
        assert_eq!(loaded.plugins[1].id, "p1");
        assert_eq!(loaded.plugins[2].id, "p2");
        assert!(loaded.plugins.iter().all(|p| is_safe_plugin_id(&p.id)));
        let ids: std::collections::HashSet<_> = loaded.plugins.iter().map(|p| &p.id).collect();
        assert_eq!(ids.len(), loaded.plugins.len());
        let _ = fs::remove_dir_all(&dir);
    }

    // --- now_unix_ms ---

    #[test]
    fn now_unix_ms_returns_reasonable_value() {
        let ms = now_unix_ms();
        // Should be after 2020-01-01 and before 2100-01-01
        assert!(ms > 1_577_836_800_000);
        assert!(ms < 4_102_444_800_000);
    }

    #[test]
    fn build_context_process_count_is_total_not_top_n() {
        let mut state = macmon_core::watcher::SystemState::default();
        for pid in 0..100u32 {
            state
                .cached_process_info
                .push(macmon_core::watcher::CachedProcessInfo {
                    pid,
                    memory_bytes: pid as u64,
                    ..Default::default()
                });
        }
        let ctx = build_context_from(&state);
        assert_eq!(ctx.process_count, 100);
        assert_eq!(ctx.top_processes.len(), 24);
        assert_eq!(ctx.top_processes[0].pid, 99);
    }

    #[test]
    fn build_context_returns_snapshot_fields() {
        let ctx = build_context();
        assert!(ctx.timestamp_ms > 0);
        assert!(ctx.cpu_usage_percent >= 0.0);
        assert!(ctx.process_count <= 24);
    }

    #[test]
    fn run_plugin_source_collects_metrics() {
        let source = r#"
            function manifest()
              return { name = "Coverage Plugin", version = "1.2.3", description = "test" }
            end
            function collect(ctx)
              return {
                metrics = {
                  { name = "cpu_sample", value = ctx.cpu_usage_percent or 0, kind = "gauge", unit = "%" }
                }
              }
            end
        "#;
        let result = run_plugin_source("coverage-plugin.lua", source).expect("lua plugin");
        assert_eq!(result.name, "Coverage Plugin");
        assert_eq!(result.version.as_deref(), Some("1.2.3"));
        assert_eq!(result.metrics.len(), 1);
        assert_eq!(result.metrics[0].name, "cpu_sample");
    }

    #[test]
    fn run_plugin_source_rejects_missing_collect() {
        let err = run_plugin_source("bad.lua", "function manifest() return {} end").unwrap_err();
        assert!(err.contains("collect"));
    }

    // --- execution timeout (#301) ---
    // Each case must terminate with the budget error well under 500 ms;
    // before the fix the coroutine and pcall cases never terminated.

    #[test]
    fn run_plugin_source_direct_infinite_loop_times_out() {
        let start = Instant::now();
        let err = run_plugin_source("loop.lua", "function collect(ctx) while true do end end")
            .unwrap_err();
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "took {:?}",
            start.elapsed()
        );
        assert!(
            err.contains("plugin execution exceeded the time budget"),
            "err={err}"
        );
    }

    #[test]
    fn run_plugin_source_coroutine_infinite_loop_times_out() {
        let start = Instant::now();
        let err = run_plugin_source(
            "loop.lua",
            "function collect(ctx) local f = coroutine.wrap(function() while true do end end); f(); return { metrics = {} } end",
        )
        .unwrap_err();
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "took {:?}",
            start.elapsed()
        );
        assert!(
            err.contains("plugin execution exceeded the time budget"),
            "err={err}"
        );
    }

    #[test]
    fn run_plugin_source_pcall_loop_cannot_swallow_timeout() {
        let start = Instant::now();
        let err = run_plugin_source(
            "loop.lua",
            "function collect(ctx) while true do pcall(function() while true do end end) end end",
        )
        .unwrap_err();
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "took {:?}",
            start.elapsed()
        );
        assert!(
            err.contains("plugin execution exceeded the time budget"),
            "err={err}"
        );
    }

    #[test]
    fn run_plugin_source_pcall_still_catches_ordinary_errors() {
        let source = r#"
            function collect(ctx)
              local ok, err = pcall(function() error("boom") end)
              if ok then error("pcall must report failure") end
              if not string.find(tostring(err), "boom", 1, true) then
                error("pcall must surface the original error")
              end
              local ok2, val = pcall(function() return 41 + 1 end)
              if not ok2 or val ~= 42 then error("pcall success path broken") end
              return { metrics = { { name = "pcall_ok", value = 1, kind = "gauge" } } }
            end
        "#;
        let result = run_plugin_source("pcall-ok.lua", source).expect("lua plugin");
        assert_eq!(result.metrics.len(), 1);
        assert_eq!(result.metrics[0].name, "pcall_ok");
    }

    #[test]
    fn run_plugin_source_rejects_syntax_error() {
        let err = run_plugin_source("bad.lua", "this is not lua !!!").unwrap_err();
        assert!(!err.is_empty());
    }

    #[test]
    fn run_plugin_source_does_not_expose_os_io_package_or_loadfile() {
        let source = r#"
            function collect(ctx)
              local banned = {}
              if os ~= nil then table.insert(banned, "os") end
              if io ~= nil then table.insert(banned, "io") end
              if package ~= nil then table.insert(banned, "package") end
              if debug ~= nil then table.insert(banned, "debug") end
              if loadfile ~= nil then table.insert(banned, "loadfile") end
              if dofile ~= nil then table.insert(banned, "dofile") end
              if load ~= nil then table.insert(banned, "load") end
              if require ~= nil then table.insert(banned, "require") end
              if #banned > 0 then
                error("restricted libraries present: " .. table.concat(banned, ","))
              end
              return { metrics = { { name = "restricted", value = 1, kind = "gauge" } } }
            end
        "#;
        let result = run_plugin_source("restricted-stdlib.lua", source)
            .expect("restricted Lua stdlib must still run collect()");
        assert_eq!(result.metrics.len(), 1);
        assert_eq!(result.metrics[0].name, "restricted");
    }

    #[test]
    fn run_plugin_source_allows_math_string_and_table() {
        let source = r#"
            function collect(ctx)
              local name = string.lower("CPU")
              local value = math.floor(math.pi)
              local tags = { source = table.concat({"lua", "math"}, "-") }
              return {
                metrics = {
                  { name = name, value = value, kind = "gauge", tags = tags }
                }
              }
            end
        "#;
        let result = run_plugin_source("math-ok.lua", source).expect("safe libs");
        assert_eq!(result.metrics[0].name, "cpu");
        assert_eq!(result.metrics[0].value, 3.0);
        assert_eq!(
            result.metrics[0].tags.get("source").map(String::as_str),
            Some("lua-math")
        );
    }

    #[test]
    fn default_manifest_schema_is_one() {
        assert_eq!(default_manifest_schema(), 1);
    }

    // --- poll_once TOCTOU (#309) ---
    // poll_once snapshots plugins, drops the lock while Lua runs, then used
    // to write runtime unconditionally, resurrecting removed plugins and
    // overwriting "disabled". These tests race poll_once against
    // remove_plugin / set_enabled and require the stale write to be dropped.

    fn slow_plugin_engine(tag: &str) -> (PluginEngine, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("omnimon-plugin-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let engine = PluginEngine::from_root(root.clone()).expect("engine");
        // Install with a fast collect (install validates by running it), then
        // swap the script body on disk for the slow one poll_once will run.
        let fast = r#"
            function collect(ctx)
              return { metrics = {} }
            end
        "#;
        engine
            .install_plugin("slow-plugin.lua".into(), fast.into())
            .expect("install plugin");
        let slow = r#"
            function collect(ctx)
              local s = 0
              for i = 1, 60000000 do s = s + i end
              return { metrics = { { name = "slow", value = s, kind = "gauge" } } }
            end
        "#;
        let script_path =
            resolve_script_path(&engine.scripts_dir, "slow-plugin").expect("script path");
        fs::write(&script_path, slow).expect("write slow script");
        (engine, root)
    }

    #[test]
    fn poll_once_does_not_resurrect_removed_plugin() {
        let (engine, root) = slow_plugin_engine("race-remove");
        let engine = Arc::new(engine);
        let poll_engine = Arc::clone(&engine);
        let poller = std::thread::spawn(move || poll_engine.poll_once());
        std::thread::sleep(Duration::from_millis(25));
        engine.remove_plugin("slow-plugin").expect("remove");
        poller.join().expect("poll thread");
        let state = read_lock_or_recover(&engine.state);
        assert!(
            state.plugins.iter().all(|p| p.id != "slow-plugin"),
            "plugin must stay removed"
        );
        assert!(
            !state.runtime.contains_key("slow-plugin"),
            "poll_once resurrected a runtime entry for a removed plugin"
        );
        drop(state);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn poll_once_preserves_disabled_status_set_during_run() {
        let (engine, root) = slow_plugin_engine("race-disable");
        let engine = Arc::new(engine);
        let poll_engine = Arc::clone(&engine);
        let poller = std::thread::spawn(move || poll_engine.poll_once());
        std::thread::sleep(Duration::from_millis(25));
        engine
            .set_enabled("slow-plugin", false)
            .expect("disable during run");
        poller.join().expect("poll thread");
        let state = read_lock_or_recover(&engine.state);
        let runtime = state
            .runtime
            .get("slow-plugin")
            .expect("runtime entry for disabled plugin");
        assert_eq!(
            runtime.status, "disabled",
            "stale poll result overwrote the disabled status"
        );
        drop(state);
        let _ = fs::remove_dir_all(&root);
    }

    fn stored_plugin(id: &str, file_name: &str, enabled: bool) -> StoredPlugin {
        StoredPlugin {
            id: id.to_string(),
            name: id.to_string(),
            file_name: file_name.to_string(),
            script_path: format!("/tmp/{file_name}"),
            enabled,
            description: None,
            version: None,
        }
    }

    fn metric(name: &str) -> PluginMetric {
        PluginMetric {
            name: name.to_string(),
            label: name.to_string(),
            kind: "gauge".to_string(),
            value: 1.0,
            unit: None,
            tags: BTreeMap::new(),
        }
    }

    #[test]
    fn record_poll_outcome_drops_result_for_removed_plugin() {
        let snapshot = stored_plugin("gone", "gone.lua", true);
        let mut state = EngineState::default();
        record_poll_outcome(
            &mut state,
            &snapshot,
            PollOutcome::Ran(Ok(vec![metric("m")]), 3),
        );
        assert!(
            state.runtime.is_empty(),
            "removed plugin must not regain a runtime entry"
        );
    }

    #[test]
    fn record_poll_outcome_preserves_disabled_set_during_run() {
        let snapshot = stored_plugin("p1", "p1.lua", true);
        let mut state = EngineState {
            plugins: vec![stored_plugin("p1", "p1.lua", false)],
            runtime: HashMap::from([(
                "p1".to_string(),
                PluginRunState {
                    status: "disabled".to_string(),
                    metrics: vec![metric("kept")],
                    ..Default::default()
                },
            )]),
        };
        record_poll_outcome(&mut state, &snapshot, PollOutcome::Ran(Ok(vec![]), 7));
        let runtime = &state.runtime["p1"];
        assert_eq!(runtime.status, "disabled");
        assert_eq!(runtime.metrics.len(), 1);
        assert!(
            runtime.last_run_ms.is_none(),
            "stale run must not stamp timings"
        );
    }

    #[test]
    fn record_poll_outcome_drops_result_after_reinstall() {
        let snapshot = stored_plugin("p1", "old.lua", true);
        let mut state = EngineState {
            plugins: vec![stored_plugin("p1", "new.lua", true)],
            runtime: HashMap::from([(
                "p1".to_string(),
                PluginRunState {
                    status: "idle".to_string(),
                    ..Default::default()
                },
            )]),
        };
        record_poll_outcome(
            &mut state,
            &snapshot,
            PollOutcome::Ran(Ok(vec![metric("m")]), 5),
        );
        let runtime = &state.runtime["p1"];
        assert_eq!(runtime.status, "idle");
        assert!(runtime.last_run_ms.is_none());
        assert!(runtime.metrics.is_empty());
    }

    #[test]
    fn record_poll_outcome_writes_current_snapshot_results() {
        let snapshot = stored_plugin("p1", "p1.lua", true);
        let mut state = EngineState {
            plugins: vec![snapshot.clone()],
            runtime: HashMap::new(),
        };
        record_poll_outcome(
            &mut state,
            &snapshot,
            PollOutcome::Ran(Ok(vec![metric("m")]), 9),
        );
        let runtime = &state.runtime["p1"];
        assert_eq!(runtime.status, "ok");
        assert_eq!(runtime.metrics.len(), 1);
        assert_eq!(runtime.last_duration_ms, Some(9));

        record_poll_outcome(
            &mut state,
            &snapshot,
            PollOutcome::Ran(Err("boom".to_string()), 4),
        );
        let runtime = &state.runtime["p1"];
        assert_eq!(runtime.status, "error");
        assert_eq!(runtime.last_error.as_deref(), Some("boom"));
        assert!(runtime.metrics.is_empty());
    }

    #[test]
    fn record_disabled_outcome_only_when_still_disabled() {
        let snapshot = stored_plugin("p1", "p1.lua", false);
        // Re-enabled during the window: the stale Disabled outcome is dropped.
        let mut state = EngineState {
            plugins: vec![stored_plugin("p1", "p1.lua", true)],
            runtime: HashMap::from([(
                "p1".to_string(),
                PluginRunState {
                    status: "ok".to_string(),
                    ..Default::default()
                },
            )]),
        };
        record_poll_outcome(&mut state, &snapshot, PollOutcome::Disabled);
        assert_eq!(state.runtime["p1"].status, "ok");

        // Still disabled: status is (re)asserted.
        state.plugins[0].enabled = false;
        record_poll_outcome(&mut state, &snapshot, PollOutcome::Disabled);
        assert_eq!(state.runtime["p1"].status, "disabled");
    }

    #[test]
    fn init_once_arc_race_shares_one_instance() {
        use std::sync::Barrier;
        let cell = Arc::new(OnceLock::<Arc<usize>>::new());
        let barrier = Arc::new(Barrier::new(2));
        let a = std::thread::spawn({
            let barrier = Arc::clone(&barrier);
            let cell = Arc::clone(&cell);
            move || {
                barrier.wait();
                init_once_arc(&cell, || Arc::new(7))
            }
        });
        let b = std::thread::spawn({
            let barrier = Arc::clone(&barrier);
            let cell = Arc::clone(&cell);
            move || {
                barrier.wait();
                init_once_arc(&cell, || Arc::new(7))
            }
        });
        let va = a.join().expect("thread a");
        let vb = b.join().expect("thread b");
        assert!(
            Arc::ptr_eq(&va, &vb),
            "racing callers must share one instance"
        );
    }

    #[test]
    fn claim_engine_start_grants_exactly_one_start() {
        let flag = AtomicBool::new(false);
        assert!(claim_engine_start(&flag));
        assert!(!claim_engine_start(&flag));
        assert!(!claim_engine_start(&flag));
    }

    #[test]
    fn guarded_poll_swallows_panic_and_next_poll_runs() {
        let mut polls = 0;
        run_guarded_poll(|| {
            polls += 1;
            panic!("boom in poll");
        });
        run_guarded_poll(|| {
            polls += 1;
        });
        assert_eq!(
            polls, 2,
            "el panic no debe propagarse ni impedir el siguiente poll"
        );
    }

    #[test]
    fn plugin_engine_install_list_enable_remove_and_poll() {
        let root =
            std::env::temp_dir().join(format!("omnimon-plugin-engine-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let engine = PluginEngine::from_root(root.clone()).expect("engine");

        let source = r#"
            function collect(ctx)
              return { metrics = { { name = "ok", value = 1.0, kind = "gauge" } } }
            end
        "#;
        let installed = engine
            .install_plugin("demo-plugin.lua".into(), source.into())
            .expect("install");
        assert_eq!(installed.id, "demo-plugin");
        assert!(installed.enabled);

        let listed = engine.list_plugins();
        assert_eq!(listed.len(), 1);

        let disabled = engine.set_enabled("demo-plugin", false).expect("disable");
        assert!(!disabled.enabled);
        assert_eq!(disabled.status, "disabled");

        let enabled = engine.set_enabled("demo-plugin", true).expect("enable");
        assert!(enabled.enabled);

        engine.poll_once();
        let after_poll = engine.list_plugins();
        assert_eq!(after_poll[0].status, "ok");
        assert!(!after_poll[0].metrics.is_empty());

        engine.remove_plugin("demo-plugin").expect("remove");
        assert!(engine.list_plugins().is_empty());

        let err = engine
            .install_plugin("demo-plugin.lua".into(), "   ".into())
            .unwrap_err();
        assert!(err.contains("empty"));

        let _ = fs::remove_dir_all(&root);
    }

    fn scratch_root(tag: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("omnimon-plugin-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    const OK_SCRIPT: &str = "function collect(ctx) return { metrics = { { name = \"ok\", value = 1.0, kind = \"gauge\" } } } end";

    #[test]
    fn bom_prefixed_plugin_installs() {
        let root = scratch_root("bom");
        let engine = PluginEngine::from_root(root.clone()).unwrap();
        let source = format!("\u{FEFF}{OK_SCRIPT}");
        engine
            .install_plugin("bom.lua".into(), source)
            .expect("BOM must be stripped, not a syntax error");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tampered_script_path_never_reads_or_deletes_outside_scripts() {
        let root = scratch_root("tamper");
        let secret = root.join("outside.lua");
        fs::write(&secret, OK_SCRIPT).unwrap();
        let engine = PluginEngine::from_root(root.clone()).unwrap();
        engine
            .install_plugin("demo.lua".into(), OK_SCRIPT.into())
            .unwrap();
        {
            let mut state = engine.state.write().unwrap();
            state.plugins[0].script_path = secret.to_string_lossy().into_owned();
        }
        engine.poll_once();
        engine.remove_plugin("demo").unwrap();
        assert!(secret.exists(), "file outside scripts/ must survive remove");
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_script_is_rejected() {
        let root = scratch_root("symlink");
        let engine = PluginEngine::from_root(root.clone()).unwrap();
        engine
            .install_plugin("demo.lua".into(), OK_SCRIPT.into())
            .unwrap();
        let target = root.join("elsewhere.lua");
        fs::write(&target, OK_SCRIPT).unwrap();
        let link = engine.scripts_dir.join("demo.lua");
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        engine.poll_once();
        let listed = engine.list_plugins();
        assert_eq!(listed[0].status, "error");
        assert!(listed[0]
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("symlink"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_manifest_is_preserved_not_dropped() {
        let root = scratch_root("corrupt");
        fs::write(root.join(MANIFEST_FILENAME), b"{ not json").unwrap();
        let engine = PluginEngine::from_root(root.clone()).unwrap();
        assert!(engine.list_plugins().is_empty());
        let baks = fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .count();
        assert_eq!(baks, 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plugin_engine_rejects_oversized_source() {
        let root = std::env::temp_dir().join(format!("omnimon-plugin-big-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let engine = PluginEngine::from_root(root.clone()).unwrap();
        let huge = "x".repeat(MAX_SCRIPT_BYTES + 1);
        let err = engine.install_plugin("huge.lua".into(), huge).unwrap_err();
        assert!(err.contains("exceeds"));
        let _ = fs::remove_dir_all(&root);
    }
}
