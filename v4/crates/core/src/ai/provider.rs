use crate::credential_store::keyring_entry;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::future::Future;
use std::time::Duration;

pub(super) const MAX_RETRIES: u32 = 1;
pub(super) const INITIAL_BACKOFF_MS: u64 = 500;
pub(super) const REQUEST_TIMEOUT_SECS: u64 = 60;
/// Upper bound honoured for a provider-supplied `Retry-After` (seconds).
pub(super) const MAX_RETRY_AFTER_SECS: u64 = 5;

// --- API URLs ---
pub(super) const API_URL_OPENROUTER: &str = "https://openrouter.ai/api/v1/chat/completions";
pub(super) const API_URL_GEMINI: &str =
    "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions";
pub(super) const API_URL_ANTHROPIC: &str = "https://api.anthropic.com/v1/messages";
pub(super) const API_URL_OLLAMA: &str = "http://localhost:11434/v1/chat/completions";
pub(super) const OLLAMA_TAGS_URL: &str = "http://localhost:11434/api/tags";

// --- Keyring service names ---
pub(super) const KEYRING_SERVICE_OPENROUTER: &str = "omnimon_openrouter";
pub(super) const KEYRING_SERVICE_GEMINI: &str = "omnimon_gemini";
pub(super) const KEYRING_SERVICE_ANTHROPIC: &str = "omnimon_anthropic";
pub(super) const KEYRING_SERVICE_OLLAMA: &str = "omnimon_ollama";
pub(super) const KEYRING_USER: &str = "ai_api_key";

// --- OpenRouter headers ---
pub(super) const OPENROUTER_REFERER: &str = "https://github.com/CAPDESIS/omnimon";
pub(super) const OPENROUTER_TITLE: &str = "OmniMon";

// --- Anthropic protocol version ---
pub(super) const ANTHROPIC_VERSION: &str = "2023-06-01";

// --- Max tokens ---
pub(super) const MAX_TOKENS_ANALYSIS: u32 = 4096;
pub(super) const MAX_TOKENS_CONTEXT: u32 = 2048;
pub(super) const MAX_TOKENS_CHAT: u32 = 2048;
pub(super) const MAX_TOKENS_VALIDATION: u32 = 1;

// --- Validation model names ---
pub(super) const VALIDATION_MODEL_ANTHROPIC: &str = "claude-haiku-4-5-20251001";
pub(super) const VALIDATION_MODEL_OPENROUTER: &str = "meta-llama/llama-3.2-3b-instruct:free";
pub(super) const VALIDATION_MODEL_GEMINI: &str = "gemini-2.0-flash";
pub(super) const DEFAULT_MODEL_OLLAMA: &str = "llama3.2";

// --- Byte conversion constants ---
pub(super) const BYTES_PER_GB: f64 = 1_073_741_824.0;
pub(super) const BYTES_PER_MB: f64 = 1_048_576.0;

/// Supported AI backend providers for process analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiProvider {
    OpenRouter,
    Gemini,
    Anthropic,
    Ollama,
}

impl AiProvider {
    pub fn keyring_service(&self) -> &'static str {
        match self {
            AiProvider::OpenRouter => KEYRING_SERVICE_OPENROUTER,
            AiProvider::Gemini => KEYRING_SERVICE_GEMINI,
            AiProvider::Anthropic => KEYRING_SERVICE_ANTHROPIC,
            AiProvider::Ollama => KEYRING_SERVICE_OLLAMA,
        }
    }

    pub fn api_url(&self) -> &'static str {
        match self {
            AiProvider::OpenRouter => API_URL_OPENROUTER,
            AiProvider::Gemini => API_URL_GEMINI,
            AiProvider::Anthropic => API_URL_ANTHROPIC,
            AiProvider::Ollama => API_URL_OLLAMA,
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            AiProvider::OpenRouter => "OpenRouter",
            AiProvider::Gemini => "Gemini",
            AiProvider::Anthropic => "Anthropic",
            AiProvider::Ollama => "Ollama (Local)",
        }
    }

    /// Returns true if this provider requires an API key.
    pub fn requires_api_key(&self) -> bool {
        !matches!(self, AiProvider::Ollama)
    }

    /// Default model identifier for this provider.
    pub fn default_model(&self) -> &'static str {
        match self {
            AiProvider::OpenRouter => VALIDATION_MODEL_OPENROUTER,
            AiProvider::Gemini => VALIDATION_MODEL_GEMINI,
            AiProvider::Anthropic => VALIDATION_MODEL_ANTHROPIC,
            AiProvider::Ollama => DEFAULT_MODEL_OLLAMA,
        }
    }
}

/// Validates an env-provided base URL that will receive an API key in the
/// `Authorization` header (#341). The override comes from the process
/// environment, which a contaminated launch (LaunchAgent, wrapper, local
/// CI) controls: without this check `http://…` shipped the key in clear
/// text and any host could harvest it. Rules: `https` always; `http` only
/// to a loopback host (local Ollama, test doubles); embedded credentials
/// rejected; every other scheme rejected. Shared with `cloud_api_base`.
pub(crate) fn validate_key_bearing_url(raw: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|e| format!("URL no válida: {e}"))?;
    let host = url.host_str().unwrap_or("").trim();
    if host.is_empty() {
        return Err("URL sin host".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URL con credenciales embebidas".to_string());
    }
    // WHATWG URLs serialise IPv6 hosts bracketed ("[::1]"); strip the
    // brackets before classifying the literal.
    let host_bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let loopback = host_bare.eq_ignore_ascii_case("localhost")
        || host_bare
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    match url.scheme() {
        "https" => Ok(()),
        "http" if loopback => Ok(()),
        "http" => {
            Err("http:// solo se permite en loopback para URLs que reciben API keys".to_string())
        }
        other => Err(format!(
            "esquema «{other}» no permitido para URLs que reciben API keys"
        )),
    }
}

/// Resolves an env URL override for requests that carry an API key,
/// validating it first (#341): a rejected override falls back to the
/// provider's built-in URL and is logged without key material; an accepted
/// override is logged too, so a tampered environment leaves a trace.
pub(super) fn resolve_api_url(provider: AiProvider) -> String {
    let env_key = match provider {
        AiProvider::OpenRouter => "OMNIMON_OPENROUTER_API_URL",
        AiProvider::Gemini => "OMNIMON_GEMINI_API_URL",
        AiProvider::Anthropic => "OMNIMON_ANTHROPIC_API_URL",
        AiProvider::Ollama => "OMNIMON_OLLAMA_API_URL",
    };
    let raw = match std::env::var(env_key) {
        Ok(v) if !v.trim().is_empty() => v,
        _ => return provider.api_url().to_string(),
    };
    match validate_key_bearing_url(&raw) {
        Ok(()) => {
            tracing::warn!("[env-url] override activo: {env_key}");
            raw
        }
        Err(reason) => {
            tracing::warn!(
                "[env-url] override rechazado: {env_key} ({reason}); uso la URL del proveedor"
            );
            provider.api_url().to_string()
        }
    }
}

impl std::str::FromStr for AiProvider {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "openrouter" => Ok(AiProvider::OpenRouter),
            "openai" => Err(
                "AI provider 'openai' was removed; use 'openrouter' with an openai/... model"
                    .to_string(),
            ),
            "gemini" => Ok(AiProvider::Gemini),
            "anthropic" => Ok(AiProvider::Anthropic),
            "ollama" => Ok(AiProvider::Ollama),
            _ => Err(format!("Unknown AI provider: {s}")),
        }
    }
}

/// Persists an API key for the given provider in the OS keyring.
pub fn save_api_key(provider: AiProvider, key: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
    let entry = keyring_entry(provider.keyring_service(), KEYRING_USER)?;
    entry.set_password(key)?;
    Ok(())
}

pub(super) fn normalize_api_key(key: &str) -> Result<String, Box<dyn Error + Send + Sync>> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err("API key cannot be empty".into());
    }
    Ok(trimmed.to_string())
}

pub(super) async fn save_api_key_validated_impl<V, VFut, S>(
    key: &str,
    validate: V,
    save: S,
) -> Result<(), Box<dyn Error + Send + Sync>>
where
    V: FnOnce(String) -> VFut,
    VFut: Future<Output = Result<(), Box<dyn Error + Send + Sync>>>,
    S: FnOnce(String) -> Result<(), Box<dyn Error + Send + Sync>>,
{
    let normalized = normalize_api_key(key)?;
    validate(normalized.clone()).await?;
    save(normalized)?;
    Ok(())
}

/// Validates the API key with a lightweight ping request, then saves it to the keyring.
pub async fn save_api_key_with_ping(
    provider: AiProvider,
    model: &str,
    key: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    save_api_key_validated_impl(
        key,
        |normalized| async move { validate_api_key(provider, model, &normalized).await },
        |normalized| save_api_key(provider, &normalized),
    )
    .await
}

/// Retrieves the stored API key for the given provider from the OS keyring.
pub fn get_api_key(provider: AiProvider) -> Result<String, Box<dyn Error + Send + Sync>> {
    let entry = keyring_entry(provider.keyring_service(), KEYRING_USER)?;
    Ok(entry.get_password()?)
}

/// Presence classification for a provider API key (#150): distinguishes
/// "nothing saved" from "keyring broken/locked" so callers never have to
/// treat a denied keyring as a missing key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiKeyStatus {
    Present,
    Missing,
    Unavailable,
}

/// Classify a keyring read result. Pure: no keyring access, no network.
pub fn classify_api_key_result(result: &Result<String, keyring_core::Error>) -> ApiKeyStatus {
    match result {
        Ok(_) => ApiKeyStatus::Present,
        Err(keyring_core::Error::NoEntry) => ApiKeyStatus::Missing,
        Err(_) => ApiKeyStatus::Unavailable,
    }
}

/// Probe the OS keyring for a provider key status (local only, no network).
/// Providers that need no key (Ollama) report `Present` via
/// `requires_api_key` so status stays aligned with `check_api_key`.
pub fn api_key_status(provider: AiProvider) -> ApiKeyStatus {
    if !provider.requires_api_key() {
        return ApiKeyStatus::Present;
    }
    match keyring_entry(provider.keyring_service(), KEYRING_USER) {
        Ok(entry) => classify_api_key_result(&entry.get_password()),
        Err(_) => ApiKeyStatus::Unavailable,
    }
}

// ---------------------------------------------------------------------------
// Header helpers
// ---------------------------------------------------------------------------

/// Adds Anthropic-specific headers (x-api-key, version, content-type) to a request.
pub(super) fn add_anthropic_headers(
    req: reqwest::RequestBuilder,
    api_key: &str,
) -> reqwest::RequestBuilder {
    req.header("x-api-key", api_key)
        .header("anthropic-version", ANTHROPIC_VERSION)
        .header("content-type", "application/json")
}

/// Adds OpenRouter-specific headers (Referer, X-Title) to a request.
pub(super) fn add_openrouter_headers(req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    req.header("HTTP-Referer", OPENROUTER_REFERER)
        .header("X-Title", OPENROUTER_TITLE)
}

/// Checks a response status and returns an error string for non-success responses.
/// On success, returns the response body as a `String`.
pub(super) async fn check_response_status(
    resp: reqwest::Response,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    let status = resp.status();
    if !status.is_success() {
        let body_text = resp
            .text()
            .await
            .unwrap_or_else(|e| format!("<failed to read error body: {e}>"));
        return Err(format!(
            "AI request failed (status {}): {}",
            status.as_u16(),
            body_text.chars().take(200).collect::<String>()
        )
        .into());
    }
    Ok(resp.text().await?)
}

/// Validate an API key by making a lightweight test request to the provider.
pub async fn validate_api_key(
    provider: AiProvider,
    _model: &str,
    key: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let client = build_client_for(provider)?;
    let url = resolve_api_url(provider);

    // Ollama: just check that the server is reachable (no API key needed)
    if provider == AiProvider::Ollama {
        let resp = client.get(ollama_tags_url()).send().await.map_err(
            |_| -> Box<dyn Error + Send + Sync> {
                "Ollama is not running — start it with `ollama serve`".into()
            },
        )?;
        if !resp.status().is_success() {
            return Err("Ollama server returned an error".into());
        }
        return Ok(());
    }

    let mut resp = match provider {
        AiProvider::Anthropic => {
            let body = format!(
                r#"{{"model":"{}","max_tokens":{},"messages":[{{"role":"user","content":"hi"}}]}}"#,
                VALIDATION_MODEL_ANTHROPIC, MAX_TOKENS_VALIDATION
            );
            // Shared retry layer (#165 H2): a transient 5xx/timeout on key
            // validation no longer fails the save outright.
            send_with_retry(|| {
                add_anthropic_headers(client.post(url.as_str()), key).body(body.clone())
            })
            .await?
        }
        AiProvider::OpenRouter => {
            let body = format!(
                r#"{{"model":"{}","max_tokens":{},"messages":[{{"role":"user","content":"hi"}}]}}"#,
                VALIDATION_MODEL_OPENROUTER, MAX_TOKENS_VALIDATION
            );
            send_with_retry(|| {
                let req = client
                    .post(url.as_str())
                    .header("Authorization", format!("Bearer {}", key))
                    .header("Content-Type", "application/json");
                add_openrouter_headers(req).body(body.clone())
            })
            .await?
        }
        AiProvider::Gemini => {
            let body = format!(
                r#"{{"model":"{}","max_tokens":{},"messages":[{{"role":"user","content":"hi"}}]}}"#,
                VALIDATION_MODEL_GEMINI, MAX_TOKENS_VALIDATION
            );
            send_with_retry(|| {
                client
                    .post(url.as_str())
                    .header("Authorization", format!("Bearer {}", key))
                    .header("Content-Type", "application/json")
                    .body(body.clone())
            })
            .await?
        }
        AiProvider::Ollama => {
            // Unreachable: Ollama returns early above (no key to validate).
            // Kept for exhaustiveness; no network I/O happens here.
            return Ok(());
        }
    };

    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err("Invalid API key — authentication failed".into());
    }
    if status == reqwest::StatusCode::BAD_REQUEST {
        // Some providers report an invalid key as 400 instead of 401/403.
        // Inspect a bounded prefix of the body: auth-shaped errors reject,
        // anything else (unknown model, bad parameters) means the key
        // itself authenticated fine.
        let mut body: Vec<u8> = Vec::new();
        while body.len() < 8192 {
            match resp.chunk().await {
                Ok(Some(chunk)) => body.extend_from_slice(&chunk),
                _ => break,
            }
        }
        let text = String::from_utf8_lossy(&body).to_ascii_lowercase();
        if text.contains("api_key_invalid")
            || text.contains("invalid_api_key")
            || text.contains("invalid api key")
            || text.contains("authentication")
        {
            return Err("Invalid API key — authentication failed".into());
        }
        return Ok(());
    }
    // 404/408/429/5xx/...: neither the key nor the service is proven, so
    // the key must not be persisted on the back of this response.
    Err(format!(
        "API key validation inconclusive (status {}): the provider did not confirm the key; not saved",
        status.as_u16()
    )
    .into())
}

/// True when `url` points at a loopback host (localhost / 127.0.0.1 / ::1).
pub(super) fn is_loopback_url(url: &str) -> bool {
    match reqwest::Url::parse(url) {
        // host_str() keeps the brackets of an IPv6 literal ("[::1]").
        Ok(u) => matches!(
            u.host_str()
                .map(|h| h.trim_start_matches('[').trim_end_matches(']')),
            Some("localhost" | "127.0.0.1" | "::1")
        ),
        Err(_) => false,
    }
}

/// Builds the HTTP client for `provider`: loopback destinations (local
/// Ollama, local mocks) bypass any HTTP(S)_PROXY from the environment
/// (#361), while external providers keep honoring it.
pub(super) fn build_client_for(
    provider: AiProvider,
) -> Result<Client, Box<dyn Error + Send + Sync>> {
    let mut builder = Client::builder().timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS));
    if is_loopback_url(&resolve_api_url(provider)) {
        builder = builder.no_proxy();
    }
    Ok(builder.build()?)
}

/// Derives the Ollama tags endpoint from the resolved Ollama origin, so
/// `OMNIMON_OLLAMA_API_URL` overrides are honored (#361).
pub(super) fn ollama_tags_url() -> String {
    match reqwest::Url::parse(&resolve_api_url(AiProvider::Ollama)) {
        Ok(u) => {
            // host_str() already brackets an IPv6 literal; wrapping it again
            // produced "[[::1]]" (#361).
            let host = u.host_str().unwrap_or("localhost");
            let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
            format!("{}://{}{}/api/tags", u.scheme(), host, port)
        }
        Err(_) => OLLAMA_TAGS_URL.to_string(),
    }
}

pub(super) async fn send_with_retry(
    request_builder: impl Fn() -> reqwest::RequestBuilder,
) -> Result<reqwest::Response, Box<dyn Error + Send + Sync>> {
    let mut backoff = INITIAL_BACKOFF_MS;
    for attempt in 0..=MAX_RETRIES {
        let resp = request_builder().send().await;
        let mut retry_delay: Option<Duration> = None;
        match resp {
            Ok(r) => {
                let status = r.status();
                // 429/408 are client errors but transient: retry them
                // like server errors instead of returning them at once.
                let retryable_client_error = status == reqwest::StatusCode::TOO_MANY_REQUESTS
                    || status == reqwest::StatusCode::REQUEST_TIMEOUT;
                if status.is_success() || (status.is_client_error() && !retryable_client_error) {
                    return Ok(r);
                }
                // Server error or rate limit — retry
                if attempt == MAX_RETRIES {
                    return Err(format!(
                        "AI service unavailable after {} retries (status {})",
                        MAX_RETRIES,
                        status.as_u16()
                    )
                    .into());
                }
                if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                    retry_delay = r
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.trim().parse::<u64>().ok())
                        .map(|secs| Duration::from_secs(secs.min(MAX_RETRY_AFTER_SECS)));
                }
            }
            Err(e) => {
                // The URL of a custom endpoint may carry a token.
                let e = e.without_url();
                tracing::warn!("[ai-retry] attempt {attempt}/{MAX_RETRIES} network error: {e}");
                if attempt == MAX_RETRIES {
                    return Err(Box::new(e));
                }
            }
        }
        tokio::time::sleep(retry_delay.unwrap_or_else(|| Duration::from_millis(backoff))).await;
        backoff *= 2;
    }
    Err("Unexpected exit from retry loop".into())
}
