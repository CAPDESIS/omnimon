use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

pub const DEFAULT_IDLE_THRESHOLD: f64 = 1.0;
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 2000;
pub const DEFAULT_AUTOMATION_INTERVAL_SECS: u64 = 5;
pub const MIN_IDLE_THRESHOLD: f64 = 0.1;
pub const MAX_IDLE_THRESHOLD: f64 = 10.0;
pub const MIN_POLL_INTERVAL_MS: u64 = 500;
pub const MAX_POLL_INTERVAL_MS: u64 = 10_000;
pub const MIN_AUTOMATION_INTERVAL_SECS: u64 = 1;
pub const MAX_AUTOMATION_INTERVAL_SECS: u64 = 300;
pub const MAX_AI_DAILY_LIMIT: u32 = 10_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfilePreset {
    pub id: String,
    pub label: String,
    pub idle_threshold: f64,
    pub poll_interval_ms: u64,
    pub automation_interval_secs: u64,
    pub ai_profile: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<u32>,
    #[serde(
        rename = "localePreference",
        alias = "locale",
        skip_serializing_if = "Option::is_none"
    )]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_profile_preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll_interval_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_interval_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_profile: Option<String>,
    /// Privacy toggle for AI prompts. When `Some(true)`, process names, exe
    /// paths, and window titles are redacted to stable pseudonymous tokens
    /// before being sent to any LLM provider. Defaults to `None` (treated as
    /// disabled). Stored in camelCase as `aiPrivacyMode`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_privacy_mode: Option<bool>,
    /// Hard ceiling on LLM calls allowed per UTC day. Complements the burst
    /// token bucket by preventing runaway-cost scenarios (e.g. an infinite
    /// retry loop overnight). `None` applies [`DEFAULT_AI_DAILY_LIMIT`].
    /// `Some(0)` disables the daily cap entirely — useful for Ollama/local
    /// providers where there is no per-call cost. Stored as `aiDailyLimit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_daily_limit: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub profile_presets: Vec<ProfilePreset>,
    #[serde(flatten)]
    pub rest: HashMap<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: None,
            font_size: None,
            locale: None,
            idle_threshold: None,
            active_profile_preset: Some("general".to_string()),
            poll_interval_ms: Some(DEFAULT_POLL_INTERVAL_MS),
            automation_interval_secs: Some(DEFAULT_AUTOMATION_INTERVAL_SECS),
            ai_profile: Some("general".to_string()),
            ai_privacy_mode: None,
            ai_daily_limit: None,
            profile_presets: default_profile_presets(),
            rest: HashMap::new(),
        }
    }
}

pub fn default_profile_presets() -> Vec<ProfilePreset> {
    vec![
        ProfilePreset {
            id: "general".to_string(),
            label: "General".to_string(),
            idle_threshold: 1.0,
            poll_interval_ms: 2000,
            automation_interval_secs: 5,
            ai_profile: "general".to_string(),
        },
        ProfilePreset {
            id: "developer".to_string(),
            label: "Developer".to_string(),
            idle_threshold: 0.6,
            poll_interval_ms: 1500,
            automation_interval_secs: 3,
            ai_profile: "developer".to_string(),
        },
        ProfilePreset {
            id: "gaming".to_string(),
            label: "Gaming".to_string(),
            idle_threshold: 0.4,
            poll_interval_ms: 1000,
            automation_interval_secs: 2,
            ai_profile: "gaming".to_string(),
        },
        ProfilePreset {
            id: "battery".to_string(),
            label: "Battery Saver".to_string(),
            idle_threshold: 2.0,
            poll_interval_ms: 4000,
            automation_interval_secs: 10,
            ai_profile: "battery".to_string(),
        },
    ]
}

pub fn sanitize_profile_presets(mut presets: Vec<ProfilePreset>) -> Vec<ProfilePreset> {
    presets
        .retain(|preset| is_valid_preset_id(&preset.id) && is_valid_ai_profile(&preset.ai_profile));

    for preset in &mut presets {
        preset.label = sanitize_label(&preset.label, &preset.id);
        preset.id = preset.id.trim().to_lowercase();
        preset.idle_threshold = clamp_idle_threshold(preset.idle_threshold);
        preset.poll_interval_ms = clamp_poll_interval_ms(preset.poll_interval_ms);
        preset.automation_interval_secs =
            clamp_automation_interval_secs(preset.automation_interval_secs);
        preset.ai_profile = preset.ai_profile.trim().to_lowercase();
    }

    if presets.is_empty() {
        return default_profile_presets();
    }

    let mut deduped = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for preset in presets {
        if seen.insert(preset.id.clone()) {
            deduped.push(preset);
        }
    }
    deduped
}

pub fn sanitize_settings(settings: &mut Settings) {
    settings.profile_presets =
        sanitize_profile_presets(std::mem::take(&mut settings.profile_presets));

    settings.idle_threshold = Some(clamp_idle_threshold(
        settings.idle_threshold.unwrap_or(DEFAULT_IDLE_THRESHOLD),
    ));
    settings.poll_interval_ms = Some(clamp_poll_interval_ms(
        settings
            .poll_interval_ms
            .unwrap_or(DEFAULT_POLL_INTERVAL_MS),
    ));
    settings.automation_interval_secs = Some(clamp_automation_interval_secs(
        settings
            .automation_interval_secs
            .unwrap_or(DEFAULT_AUTOMATION_INTERVAL_SECS),
    ));

    // Some(0) es el centinela documentado de "sin cap" (proveedores
    // locales): min() lo preserva. El resto se acota a MAX_AI_DAILY_LIMIT
    // (el mismo techo que rate_limit ya exige al default) para que un
    // JSON editado a mano no anule la protección con u32::MAX (#355).
    settings.ai_daily_limit = settings.ai_daily_limit.map(|v| v.min(MAX_AI_DAILY_LIMIT));

    let ai_profile = settings.ai_profile.as_deref().unwrap_or("general");
    settings.ai_profile = Some(normalize_ai_profile(ai_profile));

    let active_id = settings
        .active_profile_preset
        .as_deref()
        .unwrap_or("general");
    if settings
        .profile_presets
        .iter()
        .any(|preset| preset.id == active_id)
    {
        settings.active_profile_preset = Some(active_id.to_string());
    } else {
        settings.active_profile_preset = settings
            .profile_presets
            .first()
            .map(|preset| preset.id.clone());
    }
}

/// Environment override of the data directory, for the CLI and the TUI.
pub const DATA_DIR_ENV: &str = "OMNIMON_DATA_DIR";

/// Single resolver for the app data directory (#150).
///
/// Order: `OMNIMON_DATA_DIR` env override (support runs of the CLI/TUI) >
/// `dirs::data_dir()` (honors `XDG_DATA_HOME` on Linux) + identifier. The
/// desktop app drops the override at startup: its webview store always lives
/// in Tauri's `app_data_dir`, so honoring it only on this side would split the
/// preferences in two and silently ignore the saved privacy mode.
pub fn omnimon_data_dir() -> PathBuf {
    resolve_data_dir(std::env::var(DATA_DIR_ENV).ok().as_deref())
}

fn resolve_data_dir(override_dir: Option<&str>) -> PathBuf {
    if let Some(dir) = override_dir.map(str::trim).filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    let mut path = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
    path.push("com.omnimon.desktop");
    path
}

pub fn get_settings_path() -> PathBuf {
    omnimon_data_dir().join("preferences.json")
}

pub fn read_settings() -> Settings {
    read_settings_from(&get_settings_path())
}

/// Reads of a file that does not parse before it is given up. The desktop
/// store plugin truncates and then writes, so a reader can find half a file.
const READ_ATTEMPTS: u32 = 10;
const READ_RETRY_DELAY: Duration = Duration::from_millis(10);

/// Pause between the confirmation re-reads of a file that failed to parse.
/// A file only appears stable — and is only treated as corrupt — once it has
/// been seen byte-for-byte identical, metadata included, across every pause;
/// a writer still writing usually keeps changing the bytes or the mtime,
/// so its file appears still changing and is left alone.
const STABLE_CONFIRM_DELAY: Duration = Duration::from_millis(200);
const STABLE_CONFIRMATIONS: u32 = 2;

/// Stands in for a file that cannot be read and was never read before.
const PRIVATE_SETTINGS_JSON: &[u8] = br#"{"aiPrivacyMode": true}"#;

/// Content of the last successful read of each path. The lock is held for the
/// whole read, so no reader sees the gap between moving a corrupt file aside
/// and writing its replacement.
static LAST_GOOD: Mutex<BTreeMap<PathBuf, Vec<u8>>> = Mutex::new(BTreeMap::new());

enum ReadFailure {
    Corrupt(serde_json::Error),
    /// The file appears still changing while it was read, so another writer
    /// is most likely mid-write — or it disappeared after a failed read
    /// (`None`: that case has no parse error). Not corruption: it is left
    /// in place and the last good (or privacy-on) settings are returned.
    Unstable(Option<serde_json::Error>),
    Unreadable(std::io::Error),
}

/// What one read of the file found. A corrupt read carries a fingerprint of
/// the bytes seen, so later reads can tell whether the file moved on.
enum ReadOnce {
    Good(Box<(Settings, Vec<u8>)>),
    Missing,
    Corrupt {
        error: serde_json::Error,
        fingerprint: FileFingerprint,
    },
    Unreadable(std::io::Error),
}

/// The identity of one version of a file: its bytes plus when it was last
/// modified. The mtime is what catches a rewrite of the very same bytes
/// (for example a writer truncating the file again before writing).
#[derive(PartialEq)]
struct FileFingerprint {
    bytes: Vec<u8>,
    modified: SystemTime,
}

fn read_once(path: &Path) -> ReadOnce {
    // One open handle for bytes and metadata avoids mixing bytes and mtime
    // across an unlink+rename (a different inode). It does not stop an
    // in-place truncate+write on the same inode from interleaving between
    // read_to_end and metadata(); that mismatch is detected as a change on
    // the next attempt (safe side: Unstable). A metadata failure makes the
    // read Unreadable (the safe side) rather than a fingerprint with no
    // mtime that could compare equal by luck.
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return ReadOnce::Missing,
        Err(err) => return ReadOnce::Unreadable(err),
    };
    let mut bytes = Vec::new();
    if let Err(err) = file.read_to_end(&mut bytes) {
        return if err.kind() == std::io::ErrorKind::NotFound {
            ReadOnce::Missing
        } else {
            ReadOnce::Unreadable(err)
        };
    }
    let modified = match file.metadata().and_then(|meta| meta.modified()) {
        Ok(modified) => modified,
        Err(err) => return ReadOnce::Unreadable(err),
    };
    match serde_json::from_slice::<Settings>(&bytes) {
        Ok(parsed) => ReadOnce::Good(Box::new((parsed, bytes))),
        Err(error) => ReadOnce::Corrupt {
            error,
            fingerprint: FileFingerprint { bytes, modified },
        },
    }
}

/// `Ok(None)` only when the file was never seen in this call (the first
/// read is already Missing, as for a genuinely deleted file). Any other
/// failure is retried for a short while. A parse failure is only reported
/// as corruption once the bytes appear to have stopped moving (see
/// `confirm_stable_corruption`); a file that appears still changing — or
/// that disappears after a failed read — is reported as `Unstable` so the
/// caller leaves it in place and keeps the last good settings.
fn read_with_retry(path: &Path) -> Result<Option<(Settings, Vec<u8>)>, ReadFailure> {
    let mut attempt = 1;
    let mut last_fingerprint: Option<FileFingerprint> = None;
    let mut changed_while_reading = false;
    let mut seen_failure = false;
    loop {
        match read_once(path) {
            ReadOnce::Good(good) => return Ok(Some(*good)),
            ReadOnce::Missing => {
                // A disappearance after a failed read is not a deletion the
                // caller asked about: an external delete+create can land
                // here mid-write. Treating it as `Ok(None)` would clear the
                // last good settings and return privacy-off defaults.
                return if seen_failure {
                    Err(ReadFailure::Unstable(None))
                } else {
                    Ok(None)
                };
            }
            ReadOnce::Unreadable(err) => {
                seen_failure = true;
                if attempt == READ_ATTEMPTS {
                    return Err(ReadFailure::Unreadable(err));
                }
                // Whatever was there before is no longer what a retry sees.
                changed_while_reading = true;
                last_fingerprint = None;
            }
            ReadOnce::Corrupt { error, fingerprint } => {
                seen_failure = true;
                let changed = changed_while_reading
                    || last_fingerprint
                        .as_ref()
                        .is_some_and(|previous| previous != &fingerprint);
                if attempt == READ_ATTEMPTS {
                    return if changed {
                        Err(ReadFailure::Unstable(Some(error)))
                    } else {
                        confirm_stable_corruption(path, fingerprint, error)
                    };
                }
                changed_while_reading = changed;
                last_fingerprint = Some(fingerprint);
            }
        }
        attempt += 1;
        std::thread::sleep(READ_RETRY_DELAY);
    }
}

/// Confirm that a file which failed to parse appears to have stopped
/// changing before it is called corrupt. It must come back with identical
/// bytes and mtime after every pause; a successful parse (the writer
/// finished) ends it as good, while a disappearance after the failed
/// parses or any change ends it as `Unstable`, and an unreadable read
/// ends it as `Unreadable` — never as `Ok(None)`, which would clear the
/// last good settings. Only a file
/// that appears unchanged at every pause is reported as stable corruption.
fn confirm_stable_corruption(
    path: &Path,
    mut fingerprint: FileFingerprint,
    mut error: serde_json::Error,
) -> Result<Option<(Settings, Vec<u8>)>, ReadFailure> {
    for _ in 0..STABLE_CONFIRMATIONS {
        std::thread::sleep(STABLE_CONFIRM_DELAY);
        match read_once(path) {
            ReadOnce::Good(good) => return Ok(Some(*good)),
            ReadOnce::Missing => return Err(ReadFailure::Unstable(None)),
            ReadOnce::Unreadable(err) => return Err(ReadFailure::Unreadable(err)),
            ReadOnce::Corrupt {
                error: seen_error,
                fingerprint: seen,
            } => {
                if seen != fingerprint {
                    return Err(ReadFailure::Unstable(Some(seen_error)));
                }
                fingerprint = seen;
                error = seen_error;
            }
        }
    }
    Err(ReadFailure::Corrupt(error))
}

/// Settings to use when `path` cannot be read: its last good content, or the
/// defaults with AI privacy mode on, so a failed read never turns that mode
/// off. A corrupt file is moved aside and replaced with the same content, which
/// keeps the answer after a restart. If the replacement cannot be written, the
/// corrupt file goes back, so the next read recovers again. A file that
/// appears still changing (or that disappeared after a failed read) is
/// left in place for its writer.
fn recover_settings(path: &Path, last_good: Option<&[u8]>, failure: ReadFailure) -> Settings {
    let content = last_good.unwrap_or(PRIVATE_SETTINGS_JSON);
    match failure {
        ReadFailure::Corrupt(error) => match crate::secure_fs::quarantine_corrupt(path) {
            Ok(bak) => match crate::secure_fs::write_atomic(path, content) {
                Ok(()) => tracing::warn!(
                    path = %path.display(),
                    backup = %bak.display(),
                    error = %error,
                    "settings file is corrupt; moved aside and replaced"
                ),
                Err(write_err) => {
                    tracing::warn!(
                        path = %path.display(),
                        error = %error,
                        write_error = %write_err,
                        "settings file is corrupt and could not be replaced"
                    );
                    // With no file, the next read takes the defaults, which
                    // have privacy mode off. A rename needs no disk space.
                    if let Err(move_err) = fs::rename(&bak, path) {
                        tracing::warn!(
                            path = %path.display(),
                            backup = %bak.display(),
                            move_error = %move_err,
                            "could not put the corrupt settings file back"
                        );
                    }
                }
            },
            Err(move_err) => tracing::warn!(
                path = %path.display(),
                error = %error,
                move_error = %move_err,
                "settings file is corrupt and could not be moved aside"
            ),
        },
        ReadFailure::Unstable(Some(error)) => tracing::warn!(
            path = %path.display(),
            error = %error,
            "settings file is still changing; leaving it in place"
        ),
        ReadFailure::Unstable(None) => tracing::warn!(
            path = %path.display(),
            "settings file disappeared after a failed read; leaving it in place"
        ),
        ReadFailure::Unreadable(error) => tracing::warn!(
            path = %path.display(),
            error = %error,
            "settings file cannot be read"
        ),
    }
    serde_json::from_slice(content).unwrap_or_else(|_| Settings {
        ai_privacy_mode: Some(true),
        ..Settings::default()
    })
}

/// Read settings from `path`. A missing file yields defaults. A file that
/// stays unreadable or unparseable yields its last good content, or defaults
/// with AI privacy mode on. A corrupt file is kept as `*.corrupt-<ts>.bak` so
/// the user's data is never silently lost. A file that is still being written
/// is left in place and yields the last good settings.
pub fn read_settings_from(path: &Path) -> Settings {
    let mut last_good = LAST_GOOD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut settings = match read_with_retry(path) {
        Ok(Some((parsed, content))) => {
            last_good.insert(path.to_path_buf(), content);
            parsed
        }
        Ok(None) => {
            last_good.remove(path);
            Settings::default()
        }
        Err(failure) => recover_settings(path, last_good.get(path).map(Vec::as_slice), failure),
    };
    sanitize_settings(&mut settings);
    settings
}

pub fn write_settings(settings: &Settings) -> Result<(), std::io::Error> {
    write_settings_to(&get_settings_path(), settings)
}

/// Atomically write sanitized settings to `path` (0600, temp + fsync + rename).
pub fn write_settings_to(
    path: &std::path::Path,
    settings: &Settings,
) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        crate::secure_fs::create_private_dir(parent)?;
    }
    let mut sanitized = settings.clone();
    sanitize_settings(&mut sanitized);
    let content = serde_json::to_string_pretty(&sanitized)?;
    crate::secure_fs::write_atomic(path, content.as_bytes())
}

fn clamp_idle_threshold(value: f64) -> f64 {
    if !value.is_finite() {
        return DEFAULT_IDLE_THRESHOLD;
    }
    value.clamp(MIN_IDLE_THRESHOLD, MAX_IDLE_THRESHOLD)
}

/// IPC-facing idle threshold (#134): `None` falls back to the default and
/// any value is clamped through `clamp_idle_threshold`, so NaN/Infinity
/// can never silently invert the idle classification in `get_metrics`
/// (NaN comparisons are always false) and finite out-of-range values land
/// on the same [MIN, MAX] bounds the settings sanitizer enforces.
pub fn validated_idle_threshold(value: Option<f64>) -> f64 {
    clamp_idle_threshold(value.unwrap_or(DEFAULT_IDLE_THRESHOLD))
}

fn clamp_poll_interval_ms(value: u64) -> u64 {
    value.clamp(MIN_POLL_INTERVAL_MS, MAX_POLL_INTERVAL_MS)
}

fn clamp_automation_interval_secs(value: u64) -> u64 {
    value.clamp(MIN_AUTOMATION_INTERVAL_SECS, MAX_AUTOMATION_INTERVAL_SECS)
}

fn sanitize_label(label: &str, fallback_id: &str) -> String {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        fallback_id.to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn is_valid_preset_id(id: &str) -> bool {
    let trimmed = id.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 32
        && trimmed
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_')
}

fn is_valid_ai_profile(profile: &str) -> bool {
    matches!(
        profile.trim().to_lowercase().as_str(),
        "general" | "developer" | "gaming" | "battery"
    )
}

fn normalize_ai_profile(profile: &str) -> String {
    let normalized = profile.trim().to_lowercase();
    if is_valid_ai_profile(&normalized) {
        normalized
    } else {
        "general".to_string()
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn validated_idle_threshold_clamps_and_defaults() {
        assert_eq!(validated_idle_threshold(None), DEFAULT_IDLE_THRESHOLD);
        assert_eq!(
            validated_idle_threshold(Some(f64::NAN)),
            DEFAULT_IDLE_THRESHOLD
        );
        assert_eq!(
            validated_idle_threshold(Some(f64::INFINITY)),
            DEFAULT_IDLE_THRESHOLD
        );
        assert_eq!(
            validated_idle_threshold(Some(f64::NEG_INFINITY)),
            DEFAULT_IDLE_THRESHOLD
        );
        assert_eq!(validated_idle_threshold(Some(-5.0)), MIN_IDLE_THRESHOLD);
        assert_eq!(validated_idle_threshold(Some(0.0)), MIN_IDLE_THRESHOLD);
        assert_eq!(validated_idle_threshold(Some(99.0)), MAX_IDLE_THRESHOLD);
        assert_eq!(validated_idle_threshold(Some(0.5)), 0.5);
    }
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("omnimon-settings-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn corrupt_settings_are_preserved_as_backup_not_overwritten() {
        let d = scratch("corrupt");
        let f = d.join("preferences.json");
        fs::write(&f, b"{ \"poll_interval_ms\": 5").unwrap();
        let s = read_settings_from(&f);
        assert_eq!(s.poll_interval_ms, Settings::default().poll_interval_ms);
        let baks: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(baks.len(), 1);
        assert_eq!(
            fs::read(baks[0].path()).unwrap(),
            b"{ \"poll_interval_ms\": 5"
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn write_then_read_roundtrips_and_is_private() {
        let d = scratch("roundtrip");
        let f = d.join("nested").join("preferences.json");
        write_settings_to(&f, &Settings::default()).unwrap();
        let back = read_settings_from(&f);
        assert_eq!(back.poll_interval_ms, Settings::default().poll_interval_ms);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&f).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn sanitize_profile_presets_restores_defaults_when_empty() {
        let presets = sanitize_profile_presets(vec![]);
        assert_eq!(presets, default_profile_presets());
    }

    #[test]
    fn sanitize_profile_presets_clamps_and_dedupes() {
        let presets = sanitize_profile_presets(vec![
            ProfilePreset {
                id: "developer".into(),
                label: " ".into(),
                idle_threshold: 99.0,
                poll_interval_ms: 10,
                automation_interval_secs: 999,
                ai_profile: "developer".into(),
            },
            ProfilePreset {
                id: "developer".into(),
                label: "Duplicate".into(),
                idle_threshold: 1.0,
                poll_interval_ms: 2000,
                automation_interval_secs: 5,
                ai_profile: "developer".into(),
            },
        ]);

        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].label, "developer");
        assert_eq!(presets[0].idle_threshold, MAX_IDLE_THRESHOLD);
        assert_eq!(presets[0].poll_interval_ms, MIN_POLL_INTERVAL_MS);
        assert_eq!(
            presets[0].automation_interval_secs,
            MAX_AUTOMATION_INTERVAL_SECS
        );
    }

    #[test]
    fn sanitize_settings_clamps_ai_daily_limit_but_keeps_zero_sentinel() {
        // #355: u32::MAX por JSON no debe anular el cap diario; el 0 es el
        // centinela documentado de "sin cap" para proveedores locales.
        let mut settings = Settings {
            ai_daily_limit: Some(u32::MAX),
            ..Settings::default()
        };
        sanitize_settings(&mut settings);
        assert_eq!(settings.ai_daily_limit, Some(MAX_AI_DAILY_LIMIT));

        let mut settings = Settings {
            ai_daily_limit: Some(0),
            ..Settings::default()
        };
        sanitize_settings(&mut settings);
        assert_eq!(settings.ai_daily_limit, Some(0));

        let mut settings = Settings::default();
        sanitize_settings(&mut settings);
        assert_eq!(settings.ai_daily_limit, None);
    }

    #[test]
    fn sanitize_settings_normalizes_active_preset_and_profiles() {
        let mut settings = Settings {
            active_profile_preset: Some("missing".into()),
            ai_profile: Some("weird".into()),
            profile_presets: vec![ProfilePreset {
                id: "custom".into(),
                label: "Custom".into(),
                idle_threshold: 1.2,
                poll_interval_ms: 1200,
                automation_interval_secs: 6,
                ai_profile: "gaming".into(),
            }],
            ..Settings::default()
        };

        sanitize_settings(&mut settings);

        assert_eq!(settings.active_profile_preset.as_deref(), Some("custom"));
        assert_eq!(settings.ai_profile.as_deref(), Some("general"));
    }

    #[test]
    fn sanitize_settings_keeps_existing_active_preset() {
        // When the active preset id already matches one of the presets, it must
        // be preserved verbatim (the "found" branch), not reset to the first.
        let mut settings = Settings {
            active_profile_preset: Some("gaming".into()),
            ai_profile: Some("developer".into()),
            profile_presets: vec![
                ProfilePreset {
                    id: "general".into(),
                    label: "General".into(),
                    idle_threshold: 1.0,
                    poll_interval_ms: 1000,
                    automation_interval_secs: 5,
                    ai_profile: "general".into(),
                },
                ProfilePreset {
                    id: "gaming".into(),
                    label: "Gaming".into(),
                    idle_threshold: 1.0,
                    poll_interval_ms: 1000,
                    automation_interval_secs: 5,
                    ai_profile: "gaming".into(),
                },
            ],
            ..Settings::default()
        };

        sanitize_settings(&mut settings);

        // Active preset present in the list is preserved (not the first entry).
        assert_eq!(settings.active_profile_preset.as_deref(), Some("gaming"));
        // A recognized ai_profile passes through normalization unchanged.
        assert_eq!(settings.ai_profile.as_deref(), Some("developer"));
    }

    #[test]
    fn sanitize_settings_preserves_all_recognized_ai_profiles() {
        for profile in ["general", "developer", "gaming", "battery"] {
            let mut settings = Settings {
                ai_profile: Some(profile.to_uppercase()),
                ..Settings::default()
            };
            sanitize_settings(&mut settings);
            // Recognized profiles are lowercased and preserved (valid branch of
            // normalize_ai_profile), never coerced back to "general".
            assert_eq!(settings.ai_profile.as_deref(), Some(profile));
        }
    }

    #[test]
    fn settings_reads_both_locale_preference_and_legacy_locale_keys() {
        let from_desktop: Settings =
            serde_json::from_str(r#"{"localePreference":"es"}"#).expect("parse localePreference");
        assert_eq!(from_desktop.locale.as_deref(), Some("es"));

        let from_legacy_cli: Settings =
            serde_json::from_str(r#"{"locale":"es"}"#).expect("parse legacy locale");
        assert_eq!(from_legacy_cli.locale.as_deref(), Some("es"));

        let serialized = serde_json::to_string(&from_legacy_cli).unwrap();
        assert!(serialized.contains("\"localePreference\":\"es\""));
    }
}

#[cfg(test)]
mod data_dir_tests {
    use super::*;

    // The override is passed in, not set in the environment: other tests read
    // the settings path in parallel.
    #[test]
    fn data_dir_honors_the_override() {
        assert_eq!(
            resolve_data_dir(Some(" /tmp/omnimon-support ")),
            PathBuf::from("/tmp/omnimon-support")
        );
    }

    #[test]
    fn data_dir_ignores_a_blank_override() {
        assert_eq!(resolve_data_dir(Some("  ")), resolve_data_dir(None));
        assert!(resolve_data_dir(None).ends_with("com.omnimon.desktop"));
    }

    #[test]
    fn settings_live_in_the_data_dir() {
        assert_eq!(
            get_settings_path(),
            omnimon_data_dir().join("preferences.json")
        );
    }
}

#[cfg(test)]
mod concurrent_write_tests {
    use super::*;

    /// #149 acceptance: 8 threads x 50 atomic writes to one settings file;
    /// every concurrent read must observe complete, parseable JSON (never a
    /// torn file) and the final file must be `0600` on Unix.
    #[test]
    fn concurrent_settings_writes_always_parse() {
        let dir =
            std::env::temp_dir().join(format!("omnimon-settings-conc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("preferences.json");
        let mut handles = Vec::new();
        for t in 0..8u64 {
            let p = path.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..50u64 {
                    let s = Settings {
                        poll_interval_ms: Some(1000 + t * 1000 + i),
                        ..Settings::default()
                    };
                    write_settings_to(&p, &s).expect("write_settings_to");
                    let bytes = std::fs::read(&p).expect("read during writes");
                    let parsed: Settings =
                        serde_json::from_slice(&bytes).expect("concurrent write left torn JSON");
                    assert!(parsed.poll_interval_ms.is_some());
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
