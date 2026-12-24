//! AI, API-key, settings, config, auth, and cloud CLI command handlers.

use super::args::{
    AiProvider, AuthCommands, CloudCommands, ConfigCommands, SettingsCommands, EXIT_CRYPTO,
    EXIT_IO, EXIT_NOT_FOUND, EXIT_USAGE,
};
use super::build_runtime;
use core::ai as core_ai;
use core::cloud;
use core::crypto;
use core::killer;
use core::metrics;
use core::settings::{self, ProfilePreset};

pub(super) fn save_key_with<F>(set_fn: F, encoded: &str) -> Result<(), i32>
where
    F: FnOnce(&str) -> Result<(), String>,
{
    set_fn(encoded).map_err(|e| {
        eprintln!("Error: failed to store encryption key in OS keyring: {}", e);
        EXIT_CRYPTO
    })
}

/// After a successful cloud sync, delete the local report only if the user
/// asked for it (#160): the path is theirs and the upload cannot be downloaded
/// again. A failed delete only warns: the upload already succeeded, so it must
/// not flip the exit code.
pub(super) fn delete_report_after_successful_upload(report_path: &str, delete_report: bool) {
    if !delete_report {
        return;
    }
    match std::fs::remove_file(report_path) {
        Ok(()) => println!("Local report {} deleted.", report_path),
        Err(e) => eprintln!(
            "Warning: uploaded, but could not delete local report {}: {}",
            report_path, e
        ),
    }
}

pub(super) fn classify_auth_or_io_error<E: std::fmt::Display>(err: &E) -> i32 {
    let lower = err.to_string().to_ascii_lowercase();
    // keyring-core (v4) reworded its error Display strings vs keyring 3
    // ("No matching credential found" / "Platform failure" / "platform
    // storage"); keep both phrasings so a missing or inaccessible key
    // still classifies as EXIT_CRYPTO, never as an IO error (#510).
    if lower.contains("key")
        || lower.contains("keyring")
        || lower.contains("auth")
        || lower.contains("401")
        || lower.contains("secure storage")
        || lower.contains("no matching entry")
        || lower.contains("no matching credential")
        || lower.contains("platform failure")
        || lower.contains("platform storage")
    {
        EXIT_CRYPTO
    } else {
        EXIT_IO
    }
}

pub(super) fn format_preset(preset: &ProfilePreset, active: bool) -> String {
    let marker = if active { "*" } else { "-" };
    format!(
        "  {} {} ({}) -> idle {:.1}, poll {}ms, automation {}s, ai {}",
        marker,
        preset.id,
        preset.label,
        preset.idle_threshold,
        preset.poll_interval_ms,
        preset.automation_interval_secs,
        preset.ai_profile
    )
}

pub(super) fn print_preset(preset: &ProfilePreset, active: bool) {
    println!("{}", format_preset(preset, active));
}

pub(super) fn handle_optimize(ai: &AiProvider, target: &Option<String>) -> Result<(), i32> {
    let target_name = target.as_deref().unwrap_or("all");
    println!(
        "Starting Smart Optimize using {} on target '{}'...",
        ai.display_name(),
        target_name
    );

    let core_provider = ai.to_core_provider();
    let model = ai.default_model();

    let top_procs = metrics::top_processes_by_memory(30);
    // Executable paths of everything offered to the AI, keyed by
    // pid, so returned suggestions keep the path-aware filter
    // instead of falling back to name-only matching (#313).
    let sent_exe_paths: std::collections::HashMap<u32, Option<String>> = top_procs
        .iter()
        .map(|p| (p.pid, p.exe_path.clone()))
        .collect();
    let privacy_mode = settings::read_settings().ai_privacy_mode.unwrap_or(false);
    let mut procs_to_send: Vec<serde_json::Value> = Vec::new();
    for p in &top_procs {
        if !killer::is_system_process(&p.name, p.exe_path.as_deref()) {
            procs_to_send.push(serde_json::json!({
                "pid": p.pid,
                "name": core_ai::redact_process_name(&p.name, privacy_mode),
                "memory_mb": p.memory_bytes / 1_048_576
            }));
        }
    }
    let procs_json = serde_json::to_string(&procs_to_send).unwrap_or_else(|_| "[]".to_string());

    let profile = target_name;

    let rt = build_runtime();

    match rt.block_on(core_ai::analyze_with_ai(
        core_provider,
        model,
        &procs_json,
        profile,
    )) {
        Ok(mut suggestions) => {
            suggestions.retain(|s| match sent_exe_paths.get(&s.pid) {
                Some(exe) => !killer::is_system_process(&s.name, exe.as_deref()),
                None => !killer::is_immutable_blocked_process_name(&s.name),
            });
            if suggestions.is_empty() {
                println!("No optimization suggestions — your system looks healthy.");
            } else {
                println!();
                println!(
                    "AI Suggestions ({} provider, {} model):",
                    ai.display_name(),
                    model
                );
                println!("  {:>6}  {:<25}  REASON", "PID", "NAME");
                println!("  {}", "-".repeat(70));
                for s in &suggestions {
                    println!("  {:>6}  {:<25}  {}", s.pid, s.name, s.reason);
                }
            }
        }
        Err(e) => {
            eprintln!("AI optimization failed: {}", e);
            return Err(classify_auth_or_io_error(&e));
        }
    }
    Ok(())
}

pub(super) fn handle_chat(ai: &AiProvider, prompt: &str) -> Result<(), i32> {
    println!("Sending context analysis to {}...", ai.display_name());
    let core_provider = ai.to_core_provider();
    let model = ai.default_model();

    let rt = build_runtime();

    let privacy_mode = settings::read_settings().ai_privacy_mode.unwrap_or(false);
    let prompt_clone = core_ai::redact_context_json(prompt, privacy_mode);
    match rt.block_on(core_ai::analyze_context(
        core_provider,
        model,
        &prompt_clone,
    )) {
        Ok(response) => {
            println!("\nAI Response:\n{}", response);
        }
        Err(e) => {
            eprintln!("Chat failed: {}", e);
            return Err(classify_auth_or_io_error(&e));
        }
    }
    Ok(())
}

pub(super) fn handle_apikey(ai: &AiProvider, key: &str) -> Result<(), i32> {
    println!("Validating and saving API Key for {}...", ai.display_name());
    let core_provider = ai.to_core_provider();
    let model = ai.default_model();

    let rt = build_runtime();

    match rt.block_on(core_ai::save_api_key_with_ping(core_provider, model, key)) {
        Ok(()) => println!("API Key successfully validated and saved to native keyring."),
        Err(e) => {
            eprintln!("Failed to validate or save API key: {}", e);
            return Err(classify_auth_or_io_error(&e));
        }
    }
    Ok(())
}

pub(super) fn handle_settings(command: &SettingsCommands) -> Result<(), i32> {
    match command {
        SettingsCommands::Get => {
            let s = settings::read_settings();
            println!("Current Settings:");
            println!("  theme:          {}", s.theme.as_deref().unwrap_or("auto"));
            println!("  font-size:      {}", s.font_size.unwrap_or(12));
            println!(
                "  locale:         {}",
                s.locale.as_deref().unwrap_or("auto")
            );
            println!("  idle-threshold: {}", s.idle_threshold.unwrap_or(1.0));
            println!(
                "  ai-profile:     {}",
                s.ai_profile.as_deref().unwrap_or("general")
            );
            println!(
                "  poll-interval-ms: {}",
                s.poll_interval_ms
                    .unwrap_or(settings::DEFAULT_POLL_INTERVAL_MS)
            );
            println!(
                "  automation-interval-secs: {}",
                s.automation_interval_secs
                    .unwrap_or(settings::DEFAULT_AUTOMATION_INTERVAL_SECS)
            );
            println!(
                "  active-profile-preset: {}",
                s.active_profile_preset.as_deref().unwrap_or("general")
            );
        }
        SettingsCommands::Set { key, value } => {
            let mut s = settings::read_settings();
            let applied = match key.as_str() {
                "theme" => {
                    if !matches!(
                        value.as_str(),
                        "auto" | "light" | "dark" | "cyberpunk" | "custom"
                    ) {
                        eprintln!("Error: theme must be one of auto|light|dark|cyberpunk|custom");
                        return Err(EXIT_USAGE);
                    }
                    s.theme = Some(value.clone());
                    value.clone()
                }
                "font-size" => {
                    if let Ok(fs) = value.parse::<u32>() {
                        if !(8..=48).contains(&fs) {
                            eprintln!("Error: font-size must be between 8 and 48");
                            return Err(EXIT_USAGE);
                        }
                        s.font_size = Some(fs);
                        fs.to_string()
                    } else {
                        eprintln!("Error: font-size must be an integer");
                        return Err(EXIT_USAGE);
                    }
                }
                "locale" => {
                    if !matches!(value.as_str(), "auto" | "en" | "es") {
                        eprintln!("Error: locale must be one of auto|en|es");
                        return Err(EXIT_USAGE);
                    }
                    s.locale = Some(value.clone());
                    value.clone()
                }
                "idle-threshold" => {
                    if let Ok(thresh) = value.parse::<f64>() {
                        if !thresh.is_finite()
                            || !(settings::MIN_IDLE_THRESHOLD..=settings::MAX_IDLE_THRESHOLD)
                                .contains(&thresh)
                        {
                            eprintln!(
                                "Error: idle-threshold must be finite and between {} and {}",
                                settings::MIN_IDLE_THRESHOLD,
                                settings::MAX_IDLE_THRESHOLD
                            );
                            return Err(EXIT_USAGE);
                        }
                        s.idle_threshold = Some(thresh);
                        thresh.to_string()
                    } else {
                        eprintln!("Error: idle-threshold must be a number");
                        return Err(EXIT_USAGE);
                    }
                }
                "ai-profile" => {
                    if matches!(
                        value.as_str(),
                        "general" | "developer" | "gaming" | "battery"
                    ) {
                        s.ai_profile = Some(value.clone());
                        value.clone()
                    } else {
                        eprintln!(
                            "Error: ai-profile must be one of general|developer|gaming|battery"
                        );
                        return Err(EXIT_USAGE);
                    }
                }
                "poll-interval-ms" => {
                    if let Ok(interval) = value.parse::<u64>() {
                        if !(settings::MIN_POLL_INTERVAL_MS..=settings::MAX_POLL_INTERVAL_MS)
                            .contains(&interval)
                        {
                            eprintln!(
                                "Error: poll-interval-ms must be between {} and {}",
                                settings::MIN_POLL_INTERVAL_MS,
                                settings::MAX_POLL_INTERVAL_MS
                            );
                            return Err(EXIT_USAGE);
                        }
                        s.poll_interval_ms = Some(interval);
                        interval.to_string()
                    } else {
                        eprintln!("Error: poll-interval-ms must be a positive integer");
                        return Err(EXIT_USAGE);
                    }
                }
                "automation-interval-secs" => {
                    if let Ok(interval) = value.parse::<u64>() {
                        if !(settings::MIN_AUTOMATION_INTERVAL_SECS
                            ..=settings::MAX_AUTOMATION_INTERVAL_SECS)
                            .contains(&interval)
                        {
                            eprintln!(
                                "Error: automation-interval-secs must be between {} and {}",
                                settings::MIN_AUTOMATION_INTERVAL_SECS,
                                settings::MAX_AUTOMATION_INTERVAL_SECS
                            );
                            return Err(EXIT_USAGE);
                        }
                        s.automation_interval_secs = Some(interval);
                        interval.to_string()
                    } else {
                        eprintln!("Error: automation-interval-secs must be a positive integer");
                        return Err(EXIT_USAGE);
                    }
                }
                "active-profile-preset" => {
                    if !s.profile_presets.iter().any(|p| p.id == *value) {
                        eprintln!(
                                "Error: active-profile-preset '{}' does not match any configured preset",
                                value
                            );
                        return Err(EXIT_USAGE);
                    }
                    s.active_profile_preset = Some(value.clone());
                    value.clone()
                }
                _ => {
                    eprintln!("Error: unknown setting '{}'", key);
                    return Err(EXIT_USAGE);
                }
            };
            settings::sanitize_settings(&mut s);
            match settings::write_settings(&s) {
                Ok(_) => println!("Setting '{}' updated to '{}'", key, applied),
                Err(e) => {
                    eprintln!("Failed to save settings: {}", e);
                    return Err(EXIT_IO);
                }
            }
        }
        SettingsCommands::Presets => {
            let s = settings::read_settings();
            println!("Shared profile presets:");
            for preset in &s.profile_presets {
                print_preset(
                    preset,
                    s.active_profile_preset.as_deref() == Some(preset.id.as_str()),
                );
            }
        }
        SettingsCommands::Use { id } => {
            let mut s = settings::read_settings();
            let Some(preset) = s
                .profile_presets
                .iter()
                .find(|preset| preset.id == *id)
                .cloned()
            else {
                eprintln!("Error: preset '{}' not found", id);
                return Err(EXIT_NOT_FOUND);
            };
            s.active_profile_preset = Some(preset.id.clone());
            s.ai_profile = Some(preset.ai_profile.clone());
            s.idle_threshold = Some(preset.idle_threshold);
            s.poll_interval_ms = Some(preset.poll_interval_ms);
            s.automation_interval_secs = Some(preset.automation_interval_secs);
            match settings::write_settings(&s) {
                Ok(_) => {
                    println!("Applied preset '{}':", preset.id);
                    print_preset(&preset, true);
                }
                Err(e) => {
                    eprintln!("Failed to save settings: {}", e);
                    return Err(EXIT_IO);
                }
            }
        }
    }
    Ok(())
}

pub(super) fn handle_config(command: &ConfigCommands) -> Result<(), i32> {
    match command {
        ConfigCommands::RotateKey => {
            println!("Rotating scan encryption key...");
            let entry = match core::credential_store::keyring_entry(
                "omnimon_security",
                "scan_encryption_key",
            ) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("Error: cannot access OS keyring: {}", e);
                    return Err(EXIT_CRYPTO);
                }
            };

            // Key material stays in Zeroizing buffers (#356): the
            // decoded bytes and the old key are wiped on drop.
            let old_key = match entry.get_password() {
                Ok(stored) => {
                    use base64::Engine;
                    let decoded = zeroize::Zeroizing::new(
                        base64::engine::general_purpose::STANDARD
                            .decode(&stored)
                            .unwrap_or_default(),
                    );
                    if decoded.len() == 32 {
                        let mut k = [0u8; 32];
                        k.copy_from_slice(&decoded);
                        zeroize::Zeroizing::new(k)
                    } else {
                        eprintln!("Error: existing key in keyring is corrupted. Generating fresh key instead.");
                        let new_key = crypto::generate_encryption_key();
                        use base64::Engine as _;
                        let encoded =
                            base64::engine::general_purpose::STANDARD.encode(new_key.as_bytes());
                        save_key_with(
                            |val| entry.set_password(val).map_err(|e| e.to_string()),
                            &encoded,
                        )?;
                        println!("New encryption key generated and stored in OS keyring.");
                        return Ok(());
                    }
                }
                Err(_) => {
                    println!("No existing key found. Generating initial encryption key...");
                    let new_key = crypto::generate_encryption_key();
                    use base64::Engine;
                    let encoded =
                        base64::engine::general_purpose::STANDARD.encode(new_key.as_bytes());
                    save_key_with(
                        |val| entry.set_password(val).map_err(|e| e.to_string()),
                        &encoded,
                    )?;
                    println!("Encryption key generated and stored in OS keyring.");
                    return Ok(());
                }
            };

            // Generate new key and store it
            let new_key = crypto::generate_encryption_key();
            use base64::Engine;
            let encoded = base64::engine::general_purpose::STANDARD.encode(new_key.as_bytes());
            match entry.set_password(&encoded) {
                Ok(_) => {
                    // Re-encrypt existing report if present
                    let report_path = std::env::temp_dir().join("omnimon_scan_report.enc");
                    if report_path.exists() {
                        if let Ok(content) = std::fs::read_to_string(&report_path) {
                            if let Ok(payload) =
                                serde_json::from_str::<crypto::EncryptedPayload>(&content)
                            {
                                match crypto::decrypt_bytes(&old_key, &payload) {
                                    Ok(plaintext) => {
                                        let plaintext = zeroize::Zeroizing::new(plaintext);
                                        if let Ok(re_enc) =
                                            crypto::encrypt_bytes(new_key.as_bytes(), &plaintext)
                                        {
                                            if let Ok(json) = serde_json::to_string_pretty(&re_enc)
                                            {
                                                if let Err(e) = core::secure_fs::write_atomic(
                                                    &report_path,
                                                    json.as_bytes(),
                                                ) {
                                                    eprintln!(
                                                            "Error: failed to write re-encrypted report: {}",
                                                            e
                                                        );
                                                    return Err(EXIT_IO);
                                                }
                                                println!(
                                                    "Existing report re-encrypted with new key."
                                                );
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        eprintln!(
                                            "Warning: could not re-encrypt existing report: {}",
                                            e
                                        );
                                    }
                                }
                            }
                        }
                    }
                    println!("Encryption key rotated successfully.");
                }
                Err(e) => {
                    eprintln!("Error: failed to save new key to keyring: {}", e);
                    return Err(EXIT_CRYPTO);
                }
            }
        }
    }
    Ok(())
}

pub(super) fn handle_auth(command: &AuthCommands) -> Result<(), i32> {
    match command {
        AuthCommands::Login { key } => {
            println!("Validating and saving CrabNebula API Key...");
            match cloud::save_cloud_key(key) {
                Ok(_) => println!("CrabNebula API Key securely saved to the OS keyring."),
                Err(e) => {
                    eprintln!("Failed to save CrabNebula API Key: {}", e);
                    return Err(EXIT_CRYPTO);
                }
            }
        }
    }
    Ok(())
}

pub(super) fn handle_cloud(command: &CloudCommands) -> Result<(), i32> {
    match command {
        CloudCommands::Sync {
            report_path,
            delete_report,
        } => {
            println!(
                "Syncing security report {} to CrabNebula Cloud...",
                report_path
            );
            let raw = match std::fs::read_to_string(report_path) {
                Ok(content) => content,
                Err(e) => {
                    eprintln!("Error: failed to read report {}: {}", report_path, e);
                    return Err(EXIT_IO);
                }
            };
            let report_json = match serde_json::from_str::<serde_json::Value>(&raw) {
                Ok(val) => val,
                Err(_) => serde_json::Value::String(raw),
            };
            let payload = serde_json::json!({
                "kind": "security_report",
                "schema_version": 1,
                "report": report_json,
            });
            let rt = build_runtime();
            match rt.block_on(cloud::sync_stored_payload_to_cloud(&payload)) {
                Ok(result) => {
                    println!(
                        "Report uploaded to CrabNebula Cloud ({} bytes, sha256: {}).",
                        result.uploaded_bytes, result.sha256
                    );
                    delete_report_after_successful_upload(report_path, *delete_report);
                }
                Err(e) => {
                    eprintln!("Error: failed to sync report to CrabNebula Cloud: {}", e);
                    return Err(classify_auth_or_io_error(&e));
                }
            }
        }
    }
    Ok(())
}
