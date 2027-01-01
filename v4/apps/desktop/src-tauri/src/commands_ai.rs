use crate::automations;
use crate::browser_tabs::{get_browser_tabs, tabs_observed_context_messages};
use crate::preferences::read_cloud_sync_enabled;
use std::collections::HashMap;
use std::str::FromStr;
use tauri::{AppHandle, Emitter};
use tauri_plugin_store::StoreExt;

pub(crate) const MAX_AI_RULES_PAYLOAD_BYTES: usize = 64 * 1024;

/// Legacy store filename — only used for migrating existing plain-text keys.
pub(crate) const LEGACY_STORE_FILENAME: &str = "ai_keys.json";

/// Retrieve an API key from the OS keyring.
///
/// If a legacy Tauri Store key exists, it is migrated to the keyring.
/// Plain-text storage is never used for new keys.
///
/// # Safety contract
///
/// The legacy plain-text value is **erased from disk before any keyring
/// operation is attempted**. This guarantees there is no window in which
/// both the plain-text copy on disk *and* a keyring entry coexist, and
/// that a mid-flight crash (or a keyring that hangs forever) cannot leave
/// the secret readable on the filesystem.
///
/// Failure modes:
/// - Plain-text wipe fails after retries → migration is aborted before touching
///   the OS keyring and an error is returned, so a plain-text copy and a keyring
///   entry never coexist.
/// - Keyring save succeeds → key is returned; plain-text is already gone.
/// - Keyring save fails → the caller still receives the key in memory
///   for this session (so the AI call can proceed), but the plain-text
///   copy on disk has already been wiped. The user must re-enter the key
///   next session if the keyring remains unavailable. There is never a
///   state in which the disk copy survives a failed migration.
pub(crate) fn migrate_legacy_key_with<W, S>(
    provider: &str,
    legacy_key: String,
    mut wipe_store: W,
    mut save_keyring: S,
) -> Result<String, String>
where
    W: FnMut() -> Result<(), String>,
    S: FnMut(&str) -> Result<(), String>,
{
    // Wipe plain-text from the store and persist the deletion BEFORE we touch
    // the keyring. Retry up to 3 times (#140): a transient store error must
    // not leave a plain-text secret on disk. If wiping still fails, abort
    // before writing to the keyring (#165) so the two copies never coexist.
    let mut wipe_error: Option<String> = None;
    for _attempt in 0..3 {
        match wipe_store() {
            Ok(()) => {
                wipe_error = None;
                break;
            }
            Err(e) => wipe_error = Some(e),
        }
    }
    if let Some(e) = wipe_error {
        tracing::error!(
            "Failed to persist legacy-store deletion for {} ({}). Aborting keyring migration \
             so a plain-text copy and keyring entry do not coexist.",
            provider,
            e
        );
        return Err(format!("error_legacy_key_wipe_failed:{}:{}", provider, e));
    }

    match save_keyring(&legacy_key) {
        Ok(()) => {
            tracing::info!(
                "Migrated legacy plain-text API key for {} to OS keyring (plain-text wiped)",
                provider
            );
            Ok(legacy_key)
        }
        Err(e) => {
            // Keyring unavailable. The disk copy is already erased (see above),
            // so there is no persistent plain-text leak. Return the in-memory
            // copy for this session only; next session the user will be asked
            // to re-enter the key if the keyring is still broken.
            tracing::error!(
                "OS keyring unavailable during migration for {} ({}). Plain-text was wiped from \
                 disk; user must re-enter the key next session if keyring remains broken.",
                provider,
                e
            );
            Ok(legacy_key)
        }
    }
}

pub(crate) fn get_api_key_with_fallback(app: &AppHandle, provider: &str) -> Result<String, String> {
    let ai_provider = macmon_core::ai::AiProvider::from_str(provider)?;

    // 1) Try OS keyring (secure path) first.
    if let Ok(key) = macmon_core::ai::get_api_key(ai_provider) {
        return Ok(key);
    }

    // 2) Legacy plain-text migration: delete-first, then attempt secure save.
    let store = match app.store(LEGACY_STORE_FILENAME) {
        Ok(store) => store,
        Err(_) => return Err(format!("error_no_api_key:{}", provider)),
    };

    let service = ai_provider.keyring_service();
    let legacy_key = match store
        .get(service)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
    {
        Some(key) => key,
        None => return Err(format!("error_no_api_key:{}", provider)),
    };

    store.delete(service);
    migrate_legacy_key_with(
        provider,
        legacy_key,
        || store.save().map_err(|e| e.to_string()),
        |key| macmon_core::ai::save_api_key(ai_provider, key).map_err(|e| e.to_string()),
    )
}

/// IPC: Save AI Configuration — keyring only, no plain-text fallback.
pub(crate) fn save_ai_config_with<F>(
    provider: &str,
    key: &str,
    mut save_key: F,
) -> Result<(), String>
where
    F: FnMut(macmon_core::ai::AiProvider, &str) -> Result<(), String>,
{
    let trimmed_key = key.trim();
    let ai_provider = macmon_core::ai::AiProvider::from_str(provider)?;
    if trimmed_key.is_empty() {
        // Local providers (Ollama) need no key: nothing to persist.
        if !ai_provider.requires_api_key() {
            return Ok(());
        }
        return Err("error_api_key_empty".to_string());
    }
    save_key(ai_provider, trimmed_key)
}

/// Resolve the API key for a provider; keyless providers (Ollama) get an
/// empty key without touching the keyring.
pub(crate) fn resolve_api_key_with<F>(provider: &str, get_key: F) -> Result<String, String>
where
    F: FnOnce() -> Result<String, String>,
{
    let ai_provider = macmon_core::ai::AiProvider::from_str(provider)?;
    if ai_provider.requires_api_key() {
        get_key()
    } else {
        Ok(String::new())
    }
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn save_ai_config(
    _app: AppHandle,
    provider: String,
    _model: String,
    key: String,
) -> Result<(), String> {
    macmon_core::rate_limit::check_rate_limit(
        "save_ai_config",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    save_ai_config_with(&provider, &key, |ai_provider, trimmed_key| {
        macmon_core::ai::save_api_key(ai_provider, trimmed_key).map_err(|e| {
            // Raw OS error stays in the local log; the structured prefix is
            // kept because localizedUi matches on it (#150).
            tracing::error!(error = %e, "failed to save API key to OS keyring");
            "Failed to save API key to OS keyring. \
             Ensure your OS keyring service is available."
                .to_string()
        })
    })
}

/// IPC: Check whether an API key exists (keyring or store).
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn check_api_key(app: AppHandle, provider: String) -> Result<bool, String> {
    Ok(resolve_api_key_with(&provider, || get_api_key_with_fallback(&app, &provider)).is_ok())
}

/// Map a core [`ApiKeyStatus`](macmon_core::ai::ApiKeyStatus) to the status
/// vocabulary crossing to the webview (#150). Pure, like
/// `cloud_key_present`, so the mapping is unit-testable.
pub(crate) fn api_key_status_str(status: macmon_core::ai::ApiKeyStatus) -> &'static str {
    match status {
        macmon_core::ai::ApiKeyStatus::Present => "present",
        macmon_core::ai::ApiKeyStatus::Missing => "missing",
        macmon_core::ai::ApiKeyStatus::Unavailable => "unavailable",
    }
}

/// IPC: Distinguish missing vs unavailable API key (#150). `check_api_key`
/// stays the boolean has-key contract; this answers *why not* when it is
/// false, without any network call. Falls back to the raw keyring status
/// only when the normal resolution (incl. legacy migration) found nothing.
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn get_api_key_status(app: AppHandle, provider: String) -> Result<String, String> {
    if resolve_api_key_with(&provider, || get_api_key_with_fallback(&app, &provider)).is_ok() {
        return Ok("present".to_string());
    }
    let ai_provider = macmon_core::ai::AiProvider::from_str(&provider)?;
    Ok(api_key_status_str(macmon_core::ai::api_key_status(ai_provider)).to_string())
}

pub(crate) fn apply_ai_rules_with<F>(payload: &str, mut upsert_rules: F) -> Result<usize, String>
where
    F: FnMut(&str) -> Result<usize, String>,
{
    if payload.len() > MAX_AI_RULES_PAYLOAD_BYTES {
        return Err(format!(
            "payload exceeds {}KB limit",
            MAX_AI_RULES_PAYLOAD_BYTES / 1024
        ));
    }
    upsert_rules(payload)
}

/// IPC: Apply AI-generated rules payload directly into core rules engine.
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn apply_ai_rules(payload: String) -> Result<usize, String> {
    macmon_core::rate_limit::check_rate_limit(
        "apply_ai_rules",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    apply_ai_rules_with(
        &payload,
        macmon_core::rules_engine::upsert_rules_from_ai_json,
    )
}

/// Effective per-UTC-day AI call ceiling for the current user.
///
/// All remote AI commands (`ai_chat`, `analyze_processes`, `analyze_context`,
/// `validate_api_key`) share the same `ai_daily` bucket, so a user that spent
/// their budget on chat cannot spend another copy of it on analysis. This
/// mirrors how cost on the LLM-provider side works — tokens are fungible.
pub(crate) fn ai_daily_limit_effective() -> u32 {
    macmon_core::settings::read_settings()
        .ai_daily_limit
        .unwrap_or(macmon_core::rate_limit::DEFAULT_AI_DAILY_LIMIT)
}

/// Shared bucket name for the daily AI budget. Every remote AI command
/// spends one token from this bucket. Local-only providers (Ollama) bypass
/// the daily cap so they never consume the remote budget (#165 H9).
pub(crate) const AI_DAILY_BUCKET: &str = "ai_daily";

pub(crate) fn check_ai_daily_limit_for(
    provider: macmon_core::ai::AiProvider,
) -> Result<(), String> {
    if !provider.requires_api_key() {
        return Ok(());
    }
    macmon_core::rate_limit::check_daily_limit(AI_DAILY_BUCKET, ai_daily_limit_effective())
}

/// IPC: Return `(used_today, configured_limit)` for the shared AI budget.
/// The UI can render "X / Y calls today" without mutating the counter.
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn get_ai_daily_usage() -> (u32, u32) {
    let (used, _stored_limit) = macmon_core::rate_limit::daily_usage(AI_DAILY_BUCKET);
    (used, ai_daily_limit_effective())
}

/// IPC: Validate AI API key by making a test request
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) async fn validate_api_key(provider: String, key: String) -> Result<bool, String> {
    macmon_core::rate_limit::check_rate_limit(
        "validate_api_key",
        &macmon_core::rate_limit::profiles::AI,
    )?;
    let trimmed_key = key.trim().to_string();
    let ai_provider = macmon_core::ai::AiProvider::from_str(&provider)?;
    if trimmed_key.is_empty() && !ai_provider.requires_api_key() {
        return Ok(true);
    }
    if trimmed_key.is_empty() {
        return Err("error_api_key_empty".to_string());
    }
    check_ai_daily_limit_for(ai_provider)?;
    match macmon_core::ai::validate_api_key(ai_provider, "", &trimmed_key).await {
        Ok(()) => Ok(true),
        Err(e) => Err(e.to_string()),
    }
}

/// IPC: Analyze processes using AI
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) async fn analyze_processes(
    app: AppHandle,
    profile: String,
    provider: String,
    model: String,
) -> Result<Vec<macmon_core::ai::ProcessSuggestion>, String> {
    macmon_core::rate_limit::check_rate_limit(
        "analyze_processes",
        &macmon_core::rate_limit::profiles::AI,
    )?;
    let ai_provider = macmon_core::ai::AiProvider::from_str(&provider)?;
    check_ai_daily_limit_for(ai_provider)?;
    let api_key = resolve_api_key_with(&provider, || get_api_key_with_fallback(&app, &provider))?;

    let privacy_mode = macmon_core::settings::read_settings()
        .ai_privacy_mode
        .unwrap_or(false);
    let (procs_to_send, sent_exe_paths) = macmon_core::watcher::with_cached_state(|sys_state| {
        let mut refs: Vec<&macmon_core::watcher::CachedProcessInfo> =
            sys_state.cached_process_info.iter().collect();
        refs.sort_by_key(|p| std::cmp::Reverse(p.memory_bytes));
        refs.truncate(30);

        let mut out = Vec::with_capacity(refs.len());
        // Executable paths of everything offered to the AI, keyed by
        // pid, so returned suggestions keep the path-aware filter
        // instead of falling back to name-only matching (#313).
        let mut sent_exe_paths: HashMap<u32, Option<String>> = HashMap::new();
        for p in refs {
            sent_exe_paths.insert(p.pid, p.exe_path.clone());
            if !macmon_core::killer::is_system_process(&p.name, p.exe_path.as_deref()) {
                out.push(serde_json::json!({
                    "pid": p.pid,
                    "name": macmon_core::ai::redact_process_name(&p.name, privacy_mode),
                    "memory_mb": p.memory_bytes / 1_048_576
                }));
            }
        }
        (out, sent_exe_paths)
    });

    let processes_json = serde_json::to_string(&procs_to_send).map_err(|e| e.to_string())?;

    let mut suggestions = macmon_core::ai::analyze_with_ai_key(
        ai_provider,
        &model,
        &processes_json,
        &profile,
        &api_key,
    )
    .await
    .map_err(|e| e.to_string())?;

    suggestions.retain(|s| match sent_exe_paths.get(&s.pid) {
        Some(exe) => !macmon_core::killer::is_system_process(&s.name, exe.as_deref()),
        None => !macmon_core::killer::is_immutable_blocked_process_name(&s.name),
    });

    Ok(suggestions)
}

/// IPC: Free-form AI analysis of a process context (returns plain text).
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) async fn analyze_context(
    app: AppHandle,
    context: String,
    provider: String,
    model: String,
) -> Result<String, String> {
    macmon_core::rate_limit::check_rate_limit(
        "analyze_context",
        &macmon_core::rate_limit::profiles::AI,
    )?;
    let ai_provider = macmon_core::ai::AiProvider::from_str(&provider)?;
    check_ai_daily_limit_for(ai_provider)?;
    let api_key = resolve_api_key_with(&provider, || get_api_key_with_fallback(&app, &provider))?;
    // Fail-closed backend redaction (#302): every frontend caller (process
    // modal, network map, automatic smart-health checks) funnels through
    // here, so tokenization happens before any remote egress.
    let privacy_mode = macmon_core::settings::read_settings()
        .ai_privacy_mode
        .unwrap_or(false);
    let context = macmon_core::ai::redact_context_json(&context, privacy_mode);
    macmon_core::ai::analyze_context_key(ai_provider, &model, &context, &api_key)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip_all)]
#[allow(dead_code)]
pub(crate) fn save_cloud_key(key: String) -> Result<(), String> {
    macmon_core::rate_limit::check_rate_limit(
        "save_cloud_key",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    // Delegate to core: same validation (format/length/ASCII) and the same
    // keyring entry as the CLI, so a malformed key never reaches the keyring.
    macmon_core::cloud::save_cloud_key(&key)
}

/// Map a keyring read to key presence (#340): the secret itself must
/// never cross into the webview: only this boolean does, mirroring
/// `check_api_key`. `NoEntry` is the normal "nothing saved yet" state,
/// not an error; real keyring failures still propagate.
pub(crate) fn cloud_key_present(
    result: Result<String, keyring_core::Error>,
) -> Result<bool, String> {
    match result {
        Ok(_) => Ok(true),
        Err(keyring_core::Error::NoEntry) => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
#[tracing::instrument(skip_all)]
#[allow(dead_code)]
pub(crate) fn has_cloud_key() -> Result<bool, String> {
    cloud_key_present(macmon_core::credential_store::get_password(
        macmon_core::cloud::CN_KEYRING_SERVICE,
        macmon_core::cloud::CN_KEYRING_ACCOUNT,
    ))
}

/// IPC: Encrypt and upload a telemetry snapshot using the key saved by
/// `save_cloud_key` (same keyring entry via `macmon_core::cloud`).
/// Without a stored key, returns the clean `no cloud key configured` error.
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) async fn sync_cloud(
    app: tauri::AppHandle,
) -> Result<macmon_core::cloud::CloudSyncResult, String> {
    // Consent gate (#241): cloud sync is opt-in. Without the explicit
    // `cloudSyncEnabled` preference (default off) no snapshot is built
    // and no network call is made.
    if !read_cloud_sync_enabled(&app) {
        return Err("error_cloud_sync_disabled".to_string());
    }
    macmon_core::rate_limit::check_rate_limit(
        "sync_cloud",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    let snapshot = macmon_core::telemetry::telemetry_snapshot(Some(50));
    let payload = macmon_core::cloud::build_telemetry_sync_payload(&snapshot);
    macmon_core::cloud::sync_stored_payload_to_cloud(&payload).await
}

/// IPC: Interactive AI chat with live system state injection and tool calling.
// Tauri maps each named IPC argument to a parameter, so the count follows the
// frontend contract.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) async fn ai_chat(
    app: AppHandle,
    message: String,
    provider: String,
    model: String,
    history: Vec<(String, String)>,
    cache_ttl_minutes: Option<u64>,
    stream_id: Option<u32>,
    locale: Option<String>,
) -> Result<macmon_core::ai::ChatResponse, String> {
    macmon_core::rate_limit::check_rate_limit("ai_chat", &macmon_core::rate_limit::profiles::AI)?;
    macmon_core::ai::check_prompt_injection(&message).map_err(|e| e.to_string())?;
    let ai_provider = macmon_core::ai::AiProvider::from_str(&provider)?;
    check_ai_daily_limit_for(ai_provider)?;

    // Ollama doesn't need an API key
    let api_key = if ai_provider.requires_api_key() {
        get_api_key_with_fallback(&app, &provider)?
    } else {
        String::new()
    };

    // Build system prompt with live OS state + open browser tabs.
    //
    // Privacy: if the user has enabled `ai_privacy_mode` in their settings,
    // process names are replaced by stable pseudonymous tokens before being
    // sent to the remote LLM provider. The AI can still reason about
    // "process X keeps appearing" but cannot correlate tokens back to real
    // application identities without access to the local machine.
    let sys_state = macmon_core::watcher::get_cached_state();
    let privacy_mode = macmon_core::settings::read_settings()
        .ai_privacy_mode
        .unwrap_or(false);
    let mut system_prompt =
        macmon_core::ai::build_chat_system_prompt_with_privacy(&sys_state, privacy_mode);

    // Browser tabs context so the AI can make informed close_tabs
    // decisions. Privacy: tab titles and URLs routinely contain
    // customer names, ticket IDs, internal hostnames, and session
    // tokens. When privacy mode is on we redact each to a stable token
    // so the LLM can still issue a `close_tabs` pattern (matched
    // locally on the real title/URL) without having seen the plain
    // text.
    //
    // #345: tabs are untrusted observed data. They ride in their own
    // delimited `user` messages, never concatenated into the system
    // prompt, where an injection-pattern hit (or a >20k-char URL) used
    // to block the whole chat, while the trusted close_tabs guidance
    // below stays in the system prompt.
    let tabs_context = match get_browser_tabs() {
        Ok(tabs) if !tabs.is_empty() => tabs_observed_context_messages(&tabs, privacy_mode),
        _ => Vec::new(),
    };
    if !tabs_context.is_empty() {
        if privacy_mode {
            system_prompt.push_str("\nPrivacy mode is active: tab titles/URLs have been tokenized. You may still ask the user to close tabs by category (e.g. \"all youtube tabs\"), and the frontend will match your pattern against the real titles locally.");
        } else {
            system_prompt.push_str("\nWhen using close_tabs, the pattern matches against tab URLs and titles. Use pipe (|) to separate multiple patterns. To close all EXCEPT certain tabs, use close_tabs with patterns matching the tabs TO CLOSE (not the ones to keep).");
        }
    }

    // UI language arrives as its own argument (#345): it is appended to the
    // trusted system prompt here, never sent as a history entry.
    system_prompt = macmon_core::ai::with_chat_language(&system_prompt, locale.as_deref());

    // Build messages array: history + observed tabs context + current
    // user message.
    let mut messages = history;
    messages.extend(tabs_context);
    messages.push(("user".to_string(), message));

    // Send to LLM with streaming — tokens are emitted as Tauri events, tagged
    // with the caller's stream id so a cleared or cancelled request's late
    // tokens cannot be mixed into a newer response.
    let app_for_stream = app.clone();
    let (ai_text, tool_call) = macmon_core::ai::chat_with_tools_streaming(
        ai_provider,
        &model,
        &api_key,
        &messages,
        &system_prompt,
        cache_ttl_minutes.unwrap_or(5),
        move |token| {
            if let Err(e) = app_for_stream.emit(
                "ai-stream-token",
                serde_json::json!({ "stream_id": stream_id, "token": token }),
            ) {
                tracing::debug!(error = %e, "emit ai-stream-token failed");
            }
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    // If AI requested a tool call, build a plan for the frontend to confirm.
    //
    // CONFIRMATION CONTRACT: automation tools are **not** executed server-side
    // anymore — an LLM could otherwise silently register an `action: "kill"`
    // rule that later terminates processes without user consent. We validate
    // the shape here and hand the payload back to the UI, which stages it as
    // a pending action and only invokes the actual `add_automation_rule` /
    // `remove_automation_rule` IPC after the user explicitly confirms.
    let tool_result = tool_call.map(|call| match call.tool.as_str() {
        "add_automation_rule" => {
            match serde_json::from_value::<automations::AutomationRule>(call.args.clone()) {
                Ok(rule) => {
                    let summary = format!(
                        "add_automation_rule:{}:{}:{}",
                        rule.process_pattern, rule.metric, rule.action
                    );
                    macmon_core::ai::ToolResult {
                        tool: call.tool,
                        success: true,
                        details: summary,
                        payload: Some(call.args.clone()),
                    }
                }
                Err(_) => macmon_core::ai::ToolResult {
                    tool: call.tool,
                    success: false,
                    details: "automation_rule_args_invalid".into(),
                    payload: None,
                },
            }
        }
        "remove_automation_rule" => {
            if let Some(id) = call.args["id"].as_str() {
                macmon_core::ai::ToolResult {
                    tool: call.tool,
                    success: true,
                    details: format!("remove_automation_rule:{}", id),
                    payload: Some(serde_json::json!({ "id": id })),
                }
            } else {
                macmon_core::ai::ToolResult {
                    tool: call.tool,
                    success: false,
                    details: "automation_rule_id_invalid".into(),
                    payload: None,
                }
            }
        }
        _ => macmon_core::ai::execute_tool_call(&call.tool, &call.args, &sys_state),
    });

    // Build reply text: include tool result feedback
    let reply = ai_text;

    Ok(macmon_core::ai::ChatResponse {
        reply,
        tool_call: tool_result,
    })
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn clear_ai_cache() -> Result<(), String> {
    macmon_core::ai::clear_ai_cache();
    Ok(())
}
