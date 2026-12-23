//! Local backup bundle export/import (#149).
//!
//! Cloud sync is a one-way encrypted telemetry upload: it cannot restore
//! anything (see SECURITY.md). This module is the local restore path: one
//! JSON bundle holding the settings file, the automation rules store and
//! the plugin manifest metadata. Plugin *scripts* are deliberately not
//! bundled (reinstall them from source). Everything written goes through
//! `secure_fs` (0600, atomic replace), and import first copies every file
//! it is about to replace to `<stem>.bak-<unix-ms>[.<ext>]` next to it, so
//! a bad import is recoverable by hand.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const BACKUP_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupBundle {
    pub schema_version: u32,
    pub exported_at_unix_ms: u128,
    pub settings: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automations: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_manifest: Option<serde_json::Value>,
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn read_json_object(
    path: &Path,
    required: bool,
    what: &str,
) -> Result<Option<serde_json::Value>, String> {
    match fs::read_to_string(path) {
        Ok(contents) => {
            let value: serde_json::Value = serde_json::from_str(&contents)
                .map_err(|e| format!("{what} at {} is not valid JSON: {e}", path.display()))?;
            if !value.is_object() {
                return Err(format!(
                    "{what} at {} must be a JSON object",
                    path.display()
                ));
            }
            Ok(Some(value))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if required {
                Err(format!(
                    "{what} missing at {}; refusing to work with an empty substitute",
                    path.display()
                ))
            } else {
                Ok(None)
            }
        }
        Err(e) => Err(format!("cannot read {what} at {}: {e}", path.display())),
    }
}

/// Export the current local stores under `data_dir` into one bundle file.
/// Settings are required: a backup with an empty substitute is worse than
/// no backup. Automations and the plugin manifest are included when present.
pub fn export_backup(data_dir: &Path, out_path: &Path) -> Result<PathBuf, String> {
    let settings = read_json_object(&data_dir.join("preferences.json"), true, "settings")?
        .expect("required settings present");
    let automations = read_json_object(&data_dir.join("automations.json"), false, "automations")?;
    let plugin_manifest = read_json_object(
        &data_dir.join("plugins").join("index.json"),
        false,
        "plugin manifest",
    )?;
    let bundle = BackupBundle {
        schema_version: BACKUP_SCHEMA_VERSION,
        exported_at_unix_ms: unix_ms(),
        settings,
        automations,
        plugin_manifest,
    };
    let contents = serde_json::to_string_pretty(&bundle)
        .map_err(|e| format!("cannot serialize backup bundle: {e}"))?;
    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        crate::secure_fs::create_private_dir(parent)
            .map_err(|e| format!("cannot create backup directory {}: {e}", parent.display()))?;
    }
    crate::secure_fs::write_atomic(out_path, contents.as_bytes())
        .map_err(|e| format!("cannot write backup bundle {}: {e}", out_path.display()))?;
    Ok(out_path.to_path_buf())
}

fn backup_existing(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Ok(());
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return Ok(());
    };
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let bak_name = if ext.is_empty() {
        format!("{stem}.bak-{}", unix_ms())
    } else {
        format!("{stem}.bak-{unix_ms}.{ext}", unix_ms = unix_ms())
    };
    let bak = path.with_file_name(bak_name);
    fs::copy(path, &bak)
        .map_err(|e| format!("cannot back up {} before import: {e}", path.display()))?;
    Ok(())
}

fn write_bundle_member(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    let contents = serde_json::to_string_pretty(value)
        .map_err(|e| format!("cannot serialize {}: {e}", path.display()))?;
    crate::secure_fs::write_atomic(path, contents.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(())
}

/// Import a bundle produced by [`export_backup`] into `data_dir`.
///
/// Everything is validated before any file is touched (schema version,
/// settings through the real sanitizer, object shapes). Replaced files
/// are first copied to `<stem>.bak-<unix-ms>[.<ext>]` siblings.
pub fn import_backup(bundle_path: &Path, data_dir: &Path) -> Result<(), String> {
    let contents = fs::read_to_string(bundle_path)
        .map_err(|e| format!("cannot read backup bundle {}: {e}", bundle_path.display()))?;
    let bundle: BackupBundle = serde_json::from_str(&contents)
        .map_err(|e| format!("backup bundle {} is not valid: {e}", bundle_path.display()))?;
    if bundle.schema_version != BACKUP_SCHEMA_VERSION {
        return Err(format!(
            "unsupported backup schema_version {}; this build supports {}",
            bundle.schema_version, BACKUP_SCHEMA_VERSION
        ));
    }
    let settings: crate::settings::Settings = serde_json::from_value(bundle.settings.clone())
        .map_err(|e| format!("backup settings are invalid: {e}"))?;
    for (what, member) in [
        ("automations", &bundle.automations),
        ("plugin manifest", &bundle.plugin_manifest),
    ] {
        if let Some(value) = member {
            if !value.is_object() {
                return Err(format!("backup {what} must be a JSON object"));
            }
        }
    }

    crate::secure_fs::create_private_dir(data_dir)
        .map_err(|e| format!("cannot create data directory {}: {e}", data_dir.display()))?;
    let prefs_path = data_dir.join("preferences.json");
    backup_existing(&prefs_path)?;
    crate::settings::write_settings_to(&prefs_path, &settings)
        .map_err(|e| format!("cannot write imported settings: {e}"))?;

    if let Some(automations) = &bundle.automations {
        let path = data_dir.join("automations.json");
        backup_existing(&path)?;
        write_bundle_member(&path, automations)?;
    }
    if let Some(manifest) = &bundle.plugin_manifest {
        let dir = data_dir.join("plugins");
        crate::secure_fs::create_private_dir(&dir)
            .map_err(|e| format!("cannot create plugins directory {}: {e}", dir.display()))?;
        let path = dir.join("index.json");
        backup_existing(&path)?;
        write_bundle_member(&path, manifest)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "omnimon-backup-test-{name}-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed_data_dir(dir: &Path, theme: &str) {
        let settings = crate::settings::Settings {
            theme: Some(theme.to_string()),
            ..crate::settings::Settings::default()
        };
        crate::settings::write_settings_to(&dir.join("preferences.json"), &settings).unwrap();
        fs::write(dir.join("automations.json"), br#"{"rules":[{"id":"r1"}]}"#).unwrap();
        let plugins = dir.join("plugins");
        fs::create_dir_all(&plugins).unwrap();
        fs::write(
            plugins.join("index.json"),
            br#"{"schema_version":2,"plugins":[{"id":"alpha"}]}"#,
        )
        .unwrap();
    }

    #[test]
    fn roundtrip_restores_all_stores_and_backs_up_previous() {
        let src = scratch("roundtrip-src");
        let dst = scratch("roundtrip-dst");
        seed_data_dir(&src, "dark");
        let bundle_path = src.join("bundle.json");
        export_backup(&src, &bundle_path).unwrap();

        // Destination starts from a different state; import must restore
        // the bundle contents and keep a .bak of what it replaced.
        seed_data_dir(&dst, "light");
        import_backup(&bundle_path, &dst).unwrap();

        let restored = crate::settings::read_settings_from(&dst.join("preferences.json"));
        assert_eq!(restored.theme.as_deref(), Some("dark"));
        let automations: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dst.join("automations.json")).unwrap())
                .unwrap();
        assert_eq!(automations["rules"][0]["id"], "r1");
        let manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(dst.join("plugins").join("index.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["plugins"][0]["id"], "alpha");

        let bak_entries: Vec<String> = fs::read_dir(&dst)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("preferences.bak-"))
            .collect();
        assert_eq!(bak_entries.len(), 1, "previous settings backup missing");
        let bak_settings: crate::settings::Settings =
            serde_json::from_str(&fs::read_to_string(dst.join(&bak_entries[0])).unwrap()).unwrap();
        assert_eq!(bak_settings.theme.as_deref(), Some("light"));

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn export_refuses_missing_settings() {
        let dir = scratch("missing-settings");
        let err = export_backup(&dir, &dir.join("bundle.json")).unwrap_err();
        assert!(err.contains("refusing"), "{err}");
        assert!(!dir.join("bundle.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_refuses_unknown_schema_version() {
        let dir = scratch("bad-schema");
        let bundle_path = dir.join("bundle.json");
        fs::write(
            &bundle_path,
            br#"{"schema_version":99,"exported_at_unix_ms":1,"settings":{}}"#,
        )
        .unwrap();
        let err = import_backup(&bundle_path, &dir).unwrap_err();
        assert!(err.contains("schema_version"), "{err}");
        assert!(!dir.join("preferences.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_refuses_corrupt_bundle_json() {
        let dir = scratch("corrupt-bundle");
        let bundle_path = dir.join("bundle.json");
        fs::write(&bundle_path, b"{not json").unwrap();
        let err = import_backup(&bundle_path, &dir).unwrap_err();
        assert!(err.contains("not valid"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
