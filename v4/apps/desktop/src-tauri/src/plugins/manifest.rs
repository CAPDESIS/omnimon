//! Plugin manifest persistence, path safety, ID normalization, and descriptors.

use super::{PluginDescriptor, PluginRunState, MAX_PLUGINS, MAX_TEXT_FIELD_BYTES};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(super) struct PluginManifest {
    #[serde(default = "default_manifest_schema")]
    pub(super) schema_version: u32,
    #[serde(default)]
    pub(super) plugins: Vec<StoredPlugin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct StoredPlugin {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) file_name: String,
    pub(super) script_path: String,
    pub(super) enabled: bool,
    #[serde(default)]
    pub(super) description: Option<String>,
    #[serde(default)]
    pub(super) version: Option<String>,
}

pub(super) fn default_manifest_schema() -> u32 {
    1
}

pub(super) fn now_unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

pub(super) fn read_lock_or_recover<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| {
        tracing::error!("[plugins] lock poisoned on read; recovering");
        poisoned.into_inner()
    })
}

pub(super) fn write_lock_or_recover<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|poisoned| {
        tracing::error!("[plugins] lock poisoned on write; recovering");
        poisoned.into_inner()
    })
}

pub(super) fn plugin_root() -> Result<PathBuf, String> {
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
pub(super) fn normalize_manifest(mut manifest: PluginManifest) -> PluginManifest {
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

pub(super) struct LoadedManifest {
    pub(super) manifest: PluginManifest,
    /// `Some` when the manifest belongs to a newer schema: nothing is loaded
    /// and the engine must not write the file.
    pub(super) read_only_reason: Option<String>,
}

pub(super) fn load_manifest(path: &Path) -> LoadedManifest {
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
pub(super) fn strip_bom(source: &str) -> &str {
    source.strip_prefix('\u{FEFF}').unwrap_or(source)
}

/// A plugin id is only ever `[a-z0-9-]` (see `sanitize_file_stem`). Anything
/// else in a persisted manifest is treated as tampering.
pub(super) fn is_safe_plugin_id(id: &str) -> bool {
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
pub(super) fn resolve_script_path(scripts_dir: &Path, plugin_id: &str) -> Result<PathBuf, String> {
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

pub(super) fn save_manifest(path: &Path, plugins: &[StoredPlugin]) -> Result<(), String> {
    let manifest = PluginManifest {
        schema_version: default_manifest_schema(),
        plugins: plugins.to_vec(),
    };
    let contents = serde_json::to_string_pretty(&manifest).map_err(|err| err.to_string())?;
    macmon_core::secure_fs::write_atomic(path, contents.as_bytes()).map_err(|err| err.to_string())
}

pub(super) fn humanize_plugin_id(id: &str) -> String {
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

pub(super) fn sanitize_file_stem(file_name: &str) -> Result<String, String> {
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

pub(super) fn truncate_string(value: Option<String>) -> Option<String> {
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

pub(super) fn descriptor_from(
    plugin: &StoredPlugin,
    runtime: Option<&PluginRunState>,
) -> PluginDescriptor {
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
