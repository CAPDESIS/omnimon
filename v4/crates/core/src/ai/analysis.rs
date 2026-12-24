use super::provider::{
    add_anthropic_headers, add_openrouter_headers, build_client_for, check_response_status,
    get_api_key, resolve_api_url, send_with_retry, AiProvider, MAX_TOKENS_ANALYSIS,
    MAX_TOKENS_CONTEXT,
};
use super::validation::{
    check_prompt_injection, insert_cache_entry, is_cache_entry_expired, validate_prompt_input,
};
use super::{calculate_hash, get_ai_cache};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::error::Error;

/// An AI-generated suggestion to close a specific process, with a human-readable reason.
#[derive(Serialize, Deserialize, Debug)]
pub struct ProcessSuggestion {
    pub pid: u32,
    pub name: String,
    pub reason: String,
}

/// Sends the running process list to the AI provider and returns kill suggestions.
pub async fn analyze_with_ai(
    provider: AiProvider,
    model: &str,
    processes_json: &str,
    profile: &str,
) -> Result<Vec<ProcessSuggestion>, Box<dyn Error + Send + Sync>> {
    let api_key = get_api_key(provider)?;
    analyze_with_ai_key(provider, model, processes_json, profile, &api_key).await
}

/// Like `analyze_with_ai` but accepts an explicit API key (for Tauri Store fallback).
pub async fn analyze_with_ai_key(
    provider: AiProvider,
    model: &str,
    processes_json: &str,
    profile: &str,
    api_key: &str,
) -> Result<Vec<ProcessSuggestion>, Box<dyn Error + Send + Sync>> {
    validate_prompt_input(profile)?;
    validate_prompt_input(processes_json)?;
    check_prompt_injection(profile)?;
    check_prompt_injection(processes_json)?;

    // Same cache as context/chat (#144): identical analysis inputs within
    // the TTL skip the network entirely. Key covers provider/model/inputs.
    let cache_key = calculate_hash(&(provider as u8, model, processes_json, profile));
    if let Ok(cache) = get_ai_cache().read() {
        if let Some(hit) = cache.get(&cache_key) {
            if !is_cache_entry_expired(hit) {
                if let Ok(cached) = serde_json::from_str::<Vec<ProcessSuggestion>>(&hit.value) {
                    return Ok(cached);
                }
            }
        }
    }

    let client = build_client_for(provider)?;

    let prompt = format!(
        "You are OmniMon, a system optimization assistant. The user's current profile is: {}. \
        Analyze these running processes and suggest which ones should be safely closed to free up resources. \
        For browser helper/renderer processes, explain which type of activity likely causes the resource usage. \
        Return ONLY a JSON array of objects with 'pid' (number), 'name' (string), and 'reason' (string) keys. No markdown, no explanations.\n\nProcesses:\n{}",
        profile, processes_json
    );

    let suggestions = if provider == AiProvider::Anthropic {
        analyze_anthropic(&client, api_key, model, &prompt).await?
    } else {
        // OpenAI-compatible endpoint (OpenRouter, Gemini)
        let body = serde_json::json!({
            "model": model,
            "max_tokens": MAX_TOKENS_ANALYSIS,
            "messages": [
                {
                    "role": "system",
                    "content": "You are a helpful assistant that returns strictly raw JSON arrays of suggestions."
                },
                {
                    "role": "user",
                    "content": prompt
                }
            ]
        });

        let resp = send_with_retry(|| {
            let mut req = client
                .post(resolve_api_url(provider))
                .header("Authorization", format!("Bearer {}", api_key));
            if provider == AiProvider::OpenRouter {
                req = add_openrouter_headers(req);
            }
            req.json(&body)
        })
        .await?;

        let resp_text = check_response_status(resp).await?;
        let resp_json: serde_json::Value = serde_json::from_str(&resp_text)
            .map_err(|e| format!("Invalid JSON from AI provider: {e}"))?;

        let content = resp_json["choices"][0]["message"]["content"]
            .as_str()
            .ok_or("Invalid response format")?;

        parse_suggestions(content)?
    };

    if let Ok(serialized) = serde_json::to_string(&suggestions) {
        if let Ok(mut cache) = get_ai_cache().write() {
            insert_cache_entry(&mut cache, cache_key, serialized);
        }
    }
    Ok(suggestions)
}

pub(super) async fn analyze_anthropic(
    client: &Client,
    api_key: &str,
    model: &str,
    prompt: &str,
) -> Result<Vec<ProcessSuggestion>, Box<dyn Error + Send + Sync>> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": MAX_TOKENS_ANALYSIS,
        "system": "You are a helpful assistant that returns strictly raw JSON arrays of suggestions.",
        "messages": [
            {
                "role": "user",
                "content": prompt
            }
        ]
    });

    let resp = send_with_retry(|| {
        add_anthropic_headers(client.post(resolve_api_url(AiProvider::Anthropic)), api_key)
            .json(&body)
    })
    .await?;

    let resp_text = check_response_status(resp).await?;
    let resp_json: serde_json::Value = serde_json::from_str(&resp_text)
        .map_err(|e| format!("Invalid JSON from AI provider: {e}"))?;

    let content = resp_json["content"][0]["text"]
        .as_str()
        .ok_or("Invalid Anthropic response format")?;

    parse_suggestions(content)
}

/// Free-form AI analysis: send context, get back plain text insight.
pub async fn analyze_context(
    provider: AiProvider,
    model: &str,
    context: &str,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    let api_key = get_api_key(provider)?;
    analyze_context_key(provider, model, context, &api_key).await
}

/// Like `analyze_context` but accepts an explicit API key (for Tauri Store fallback).
pub async fn analyze_context_key(
    provider: AiProvider,
    model: &str,
    context: &str,
    api_key: &str,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    check_prompt_injection(context)?;

    let cache_key = calculate_hash(&(provider as u8, model, context));
    if let Ok(cache) = get_ai_cache().read() {
        if let Some(cached_response) = cache.get(&cache_key) {
            if !is_cache_entry_expired(cached_response) {
                return Ok(cached_response.value.clone());
            }
        }
    }

    let client = build_client_for(provider)?;

    let system_msg = "You are OmniMon, a cross-platform system monitor assistant. Analyze the given process and browser tab information. If the process is a browser renderer/helper, use the tab context to explain which tab or site it likely belongs to. Provide concise, actionable insights: what the process does, whether it's safe to close, memory impact, and any recommendations. Use short paragraphs. Be direct.";

    let result_text = if provider == AiProvider::Anthropic {
        let body = serde_json::json!({
            "model": model,
            "max_tokens": MAX_TOKENS_CONTEXT,
            "system": system_msg,
            "messages": [{ "role": "user", "content": context }]
        });
        let resp = send_with_retry(|| {
            add_anthropic_headers(client.post(resolve_api_url(AiProvider::Anthropic)), api_key)
                .json(&body)
        })
        .await?;
        let resp_text = check_response_status(resp).await?;
        let resp_json: serde_json::Value = serde_json::from_str(&resp_text)
            .map_err(|e| format!("Invalid JSON from AI provider: {e}"))?;
        let text_res: Result<String, Box<dyn Error + Send + Sync>> = resp_json["content"][0]
            ["text"]
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| "Invalid Anthropic response format".into());
        text_res?
    } else {
        // OpenAI-compatible
        let body = serde_json::json!({
            "model": model,
            "max_tokens": MAX_TOKENS_CONTEXT,
            "messages": [
                { "role": "system", "content": system_msg },
                { "role": "user", "content": context }
            ]
        });
        let resp = send_with_retry(|| {
            let mut req = client
                .post(resolve_api_url(provider))
                .header("Authorization", format!("Bearer {api_key}"));
            if provider == AiProvider::OpenRouter {
                req = add_openrouter_headers(req);
            }
            req.json(&body)
        })
        .await?;
        let resp_text = check_response_status(resp).await?;
        let resp_json: serde_json::Value = serde_json::from_str(&resp_text)
            .map_err(|e| format!("Invalid JSON from AI provider: {e}"))?;
        let text_res: Result<String, Box<dyn Error + Send + Sync>> = resp_json["choices"][0]
            ["message"]["content"]
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| "Invalid response format".into());
        text_res?
    };

    if let Ok(mut cache) = get_ai_cache().write() {
        insert_cache_entry(&mut cache, cache_key, result_text.clone());
    }

    Ok(result_text)
}

// ---------------------------------------------------------------------------
// Interactive Chat with Tool Calling
// ---------------------------------------------------------------------------

pub(super) fn parse_suggestions(
    content: &str,
) -> Result<Vec<ProcessSuggestion>, Box<dyn Error + Send + Sync>> {
    let content_clean = content
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();

    let suggestions: Vec<ProcessSuggestion> = serde_json::from_str(content_clean)?;
    Ok(suggestions)
}
