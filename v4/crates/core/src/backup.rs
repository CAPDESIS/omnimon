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
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const BACKUP_SCHEMA_VERSION: u32 = 1;

/// Newest plugin manifest the desktop app reads (`default_manifest_schema`).
const PLUGIN_MANIFEST_SCHEMA_VERSION: u64 = 1;

/// Far above any real bundle (a few KiB); keeps a wrong path from being read
/// whole into memory.
const MAX_BUNDLE_BYTES: u64 = 16 * 1024 * 1024;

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
/// An existing destination is never overwritten.
pub fn export_backup(data_dir: &Path, out_path: &Path) -> Result<PathBuf, String> {
    if out_path.symlink_metadata().is_ok() {
        return Err(format!(
            "{} already exists; choose another destination",
            out_path.display()
        ));
    }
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

/// What an import touched and the caller should tell the user about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportSummary {
    /// Imported automation rules that terminate processes by themselves.
    pub kill_rules: usize,
}

/// Copy `path` to a private `<stem>.bak-<unix-ms>[.<ext>]` sibling, never over
/// an older copy.
fn backup_existing(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let stamp = unix_ms();
    let mut bak = path.with_file_name(format!("{stem}.bak-{stamp}{ext}"));
    let mut n = 1;
    while bak.symlink_metadata().is_ok() {
        bak = path.with_file_name(format!("{stem}.bak-{stamp}-{n}{ext}"));
        n += 1;
    }
    crate::secure_fs::write_atomic(&bak, bytes)
        .map_err(|e| format!("cannot back up {} before import: {e}", path.display()))
}

fn to_pretty_bytes(value: &serde_json::Value, what: &str) -> Result<Vec<u8>, String> {
    serde_json::to_vec_pretty(value).map_err(|e| format!("cannot serialize {what}: {e}"))
}

/// Read a bundle, refusing anything that is not a regular file of sane size.
fn read_bundle(path: &Path) -> Result<BackupBundle, String> {
    let fail = |e: String| format!("cannot read backup bundle {}: {e}", path.display());
    let meta = fs::metadata(path).map_err(|e| fail(e.to_string()))?;
    if !meta.is_file() {
        return Err(fail("not a regular file".to_string()));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_BUNDLE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| fail(e.to_string()))?;
    if bytes.len() as u64 > MAX_BUNDLE_BYTES {
        return Err(fail(format!("larger than {MAX_BUNDLE_BYTES} bytes")));
    }
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("backup bundle {} is not valid: {e}", path.display()))
}

/// The entries of `value[list]`, each one checked for the string `fields` the
/// desktop app requires. It would move aside a store it cannot parse, so a bad
/// member has to be refused here, before anything is replaced.
fn checked_entries<'a>(
    value: &'a serde_json::Value,
    what: &str,
    list: &str,
    fields: &[&str],
) -> Result<&'a [serde_json::Value], String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("backup {what} must be a JSON object"))?;
    let Some(entries) = object.get(list) else {
        return Ok(&[]);
    };
    let entries = entries
        .as_array()
        .ok_or_else(|| format!("backup {what}: '{list}' must be an array"))?;
    for entry in entries {
        if let Some(field) = fields.iter().find(|field| !entry[**field].is_string()) {
            return Err(format!("backup {what}: an entry has no valid '{field}'"));
        }
    }
    Ok(entries)
}

fn check_automations(value: &serde_json::Value) -> Result<ImportSummary, String> {
    let rules = checked_entries(
        value,
        "automations",
        "rules",
        &["id", "process_pattern", "metric", "action"],
    )?;
    if rules
        .iter()
        .any(|rule| !rule["threshold"].is_number() || !rule["duration_secs"].is_u64())
    {
        return Err("backup automations: a rule has no valid threshold or duration".to_string());
    }
    Ok(ImportSummary {
        kill_rules: rules.iter().filter(|rule| rule["action"] == "kill").count(),
    })
}

fn check_plugin_manifest(value: &serde_json::Value) -> Result<(), String> {
    let plugins = checked_entries(
        value,
        "plugin manifest",
        "plugins",
        &["id", "name", "file_name", "script_path"],
    )?;
    if plugins.iter().any(|plugin| !plugin["enabled"].is_boolean()) {
        return Err("backup plugin manifest: an entry has no valid 'enabled'".to_string());
    }
    match value.get("schema_version") {
        None => Ok(()),
        Some(version)
            if version
                .as_u64()
                .is_some_and(|v| v <= PLUGIN_MANIFEST_SCHEMA_VERSION) =>
        {
            Ok(())
        }
        Some(version) => Err(format!(
            "backup plugin manifest: unsupported schema_version {version}"
        )),
    }
}

/// Replace every file or none: when one write fails, the files already
/// replaced get their previous contents back.
fn replace_all(files: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    let mut previous = Vec::with_capacity(files.len());
    for (path, _) in files {
        let old = match fs::read(path) {
            Ok(bytes) => {
                backup_existing(path, &bytes)?;
                Some(bytes)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(format!(
                    "cannot back up {} before import: {e}",
                    path.display()
                ))
            }
        };
        previous.push(old);
    }
    for (index, (path, bytes)) in files.iter().enumerate() {
        let Err(e) = crate::secure_fs::write_atomic(path, bytes) else {
            continue;
        };
        for ((done, _), old) in files[..index].iter().zip(&previous) {
            let undone = match old {
                Some(old) => crate::secure_fs::write_atomic(done, old),
                None => fs::remove_file(done),
            };
            if let Err(e) = undone {
                tracing::error!(path = %done.display(), error = %e, "import rollback failed; restore the .bak copy");
            }
        }
        return Err(format!("cannot write {}: {e}", path.display()));
    }
    Ok(())
}

/// Import a bundle produced by [`export_backup`] into `data_dir`.
///
/// Everything is validated before any file is touched (size, schema version,
/// settings through the real sanitizer, shape of the rules and the manifest).
/// The destination names are fixed: nothing in the bundle chooses a path.
/// Replaced files are first copied to `<stem>.bak-<unix-ms>[.<ext>]` siblings.
pub fn import_backup(bundle_path: &Path, data_dir: &Path) -> Result<ImportSummary, String> {
    let bundle = read_bundle(bundle_path)?;
    if bundle.schema_version != BACKUP_SCHEMA_VERSION {
        return Err(format!(
            "unsupported backup schema_version {}; this build supports {}",
            bundle.schema_version, BACKUP_SCHEMA_VERSION
        ));
    }
    let mut settings: crate::settings::Settings = serde_json::from_value(bundle.settings)
        .map_err(|e| format!("backup settings are invalid: {e}"))?;
    crate::settings::sanitize_settings(&mut settings);
    let settings = serde_json::to_vec_pretty(&settings)
        .map_err(|e| format!("cannot serialize settings: {e}"))?;

    let mut summary = ImportSummary::default();
    let mut files = vec![(data_dir.join("preferences.json"), settings)];
    if let Some(automations) = &bundle.automations {
        summary = check_automations(automations)?;
        files.push((
            data_dir.join("automations.json"),
            to_pretty_bytes(automations, "automations")?,
        ));
    }
    let plugins_dir = data_dir.join("plugins");
    if let Some(manifest) = &bundle.plugin_manifest {
        check_plugin_manifest(manifest)?;
        files.push((
            plugins_dir.join("index.json"),
            to_pretty_bytes(manifest, "plugin manifest")?,
        ));
    }

    crate::secure_fs::create_private_dir(data_dir)
        .map_err(|e| format!("cannot create data directory {}: {e}", data_dir.display()))?;
    if bundle.plugin_manifest.is_some() {
        crate::secure_fs::create_private_dir(&plugins_dir).map_err(|e| {
            format!(
                "cannot create plugins directory {}: {e}",
                plugins_dir.display()
            )
        })?;
    }
    replace_all(&files)?;
    Ok(summary)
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
        fs::write(dir.join("automations.json"), br#"{"rules":[{"id":"r1","process_pattern":"p","metric":"cpu","threshold":90.0,"duration_secs":5,"action":"kill"}]}"#).unwrap();
        let plugins = dir.join("plugins");
        fs::create_dir_all(&plugins).unwrap();
        fs::write(
            plugins.join("index.json"),
            br#"{"schema_version":1,"plugins":[{"id":"alpha","name":"A","file_name":"alpha.lua","script_path":"alpha.lua","enabled":false}]}"#,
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
        let summary = import_backup(&bundle_path, &dst).unwrap();
        assert_eq!(summary.kill_rules, 1);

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

    #[test]
    fn export_never_overwrites_an_existing_file() {
        let dir = scratch("no-overwrite");
        seed_data_dir(&dir, "dark");
        let target = dir.join("preferences.json");
        let before = fs::read(&target).unwrap();
        let err = export_backup(&dir, &target).unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(fs::read(&target).unwrap(), before);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_refuses_members_the_desktop_app_cannot_read() {
        let dir = scratch("bad-members");
        seed_data_dir(&dir, "light");
        let before = fs::read(dir.join("preferences.json")).unwrap();
        for member in [
            r#""automations":{"rules":{}}"#,
            r#""automations":{"rules":[{"id":"r1"}]}"#,
            r#""automations":[]"#,
            r#""plugin_manifest":{"schema_version":2,"plugins":[]}"#,
            r#""plugin_manifest":{"plugins":[{"id":"alpha"}]}"#,
            r#""../../evil.json":{}"#,
        ] {
            let bundle_path = dir.join("bundle.json");
            fs::write(
                &bundle_path,
                format!(
                    r#"{{"schema_version":1,"exported_at_unix_ms":1,"settings":{{"theme":"dark"}},{member}}}"#
                ),
            )
            .unwrap();
            assert!(import_backup(&bundle_path, &dir).is_err(), "{member}");
            assert_eq!(
                fs::read(dir.join("preferences.json")).unwrap(),
                before,
                "{member}"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_import_puts_back_what_it_had_replaced() {
        let dir = scratch("rollback");
        let first = dir.join("a.json");
        let created = dir.join("b.json");
        fs::write(&first, b"old").unwrap();
        let files = vec![
            (first.clone(), b"new".to_vec()),
            (created.clone(), b"new".to_vec()),
            (dir.join("missing-dir").join("c.json"), b"new".to_vec()),
        ];
        assert!(replace_all(&files).is_err());
        assert_eq!(fs::read(&first).unwrap(), b"old");
        assert!(!created.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn import_replaces_a_symlink_instead_of_writing_through_it() {
        let src = scratch("symlink-src");
        let dst = scratch("symlink-dst");
        seed_data_dir(&src, "dark");
        let bundle_path = src.join("bundle.json");
        export_backup(&src, &bundle_path).unwrap();
        let outside = src.join("outside.json");
        fs::write(&outside, b"{}").unwrap();
        std::os::unix::fs::symlink(&outside, dst.join("preferences.json")).unwrap();
        import_backup(&bundle_path, &dst).unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"{}");
        assert!(!dst.join("preferences.json").is_symlink());
        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }
}
