use crate::commands_system::metrics_for_event;
use crate::preferences::{read_ui_locale, tr, tray_tooltip};
use crate::{automations, plugins, zombie_killer};
use macmon_core::notification_target::{NotificationTarget, EXTRA_KEY};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Instant;
use tauri::{
    menu::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager,
};
use tauri_plugin_notification::NotificationExt;

pub(crate) const TRAY_DEBOUNCE_MS: u64 = 300;
pub(crate) static TRAY_EPOCH: OnceLock<Instant> = OnceLock::new();
pub(crate) static LAST_TRAY_ACTION_MS: AtomicU64 = AtomicU64::new(0);
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// Set once the "still running in the tray" notice has been emitted.
pub(crate) static TRAY_NOTICE_SHOWN: AtomicBool = AtomicBool::new(false);

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// True only the first time it is called with `flag` (swap-once latch).
pub(crate) fn first_time(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::SeqCst)
}

/// How long quitting waits for an engine tick that is already running (a kill
/// plus its audit entry, a plugin write). Bounded so quit never hangs.
pub(crate) const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether a Tauri run event means the app is exiting for good, so the
/// detached background loops must stop cooperatively.
///
/// Only [`tauri::RunEvent::Exit`] qualifies. `ExitRequested` deliberately
/// does not: that exit can still be prevented, and the engines must keep
/// running while the app lives in the tray (issue #317).
pub(crate) fn run_event_requests_shutdown(event: &tauri::RunEvent) -> bool {
    matches!(event, tauri::RunEvent::Exit)
}

/// Whether a macOS Dock reopen should bring the main window back.
///
/// After close-to-tray the main window is hidden but the app stays in the
/// Dock; clicking the Dock icon (or `open -a OmniMon`) yields
/// `RunEvent::Reopen`. When no window is visible we must show the main one
/// ourselves: macOS does not unhide it. When some window is already
/// visible, leave the user's windows alone.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn should_show_window_on_reopen(has_visible_windows: bool) -> bool {
    !has_visible_windows
}

pub(crate) fn tray_monotonic_ms() -> u64 {
    let start = TRAY_EPOCH.get_or_init(Instant::now);
    (start.elapsed().as_millis() as u64).saturating_add(1)
}

pub(crate) fn try_acquire_tray_debounce(
    last_ms: &AtomicU64,
    now_ms: u64,
    debounce_ms: u64,
) -> bool {
    let mut prev = last_ms.load(Ordering::Acquire);
    loop {
        if prev != 0 && now_ms.saturating_sub(prev) < debounce_ms {
            return false;
        }
        match last_ms.compare_exchange_weak(prev, now_ms, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(actual) => prev = actual,
        }
    }
}

pub(crate) fn should_toggle_on_shortcut_state(
    state: tauri_plugin_global_shortcut::ShortcutState,
) -> bool {
    matches!(state, tauri_plugin_global_shortcut::ShortcutState::Pressed)
}

/// Notifications that may hold a thread waiting for a click, in the whole
/// process. `notify-rust` waits without a time limit, so without a cap every
/// notification the user ignores could keep a thread (#190).
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) const MAX_CLICK_WAITERS: usize = 1;

#[cfg(any(windows, target_os = "macos"))]
pub(crate) static CLICK_WAITERS: AtomicUsize = AtomicUsize::new(0);

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) fn may_wait_for_click(waiting: usize) -> bool {
    waiting < MAX_CLICK_WAITERS
}

/// One place among the click waiters, given back on drop: also when the
/// notification fails, its thread cannot start or it panics.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) struct ClickSlot<'a>(&'a AtomicUsize);

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
impl<'a> ClickSlot<'a> {
    /// `None` when the places are taken: the notification goes out without
    /// waiting for a click. Losing a race counts as taken.
    pub(crate) fn acquire(waiters: &'a AtomicUsize) -> Option<Self> {
        let waiting = waiters.load(Ordering::SeqCst);
        let acquired = may_wait_for_click(waiting)
            && waiters
                .compare_exchange(waiting, waiting + 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok();
        acquired.then(|| ClickSlot(waiters))
    }
}

impl Drop for ClickSlot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether a `notify-rust` response is a click on the notification body.
/// Shared by the Windows and macOS click waiters: only the default action
/// ("tap") opens the target; a named action, a reply, or a close does not.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn notification_response_opens_target(
    response: &notify_rust::NotificationResponse,
) -> bool {
    response.is_default_action()
}

/// Windows: shows the notification and opens its target on a click.
/// The plugin would start such a thread for every notification and offers no
/// way to stop, hence the direct use of its backend.
#[cfg(windows)]
pub(crate) fn show_waiting_for_click(
    app: &tauri::AppHandle,
    title: &str,
    body: &str,
    target: NotificationTarget,
    slot: ClickSlot<'static>,
) -> std::io::Result<()> {
    let mut notification = notify_rust::Notification::new();
    notification.summary(title).body(body);
    // Same rule as the plugin: a build tree has no registered app id.
    let exe = std::env::current_exe()?;
    let in_build_tree = exe
        .parent()
        .is_some_and(|dir| dir.ends_with("target/debug") || dir.ends_with("target/release"));
    if !in_build_tree {
        notification.app_id(&app.config().identifier);
    }
    let app = app.clone();
    let title = title.to_string();
    std::thread::Builder::new()
        .name("notification-click".into())
        .spawn(move || {
            let _slot = slot;
            let handle = match notification.show() {
                Ok(handle) => handle,
                Err(e) => return report_notification_failure(&app, &title, &e.to_string()),
            };
            let waited =
                handle.wait_for_response(|response: &notify_rust::NotificationResponse| {
                    if notification_response_opens_target(response) {
                        open_notification_target(&app, Some(&target));
                    }
                });
            if let Err(e) = waited {
                tracing::debug!(error = %e, "notification closed without a response");
            }
        })
        .map(|_| ())
}

/// macOS: shows the notification and opens its target on a click.
/// Mirrors the plugin's own macOS backend (`show_tracked`/`wait` in
/// tauri-plugin-notification 2.8.1), but bounded by the same single
/// click waiter Windows uses: without the cap, every notification the
/// user ignores would keep its thread blocked in `wait_for_response`.
#[cfg(target_os = "macos")]
pub(crate) fn show_waiting_for_click_macos(
    app: &tauri::AppHandle,
    title: &str,
    body: &str,
    target: NotificationTarget,
    slot: ClickSlot<'static>,
) -> std::io::Result<()> {
    let mut notification = notify_rust::Notification::new();
    notification.summary(title).body(body).auto_icon();
    // Same identity the plugin's macOS backend uses: the Terminal app in
    // dev (no bundle id registered), the configured identifier otherwise.
    let _ = notify_rust::set_application(if tauri::is_dev() {
        "com.apple.Terminal"
    } else {
        &app.config().identifier
    });
    let app = app.clone();
    let title = title.to_string();
    std::thread::Builder::new()
        .name("notification-click".into())
        .spawn(move || {
            let _slot = slot;
            let handle = match notification.show() {
                Ok(handle) => handle,
                Err(e) => return report_notification_failure(&app, &title, &e.to_string()),
            };
            let waited =
                handle.wait_for_response(|response: &notify_rust::NotificationResponse| {
                    if notification_response_opens_target(response) {
                        open_notification_target(&app, Some(&target));
                    }
                });
            if let Err(e) = waited {
                tracing::debug!(error = %e, "notification closed without a response");
            }
        })
        .map(|_| ())
}

/// What the plugin reports about a clicked notification (Linux).
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub(crate) fn clicked_target(
    performed: &tauri_plugin_notification::ActionPerformed,
) -> Option<NotificationTarget> {
    NotificationTarget::from_extra(performed.notification()?.extra())
}

/// A click on a notification: bring the window forward and tell the interface
/// what to open.
pub(crate) fn open_notification_target(
    app: &tauri::AppHandle,
    target: Option<&NotificationTarget>,
) {
    show_main_window(app);
    if let Some(target) = target {
        if let Err(e) = app.emit("notification-opened", target) {
            tracing::debug!(error = %e, "emit notification-opened failed");
        }
    }
}

pub(crate) fn report_notification_failure(app: &tauri::AppHandle, title: &str, error: &str) {
    tracing::warn!(error, "OS notification could not be shown");
    if let Err(e) = app.emit(
        "os-notification-failed",
        serde_json::json!({ "title": title, "error": error }),
    ) {
        tracing::debug!(error = %e, "emit os-notification-failed failed");
    }
}

/// Show an OS notification; callers check the notification level first.
///
/// The desktop plugin delivers it on a background thread and drops the result,
/// so an error from it only means it could not be prepared. A permission denied
/// in the system settings is not reported: the preferences screen tells the
/// user where to look (#190).
///
/// A click opens `target` on Linux, Windows and macOS. On macOS and
/// Windows the click waiter is bounded to one thread (see
/// `show_waiting_for_click_macos`): while that first notification has
/// no response or close yet, later ones go out without a listener.
/// An ignored banner therefore keeps the single waiter until the
/// system closes it; that is the accepted tradeoff for #190.
pub(crate) fn show_os_notification(
    app: &tauri::AppHandle,
    title: &str,
    body: &str,
    target: &NotificationTarget,
) {
    #[cfg(windows)]
    if let Some(slot) = ClickSlot::acquire(&CLICK_WAITERS) {
        match show_waiting_for_click(app, title, body, target.clone(), slot) {
            Ok(()) => return,
            Err(e) => tracing::debug!(error = %e, "notification sent without a click listener"),
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(slot) = ClickSlot::acquire(&CLICK_WAITERS) {
        match show_waiting_for_click_macos(app, title, body, target.clone(), slot) {
            Ok(()) => return,
            Err(e) => tracing::debug!(error = %e, "notification sent without a click listener"),
        }
    }
    let notification = app.notification().builder().title(title).body(body);
    if let Err(e) = notification.extra(EXTRA_KEY, target).show() {
        report_notification_failure(app, title, &e.to_string());
    }
}

pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if let Err(e) = window.show() {
            tracing::debug!(error = %e, "window show failed");
        }
        if let Err(e) = window.unminimize() {
            tracing::debug!(error = %e, "window unminimize failed");
        }
        if let Err(e) = window.set_focus() {
            tracing::debug!(error = %e, "window set_focus failed");
        }
        if let Err(e) = app.emit("window-visibility", true) {
            tracing::debug!(error = %e, "emit window-visibility failed");
        }
    }
}

pub(crate) fn hide_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if let Err(e) = window.hide() {
            tracing::debug!(error = %e, "window hide failed");
        }
        if let Err(e) = app.emit("window-visibility", false) {
            tracing::debug!(error = %e, "emit window-visibility failed");
        }
    }
}

pub(crate) fn toggle_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if window.is_visible().unwrap_or(false) {
            hide_main_window(app);
        } else {
            show_main_window(app);
        }
    }
}

pub(crate) fn configure_app_shell(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let locale = read_ui_locale(app.handle());
    // --- macOS Application Menu Bar ---
    let about_metadata = AboutMetadata {
        name: Some("OmniMon".into()),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        authors: Some(vec!["Jorge Salgado Miranda".into()]),
        copyright: Some("© 2024-2026 Jorge Salgado Miranda".into()),
        website: Some("https://github.com/CAPDESIS/omnimon".into()),
        website_label: Some(tr(locale, "about.more_info").into()),
        comments: Some(tr(locale, "about.comments").into()),
        ..Default::default()
    };
    let about_item =
        PredefinedMenuItem::about(app, Some(tr(locale, "about.title")), Some(about_metadata))?;
    let hide = PredefinedMenuItem::hide(app, None)?;
    let hide_others = PredefinedMenuItem::hide_others(app, None)?;
    let show_all = PredefinedMenuItem::show_all(app, None)?;
    let quit_item = PredefinedMenuItem::quit(app, None)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let sep3 = PredefinedMenuItem::separator(app)?;

    let app_submenu = Submenu::with_items(
        app,
        "OmniMon",
        true,
        &[
            &about_item,
            &sep1,
            &hide,
            &hide_others,
            &show_all,
            &sep2,
            &sep3,
            &quit_item,
        ],
    )?;
    let app_menu = Menu::with_items(app, &[&app_submenu])?;
    app.set_menu(app_menu)?;

    // Start the background watcher thread for system-level metrics
    macmon_core::watcher::start_watcher();
    automations::start_engine(app.handle().clone());
    let _ = plugins::start_engine(app.handle().clone());
    zombie_killer::start_engine(app.handle().clone());

    // Emit dynamic security alerts to frontend in real time.
    // Guard: only spawn the alert thread once, even if setup() is called multiple times.
    static ALERT_THREAD_STARTED: AtomicBool = AtomicBool::new(false);
    if ALERT_THREAD_STARTED.swap(true, Ordering::SeqCst) {
        // Already running — skip duplicate spawn.
    } else {
        let app_for_alerts = app.handle().clone();
        std::thread::spawn(move || {
            let mut dedupe = HashMap::<String, Instant>::new();
            loop {
                if macmon_core::shutdown::sleep_interruptible(std::time::Duration::from_millis(900))
                {
                    break;
                }
                let (dynamic_rule_alerts, network_alerts) =
                    macmon_core::watcher::get_cached_alerts();
                if dynamic_rule_alerts.is_empty() && network_alerts.is_empty() {
                    continue;
                }
                let now = Instant::now();
                dedupe.retain(|_, seen| now.duration_since(*seen).as_secs() < 20);

                for alert in dynamic_rule_alerts {
                    let key = format!(
                        "{}:{}:{}:{}",
                        alert.rule_id, alert.pid, alert.dst_ip, alert.dst_port
                    );
                    if let Err(e) = emit_with_dedupe(&mut dedupe, key, now, || {
                        app_for_alerts.emit("security-alert", alert)
                    }) {
                        tracing::debug!(error = %e, "emit security-alert failed");
                    }
                }

                for alert in network_alerts {
                    let key = alert.id.clone();
                    if let Err(e) = emit_with_dedupe(&mut dedupe, key, now, || {
                        app_for_alerts.emit("network-alert", alert)
                    }) {
                        tracing::debug!(error = %e, "emit network-alert failed");
                    }
                }
            }
        });

        let app_for_metrics = app.handle().clone();
        std::thread::spawn(move || loop {
            // Same cadence as the watcher that produces the data (#240).
            if macmon_core::shutdown::sleep_interruptible(
                macmon_core::watcher::configured_tick_duration(),
            ) {
                break;
            }
            let metrics = metrics_for_event(
                &macmon_core::telemetry::telemetry_snapshot(Some(100)),
                &macmon_core::settings::get_settings_path(),
            );
            if let Err(e) = app_for_metrics.emit("metrics-update", metrics) {
                tracing::debug!(error = %e, "emit metrics-update failed");
            }
        });

        // Emit network-update events when new snapshots are available
        let app_for_network = app.handle().clone();
        std::thread::spawn(move || loop {
            if macmon_core::shutdown::sleep_interruptible(std::time::Duration::from_millis(5000)) {
                break;
            }
            if let Some(snapshot) = macmon_core::watcher::get_network_snapshot() {
                if let Err(e) = app_for_network.emit("network-update", &snapshot) {
                    tracing::debug!(error = %e, "emit network-update failed");
                }
            }
        });
    } // end ALERT_THREAD_STARTED guard

    // --- System Tray Menu ---
    let show = MenuItem::with_id(
        app,
        "show",
        tr(locale, "tray.dashboard"),
        true,
        None::<&str>,
    )?;
    let settings = MenuItem::with_id(
        app,
        "settings",
        tr(locale, "tray.settings"),
        true,
        None::<&str>,
    )?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", tr(locale, "tray.quit"), true, None::<&str>)?;

    let menu = Menu::with_items(app, &[&show, &settings, &sep, &quit])?;

    // The icon is set here (not via `app.trayIcon` in tauri.conf.json):
    // Tauri auto-creates a tray from that config, which produced a
    // second, menu-less icon next to this one. Use the same 512px
    // icon the config used; `default_window_icon()` resolves to the
    // first PNG in bundle.icon (32x32), which is blurry on Retina.
    let tray_icon = TrayIconBuilder::new()
        .icon(tauri::include_image!("./icons/icon.png"))
        .menu(&menu)
        .tooltip(tr(locale, "tray.tooltip_idle"))
        .on_menu_event(|app, event| match event.id.as_ref() {
            "quit" => app.exit(0),
            "show" => {
                show_main_window(app);
                if let Err(e) = app.emit("navigate-dashboard", ()) {
                    tracing::debug!(error = %e, "emit navigate-dashboard failed");
                }
            }
            "settings" => {
                show_main_window(app);
                if let Err(e) = app.emit("open-settings", ()) {
                    tracing::debug!(error = %e, "emit open-settings failed");
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } if try_acquire_tray_debounce(
                &LAST_TRAY_ACTION_MS,
                tray_monotonic_ms(),
                TRAY_DEBOUNCE_MS,
            ) =>
            {
                toggle_main_window(tray.app_handle());
            }
            TrayIconEvent::DoubleClick { .. }
                if try_acquire_tray_debounce(
                    &LAST_TRAY_ACTION_MS,
                    tray_monotonic_ms(),
                    TRAY_DEBOUNCE_MS,
                ) =>
            {
                show_main_window(tray.app_handle());
            }
            _ => {}
        })
        .build(app)?;

    // Update tray tooltip every 5 seconds with CPU/RAM stats
    let tray_for_tooltip = tray_icon.clone();
    let app_for_tooltip = app.handle().clone();
    std::thread::spawn(move || loop {
        if macmon_core::shutdown::sleep_interruptible(std::time::Duration::from_secs(5)) {
            break;
        }
        let summary = macmon_core::watcher::get_system_health_summary();
        let cpu_pct = (summary.cpu_usage_percent as f64 * 10.0).round() / 10.0;
        let ram_total_gb =
            (summary.total_memory_bytes as f64 / 1_073_741_824.0 * 10.0).round() / 10.0;
        let ram_used_pct = if summary.total_memory_bytes > 0 {
            ((summary.used_memory_bytes as f64 / summary.total_memory_bytes as f64) * 100.0)
                .min(100.0) as u32
        } else {
            0
        };
        let tooltip = tray_tooltip(
            read_ui_locale(&app_for_tooltip),
            cpu_pct,
            ram_total_gb * (ram_used_pct as f64 / 100.0),
            ram_used_pct,
        );
        let _ = tray_for_tooltip.set_tooltip(Some(tooltip));
    });

    // --- Window close behavior: Windows exits, macOS hides to tray ---
    if let Some(window) = app.get_webview_window("main") {
        let app_handle = app.handle().clone();
        window.on_window_event(move |event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                #[cfg(target_os = "macos")]
                {
                    // macOS: Hide to tray for better UX
                    api.prevent_close();
                    hide_main_window(&app_handle);
                    if first_time(&TRAY_NOTICE_SHOWN) {
                        if let Err(e) = app_handle.emit("hidden-to-tray", ()) {
                            tracing::debug!(error = %e, "emit hidden-to-tray failed");
                        }
                    }
                }

                #[cfg(not(target_os = "macos"))]
                let _ = &api; // suppress unused warning on non-macOS

                #[cfg(target_os = "windows")]
                {
                    // Windows: Actually exit the application
                    // This stops all background threads and processes
                    app_handle.exit(0);
                }

                #[cfg(target_os = "linux")]
                {
                    // Linux: Exit like Windows
                    app_handle.exit(0);
                }
            }
        });
    }

    // --- Global Hotkey: Ctrl+Alt+O (Win/Linux) / Cmd+Option+O (macOS) ---
    {
        use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
        let app_handle = app.handle().clone();
        let shortcut = "CommandOrControl+Alt+O".parse::<Shortcut>();

        match shortcut {
            Ok(s) => {
                let register_result =
                    app.global_shortcut()
                        .on_shortcut(s, move |_app, _shortcut, event| {
                            if should_toggle_on_shortcut_state(event.state()) {
                                toggle_main_window(&app_handle);
                            }
                        });

                if let Err(e) = register_result {
                    tracing::error!("Failed to register global hotkey: {}", e);
                } else {
                    #[cfg(target_os = "macos")]
                    tracing::info!("Global hotkey Cmd+Option+O registered successfully");
                    #[cfg(not(target_os = "macos"))]
                    tracing::info!("Global hotkey Ctrl+Alt+O registered successfully");
                }
            }
            Err(e) => {
                tracing::error!("Failed to parse global hotkey shortcut: {}", e);
            }
        }
    }

    Ok(())
}

/// Emit an alert only if `key` is not currently deduplicated.
///
/// The key is recorded in `dedupe` only after `emit` succeeds so a transient
/// IPC emit failure does not silently suppress the alert for the dedupe window.
fn emit_with_dedupe<E, F>(
    dedupe: &mut HashMap<String, Instant>,
    key: String,
    now: Instant,
    emit: F,
) -> Result<bool, E>
where
    F: FnOnce() -> Result<(), E>,
{
    if dedupe.contains_key(&key) {
        return Ok(false);
    }
    emit()?;
    dedupe.insert(key, now);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn failed_emit_does_not_dedupe_and_retries_next_tick() {
        let mut dedupe = HashMap::new();
        let now = Instant::now();
        let key = "rule-1:42:1.2.3.4:443".to_string();

        let err = emit_with_dedupe(&mut dedupe, key.clone(), now, || Err("ipc unavailable"));
        assert_eq!(err, Err("ipc unavailable"));
        assert!(
            !dedupe.contains_key(&key),
            "failed emit must not record alert key in dedupe"
        );

        let mut attempts = 0;
        let retried = emit_with_dedupe(&mut dedupe, key.clone(), now, || {
            attempts += 1;
            Ok::<(), &str>(())
        });
        assert_eq!(retried, Ok(true));
        assert_eq!(attempts, 1);
        assert!(dedupe.contains_key(&key));
    }

    #[test]
    fn successful_emit_suppresses_duplicate_within_window() {
        let mut dedupe = HashMap::new();
        let now = Instant::now();
        let key = "net-alert-1".to_string();
        let mut attempts = 0;

        let first = emit_with_dedupe(&mut dedupe, key.clone(), now, || {
            attempts += 1;
            Ok::<(), &str>(())
        });
        assert_eq!(first, Ok(true));
        assert_eq!(attempts, 1);

        let second = emit_with_dedupe(&mut dedupe, key, now, || {
            attempts += 1;
            Ok::<(), &str>(())
        });
        assert_eq!(second, Ok(false));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn expired_dedupe_entry_allows_reemit_after_retain() {
        let mut dedupe = HashMap::new();
        let old = Instant::now() - Duration::from_secs(21);
        let key = "net-alert-expired".to_string();

        assert_eq!(
            emit_with_dedupe(&mut dedupe, key.clone(), old, || Ok::<(), &str>(())),
            Ok(true)
        );
        let now = Instant::now();
        dedupe.retain(|_, seen| now.duration_since(*seen).as_secs() < 20);
        assert!(!dedupe.contains_key(&key));

        let mut attempts = 0;
        let reemitted = emit_with_dedupe(&mut dedupe, key, now, || {
            attempts += 1;
            Ok::<(), &str>(())
        });
        assert_eq!(reemitted, Ok(true));
        assert_eq!(attempts, 1);
    }
}
