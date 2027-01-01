//! Artificial Intelligence integration module. Handles communication with various LLM providers (OpenRouter, Anthropic, Gemini, Ollama) for predictive system optimization and context analysis.
//! Fleet rule: no direct OpenAI API usage. OpenAI models are reached through OpenRouter (`openai/...` slugs).

mod analysis;
mod chat;
mod provider;
mod redaction;
mod sse;
#[cfg(test)]
mod tests;
mod tools;
mod validation;

pub use analysis::{
    analyze_context, analyze_context_key, analyze_with_ai, analyze_with_ai_key, ProcessSuggestion,
};
pub use chat::{
    build_chat_system_prompt, build_chat_system_prompt_with_privacy, chat_with_tools,
    chat_with_tools_streaming, with_chat_language,
};
pub(crate) use provider::validate_key_bearing_url;
pub use provider::{
    api_key_status, classify_api_key_result, get_api_key, save_api_key, save_api_key_with_ping,
    validate_api_key, AiProvider, ApiKeyStatus,
};
pub use redaction::{
    redact_context_json, redact_hostname_or_ip, redact_path, redact_process_name, redact_tab_title,
    redact_url, strip_observed_tags,
};
pub(crate) use redaction::{redact_host_value, scrub_free_text};
pub(crate) use tools::pseudonym;
pub use tools::{execute_tool_call, ChatResponse, RawToolCall, ToolResult};
pub use validation::{
    check_prompt_injection, MAX_CHAT_MESSAGE_CHARS, OBSERVED_CONTEXT_CLOSE, OBSERVED_CONTEXT_OPEN,
};

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

const DEFAULT_AI_CACHE_TTL_SECS: u64 = 300;
const AI_CACHE_MAX_ENTRIES: usize = 128;

static AI_CACHE: OnceLock<RwLock<HashMap<u64, CacheEntry>>> = OnceLock::new();
static AI_CACHE_TTL_SECS: AtomicU64 = AtomicU64::new(DEFAULT_AI_CACHE_TTL_SECS);

#[derive(Debug, Clone)]
struct CacheEntry {
    value: String,
    inserted_at: Instant,
    /// TTL captured at insertion time (either explicitly by the caller or
    /// from the default set via [`set_ai_cache_ttl_minutes`]). A later
    /// call with a different TTL must not retroactively expire entries
    /// stored under their own TTL (#165 H9).
    ttl: Duration,
}

fn get_ai_cache() -> &'static RwLock<HashMap<u64, CacheEntry>> {
    AI_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn calculate_hash<T: Hash>(t: &T) -> u64 {
    let mut s = DefaultHasher::new();
    t.hash(&mut s);
    s.finish()
}

pub fn set_ai_cache_ttl_minutes(minutes: u64) {
    AI_CACHE_TTL_SECS.store(minutes.saturating_mul(60), Ordering::Relaxed);
}

pub fn get_ai_cache_ttl_minutes() -> u64 {
    AI_CACHE_TTL_SECS.load(Ordering::Relaxed) / 60
}

pub fn clear_ai_cache() {
    if let Ok(mut cache) = get_ai_cache().write() {
        cache.clear();
    }
}

fn current_ai_cache_ttl() -> Duration {
    Duration::from_secs(AI_CACHE_TTL_SECS.load(Ordering::Relaxed))
}
