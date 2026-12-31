#[cfg(debug_assertions)]
mod demo;
#[cfg(any(debug_assertions, test))]
mod demo_mode;

pub mod automations;
mod browser_tabs;
mod commands_ai;
mod commands_system;
pub mod plugins;
mod preferences;
mod tray;
pub mod zombie_killer;

pub use commands_system::{KillProcessesResult, KillTarget, Metrics, ProcessEntry, SystemStats};
pub(crate) use preferences::{
    os_notification_allowed, read_notification_level, read_ui_locale, UiLocale,
};
pub(crate) use tray::show_os_notification;

use tauri_plugin_autostart::MacosLauncher;
#[cfg(all(unix, not(target_os = "macos")))]
use tauri_plugin_notification::NotificationExt;

/// Drops `OMNIMON_DATA_DIR` before preferences or telemetry read it (#347).
///
/// The desktop app stores preferences via Tauri and does not expose
/// `OMNIMON_DATA_DIR`; keeping a process-level override would split state
/// between core and the UI shell.
///
/// `main` calls it before opening the log file, so it reports whether there was
/// an override instead of logging it.
pub fn drop_data_dir_override() -> bool {
    let key = macmon_core::settings::DATA_DIR_ENV;
    let present = std::env::var_os(key).is_some();
    if present {
        std::env::remove_var(key);
    }
    present
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    drop_data_dir_override();
    let context = tauri::generate_context!();
    #[cfg(debug_assertions)]
    if demo_mode::enabled(std::env::var_os("OMNIMON_DEMO").as_deref()) {
        return demo::run(context);
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None::<Vec<&str>>,
        ))
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(|app| {
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                let handle = app.handle().clone();
                if let Err(e) = app.notification().on_action(move |performed| {
                    let target = tray::clicked_target(performed);
                    tray::open_notification_target(&handle, target.as_ref())
                }) {
                    tracing::warn!(error = %e, "notification click listener not registered");
                }
            }
            tray::configure_app_shell(app)
        })
        .invoke_handler(tauri::generate_handler![
            commands_system::get_metrics,
            preferences::save_preferences,
            commands_system::get_network_data,
            commands_system::kill_process,
            commands_system::kill_processes,
            commands_ai::save_ai_config,
            commands_ai::check_api_key,
            commands_ai::get_api_key_status,
            commands_ai::apply_ai_rules,
            commands_ai::validate_api_key,
            commands_ai::analyze_processes,
            commands_ai::analyze_context,
            commands_system::set_network_alert_rules,
            commands_ai::ai_chat,
            commands_ai::clear_ai_cache,
            browser_tabs::get_browser_tabs,
            browser_tabs::close_browser_tab,
            browser_tabs::focus_browser_tab,
            browser_tabs::check_cdp_availability,
            commands_system::get_window_visible,
            commands_ai::save_cloud_key,
            commands_ai::has_cloud_key,
            commands_ai::sync_cloud,
            automations::get_automation_rules,
            automations::add_automation_rule,
            automations::remove_automation_rule,
            plugins::list_plugins,
            plugins::install_plugin,
            plugins::set_plugin_enabled,
            plugins::remove_plugin,
            zombie_killer::get_zombie_killer_config,
            zombie_killer::set_zombie_killer_config,
            zombie_killer::list_zombie_candidates,
            zombie_killer::kill_zombie,
            zombie_killer::kill_all_zombies,
            commands_ai::get_ai_daily_usage,
        ])
        .build(context)
        .unwrap_or_else(|e| {
            tracing::error!("[omnimon] fatal: tauri application failed to start: {e}");
            std::process::exit(1);
        })
        .run(|app_handle, event| {
            if tray::run_event_requests_shutdown(&event) {
                macmon_core::shutdown::request_shutdown();
                if !macmon_core::shutdown::wait_for_workers(tray::SHUTDOWN_GRACE) {
                    tracing::warn!("[omnimon] background engines still busy at exit");
                }
            }
            #[cfg(target_os = "macos")]
            {
                if let tauri::RunEvent::Reopen {
                    has_visible_windows,
                    ..
                } = event
                {
                    if tray::should_show_window_on_reopen(has_visible_windows) {
                        tray::show_main_window(app_handle);
                    }
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app_handle, event);
        });
}

#[cfg(test)]
mod tests;
