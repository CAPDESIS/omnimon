use tauri::{AppHandle, Manager};
use tauri_plugin_store::StoreExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UiLocale {
    En,
    Es,
}

pub(crate) fn detect_system_locale() -> UiLocale {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            if value.to_ascii_lowercase().starts_with("es") {
                return UiLocale::Es;
            }
        }
    }
    UiLocale::En
}

/// Text of the `preferences.json` stored in `dir`, if it can be read.
pub(crate) fn read_preferences_in(dir: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(dir.join("preferences.json")).ok()
}

/// Read the saved preferences WITHOUT going through tauri-plugin-store.
/// `app.store("preferences.json")` would register the shared store instance
/// with the plugin's default autoSave (100 ms) before the frontend loads it
/// with `autoSave: false`. The plugin returns the already-registered instance
/// and discards the frontend builder's options, so every `set` would save
/// twice (autosave debounce plus the explicit save) on a non-atomic write
/// (#230). Reading the small JSON file directly keeps a single store owner:
/// the frontend. The directory must be `app_data_dir`, where the plugin
/// resolves its stores; `app_config_dir` is a different one on Linux.
pub(crate) fn read_saved_preferences(app: &AppHandle) -> Option<String> {
    read_preferences_in(&app.path().app_data_dir().ok()?)
}

/// Writes `entries` as the `preferences.json` of `dir` through a temp file and
/// a rename. The store plugin's own `save` truncates the file and then writes
/// it, so a reader in between found half a file.
pub(crate) fn write_preferences_in(
    dir: &std::path::Path,
    entries: Vec<(String, serde_json::Value)>,
) -> Result<(), String> {
    let preferences: serde_json::Map<String, serde_json::Value> = entries.into_iter().collect();
    let content = serde_json::to_vec_pretty(&preferences).map_err(|e| e.to_string())?;
    macmon_core::secure_fs::create_private_dir(dir).map_err(|e| e.to_string())?;
    macmon_core::secure_fs::write_atomic(&dir.join("preferences.json"), &content)
        .map_err(|e| e.to_string())
}

/// IPC: persist what the frontend has set in its preference store.
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) async fn save_preferences(app: AppHandle) -> Result<(), String> {
    let store = app
        .get_store("preferences.json")
        .ok_or("preference store is not loaded")?;
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    write_preferences_in(&dir, store.entries())
}

/// String preference `key` out of a `preferences.json` payload. `None` when
/// the payload is invalid, or the key is absent or not a string.
pub(crate) fn string_preference(contents: &str, key: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(contents).ok()?;
    Some(value.get(key)?.as_str()?.to_string())
}

/// Saved `localePreference`. `None` when absent or unrecognized: callers
/// fall back to system detection.
pub(crate) fn locale_preference_from_contents(contents: &str) -> Option<UiLocale> {
    match string_preference(contents, "localePreference")?.as_str() {
        "es" => Some(UiLocale::Es),
        "en" => Some(UiLocale::En),
        _ => None,
    }
}

pub(crate) fn read_ui_locale(app: &AppHandle) -> UiLocale {
    read_saved_preferences(app)
        .and_then(|contents| locale_preference_from_contents(&contents))
        .unwrap_or_else(detect_system_locale)
}

/// User-selected OS-notification level, mirrored from the frontend
/// `notificationLevel` preference (`preferences.json`), same pattern as
/// `read_ui_locale` (#190). Unknown/missing values fall back to `All`,
/// matching the frontend default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotificationLevel {
    Off,
    Critical,
    All,
}

pub(crate) fn parse_notification_level(raw: Option<&str>) -> NotificationLevel {
    match raw {
        Some("off") => NotificationLevel::Off,
        Some("critical") => NotificationLevel::Critical,
        _ => NotificationLevel::All,
    }
}

/// Whether an OS notification may be shown under `level`. `critical`
/// notifications (kills, kill failures) pass `Critical`; routine alerts
/// only pass `All`.
pub(crate) fn os_notification_allowed(level: NotificationLevel, critical: bool) -> bool {
    match level {
        NotificationLevel::Off => false,
        NotificationLevel::Critical => critical,
        NotificationLevel::All => true,
    }
}

pub(crate) fn notification_level_from_contents(contents: Option<&str>) -> NotificationLevel {
    let saved = contents.and_then(|contents| string_preference(contents, "notificationLevel"));
    parse_notification_level(saved.as_deref())
}

pub(crate) fn read_notification_level(app: &AppHandle) -> NotificationLevel {
    notification_level_from_contents(read_saved_preferences(app).as_deref())
}

/// Consent gate for cloud sync (#241): only an explicit JSON `true` in the
/// saved `cloudSyncEnabled` preference enables uploads. An unreadable file,
/// an absent key or any other type fails closed.
pub(crate) fn cloud_sync_enabled_from_contents(contents: Option<&str>) -> bool {
    contents
        .and_then(|contents| serde_json::from_str::<serde_json::Value>(contents).ok())
        .and_then(|saved| saved.get("cloudSyncEnabled")?.as_bool())
        .unwrap_or(false)
}

pub(crate) fn read_cloud_sync_enabled(app: &AppHandle) -> bool {
    cloud_sync_enabled_from_contents(read_saved_preferences(app).as_deref())
}

pub(crate) fn tr(locale: UiLocale, key: &str) -> &'static str {
    match (locale, key) {
        (UiLocale::Es, "about.more_info") => "Más información",
        (UiLocale::En, "about.more_info") => "More information",
        (UiLocale::Es, "about.comments") => {
            "System Monitor — monitoreo avanzado de procesos, pestañas y red."
        }
        (UiLocale::En, "about.comments") => {
            "System Monitor - advanced monitoring for processes, tabs, and network."
        }
        (UiLocale::Es, "about.title") => "Acerca de OmniMon",
        (UiLocale::En, "about.title") => "About OmniMon",
        (UiLocale::Es, "tray.dashboard") => "Dashboard",
        (UiLocale::En, "tray.dashboard") => "Dashboard",
        (UiLocale::Es, "tray.settings") => "Configuración",
        (UiLocale::En, "tray.settings") => "Settings",
        (UiLocale::Es, "tray.quit") => "Salir",
        (UiLocale::En, "tray.quit") => "Quit",
        (UiLocale::Es, "tray.tooltip_idle") => "OmniMon - Monitor del sistema",
        (UiLocale::En, "tray.tooltip_idle") => "OmniMon - System Monitor",
        _ => "OmniMon",
    }
}

pub(crate) fn tray_tooltip(
    locale: UiLocale,
    cpu_pct: f64,
    ram_used_gb: f64,
    ram_used_pct: u32,
) -> String {
    match locale {
        UiLocale::Es => format!(
            "OmniMon - CPU: {:.1}% | RAM: {:.1}GB ({:.0}%)",
            cpu_pct, ram_used_gb, ram_used_pct
        ),
        UiLocale::En => format!(
            "OmniMon - CPU: {:.1}% | RAM: {:.1}GB ({:.0}%)",
            cpu_pct, ram_used_gb, ram_used_pct
        ),
    }
}
