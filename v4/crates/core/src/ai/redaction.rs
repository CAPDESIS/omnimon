use super::tools::pseudonym;

/// Redact a process name for LLM consumption when privacy mode is enabled.
///
/// The redacted form is a stable pseudonymous token derived from a hash of
/// the original name. Same name → same token across calls, so the LLM can
/// still reason about "process X appears multiple times" without ever seeing
/// the real identifier. If `privacy_mode` is false, the name is returned
/// unchanged.
///
/// The hash is [`DefaultHasher`] (siphash 1-3): adequate for a stable short
/// pseudonym, and explicitly *not* a cryptographic commitment — the goal is
/// privacy from the LLM provider, not resistance against a local attacker
/// who already has `ps` access.
pub fn redact_process_name(name: &str, privacy_mode: bool) -> String {
    if !privacy_mode {
        return name.to_string();
    }
    format!("process_{:06x}", pseudonym(name))
}

/// Redact an executable or filesystem path when privacy mode is enabled.
/// Preserves the extension so the LLM can still reason about file types
/// (`.app` vs `.py` vs `.sh`), but replaces the full path with a token.
pub fn redact_path(path: &str, privacy_mode: bool) -> String {
    if !privacy_mode {
        return path.to_string();
    }
    let token = pseudonym(path);
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    if ext.is_empty() {
        format!("path_{:06x}", token)
    } else {
        format!("path_{:06x}.{}", token, ext)
    }
}

/// Redact a URL when privacy mode is enabled. The scheme (http vs https) is
/// preserved so the LLM can still distinguish secure from insecure endpoints,
/// but the host, path, and query string are all collapsed into a token.
pub fn redact_url(url: &str, privacy_mode: bool) -> String {
    if !privacy_mode {
        return url.to_string();
    }
    let token = pseudonym(url);
    let scheme = if url.starts_with("https://") {
        "https"
    } else if url.starts_with("http://") {
        "http"
    } else if url.starts_with("file://") {
        "file"
    } else {
        "url"
    };
    format!("{}://redacted-{:06x}", scheme, token)
}

/// Redact a browser tab title when privacy mode is enabled. Tab titles often
/// leak document names, ticket numbers, or customer identifiers.
pub fn redact_tab_title(title: &str, privacy_mode: bool) -> String {
    if !privacy_mode {
        return title.to_string();
    }
    format!("tab_{:06x}", pseudonym(title))
}

/// Redact an IPv4/IPv6 literal or hostname. Keeps RFC 1918 / loopback /
/// link-local traffic as `<lan>` (not sensitive; helps the LLM reason about
/// traffic topology). External IPs and hostnames collapse to per-value
/// tokens.
pub fn redact_hostname_or_ip(value: &str, privacy_mode: bool) -> String {
    if !privacy_mode {
        return value.to_string();
    }
    if value.is_empty() {
        return "<empty>".to_string();
    }
    if let Ok(ip) = value.parse::<std::net::IpAddr>() {
        if is_private_ip(&ip) {
            return "<lan>".to_string();
        }
        return format!("<ip-{:06x}>", pseudonym(value));
    }
    format!("<host-{:06x}>", pseudonym(value))
}

pub(super) fn is_private_ip(ip: &std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.octets()[0] == 0 // 0.0.0.0/8 (incluye la wildcard 0.0.0.0)
        }
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified() // ::
                || v6.is_multicast() // ff00::/8
                || (segs[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
                || (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 link local
        }
    }
}

/// Redacts sensitive fields from a free-form analysis context before it is
/// sent to a remote LLM (#302).
///
/// The context payloads built by the desktop frontend are structured JSON
/// (process names, executable paths, tab titles/domains/URLs, connection
/// destinations) wrapped, for some callers, in free-text instructions. This
/// walks JSON values and tokenizes strings by key class (name/process,
/// path/executable, url, title, host/domain/ip/destination); remaining
/// free text is scrubbed for known process names, URLs and IPv4 literals.
/// Numbers, booleans and structure survive so the LLM can still reason
/// about shapes and magnitudes. With privacy off this is the identity.
pub fn redact_context_json(context: &str, privacy_mode: bool) -> String {
    if !privacy_mode {
        return context.to_string();
    }
    let names: Vec<String> = crate::watcher::get_cached_state()
        .cached_process_info
        .iter()
        .map(|p| p.name.clone())
        .collect();
    redact_context_with_process_names(context, true, &names)
}

pub(super) fn redact_context_with_process_names(
    context: &str,
    privacy_mode: bool,
    process_names: &[String],
) -> String {
    if !privacy_mode {
        return context.to_string();
    }
    let mut names: Vec<&str> = process_names
        .iter()
        .map(|s| s.as_str())
        .filter(|s| s.chars().count() >= 3)
        .collect();
    names.sort_by_key(|s| std::cmp::Reverse(s.len()));
    names.dedup();

    if let Ok(value) = serde_json::from_str::<serde_json::Value>(context) {
        return serde_json::to_string(&redact_json_value(value, None, &names))
            .unwrap_or_else(|_| context.to_string());
    }

    // Mixed text + JSON (some frontend callers wrap the telemetry blob in
    // instructions): redact each JSON segment, scrub the text around it.
    let mut out = String::with_capacity(context.len());
    let mut rest = context;
    loop {
        let Some(start) = rest.find(['{', '[']) else {
            out.push_str(&scrub_free_text(rest, &names));
            break;
        };
        out.push_str(&scrub_free_text(&rest[..start], &names));
        let after = &rest[start..];
        match find_json_segment(after) {
            Some((segment, consumed)) => {
                let redacted_segment = serde_json::from_str::<serde_json::Value>(segment)
                    .map(|value| {
                        serde_json::to_string(&redact_json_value(value, None, &names))
                            .unwrap_or_else(|_| scrub_free_text(segment, &names))
                    })
                    .unwrap_or_else(|_| scrub_free_text(segment, &names));
                out.push_str(&redacted_segment);
                rest = &after[consumed..];
            }
            None => {
                out.push_str(&scrub_free_text(after, &names));
                break;
            }
        }
    }
    out
}

/// Returns the first balanced JSON object/array segment of `text` and its
/// byte length, respecting string literals and escapes.
pub(super) fn find_json_segment(text: &str) -> Option<(&str, usize)> {
    let mut stack: Vec<char> = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for (idx, ch) in text.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' => {
                if stack.pop() != Some(ch) {
                    return None;
                }
                if stack.is_empty() {
                    let end = idx + ch.len_utf8();
                    return Some((&text[..end], end));
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn redact_json_value(
    value: serde_json::Value,
    key: Option<String>,
    names: &[&str],
) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| {
                    let child = redact_json_value(v, Some(k.clone()), names);
                    (k, child)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|v| redact_json_value(v, key.clone(), names))
                .collect(),
        ),
        Value::String(s) => Value::String(redact_string_for_key(&s, key.as_deref(), names)),
        other => other,
    }
}

pub(super) fn redact_string_for_key(s: &str, key: Option<&str>, names: &[&str]) -> String {
    let Some(key) = key else {
        return scrub_free_text(s, names);
    };
    let k = key.to_lowercase();
    if k.contains("url") {
        redact_url(s, true)
    } else if k.contains("title") {
        redact_tab_title(s, true)
    } else if k.contains("path") || k.contains("exec") {
        redact_path(s, true)
    } else if k.contains("domain")
        || k.contains("host")
        || k.contains("addr")
        || k == "ip"
        || k.ends_with("_ip")
        || k.contains("destination")
    {
        redact_host_value(s)
    } else if k.contains("name") || k.contains("process") {
        redact_process_name(s, true)
    } else {
        scrub_free_text(s, names)
    }
}

pub(crate) fn redact_host_value(value: &str) -> String {
    // "203.0.113.7:443" keeps its port; only the host part is tokenized.
    if let Some((host, port)) = value.rsplit_once(':') {
        if !port.is_empty()
            && port.bytes().all(|b| b.is_ascii_digit())
            && (host.parse::<std::net::IpAddr>().is_ok() || host.contains('.'))
        {
            return format!("{}:{}", redact_hostname_or_ip(host, true), port);
        }
    }
    redact_hostname_or_ip(value, true)
}

pub(crate) fn scrub_free_text(s: &str, names: &[&str]) -> String {
    let mut out = s.to_string();
    for name in names {
        if out.contains(name) {
            out = out.replace(name, &redact_process_name(name, true));
        }
    }
    out = context_url_regex()
        .replace_all(&out, |caps: &regex::Captures| {
            redact_url(caps.get(0).map(|m| m.as_str()).unwrap_or(""), true)
        })
        .into_owned();
    out = context_ipv4_regex()
        .replace_all(&out, |caps: &regex::Captures| {
            redact_host_value(caps.get(0).map(|m| m.as_str()).unwrap_or(""))
        })
        .into_owned();
    out
}

pub(super) fn context_url_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"https?://[^\s"'<>\[\]{}]+"#).expect("static url regex must compile")
    })
}

pub(super) fn context_ipv4_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b")
            .expect("static ipv4 regex must compile")
    })
}

/// Builds a system prompt injected with live OS state, with optional
/// privacy-mode redaction of process names and network process labels.
/// Remove every delimiter tag from an observed value, ignoring ASCII case.
///
/// Removal repeats until no tag is left: a single pass over
/// `</observed_</observed_context>context>` would delete the inner tag and
/// leave a working outer one behind (#345).
pub fn strip_observed_tags(value: &str, tags: &[&str]) -> String {
    let mut out = value.to_string();
    loop {
        // ASCII lowercasing keeps byte offsets, so matches map back to `out`.
        let lower = out.to_ascii_lowercase();
        let hit = tags.iter().filter(|tag| !tag.is_empty()).find_map(|tag| {
            lower
                .find(&tag.to_ascii_lowercase())
                .map(|at| (at, tag.len()))
        });
        match hit {
            Some((at, len)) => out.replace_range(at..at + len, ""),
            None => return out,
        }
    }
}

/// Sanitize one observed label (process name, hostname) for the
/// delimited observed section of the system prompt (#345): flatten
/// newlines/control chars, strip the delimiter tags themselves so a
/// crafted name cannot close the block early, and cap the length.
pub(super) fn sanitize_observed_label(value: &str) -> String {
    let flattened: String = value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let stripped = strip_observed_tags(
        &flattened,
        &["</observed_processes>", "<observed_processes>"],
    );
    stripped.chars().take(120).collect()
}
