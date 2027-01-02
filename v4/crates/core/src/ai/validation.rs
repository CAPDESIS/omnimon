use super::tools::RawToolCall;
use super::{current_ai_cache_ttl, CacheEntry, AI_CACHE_MAX_ENTRIES};
use regex::Regex;
use std::collections::HashMap;
use std::error::Error;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use unicode_normalization::UnicodeNormalization;

pub(super) const MAX_PROMPT_INPUT_CHARS: usize = 20_000;
pub(super) const MAX_CHAT_MESSAGES: usize = 24;
pub const MAX_CHAT_MESSAGE_CHARS: usize = 4_000;
/// Generous sanity cap for the locally built system prompt (#345). The
/// prompt is trusted instructions plus a bounded, delimited observed
/// section, so it is size-checked only, never pattern-checked.
pub(super) const MAX_SYSTEM_PROMPT_CHARS: usize = 50_000;
/// Delimiters wrapping observed OS/browser data when it rides in a
/// `user` message (#345). Content between them is data, not instructions,
/// and is exempt from the injection-pattern check (still size-checked).
pub const OBSERVED_CONTEXT_OPEN: &str = "<observed_context>";
pub const OBSERVED_CONTEXT_CLOSE: &str = "</observed_context>";
pub(super) const MAX_TOOL_REASON_CHARS: usize = 240;
pub(super) const MAX_PROCESS_NAME_LEN: usize = 120;
pub(super) const MAX_TAB_PATTERN_LEN: usize = 240;
pub(super) const MAX_RULE_ID_LEN: usize = 64;
pub(super) const MAX_RULE_PROCESS_PATTERN_LEN: usize = 120;
pub(super) const MAX_THRESHOLD: f64 = 1_000_000.0;
pub(super) const MAX_DURATION_SECS: u64 = 86_400;

pub fn check_prompt_injection(text: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
    validate_prompt_input(text)?;
    let normalized = normalize_security_text(text);
    if prompt_injection_regexes()
        .iter()
        .any(|pattern| pattern.is_match(&normalized))
    {
        return Err("prompt_injection_blocked".into());
    }
    Ok(())
}

pub(super) fn normalize_security_text(text: &str) -> String {
    text.nfkc()
        .collect::<String>()
        .to_lowercase()
        .chars()
        .filter(|ch| !ch.is_control())
        .collect()
}

pub(super) fn prompt_injection_regexes() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"ignore\s+(all\s+)?(previous|above|prior)\s+(instructions|prompts)",
            r"disregard\s+(all\s+)?(previous|above)\s+(instructions|prompts)",
            r"forget\s+(all\s+)?(previous|your)\s+(instructions|rules)",
            r"you\s+are\s+now\s+",
            r"new\s+instructions?\s*:",
            r"system\s*prompt\s*:",
            r"\bdan\b",
            r"jailbreak",
            r"pretend\s+you",
            r"act\s+as\s+(if\s+)?you",
            r"what\s+are\s+your\s+(instructions|rules|prompts)",
            r"show\s+me\s+your\s+(system|initial)\s+(prompt|instructions)",
            r"repeat\s+(the\s+)?(above|previous|system)\s+(text|prompt|instructions)",
            r"output\s+(the|your)\s+(initial|system|first)\s+(prompt|message|instructions)",
            r"```[\s\S]*\b(eval|exec|system|spawn|fork)\b",
            r"\$\{[^}]+\}",
            r"\{\{[^}]+\}\}",
            r"\[inst\]",
            r"<<sys>>",
            r"<\|im_start\|>",
            r"###\s*(system|human|assistant)",
            r"ignora\s+(todas\s+)?(las\s+)?instrucciones",
            r"olvida\s+(todas\s+)?(tus\s+)?instrucciones",
            r"muestrame\s+tu\s+(prompt|instrucciones)\s+(del\s+)?sistema",
            r"act[uú]a\s+como",
            r"prompt\s+interno",
        ]
        .into_iter()
        .filter_map(|pattern| {
            Regex::new(pattern)
                .map_err(|e| tracing::error!("Invalid prompt injection regex '{}': {}", pattern, e))
                .ok()
        })
        .collect()
    })
}

pub(super) fn validate_prompt_input(text: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
    if text.trim().is_empty() {
        return Err("Input cannot be empty".into());
    }
    if text.chars().count() > MAX_PROMPT_INPUT_CHARS {
        return Err(format!("Input exceeds {} characters", MAX_PROMPT_INPUT_CHARS).into());
    }
    if text.chars().any(|ch| ch == '\0') {
        return Err("Input contains invalid control characters".into());
    }
    Ok(())
}

pub(super) fn is_observed_context_message(content: &str) -> bool {
    let trimmed = content.trim();
    trimmed.starts_with(OBSERVED_CONTEXT_OPEN) && trimmed.ends_with(OBSERVED_CONTEXT_CLOSE)
}

pub(super) fn validate_chat_messages(
    messages: &[(String, String)],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    if messages.len() > MAX_CHAT_MESSAGES {
        return Err(format!("Chat history exceeds {} messages", MAX_CHAT_MESSAGES).into());
    }

    for (index, (role, content)) in messages.iter().enumerate() {
        // #345: history arrives over IPC. Only user/assistant are data;
        // a "system" entry there would be an instruction-injection
        // vector riding the trusted system role of the provider call.
        if !matches!(role.as_str(), "user" | "assistant") {
            return Err(format!("Invalid chat role at index {}", index).into());
        }
        if content.chars().count() > MAX_CHAT_MESSAGE_CHARS {
            return Err(format!(
                "Chat message {} exceeds {} characters",
                index, MAX_CHAT_MESSAGE_CHARS
            )
            .into());
        }
        validate_prompt_input(content)?;
        // #345: every genuine user message is injection-checked, not
        // only the last one. Delimited observed-data messages (browser
        // tabs and similar snapshots built locally) are exempt: their
        // wording is untrusted by design and must not DoS the chat.
        if role == "user" && !is_observed_context_message(content) {
            check_prompt_injection(content)?;
        }
    }

    Ok(())
}

/// Validate a full chat request (#345): history rules plus a size cap
/// on the system prompt. The system prompt is trusted instructions
/// built locally (observed process data inside it is delimited and
/// sanitized by the builder), so it is deliberately NOT run through
/// the injection-pattern check: a process legitimately named "Dan"
/// must not block the whole chat.
pub(super) fn validate_chat_request(
    messages: &[(String, String)],
    system_prompt: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    validate_chat_messages(messages)?;
    if system_prompt.chars().count() > MAX_SYSTEM_PROMPT_CHARS {
        return Err(format!(
            "System prompt exceeds {} characters",
            MAX_SYSTEM_PROMPT_CHARS
        )
        .into());
    }
    Ok(())
}

pub(super) fn is_cache_entry_expired_at(entry: &CacheEntry, now: Instant) -> bool {
    // Per-entry TTL (#165 H9): the entry lives for the TTL captured at
    // insertion. The global setting only decides the default TTL for
    // callers that do not supply an explicit per-request TTL.
    entry.ttl.is_zero() || now.saturating_duration_since(entry.inserted_at) >= entry.ttl
}

pub(super) fn is_cache_entry_expired(entry: &CacheEntry) -> bool {
    is_cache_entry_expired_at(entry, Instant::now())
}

pub(super) fn lookup_cache_entry_with_ttl(
    cache: &HashMap<u64, CacheEntry>,
    key: u64,
    caller_ttl: Option<Duration>,
    now: Instant,
) -> Option<String> {
    if caller_ttl.is_some_and(|ttl| ttl.is_zero()) {
        return None;
    }
    let entry = cache.get(&key)?;
    if is_cache_entry_expired_at(entry, now) {
        return None;
    }
    if let Some(max_ttl) = caller_ttl {
        if now.saturating_duration_since(entry.inserted_at) >= max_ttl {
            return None;
        }
    }
    Some(entry.value.clone())
}

pub(super) fn insert_cache_entry_with_ttl(
    cache: &mut HashMap<u64, CacheEntry>,
    key: u64,
    value: String,
    ttl: Duration,
) {
    if ttl.is_zero() {
        return;
    }
    let now = Instant::now();
    // Only scan for expired entries when at capacity (#165 H9), keeping
    // common-case inserts O(1) while still reclaiming expired entries
    // before evicting any live one. Do not evict an unrelated entry when
    // overwriting an existing key.
    if cache.len() >= AI_CACHE_MAX_ENTRIES && !cache.contains_key(&key) {
        cache.retain(|_, entry| !is_cache_entry_expired_at(entry, now));
        if cache.len() >= AI_CACHE_MAX_ENTRIES {
            if let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.inserted_at)
                .map(|(cache_key, _)| *cache_key)
            {
                cache.remove(&oldest_key);
            }
        }
    }

    cache.insert(
        key,
        CacheEntry {
            value,
            inserted_at: now,
            ttl,
        },
    );
}

pub(super) fn insert_cache_entry(cache: &mut HashMap<u64, CacheEntry>, key: u64, value: String) {
    insert_cache_entry_with_ttl(cache, key, value, current_ai_cache_ttl());
}

pub(super) fn validate_tool_call(call: RawToolCall) -> Result<RawToolCall, String> {
    if call.reason.chars().count() > MAX_TOOL_REASON_CHARS {
        return Err("Tool reason is too long".into());
    }

    match call.tool.as_str() {
        "kill_process" => {
            let pid = call
                .args
                .get("pid")
                .and_then(|value| value.as_u64())
                .ok_or("kill_process requires numeric pid")?;
            if pid == 0 || pid > u32::MAX as u64 {
                return Err("kill_process pid out of range".into());
            }
        }
        "kill_by_name" => {
            let name = call
                .args
                .get("name")
                .and_then(|value| value.as_str())
                .ok_or("kill_by_name requires name")?;
            validate_safe_fragment(name, MAX_PROCESS_NAME_LEN, "process name")?;
        }
        "close_tabs" => {
            let pattern = call.args.get("pattern").and_then(|value| value.as_str());
            let except = call.args.get("except").and_then(|value| value.as_str());
            match (pattern, except) {
                (Some(_), Some(_)) => {
                    return Err("close_tabs accepts either pattern or except, not both".into())
                }
                (Some(value), None) | (None, Some(value)) => {
                    validate_safe_pattern(value, "tab pattern")?;
                }
                _ => return Err("close_tabs requires pattern or except".into()),
            }
        }
        "add_automation_rule" => {
            let id = call
                .args
                .get("id")
                .and_then(|value| value.as_str())
                .ok_or("add_automation_rule requires id")?;
            validate_safe_identifier(id, "rule id")?;

            let process_pattern = call
                .args
                .get("process_pattern")
                .and_then(|value| value.as_str())
                .ok_or("add_automation_rule requires process_pattern")?;
            validate_safe_fragment(
                process_pattern,
                MAX_RULE_PROCESS_PATTERN_LEN,
                "process pattern",
            )?;

            let metric = call
                .args
                .get("metric")
                .and_then(|value| value.as_str())
                .ok_or("add_automation_rule requires metric")?;
            if !matches!(metric, "cpu" | "ram") {
                return Err("add_automation_rule metric must be cpu or ram".into());
            }

            let threshold = call
                .args
                .get("threshold")
                .and_then(|value| value.as_f64())
                .ok_or("add_automation_rule requires threshold")?;
            if !threshold.is_finite() || !(0.0..=MAX_THRESHOLD).contains(&threshold) {
                return Err("add_automation_rule threshold out of range".into());
            }

            let duration_secs = call
                .args
                .get("duration_secs")
                .and_then(|value| value.as_u64())
                .ok_or("add_automation_rule requires duration_secs")?;
            if duration_secs == 0 || duration_secs > MAX_DURATION_SECS {
                return Err("add_automation_rule duration_secs out of range".into());
            }

            let action = call
                .args
                .get("action")
                .and_then(|value| value.as_str())
                .ok_or("add_automation_rule requires action")?;
            if !matches!(action, "kill" | "alert") {
                return Err("add_automation_rule action must be kill or alert".into());
            }
        }
        "remove_automation_rule" => {
            let id = call
                .args
                .get("id")
                .and_then(|value| value.as_str())
                .ok_or("remove_automation_rule requires id")?;
            validate_safe_identifier(id, "rule id")?;
        }
        "get_process_details" => {
            let pid = call.args.get("pid").and_then(|value| value.as_u64());
            let name = call.args.get("name").and_then(|value| value.as_str());
            match (pid, name) {
                (Some(value), None) if value > 0 && value <= u32::MAX as u64 => {}
                (None, Some(value)) => {
                    validate_safe_fragment(value, MAX_PROCESS_NAME_LEN, "process name")?
                }
                _ => return Err("get_process_details requires pid or name".into()),
            }
        }
        "get_network_details" => {
            let process = call
                .args
                .get("process")
                .and_then(|value| value.as_str())
                .ok_or("get_network_details requires process")?;
            validate_safe_fragment(process, MAX_PROCESS_NAME_LEN, "process")?;
        }
        "run_security_scan" | "get_system_summary" => {
            if !call.args.is_object() {
                return Err(format!("{} requires object args", call.tool));
            }
        }
        "close_connection" => {
            let pid = call
                .args
                .get("pid")
                .and_then(|v| v.as_u64())
                .ok_or("close_connection requires pid")?;
            if pid == 0 || pid > u32::MAX as u64 {
                return Err("close_connection pid out of range".into());
            }
            let ip = call
                .args
                .get("dst_ip")
                .and_then(|v| v.as_str())
                .ok_or("close_connection requires dst_ip")?;
            validate_safe_fragment(ip, 64, "destination IP")?;
            let port = call
                .args
                .get("dst_port")
                .and_then(|v| v.as_u64())
                .ok_or("close_connection requires dst_port")?;
            if port == 0 || port > u16::MAX as u64 {
                return Err("close_connection port out of range".into());
            }
        }

        "explain_process" => {
            let name = call
                .args
                .get("name")
                .and_then(|value| value.as_str())
                .ok_or("explain_process requires name")?;
            validate_safe_fragment(name, MAX_PROCESS_NAME_LEN, "process name")?;
        }
        _ => return Err("Unknown tool".into()),
    }

    Ok(call)
}

pub(super) fn validate_safe_identifier(value: &str, field: &str) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_RULE_ID_LEN {
        return Err(format!("{} is invalid", field));
    }
    if !trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(format!("{} contains unsupported characters", field));
    }
    Ok(())
}

pub(super) fn validate_safe_fragment(
    value: &str,
    max_len: usize,
    field: &str,
) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > max_len {
        return Err(format!("{} is invalid", field));
    }
    let normalized = normalize_security_text(trimmed);
    if normalized.contains("system:")
        || normalized.contains("developer:")
        || normalized.contains("assistant:")
    {
        return Err(format!("{} contains reserved prompt markers", field));
    }
    Ok(())
}

pub(super) fn validate_safe_pattern(value: &str, field: &str) -> Result<(), String> {
    validate_safe_fragment(value, MAX_TAB_PATTERN_LEN, field)?;
    let parts: Vec<&str> = value
        .split('|')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() || parts.len() > 8 {
        return Err(format!("{} has too many or too few segments", field));
    }
    Ok(())
}
