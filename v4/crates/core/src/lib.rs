//! OmniMon Core Library. This crate contains all the high-performance native logic, including system telemetry, network capture, and AI processing, completely decoupled from the UI.

pub mod ai;
pub mod app_icons;
pub mod audit;
pub mod audit_trail;
pub mod backup;
pub mod browser;
pub mod cloud;
pub mod credential_store;
pub mod crypto;
pub mod killer;
pub mod logging;
pub mod metrics;
pub mod network;
pub mod network_alerts;
pub mod network_analysis;
pub mod notification_target;
mod os_native;
pub mod process_identity;
pub mod rate_limit;
pub mod rules_engine;
pub mod secure_fs;
pub mod security;
pub mod settings;
pub mod shutdown;
pub mod telemetry;
pub mod watcher;
#[cfg(target_os = "windows")]
pub mod windows_tabs;
pub mod zombie_killer;
