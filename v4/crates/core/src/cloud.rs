//! CrabNebula Cloud integration. Handles API key validation, tier detection,
//! and provides a robust silent fallback so the app works without cloud features.

use crate::credential_store;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// OS keyring entry for the CrabNebula API key. Single source of truth:
/// every writer/reader (core, CLI, desktop) must use this pair via
/// `macmon_core::cloud` so the surfaces can never split-brain again (#354).
pub const CN_KEYRING_SERVICE: &str = "omnimon";
/// See [`CN_KEYRING_SERVICE`].
pub const CN_KEYRING_ACCOUNT: &str = "crabnebula_api_key";
const CN_API_BASE: &str = "https://api.crabnebula.dev/v1";

/// Optional override for tests (and rare staging setups). Production leaves this unset.
/// The override receives the CrabNebula API key, so it goes through the
/// same validation as the AI provider URLs (#341): rejected overrides fall
/// back to the built-in base and are logged without key material.
fn cloud_api_base() -> String {
    let raw = match std::env::var("OMNIMON_CN_API_BASE") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => return CN_API_BASE.to_string(),
    };
    match crate::ai::validate_key_bearing_url(&raw) {
        Ok(()) => {
            tracing::warn!("[env-url] override activo: OMNIMON_CN_API_BASE");
            raw
        }
        Err(reason) => {
            tracing::warn!(
                "[env-url] override rechazado: OMNIMON_CN_API_BASE ({reason}); uso la URL por defecto"
            );
            CN_API_BASE.to_string()
        }
    }
}
const VALIDATION_TIMEOUT_SECS: u64 = 10;
const VALIDATION_MAX_ATTEMPTS: usize = 2;
const VALIDATION_RETRY_BASE_MS: u64 = 500;
/// Upper bound honored for a server-supplied `Retry-After` header (seconds),
/// matching the AI retry policy.
const MAX_RETRY_AFTER_SECS: u64 = 5;

fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    status.is_server_error()
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status == reqwest::StatusCode::REQUEST_TIMEOUT
}

fn retry_after_delay(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|secs| Duration::from_secs(secs.min(MAX_RETRY_AFTER_SECS)))
}

/// Cloud subscription tier determined from the API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloudTier {
    Free,
    Premium,
    Unknown,
}

impl CloudTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            CloudTier::Free => "free",
            CloudTier::Premium => "premium",
            CloudTier::Unknown => "unknown",
        }
    }
}

/// Result of a CrabNebula API key validation attempt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudValidation {
    pub valid: bool,
    pub tier: CloudTier,
    pub organization: Option<String>,
    pub error: Option<String>,
}

impl CloudValidation {
    /// Constructs a failed validation result with the given error.
    fn failed(reason: impl Into<String>) -> Self {
        Self {
            valid: false,
            tier: CloudTier::Unknown,
            organization: None,
            error: Some(reason.into()),
        }
    }

    /// Constructs a successful validation result.
    fn success(tier: CloudTier, organization: Option<String>) -> Self {
        Self {
            valid: true,
            tier,
            organization,
            error: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Key Storage (keyring + fallback)
// ---------------------------------------------------------------------------

/// Save the CrabNebula API key to the OS keyring.
pub fn save_cloud_key(key: &str) -> Result<(), String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err("Cloud API key cannot be empty".to_string());
    }
    // Same format rules as validation, so a malformed key never reaches the keyring.
    validate_key_format(trimmed)?;
    credential_store::set_password(CN_KEYRING_SERVICE, CN_KEYRING_ACCOUNT, trimmed).map_err(|e| {
        tracing::warn!(error = %e, "cloud keyring set failed");
        "OS keyring unavailable".to_string()
    })
}

/// Retrieve the CrabNebula API key from the OS keyring.
///
/// Error strings crossing to callers/frontends are classified, never raw
/// (#150): `NoEntry` becomes the stable "no cloud API key saved"; any other
/// keyring failure becomes "OS keyring unavailable" with the OS detail kept
/// in the local log only. Use [`cloud_key_status`] when the distinction
/// itself is the answer.
pub fn get_cloud_key() -> Result<String, String> {
    credential_store::get_password(CN_KEYRING_SERVICE, CN_KEYRING_ACCOUNT).map_err(|e| match e {
        keyring_core::Error::NoEntry => "no cloud API key saved".to_string(),
        other => {
            tracing::warn!(error = %other, "cloud keyring get failed");
            "OS keyring unavailable".to_string()
        }
    })
}

/// Presence classification for the stored cloud key (#150): distinguishes
/// "nothing saved" from "keyring broken/locked" so UI can say the right
/// thing instead of treating denied as missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudKeyStatus {
    Present,
    Missing,
    Unavailable,
}

/// Classify a keyring read result. Pure: no keyring access, no network.
pub fn classify_cloud_key_result(result: &Result<String, keyring_core::Error>) -> CloudKeyStatus {
    match result {
        Ok(_) => CloudKeyStatus::Present,
        Err(keyring_core::Error::NoEntry) => CloudKeyStatus::Missing,
        Err(_) => CloudKeyStatus::Unavailable,
    }
}

/// Probe the OS keyring for the cloud key status (local only, no network).
pub fn cloud_key_status() -> CloudKeyStatus {
    classify_cloud_key_result(&credential_store::get_password(
        CN_KEYRING_SERVICE,
        CN_KEYRING_ACCOUNT,
    ))
}

// ---------------------------------------------------------------------------
// API Key Validation
// ---------------------------------------------------------------------------

/// Validate a CN API key format before making any network request.
/// Keys must be non-empty, ASCII-printable, and within a reasonable length.
pub fn validate_key_format(key: &str) -> Result<(), String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err("API key is empty".to_string());
    }
    if trimmed.len() > 512 {
        return Err("API key exceeds maximum length".to_string());
    }
    if !trimmed.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("API key contains invalid characters".to_string());
    }
    Ok(())
}

/// Bounded retry for cloud HTTP requests (#165 H2), mirroring the AI
/// layer's policy: transient transport errors (timeout/connect) and
/// retryable statuses (5xx, 429, 408) are retried up to `max_attempts`
/// total tries with exponential backoff (or bounded `Retry-After` on 429).
/// Auth/client errors (400/401/403/404) are never retried.
/// The final response (even an error status) is returned to the caller,
/// which keeps its existing status/error mapping.
async fn send_cloud_with_retry<F>(
    max_attempts: usize,
    base_backoff_ms: u64,
    build_request: F,
) -> Result<reqwest::Response, reqwest::Error>
where
    F: Fn() -> reqwest::RequestBuilder,
{
    let max_attempts = max_attempts.max(1);
    let mut backoff_ms = base_backoff_ms;
    for attempt in 1..=max_attempts {
        let retry_delay = match build_request().send().await {
            Ok(resp) => {
                let status = resp.status();
                if !is_retryable_status(status) || attempt == max_attempts {
                    return Ok(resp);
                }
                if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                    retry_after_delay(resp.headers())
                } else {
                    None
                }
            }
            Err(e) => {
                let e = e.without_url();
                let retryable = e.is_timeout() || e.is_connect();
                if !retryable || attempt == max_attempts {
                    return Err(e);
                }
                None
            }
        };
        tokio::time::sleep(retry_delay.unwrap_or_else(|| Duration::from_millis(backoff_ms))).await;
        backoff_ms = backoff_ms.saturating_mul(2);
    }
    unreachable!("retry loop always returns on its last attempt")
}

/// Validate the CrabNebula API key by making a lightweight authenticated request.
///
/// Returns a [`CloudValidation`] result. On network failure or API errors,
/// the result is marked as invalid but the app can still function (silent fallback).
pub async fn validate_cloud_key(key: &str) -> CloudValidation {
    if let Err(e) = validate_key_format(key) {
        return CloudValidation::failed(e);
    }

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(VALIDATION_TIMEOUT_SECS))
        .build()
    {
        Ok(c) => c,
        Err(e) => return CloudValidation::failed(format!("http client: {e}")),
    };

    let url = format!("{}/account", cloud_api_base());
    let response =
        match send_cloud_with_retry(VALIDATION_MAX_ATTEMPTS, VALIDATION_RETRY_BASE_MS, || {
            client
                .get(&url)
                .header("Authorization", format!("Bearer {}", key.trim()))
                .header("User-Agent", concat!("OmniMon/", env!("CARGO_PKG_VERSION")))
        })
        .await
        {
            Ok(r) => r,
            Err(e) => {
                if e.is_timeout() {
                    return CloudValidation::failed("request timed out");
                }
                if e.is_connect() {
                    return CloudValidation::failed("could not connect to CrabNebula API");
                }
                return CloudValidation::failed(format!("network error: {e}"));
            }
        };

    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return CloudValidation::failed("invalid or expired API key");
    }

    if !status.is_success() {
        return CloudValidation::failed(format!("API returned status {status}"));
    }

    // Parse the response to determine tier and organization
    let body: serde_json::Value = match response.json().await {
        Ok(v) => v,
        Err(e) => return CloudValidation::failed(format!("invalid response body: {e}")),
    };

    let organization = body
        .get("organization")
        .or_else(|| body.get("org"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let tier = detect_tier_from_response(&body);

    CloudValidation::success(tier, organization)
}

/// Validate the stored API key (from keyring). Returns a silent-failure result
/// if no key is stored — the app continues without cloud features.
pub async fn validate_stored_cloud_key() -> CloudValidation {
    match get_cloud_key() {
        Ok(key) => validate_cloud_key(&key).await,
        Err(_) => CloudValidation::failed("no cloud key configured"),
    }
}

// ---------------------------------------------------------------------------
// Cloud Sync (upload)
// ---------------------------------------------------------------------------

const SYNC_TIMEOUT_SECS: u64 = 30;

/// Total upload attempts for retryable failures (#241): 1 initial try + 2 retries.
const SYNC_MAX_ATTEMPTS: usize = 3;

/// Base backoff between upload attempts; doubles on each retry (250ms, 500ms).
const SYNC_RETRY_BASE_MS: u64 = 250;

/// Result of a successful cloud sync upload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudSyncResult {
    pub uploaded_bytes: usize,
    pub sha256: String,
}

/// Clean, user-facing error used when sync is attempted without a key.
/// Never leaks keyring internals or key material.
pub const NO_CLOUD_KEY_ERROR: &str = "no cloud key configured";

fn validate_sync_key(key: &str) -> Result<String, String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(NO_CLOUD_KEY_ERROR.to_string());
    }
    validate_key_format(trimmed)?;
    Ok(trimmed.to_string())
}

/// Build the minimal telemetry payload sent to the cloud. Process paths and
/// icon data are deliberately excluded (privacy + payload size).
pub fn build_telemetry_sync_payload(
    snapshot: &crate::telemetry::TelemetrySnapshot,
) -> serde_json::Value {
    let processes: Vec<serde_json::Value> = snapshot
        .processes
        .iter()
        .map(|p| {
            serde_json::json!({
                "pid": p.pid,
                "name": p.name,
                "memory_bytes": p.memory_bytes,
                "cpu_usage_percent": p.cpu_usage_percent,
                "net_rx_bytes_per_sec": p.net_rx_bytes_per_sec,
                "net_tx_bytes_per_sec": p.net_tx_bytes_per_sec,
                "is_system": p.is_system,
            })
        })
        .collect();
    serde_json::json!({
        "kind": "telemetry_snapshot",
        "schema_version": 1,
        "app_version": env!("CARGO_PKG_VERSION"),
        "cpu_usage_percent": snapshot.cpu_usage_percent,
        "total_memory_bytes": snapshot.total_memory_bytes,
        "used_memory_bytes": snapshot.used_memory_bytes,
        "swap_used_mb": snapshot.swap_used_mb,
        "net_rx_bytes_per_sec": snapshot.net_rx_bytes_per_sec,
        "net_tx_bytes_per_sec": snapshot.net_tx_bytes_per_sec,
        "total_processes": snapshot.total_processes,
        "processes": processes,
    })
}

/// Canonical digest over the full encrypted envelope. Each field is
/// length-prefixed (u64 BE) so mutating algorithm, nonce, or ciphertext
/// changes the digest and field boundaries cannot be shifted.
fn payload_sha256(encrypted: &crate::crypto::EncryptedPayload) -> String {
    let mut canonical = Vec::new();
    for part in [
        &encrypted.algorithm,
        &encrypted.nonce_b64,
        &encrypted.ciphertext_b64,
    ] {
        canonical.extend_from_slice(&(part.len() as u64).to_be_bytes());
        canonical.extend_from_slice(part.as_bytes());
    }
    crate::crypto::sha256_hex(&canonical)
}

/// Encrypt `payload` with a key HKDF-derived from the cloud API key.
///
/// Honest-scope note (#241): the same API key travels as the `Bearer`
/// credential, so the server can derive the identical key and decrypt the
/// payload. The encryption only protects against third-party observers of
/// the ciphertext; it is **not** confidentiality against CrabNebula itself.
pub fn encrypt_sync_payload(
    key: &str,
    payload: &serde_json::Value,
) -> Result<(crate::crypto::EncryptedPayload, String), String> {
    let key = validate_sync_key(key)?;
    let derived =
        crate::crypto::derive_key(key.as_bytes(), crate::crypto::kdf_context::DATA_ENCRYPTION);
    let encrypted = crate::crypto::encrypt_json(derived.as_bytes(), payload)?;
    let sha256 = payload_sha256(&encrypted);
    Ok((encrypted, sha256))
}

/// Encrypt and upload `payload` to `{CN_API_BASE}/sync` with `key`.
/// No network call is made when the key is missing or malformed.
pub async fn sync_payload_to_cloud(
    key: &str,
    payload: &serde_json::Value,
) -> Result<CloudSyncResult, String> {
    let key = validate_sync_key(key)?;
    let (encrypted, sha256) = encrypt_sync_payload(&key, payload)?;
    let uploaded_bytes = base64::engine::general_purpose::STANDARD
        .decode(&encrypted.ciphertext_b64)
        .map_err(|e| format!("ciphertext decode: {e}"))?
        .len();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(SYNC_TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("http client: {e}"))?;

    let url = format!("{}/sync", cloud_api_base());
    let body = serde_json::json!({
        "algorithm": encrypted.algorithm,
        "nonce_b64": encrypted.nonce_b64,
        "ciphertext_b64": encrypted.ciphertext_b64,
        "sha256": sha256,
    });

    // Bounded retry (#165 H2, #241): transient transport failures and
    // 5xx/429/408 responses are retried up to SYNC_MAX_ATTEMPTS total tries
    // with exponential backoff (or bounded Retry-After on 429). Auth failures
    // (401/403) and other 4xx (400/404) are terminal and never retried.
    let response = match send_cloud_with_retry(SYNC_MAX_ATTEMPTS, SYNC_RETRY_BASE_MS, || {
        client
            .post(&url)
            .header("Authorization", format!("Bearer {key}"))
            .header("User-Agent", concat!("OmniMon/", env!("CARGO_PKG_VERSION")))
            .json(&body)
    })
    .await
    {
        Ok(r) => r,
        Err(e) => {
            return Err(if e.is_timeout() {
                "request timed out".to_string()
            } else if e.is_connect() {
                "could not connect to CrabNebula API".to_string()
            } else {
                format!("network error: {e}")
            });
        }
    };

    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err("invalid or expired API key".to_string());
    }
    if !status.is_success() {
        return Err(format!("API returned status {status}"));
    }
    Ok(CloudSyncResult {
        uploaded_bytes,
        sha256,
    })
}

/// Sync using the key stored via [`save_cloud_key`]. Without a stored key this
/// returns [`NO_CLOUD_KEY_ERROR`] and makes no network call.
pub async fn sync_stored_payload_to_cloud(
    payload: &serde_json::Value,
) -> Result<CloudSyncResult, String> {
    let key = match get_cloud_key() {
        Ok(k) if !k.trim().is_empty() => k,
        _ => return Err(NO_CLOUD_KEY_ERROR.to_string()),
    };
    sync_payload_to_cloud(&key, payload).await
}

fn classify_tier_label(label: &str) -> CloudTier {
    let mut has_free = false;
    let mut has_premium = false;
    for token in label
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        match token {
            "free" | "starter" | "hobby" => has_free = true,
            "premium" | "pro" | "enterprise" => has_premium = true,
            _ => {}
        }
    }
    match (has_free, has_premium) {
        (true, false) => CloudTier::Free,
        (false, true) => CloudTier::Premium,
        (true, true) => CloudTier::Free,
        (false, false) => CloudTier::Unknown,
    }
}

/// Determines the cloud tier from the API response body using exact token matching.
fn detect_tier_from_response(body: &serde_json::Value) -> CloudTier {
    // Check explicit string plan/tier fields
    if let Some(plan) = body
        .get("plan")
        .or_else(|| body.get("tier"))
        .and_then(|v| v.as_str())
    {
        let tier = classify_tier_label(plan);
        if tier != CloudTier::Unknown {
            return tier;
        }
    }

    // Check "subscription" — can be a plain string or a nested object
    if let Some(sub) = body.get("subscription") {
        if let Some(sub_str) = sub.as_str() {
            let tier = classify_tier_label(sub_str);
            if tier != CloudTier::Unknown {
                return tier;
            }
        }
        if let Some(plan_name) = sub.get("plan").and_then(|v| v.as_str()) {
            let tier = classify_tier_label(plan_name);
            if tier != CloudTier::Unknown {
                return tier;
            }
        }
    }

    CloudTier::Unknown
}

#[cfg(test)]
mod tests {
    #[test]
    fn cloud_keyring_entry_is_the_shared_pair() {
        assert_eq!(CN_KEYRING_SERVICE, "omnimon");
        assert_eq!(CN_KEYRING_ACCOUNT, "crabnebula_api_key");
    }

    #[test]
    fn classify_cloud_key_result_distinguishes_missing_from_unavailable() {
        assert_eq!(
            super::classify_cloud_key_result(&Ok("cn_live_key".to_string())),
            super::CloudKeyStatus::Present
        );
        assert_eq!(
            super::classify_cloud_key_result(&Err(keyring_core::Error::NoEntry)),
            super::CloudKeyStatus::Missing
        );
        let failure =
            keyring_core::Error::PlatformFailure(Box::new(std::io::Error::other("keyring locked")));
        assert_eq!(
            super::classify_cloud_key_result(&Err(failure)),
            super::CloudKeyStatus::Unavailable
        );
    }

    #[test]
    fn save_cloud_key_rejects_malformed_keys_before_keyring() {
        let too_long = "a".repeat(513);
        for bad in [
            "has space inside",
            "tab\tinside",
            "ñandú",
            too_long.as_str(),
        ] {
            let err = super::save_cloud_key(bad).expect_err("malformed key must be rejected");
            assert!(
                err.contains("invalid characters") || err.contains("maximum length"),
                "unexpected error: {err}"
            );
        }
    }

    use super::*;

    /// Serializes tests that override the shared `OMNIMON_CN_API_BASE` env var
    /// so the suite passes under `cargo test`'s default parallel execution.
    static CN_API_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// RAII env guard (#163 H4): restores the previous value on drop,
    /// including during unwinding, so a panicking assert mid-test cannot
    /// leak an `OMNIMON_CN_API_BASE` override into the next test.
    struct EnvGuard {
        key: &'static str,
        previous: Option<String>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = std::env::var(key).ok();
            std::env::set_var(key, value);
            Self { key, previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }

    #[test]
    fn env_guard_restores_env_var_on_panic() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let before = std::env::var("OMNIMON_CN_API_BASE").ok();
        let panicked = std::panic::catch_unwind(|| {
            let _env = EnvGuard::set("OMNIMON_CN_API_BASE", "http://127.0.0.1:9/panic-test");
            panic!("simulated test failure while env override is active");
        });
        assert!(panicked.is_err());
        assert_eq!(std::env::var("OMNIMON_CN_API_BASE").ok(), before);
    }

    #[test]
    fn cloud_api_base_rejects_non_loopback_http_override() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", "http://192.0.2.10/v1");
        let base = cloud_api_base();
        assert_eq!(base, CN_API_BASE);
    }

    #[test]
    fn validate_key_format_rejects_empty() {
        assert!(validate_key_format("").is_err());
        assert!(validate_key_format("   ").is_err());
    }

    #[test]
    fn validate_key_format_rejects_too_long() {
        let long_key = "a".repeat(513);
        assert!(validate_key_format(&long_key).is_err());
    }

    #[test]
    fn validate_key_format_rejects_non_ascii() {
        assert!(validate_key_format("key with\nnewline").is_err());
        assert!(validate_key_format("key with\ttab").is_err());
        assert!(validate_key_format("key with space").is_err());
    }

    #[test]
    fn validate_key_format_accepts_valid_keys() {
        assert!(validate_key_format("cn_live_abc123XYZ").is_ok());
        assert!(validate_key_format("sk-test-1234567890abcdef").is_ok());
        assert!(validate_key_format(&"x".repeat(512)).is_ok());
    }

    #[test]
    fn cloud_validation_failed_has_error() {
        let v = CloudValidation::failed("test error");
        assert!(!v.valid);
        assert_eq!(v.tier, CloudTier::Unknown);
        assert_eq!(v.error.as_deref(), Some("test error"));
    }

    #[test]
    fn cloud_validation_success_is_valid() {
        let v = CloudValidation::success(CloudTier::Premium, Some("Acme Corp".to_string()));
        assert!(v.valid);
        assert_eq!(v.tier, CloudTier::Premium);
        assert_eq!(v.organization.as_deref(), Some("Acme Corp"));
        assert!(v.error.is_none());
    }

    #[test]
    fn tier_as_str_matches() {
        assert_eq!(CloudTier::Free.as_str(), "free");
        assert_eq!(CloudTier::Premium.as_str(), "premium");
        assert_eq!(CloudTier::Unknown.as_str(), "unknown");
    }

    #[test]
    fn detect_tier_premium_from_plan_field() {
        let body = serde_json::json!({"plan": "Premium Pro"});
        assert_eq!(detect_tier_from_response(&body), CloudTier::Premium);
    }

    #[test]
    fn detect_tier_free_from_plan_field() {
        let body = serde_json::json!({"plan": "free"});
        assert_eq!(detect_tier_from_response(&body), CloudTier::Free);
    }

    #[test]
    fn detect_tier_from_nested_subscription() {
        let body = serde_json::json!({"subscription": {"plan": "enterprise"}});
        assert_eq!(detect_tier_from_response(&body), CloudTier::Premium);
    }

    #[test]
    fn detect_tier_unknown_on_empty_body() {
        let body = serde_json::json!({});
        assert_eq!(detect_tier_from_response(&body), CloudTier::Unknown);
    }

    #[test]
    fn detect_tier_premium_from_subscription_string() {
        let body = serde_json::json!({"subscription": "Pro Monthly"});
        assert_eq!(detect_tier_from_response(&body), CloudTier::Premium);
    }

    #[test]
    fn detect_tier_free_from_subscription_string() {
        let body = serde_json::json!({"subscription": "starter"});
        assert_eq!(detect_tier_from_response(&body), CloudTier::Free);
    }

    #[test]
    fn detect_tier_free_from_nested_subscription_plan() {
        let body = serde_json::json!({"subscription": {"plan": "free"}});
        assert_eq!(detect_tier_from_response(&body), CloudTier::Free);
    }

    #[test]
    fn detect_tier_unknown_from_unrelated_subscription_string() {
        // A subscription string that matches no known keyword must not be
        // misclassified as a paid or free tier.
        let body = serde_json::json!({"subscription": "trial-cohort-7"});
        assert_eq!(detect_tier_from_response(&body), CloudTier::Unknown);
    }

    #[test]
    fn detect_tier_premium_from_tier_alias_field() {
        // The `tier` field is an accepted alias for `plan`.
        let body = serde_json::json!({"tier": "enterprise"});
        assert_eq!(detect_tier_from_response(&body), CloudTier::Premium);
    }

    #[test]
    fn cloud_validation_serializes_correctly() {
        let v = CloudValidation::success(CloudTier::Free, Some("TestOrg".to_string()));
        let json = serde_json::to_string(&v).expect("serialize");
        assert!(json.contains("\"valid\":true"));
        assert!(json.contains("\"Free\""));
    }

    /// Manual OS-keyring roundtrip (#163 H3). Ignored by default because
    /// it touches the real login keychain (may prompt/unlock); run with
    /// `cargo test -p core keyring_roundtrip_real -- --ignored --nocapture`.
    /// Restores any pre-existing key and deletes the entry it created.
    #[test]
    #[ignore = "manual: touches the real OS keyring"]
    fn keyring_roundtrip_real() {
        /// Puts the user's key back on drop, so a failing assert cannot
        /// leave the probe in its place.
        struct RestoreKey(Option<String>);
        impl Drop for RestoreKey {
            fn drop(&mut self) {
                let restored = match &self.0 {
                    Some(key) => save_cloud_key(key),
                    None => credential_store::keyring_entry(CN_KEYRING_SERVICE, CN_KEYRING_ACCOUNT)
                        .and_then(|entry| entry.delete_credential())
                        .map_err(|e| e.to_string()),
                };
                if let Err(e) = restored {
                    eprintln!("could not restore the previous cloud key: {e}");
                }
            }
        }

        // A locked keyring is not an empty one: overwriting it would lose
        // the key that could not be read.
        let previous = match cloud_key_status() {
            CloudKeyStatus::Present => Some(get_cloud_key().expect("read existing key")),
            CloudKeyStatus::Missing => None,
            CloudKeyStatus::Unavailable => panic!("OS keyring unavailable; nothing was changed"),
        };
        let _restore = RestoreKey(previous);
        let probe = "cn_live_roundtrip_probe_key_163";
        save_cloud_key(probe).expect("save to OS keyring");
        assert!(get_cloud_key().expect("get from OS keyring") == probe);
    }

    #[tokio::test]
    async fn validate_cloud_key_rejects_empty() {
        let result = validate_cloud_key("").await;
        assert!(!result.valid);
        assert!(result.error.unwrap().contains("empty"));
    }

    #[tokio::test]
    async fn validate_cloud_key_rejects_invalid_format() {
        let result = validate_cloud_key("key with spaces").await;
        assert!(!result.valid);
        assert!(result.error.unwrap().contains("invalid characters"));
    }

    #[tokio::test]
    async fn validate_stored_key_fails_gracefully_without_key() {
        // In CI/test environments, no key is stored — should fail silently
        let result = validate_stored_cloud_key().await;
        // Either fails because no key or because no network — both are valid
        assert!(!result.valid || result.tier != CloudTier::Unknown);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn validate_cloud_key_retries_transient_server_error() {
        let _cn_api_env_guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut server = mockito::Server::new_async().await;
        // FIFO sequencing verified against the retry: first request sees
        // the transient 500, the retry sees 200.
        let _transient = server
            .mock("GET", "/account")
            .with_status(500)
            .with_body("internal error")
            .expect(1)
            .create_async()
            .await;
        let _ok = server
            .mock("GET", "/account")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"plan":"premium","organization":"Acme"}"#)
            .expect(1)
            .create_async()
            .await;
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &server.url());
        let result = validate_cloud_key("sk-test-key-1234567890").await;
        assert!(result.valid, "transient 500 must be retried: {result:?}");
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn validate_cloud_key_accepts_mocked_premium_account() {
        let _cn_api_env_guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut server = mockito::Server::new_async().await;
        let _m = server
            .mock("GET", "/account")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"plan":"premium","organization":"Acme"}"#)
            .create_async()
            .await;

        // Env override is serialized via CN_API_ENV_LOCK (see mod tests).
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &server.url());
        let result = validate_cloud_key("cn_live_test_key_ok").await;

        assert!(result.valid);
        assert_eq!(result.tier, CloudTier::Premium);
        assert_eq!(result.organization.as_deref(), Some("Acme"));
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn validate_cloud_key_maps_unauthorized() {
        let _cn_api_env_guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut server = mockito::Server::new_async().await;
        let _m = server
            .mock("GET", "/account")
            .with_status(401)
            .create_async()
            .await;

        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &server.url());
        let result = validate_cloud_key("cn_live_bad_key").await;

        assert!(!result.valid);
        assert!(result.error.unwrap().contains("invalid or expired"));
    }

    #[test]
    fn sync_key_missing_is_clean_error() {
        assert_eq!(validate_sync_key("").unwrap_err(), NO_CLOUD_KEY_ERROR);
        assert_eq!(validate_sync_key("   ").unwrap_err(), NO_CLOUD_KEY_ERROR);
    }

    #[tokio::test]
    async fn sync_without_key_makes_no_upload_and_errors_cleanly() {
        let payload = serde_json::json!({"kind": "telemetry_snapshot"});
        let err = sync_payload_to_cloud("", &payload).await.unwrap_err();
        assert_eq!(err, NO_CLOUD_KEY_ERROR);
        let err = sync_payload_to_cloud("key with spaces", &payload)
            .await
            .unwrap_err();
        assert!(err.contains("invalid characters"));
    }

    #[test]
    fn sync_payload_encrypts_and_roundtrips() {
        let payload = serde_json::json!({"kind": "telemetry_snapshot", "total_processes": 2});
        let (encrypted, sha256) =
            encrypt_sync_payload("cn_live_test_key_ok", &payload).expect("encrypt");
        assert_eq!(encrypted.algorithm, "AES-256-GCM");
        assert_eq!(sha256.len(), 64);
        // Canonical digest: length-prefixed (algorithm, nonce, ciphertext),
        // not the bare ciphertext string.
        let mut canonical = Vec::new();
        for part in [
            &encrypted.algorithm,
            &encrypted.nonce_b64,
            &encrypted.ciphertext_b64,
        ] {
            canonical.extend_from_slice(&(part.len() as u64).to_be_bytes());
            canonical.extend_from_slice(part.as_bytes());
        }
        assert_eq!(sha256, crate::crypto::sha256_hex(&canonical));
        assert_ne!(
            sha256,
            crate::crypto::sha256_hex(encrypted.ciphertext_b64.as_bytes())
        );
        let derived = crate::crypto::derive_key(
            b"cn_live_test_key_ok",
            crate::crypto::kdf_context::DATA_ENCRYPTION,
        );
        let decrypted: serde_json::Value =
            crate::crypto::decrypt_json(derived.as_bytes(), &encrypted).expect("decrypt");
        assert_eq!(decrypted, payload);
    }

    #[test]
    fn payload_sha256_changes_with_algorithm_and_nonce() {
        let base = crate::crypto::EncryptedPayload {
            algorithm: "AES-256-GCM".to_string(),
            nonce_b64: "bm9uY2U=".to_string(),
            ciphertext_b64: "Y2lwaGVy".to_string(),
        };
        let digest = payload_sha256(&base);
        let other_nonce = crate::crypto::EncryptedPayload {
            nonce_b64: "b3RoZXI=".to_string(),
            ..base.clone()
        };
        assert_ne!(digest, payload_sha256(&other_nonce));
        let other_algorithm = crate::crypto::EncryptedPayload {
            algorithm: "OTHER".to_string(),
            ..base.clone()
        };
        assert_ne!(digest, payload_sha256(&other_algorithm));
        let other_ciphertext = crate::crypto::EncryptedPayload {
            ciphertext_b64: "b3RoZXI=".to_string(),
            ..base
        };
        assert_ne!(digest, payload_sha256(&other_ciphertext));
    }

    #[test]
    fn telemetry_sync_payload_excludes_paths_and_icons() {
        let snapshot = crate::telemetry::TelemetrySnapshot {
            total_memory_bytes: 100,
            free_memory_bytes: 40,
            used_memory_bytes: 60,
            free_percent: 40,
            swap_used_mb: 0,
            cpu_usage_percent: 1.5,
            net_rx_bytes_per_sec: 10,
            net_tx_bytes_per_sec: 20,
            total_processes: 1,
            processes: vec![crate::telemetry::ProcessTelemetryView {
                pid: 42,
                name: "demo".into(),
                exec_name: "demo".into(),
                group: "Apps".into(),
                group_key: "demo".into(),
                group_identity_type: "name".into(),
                grouped_display_name: "demo".into(),
                process_count: 1,
                bundle_id: Some("com.example.demo".into()),
                exe_path: Some("/secret/path/demo".into()),
                icon_data_url: Some("data:image/png;base64,AAAA".into()),
                memory_bytes: 1024,
                virtual_memory_bytes: 2048,
                disk_read_bytes: 0,
                disk_write_bytes: 0,
                net_rx_bytes_per_sec: 1,
                net_tx_bytes_per_sec: 2,
                energy_impact_score: None,
                cpu_usage_percent: 0.5,
                start_time: 1,
                is_system: false,
            }],
            super_processes: vec![],
        };
        let payload = build_telemetry_sync_payload(&snapshot);
        let text = payload.to_string();
        assert!(!text.contains("/secret/path"));
        assert!(!text.contains("data:image"));
        assert_eq!(payload["processes"][0]["name"], "demo");
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn sync_payload_uploads_encrypted_to_mock_server() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut server = mockito::Server::new_async().await;
        let _m = server
            .mock("POST", "/sync")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"ok":true}"#)
            .create_async()
            .await;
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &server.url());
        let payload = serde_json::json!({"kind": "telemetry_snapshot"});
        let result = sync_payload_to_cloud("cn_live_test_key_ok", &payload).await;
        let result = result.expect("sync");
        // Decoded ciphertext bytes: JSON plaintext + 16-byte GCM tag,
        // not the inflated base64 length.
        let plaintext_len = serde_json::to_vec(&payload).expect("serialize").len();
        assert_eq!(result.uploaded_bytes, plaintext_len + 16);
        assert_eq!(result.sha256.len(), 64);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn sync_payload_maps_unauthorized() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut server = mockito::Server::new_async().await;
        let _m = server
            .mock("POST", "/sync")
            .with_status(401)
            .create_async()
            .await;
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &server.url());
        let err = sync_payload_to_cloud(
            "cn_live_bad_key",
            &serde_json::json!({"kind": "telemetry_snapshot"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("invalid or expired"));
    }

    /// Minimal per-connection HTTP server for retry tests: responds with
    /// the given status sequence (one status per request) and closes the
    /// connection so reqwest opens a fresh one per attempt.
    async fn spawn_status_sequence_server_with_body(
        responses: Vec<(u16, &'static str, &'static str)>,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_loop = hits.clone();
        tokio::spawn(async move {
            let mut seq = responses.into_iter();
            while let Ok((mut socket, _)) = listener.accept().await {
                let (status, extra_headers, body) = seq.next().unwrap_or((200, "", "{}"));
                hits_loop.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let _ = socket.read(&mut buf).await;
                    let reason = match status {
                        200 => "OK",
                        400 => "Bad Request",
                        401 => "Unauthorized",
                        408 => "Request Timeout",
                        429 => "Too Many Requests",
                        500 => "Internal Server Error",
                        _ => "Status",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{extra_headers}connection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });
        (format!("http://{addr}"), hits)
    }

    async fn spawn_status_sequence_server(
        statuses: Vec<u16>,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        spawn_status_sequence_server_with_body(
            statuses.into_iter().map(|s| (s, "", "{}")).collect(),
        )
        .await
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn validate_cloud_key_retries_429_then_succeeds() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (base, hits) = spawn_status_sequence_server_with_body(vec![
            (429, "retry-after: 0\r\n", "{}"),
            (200, "", r#"{"plan":"premium","organization":"Acme"}"#),
        ])
        .await;
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &base);
        let result = validate_cloud_key("cn_live_retry_429").await;
        assert!(result.valid, "429 must be retried: {result:?}");
        assert_eq!(result.tier, CloudTier::Premium);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn validate_cloud_key_does_not_retry_401() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (base, hits) = spawn_status_sequence_server(vec![401, 200]).await;
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &base);
        let result = validate_cloud_key("cn_live_bad_401").await;
        assert!(!result.valid);
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "401 must never be retried"
        );
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn sync_retries_429_then_succeeds() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (base, hits) = spawn_status_sequence_server_with_body(vec![
            (429, "retry-after: 0\r\n", "{}"),
            (200, "", "{}"),
        ])
        .await;
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &base);
        let result = sync_payload_to_cloud(
            "cn_live_retry_429",
            &serde_json::json!({"kind": "telemetry_snapshot"}),
        )
        .await;
        assert!(result.is_ok(), "429 must be retried on sync: {result:?}");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn sync_retries_408_then_succeeds() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (base, hits) = spawn_status_sequence_server(vec![408, 200]).await;
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &base);
        let result = sync_payload_to_cloud(
            "cn_live_retry_408",
            &serde_json::json!({"kind": "telemetry_snapshot"}),
        )
        .await;
        assert!(result.is_ok(), "408 must be retried on sync: {result:?}");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn sync_does_not_retry_401_or_400() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (status, expected_msg) in [
            (401, "invalid or expired API key"),
            (400, "API returned status 400"),
        ] {
            let (base, hits) = spawn_status_sequence_server(vec![status, 200]).await;
            let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &base);
            let err = sync_payload_to_cloud(
                "cn_live_no_retry",
                &serde_json::json!({"kind": "telemetry_snapshot"}),
            )
            .await
            .expect_err("client error must fail immediately");
            assert!(
                err.contains(expected_msg),
                "status {status}: unexpected error {err}"
            );
            assert_eq!(
                hits.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "status {status} must never be retried"
            );
        }
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn sync_retries_server_errors_then_succeeds() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (base, hits) = spawn_status_sequence_server(vec![500, 500, 200]).await;
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &base);
        let result = sync_payload_to_cloud(
            "cn_live_retry_ok",
            &serde_json::json!({"kind": "telemetry_snapshot"}),
        )
        .await;
        assert!(
            result.is_ok(),
            "expected success after retries, got {result:?}"
        );
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn sync_gives_up_after_bounded_attempts_on_persistent_server_error() {
        let _guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (base, hits) = spawn_status_sequence_server(vec![500, 500, 500, 500]).await;
        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &base);
        let err = sync_payload_to_cloud(
            "cn_live_retry_fail",
            &serde_json::json!({"kind": "telemetry_snapshot"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("API returned status 500"), "{err}");
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            SYNC_MAX_ATTEMPTS
        );
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn validate_cloud_key_maps_server_error_status() {
        let _cn_api_env_guard = CN_API_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut server = mockito::Server::new_async().await;
        let _m = server
            .mock("GET", "/account")
            .with_status(500)
            .create_async()
            .await;

        let _env = EnvGuard::set("OMNIMON_CN_API_BASE", &server.url());
        let result = validate_cloud_key("cn_live_server_error").await;

        assert!(!result.valid);
        assert!(result.error.unwrap().contains("API returned status"));
    }

    #[test]
    fn detect_tier_does_not_misclassify_substring_pro_or_ambiguous_plans() {
        for plan in [
            "Productivity",
            "Proteus",
            "Nonprofit",
            "Production",
            "Prototype",
        ] {
            let body = serde_json::json!({ "plan": plan });
            assert_eq!(
                detect_tier_from_response(&body),
                CloudTier::Unknown,
                "plan '{plan}' must not match 'pro' by substring"
            );
        }
        assert_eq!(
            detect_tier_from_response(&serde_json::json!({ "plan": "Pro Plan" })),
            CloudTier::Premium
        );
        assert_eq!(
            detect_tier_from_response(&serde_json::json!({ "plan": "free-pro-trial" })),
            CloudTier::Free
        );
        assert_eq!(
            detect_tier_from_response(
                &serde_json::json!({ "subscription": { "plan": "Productivity" } })
            ),
            CloudTier::Unknown
        );
    }
}
