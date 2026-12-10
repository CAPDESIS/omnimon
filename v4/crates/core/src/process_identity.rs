use std::path::Path;

#[derive(Debug, Clone)]
pub struct ProcessGroupIdentity {
    pub key: String,
    pub identity_type: String,
    pub display_name: String,
    pub group: String,
}

pub fn detect_bundle_id(exe: Option<&Path>) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let exe = exe?;
        let path = exe.to_string_lossy();
        let marker = ".app/";
        let pos = path.find(marker)?;
        let bundle_root = &path[..pos + 4];
        Some(bundle_root.to_ascii_lowercase())
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = exe;
        None
    }
}

pub fn normalize_process_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut depth = 0u32;
    let mut prev_space = false;

    for ch in name.chars() {
        match ch {
            '(' => depth = depth.saturating_add(1),
            ')' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            _ => {
                let mapped = if ch.is_ascii_alphanumeric() { ch } else { ' ' };
                if mapped == ' ' {
                    if !prev_space {
                        out.push(' ');
                        prev_space = true;
                    }
                } else {
                    out.push(mapped.to_ascii_lowercase());
                    prev_space = false;
                }
            }
        }
    }

    out.trim().to_string()
}

#[inline]
fn match_browser_family_lower(haystack: &str) -> Option<&'static str> {
    if haystack.contains("chromium") {
        return Some("Chromium");
    }
    if haystack.contains("chrome") {
        return Some("Chrome");
    }
    if haystack.contains("safari") || haystack.contains("webkit.webcontent") {
        return Some("Safari");
    }
    if haystack.contains("brave") {
        return Some("Brave");
    }
    if haystack.contains("msedge") {
        return Some("Edge");
    }
    if haystack.contains("firefox") {
        return Some("Firefox");
    }
    None
}

/// True when `needle` is a whole word of `text` (split on non-alphanumerics),
/// so `edge` matches "Microsoft Edge Helper" but not "knowledge" or "ledger".
fn has_word(text: &str, needle: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| token == needle)
}

/// True when the executable path has a component that is exactly the
/// product (optionally with `.app`/`.exe`), e.g. `/Applications/Arc.app/...`.
fn path_has_component(exe_path: &str, product: &str) -> bool {
    exe_path.split(['/', '\\']).any(|component| {
        let component = component.to_ascii_lowercase();
        let stem = component
            .strip_suffix(".app")
            .or_else(|| component.strip_suffix(".exe"))
            .unwrap_or(&component);
        stem == product
    })
}

/// Edge and Arc are short words that appear inside unrelated names, so they
/// are matched on word boundaries instead of as substrings.
fn match_short_browser_family(
    name: &str,
    exec_name: &str,
    exe_path: Option<&str>,
) -> Option<&'static str> {
    let lower_name = name.to_ascii_lowercase();
    let lower_exec = exec_name.to_ascii_lowercase();
    let path = exe_path.unwrap_or_default();
    for (word, family) in [("edge", "Edge"), ("arc", "Arc")] {
        if has_word(&lower_name, word)
            || has_word(&lower_exec, word)
            || path_has_component(path, word)
        {
            return Some(family);
        }
    }
    None
}

pub fn browser_family(name: &str, exec_name: &str, exe_path: Option<&str>) -> Option<&'static str> {
    if let Some(family) = browser_family_substring(name, exec_name, exe_path) {
        return Some(family);
    }
    if let Some(family) = match_short_browser_family(name, exec_name, exe_path) {
        return Some(family);
    }
    None
}

fn browser_family_substring(
    name: &str,
    exec_name: &str,
    exe_path: Option<&str>,
) -> Option<&'static str> {
    let exe = exe_path.unwrap_or_default();
    let total_len = name.len() + exec_name.len() + exe.len() + 2;

    if total_len <= 512 && name.is_ascii() && exec_name.is_ascii() && exe.is_ascii() {
        let mut buf = [0u8; 512];
        let mut idx = 0usize;
        for &b in name.as_bytes() {
            buf[idx] = b.to_ascii_lowercase();
            idx += 1;
        }
        buf[idx] = b' ';
        idx += 1;
        for &b in exec_name.as_bytes() {
            buf[idx] = b.to_ascii_lowercase();
            idx += 1;
        }
        if !exe.is_empty() {
            buf[idx] = b' ';
            idx += 1;
            for &b in exe.as_bytes() {
                buf[idx] = b.to_ascii_lowercase();
                idx += 1;
            }
        }
        if let Ok(haystack) = std::str::from_utf8(&buf[..idx]) {
            return match_browser_family_lower(haystack);
        }
    }

    let haystack = format!(
        "{} {} {}",
        name.to_ascii_lowercase(),
        exec_name.to_ascii_lowercase(),
        exe.to_ascii_lowercase()
    );
    match_browser_family_lower(&haystack)
}

#[inline]
fn non_browser_group(is_system: bool) -> String {
    if is_system {
        "System".to_string()
    } else {
        String::new()
    }
}

pub fn classify_group(
    name: &str,
    exec_name: &str,
    exe_path: Option<&str>,
    is_system: bool,
) -> String {
    if browser_family(name, exec_name, exe_path).is_some() {
        return "Browser".to_string();
    }
    non_browser_group(is_system)
}

pub fn resolve_group_identity(
    name: &str,
    exec_name: &str,
    exe_path: Option<&str>,
    bundle_id: Option<&str>,
    is_system: bool,
) -> ProcessGroupIdentity {
    if let Some(browser) = browser_family(name, exec_name, exe_path) {
        return ProcessGroupIdentity {
            key: format!("browser:{}", browser.to_ascii_lowercase()),
            identity_type: "browser_family".to_string(),
            display_name: browser.to_string(),
            group: "Browser".to_string(),
        };
    }

    if let Some(bundle) = bundle_id {
        let display_name = Path::new(bundle)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|stem| !stem.is_empty())
            .unwrap_or_else(|| name.to_string());
        return ProcessGroupIdentity {
            key: format!("bundle:{}", bundle.to_ascii_lowercase()),
            identity_type: "bundle_id".to_string(),
            display_name,
            group: non_browser_group(is_system),
        };
    }

    if let Some(path) = exe_path {
        let display_name = Path::new(path)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|stem| !stem.is_empty())
            .unwrap_or_else(|| name.to_string());
        let basename = Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| normalize_process_name(name));
        return ProcessGroupIdentity {
            key: format!("exec:{}", basename),
            identity_type: "exec_name".to_string(),
            display_name,
            group: non_browser_group(is_system),
        };
    }

    let normalized = normalize_process_name(name);
    ProcessGroupIdentity {
        key: format!("name:{}", normalized),
        identity_type: "normalized_name".to_string(),
        display_name: name.to_string(),
        group: non_browser_group(is_system),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_removes_renderer_suffix_noise() {
        assert_eq!(
            normalize_process_name("Google Chrome Helper (Renderer)"),
            "google chrome helper"
        );
    }

    #[test]
    fn browser_identity_groups_helpers_together() {
        let identity = resolve_group_identity(
            "Google Chrome Helper (Renderer)",
            "Google Chrome Helper",
            Some("/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper"),
            Some("/applications/google chrome.app"),
            false,
        );
        assert_eq!(identity.key, "browser:chrome");
        assert_eq!(identity.display_name, "Chrome");
    }

    #[test]
    fn browser_family_prefers_chromium_over_chrome_and_matches_case_insensitively() {
        assert_eq!(
            browser_family("CHROMIUM Helper", "chromium", None),
            Some("Chromium")
        );
        assert_eq!(
            browser_family("Chrome", "chrome", Some("/opt/chromium/chrome-wrapper")),
            Some("Chromium")
        );
        assert_eq!(
            browser_family("com.apple.WebKit.WebContent", "WebContent", None),
            Some("Safari")
        );
        assert_eq!(browser_family("worker", "worker", None), None);
    }

    #[test]
    fn short_browser_names_match_on_word_boundaries_only() {
        for (name, exec, path) in [
            ("searchd", "searchd", None),
            ("searchindexer", "searchindexer", None),
            ("knowledge", "knowledge", None),
            ("ledger-daemon", "ledger-daemon", None),
            ("agent", "agent", Some("/opt/edge-agent/bin/agent")),
            (
                "Research",
                "Research",
                Some("/Applications/Research.app/Contents/MacOS/Research"),
            ),
        ] {
            assert_eq!(browser_family(name, exec, path), None, "{name}");
            assert_eq!(classify_group(name, exec, path, false), "", "{name}");
        }
        assert_eq!(browser_family("Arc", "Arc", None), Some("Arc"));
        assert_eq!(
            browser_family(
                "Arc Helper",
                "Arc Helper",
                Some("/Applications/Arc.app/Contents/MacOS/Arc")
            ),
            Some("Arc")
        );
        assert_eq!(
            browser_family("Microsoft Edge Helper", "msedge", None),
            Some("Edge")
        );
        assert_eq!(
            browser_family("msedge.exe", "msedge.exe", None),
            Some("Edge")
        );
        assert_eq!(
            browser_family(
                "x",
                "x",
                Some("C:\\Program Files\\Microsoft\\Edge\\edge.exe")
            ),
            Some("Edge")
        );
    }
}
