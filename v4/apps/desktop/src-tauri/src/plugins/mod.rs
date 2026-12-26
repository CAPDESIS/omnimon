//! User-supplied Lua metric plugins: engine lifecycle, scheduling, and Tauri IPC.

mod manifest;
mod sandbox;

#[cfg(test)]
mod tests;

use manifest::{
    descriptor_from, load_manifest, now_unix_ms, plugin_root, read_lock_or_recover,
    resolve_script_path, sanitize_file_stem, save_manifest, write_lock_or_recover, StoredPlugin,
};
use sandbox::run_plugin_source;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};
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

static ENGINE: OnceLock<Arc<PluginEngine>> = OnceLock::new();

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
        let index = state
            .plugins
            .iter()
            .position(|plugin| plugin.id == plugin_id)
            .ok_or_else(|| format!("plugin '{plugin_id}' was not found"))?;

        let mut plugins = state.plugins.clone();
        plugins[index].enabled = enabled;
        let plugin_snapshot = plugins[index].clone();
        let plugin_id = plugin_snapshot.id.clone();

        // Persist before mutating in-memory state so a failed manifest write
        // leaves memory and disk aligned (#165).
        self.persist(&plugins)?;
        state.plugins = plugins;

        let runtime = state.runtime.entry(plugin_id).or_default();
        runtime.status = if enabled {
            "idle".to_string()
        } else {
            "disabled".to_string()
        };
        if !enabled {
            runtime.last_error = None;
        }
        let runtime_snapshot = runtime.clone();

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

        let mut plugins = state.plugins.clone();
        let plugin = plugins.remove(index);
        // Persist before deleting in-memory state or the script file so a
        // failed manifest write does not leave an unlinked orphan entry (#165).
        self.persist(&plugins)?;

        state.plugins = plugins;
        state.runtime.remove(plugin_id);
        match resolve_script_path(&self.scripts_dir, &plugin.id) {
            Ok(path) => {
                if let Err(err) = fs::remove_file(&path) {
                    tracing::warn!(
                        error = %err,
                        path = %path.display(),
                        "could not remove script file for deleted plugin"
                    );
                }
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    plugin_id = %plugin.id,
                    "could not resolve script path for deleted plugin"
                );
            }
        }
        Ok(())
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
