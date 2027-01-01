//! Browser integration. Uses the Chrome DevTools Protocol (CDP) to track, focus, and manage individual browser tabs across Chrome, Safari, Brave, Edge, and Arc.

use crate::watcher::CachedProcessInfo;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use std::time::Duration;

/// Validate a tab ID: reject empty, >512 chars, control chars, path traversal chars, and URL query/fragment delimiters.
pub fn sanitize_tab_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("error_tab_id_empty".to_string());
    }
    if id.len() > 512 {
        return Err("error_tab_id_too_long".to_string());
    }
    if id.chars().any(|c| c.is_control()) {
        return Err("error_tab_id_control_chars".to_string());
    }
    if id.contains('/')
        || id.contains('\\')
        || id.contains("..")
        || id.contains('?')
        || id.contains('#')
    {
        return Err("error_tab_id_path_traversal".to_string());
    }
    Ok(())
}

/// Whether a tab id came from the Windows native enumerators
/// (`windows_tabs::list_tabs_native`) rather than from CDP. Native ids
/// are minted there with the `uia-`, `wt-`, or `win-` prefixes; CDP
/// target ids never carry them. Replaces the old `id.contains('-')`
/// heuristic (#136), which classified by an incidental character
/// instead of the producer. Lives here (not in `windows_tabs`, which is
/// `#![cfg(windows)]`) so the predicate and its tests run everywhere.
pub fn is_native_tab_id(id: &str) -> bool {
    id.starts_with("uia-") || id.starts_with("wt-") || id.starts_with("win-")
}

/// Validate a tab URL: reject >4096 chars, control chars, disallowed schemes.
pub fn sanitize_tab_url(url: &str) -> Result<(), String> {
    if url.len() > 4096 {
        return Err("error_tab_url_too_long".to_string());
    }
    if url.chars().any(|c| c.is_control()) {
        return Err("error_tab_url_control_chars".to_string());
    }
    if !url.is_empty() {
        let allowed_prefixes = [
            "http://",
            "https://",
            "about:",
            "chrome://",
            "chrome-extension://",
            "safari-web-extension://",
            "brave://",
            "edge://",
            "arc://",
        ];
        if !allowed_prefixes.iter().any(|p| url.starts_with(p)) {
            return Err(format!(
                "error_tab_url_scheme:{}",
                url.split(':').next().unwrap_or("")
            ));
        }
    }
    Ok(())
}

/// Known browser types supported for tab enumeration and control.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum BrowserKind {
    Chrome,
    Safari,
    Brave,
    Edge,
    Arc,
    Firefox,
}

impl BrowserKind {
    /// Whether this browser supports CDP (Chrome DevTools Protocol).
    pub fn supports_cdp(&self) -> bool {
        matches!(
            self,
            BrowserKind::Chrome | BrowserKind::Brave | BrowserKind::Edge | BrowserKind::Arc
        )
    }

    /// macOS application name for AppleScript.
    pub fn applescript_app_name(&self) -> Option<&'static str> {
        match self {
            BrowserKind::Chrome => Some("Google Chrome"),
            BrowserKind::Safari => Some("Safari"),
            BrowserKind::Brave => Some("Brave Browser"),
            BrowserKind::Edge => Some("Microsoft Edge"),
            BrowserKind::Arc => Some("Arc"),
            BrowserKind::Firefox => None, // Firefox doesn't support AppleScript tab enumeration
        }
    }

    /// Default CDP debugging port.
    pub fn cdp_port(&self) -> u16 {
        match self {
            BrowserKind::Chrome => 9222,
            BrowserKind::Brave => 9223,
            BrowserKind::Edge => 9224,
            BrowserKind::Arc => 9225,
            _ => 0,
        }
    }

    /// Human-readable display name.
    pub fn display_name(&self) -> &'static str {
        match self {
            BrowserKind::Chrome => "Chrome",
            BrowserKind::Safari => "Safari",
            BrowserKind::Brave => "Brave",
            BrowserKind::Edge => "Edge",
            BrowserKind::Arc => "Arc",
            BrowserKind::Firefox => "Firefox",
        }
    }

    /// All browser kinds.
    pub fn all() -> &'static [BrowserKind] {
        &[
            BrowserKind::Chrome,
            BrowserKind::Safari,
            BrowserKind::Brave,
            BrowserKind::Edge,
            BrowserKind::Arc,
        ]
    }
}

impl std::str::FromStr for BrowserKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "Chrome" => Ok(BrowserKind::Chrome),
            "Safari" => Ok(BrowserKind::Safari),
            "Brave" => Ok(BrowserKind::Brave),
            "Edge" => Ok(BrowserKind::Edge),
            "Arc" => Ok(BrowserKind::Arc),
            // Firefox has no CDP and no AppleScript tab enumeration: it
            // is a known kind (process detection still reports it), but
            // accepting it here made every tab command silently return
            // empty/errors (#136). Reject explicitly instead.
            "Firefox" => Err("error_firefox_not_supported".to_string()),
            _ => Err(format!("error_unknown_browser:{}", s)),
        }
    }
}

/// Represents a single open browser tab with its ID, title, URL, and owning browser.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserTab {
    pub id: String,
    pub title: String,
    pub url: String,
    pub browser: BrowserKind,
}

/// Abstraction for listing, closing, and focusing browser tabs across platforms.
pub trait TabProvider {
    fn list_tabs(&self, browser: BrowserKind) -> Result<Vec<BrowserTab>, String>;
    fn close_tab(&self, browser: BrowserKind, tab: &BrowserTab) -> Result<bool, String>;
    fn focus_tab(&self, browser: BrowserKind, tab: &BrowserTab) -> Result<bool, String>;
}

#[derive(Debug, Deserialize)]
struct CdpTabTarget {
    id: String,
    title: Option<String>,
    url: Option<String>,
    #[serde(rename = "type")]
    target_type: Option<String>,
}

fn build_runtime() -> Result<tokio::runtime::Runtime, String> {
    // Multi-thread: the shared runtime is driven via block_on from several
    // caller threads (IPC pool, watcher, availability probes) (#306).
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("failed to build tokio runtime: {e}"))
}

/// The one Tokio runtime shared by every CDP call (#306). Building (and
/// tearing down) a runtime per invocation cost a thread pool spawn per
/// probe; a build failure is cached and re-reported to every caller.
fn shared_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    match RUNTIME.get_or_init(build_runtime) {
        Ok(runtime) => Ok(runtime),
        Err(err) => Err(err.clone()),
    }
}

fn map_cdp_targets_to_tabs(targets: Vec<CdpTabTarget>, browser: BrowserKind) -> Vec<BrowserTab> {
    targets
        .into_iter()
        .filter(|t| t.target_type.as_deref() == Some("page"))
        .map(|t| BrowserTab {
            id: t.id,
            title: t.title.unwrap_or_default(),
            url: t.url.unwrap_or_default(),
            browser,
        })
        .collect()
}

/// Time to open a CDP connection. It must stay below the per-request timeout:
/// Windows retries a refused loopback connection for about two seconds, and
/// without this limit a browser with no debugging port looks like one that
/// accepted the request and never answered.
const CDP_CONNECT_TIMEOUT: Duration = Duration::from_secs(1);

/// True when the browser took the connection but did not answer in time. A
/// connection that never opened means that no browser is listening there.
fn cdp_unanswered(err: &reqwest::Error) -> bool {
    err.is_timeout() && !err.is_connect()
}

/// True when nothing is listening on the CDP port: the OS refused the
/// loopback connection (or the connect itself timed out, which on
/// loopback means the same "no browser there" — #165 H3). Only this
/// outcome keeps the historical best-effort mapping to an empty tab
/// list / `false`, so a closed browser never looks like an error.
/// Any other transport failure (reset mid-response, undecodable body,
/// ...) means something answered but could not be read, and is
/// reported as `error_cdp_unavailable` instead of silently empty.
fn cdp_no_browser_listening(err: &reqwest::Error) -> bool {
    if err.is_connect() && err.is_timeout() {
        return true;
    }
    // Connection-refused may sit several layers down (reqwest -> hyper
    // -> tokio io): walk the source chain for the io error kind.
    // Only a ConnectionRefused io error proves "nothing listening";
    // any other io error kind (reset, broken pipe, ...) means deeper
    // sources may still hold the refused signal, so keep walking
    // instead of returning on the first io::Error (#165 H3).
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(current) = source {
        if let Some(io_err) = current.downcast_ref::<std::io::Error>() {
            if io_err.kind() == std::io::ErrorKind::ConnectionRefused {
                return true;
            }
        }
        source = current.source();
    }
    false
}

/// Client for CDP endpoints, which [`validate_cdp_url`] restricts to
/// loopback. `.no_proxy()` keeps the request direct even when the
/// environment defines HTTP(S)_PROXY (#361): loopback traffic must never
/// be routed through an external proxy.
/// The one HTTP client shared by every CDP call (#306). Per-request
/// timeouts are applied at the call sites instead of baking them into a
/// fresh client (and connection pool) per invocation.
fn shared_loopback_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    match CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(CDP_CONNECT_TIMEOUT)
            .build()
            .map_err(|e| e.to_string())
    }) {
        Ok(client) => Ok(client),
        Err(err) => Err(err.clone()),
    }
}

/// Validates that a CDP base URL is HTTP(S) loopback with no userinfo (prevents SSRF).
fn validate_cdp_url(base_url: &str) -> Result<(), String> {
    let parsed =
        reqwest::Url::parse(base_url).map_err(|_| "error_cdp_not_localhost".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("error_cdp_not_localhost".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("error_cdp_not_localhost".to_string());
    }
    match parsed.host_str() {
        Some("localhost") | Some("127.0.0.1") | Some("[::1]") | Some("::1") => Ok(()),
        _ => Err("error_cdp_not_localhost".to_string()),
    }
}

/// Check if CDP is available on a given port by attempting a simple connection.
/// Returns true if the endpoint responds, false otherwise.
pub fn cdp_is_available(base_url: &str) -> bool {
    if validate_cdp_url(base_url).is_err() {
        return false;
    }
    let runtime = match shared_runtime() {
        Ok(r) => r,
        Err(_) => return false,
    };

    runtime.block_on(async {
        let client = match shared_loopback_client() {
            Ok(c) => c,
            Err(_) => return false,
        };

        match client
            .get(format!("{}/json/version", base_url))
            .timeout(Duration::from_millis(500))
            .send()
            .await
        {
            Ok(response) => response.status().is_success(),
            Err(_) => false,
        }
    })
}

/// Outcome of one CDP HTTP attempt (#165 H3): a non-2xx status keeps its
/// code so unanswered/out-of-band answers never collapse into "no tabs".
enum CdpAttempt<T> {
    Ok(T),
    HttpStatus(u16),
    Transport(reqwest::Error),
}

async fn cdp_list_attempt(
    client: &reqwest::Client,
    base_url: &str,
) -> Result<CdpAttempt<Vec<CdpTabTarget>>, reqwest::Error> {
    let response = client
        .get(format!("{}/json/list", base_url))
        .timeout(Duration::from_secs(2))
        .send()
        .await?;

    let status = response.status();
    if !status.is_success() {
        return Ok(CdpAttempt::HttpStatus(status.as_u16()));
    }

    let parsed = response.json::<Vec<CdpTabTarget>>().await?;
    Ok(CdpAttempt::Ok(parsed))
}

async fn cdp_tab_action_attempt(
    client: &reqwest::Client,
    base_url: &str,
    action: &str,
    tab_id: &str,
) -> Result<CdpAttempt<bool>, reqwest::Error> {
    let endpoint = format!("{}/json/{}/{}", base_url, action, tab_id);
    let response = client
        .get(endpoint)
        .timeout(Duration::from_secs(2))
        .send()
        .await?;
    let status = response.status();
    if status.is_success() {
        return Ok(CdpAttempt::Ok(true));
    }
    // 404 is the only non-2xx that means "tab already gone" (false).
    // Every other status propagates as a typed error (#165 H3).
    if status.as_u16() == 404 {
        return Ok(CdpAttempt::Ok(false));
    }
    Ok(CdpAttempt::HttpStatus(status.as_u16()))
}

/// Maps one attempt outcome to the public CDP errors (#165 H3): an
/// unanswered (timed-out) probe reports `error_cdp_timeout`, a non-2xx
/// status reports `error_cdp_http_status:<code>`, and a transport
/// failure that is not "nothing is listening" reports
/// `error_cdp_unavailable`. Connection-refused keeps the historical
/// best-effort `None` marker (empty list / `false`).
fn cdp_attempt_error<T>(attempt: &CdpAttempt<T>) -> Option<String> {
    match attempt {
        CdpAttempt::Ok(_) => None,
        CdpAttempt::HttpStatus(code) => Some(format!("error_cdp_http_status:{code}")),
        CdpAttempt::Transport(e) if cdp_unanswered(e) => Some("error_cdp_timeout".to_string()),
        CdpAttempt::Transport(e) if cdp_no_browser_listening(e) => None,
        CdpAttempt::Transport(_) => Some("error_cdp_unavailable".to_string()),
    }
}

/// Runs one list attempt, capturing transport failures as data so the
/// caller can retry on timeout and map the rest (#165 H3).
async fn cdp_list_attempt_captured(
    client: &reqwest::Client,
    base_url: &str,
) -> CdpAttempt<Vec<CdpTabTarget>> {
    match cdp_list_attempt(client, base_url).await {
        Ok(attempt) => attempt,
        Err(e) => CdpAttempt::Transport(e),
    }
}

/// Runs one tab action attempt (`close` or `activate`), capturing transport
/// failures as data so the caller can retry on timeout and map the rest (#165 H3).
async fn cdp_tab_action_attempt_captured(
    client: &reqwest::Client,
    base_url: &str,
    action: &str,
    tab_id: &str,
) -> CdpAttempt<bool> {
    match cdp_tab_action_attempt(client, base_url, action, tab_id).await {
        Ok(attempt) => attempt,
        Err(e) => CdpAttempt::Transport(e),
    }
}

/// Lists open tabs via the Chrome DevTools Protocol, defaulting to [`BrowserKind::Chrome`].
pub fn cdp_list_tabs(base_url: &str) -> Result<Vec<BrowserTab>, String> {
    cdp_list_tabs_for(base_url, BrowserKind::Chrome)
}

/// Lists open tabs via CDP for a specific browser kind, filtering to page-type targets.
pub fn cdp_list_tabs_for(base_url: &str, browser: BrowserKind) -> Result<Vec<BrowserTab>, String> {
    validate_cdp_url(base_url)?;
    let runtime = shared_runtime()?;
    let client = shared_loopback_client()?;
    // One retry on timeout (#165 H3): a timed-out probe must not be
    // reported as "no tabs". Connection-refused keeps the historical
    // empty-list result; a non-2xx status or any other transport
    // failure is a typed error (#165 H3).
    let first = runtime.block_on(cdp_list_attempt_captured(client, base_url));
    let attempt = match &first {
        CdpAttempt::Transport(e) if cdp_unanswered(e) => {
            std::thread::sleep(Duration::from_millis(200));
            runtime.block_on(cdp_list_attempt_captured(client, base_url))
        }
        _ => first,
    };

    if let Some(err) = cdp_attempt_error(&attempt) {
        return Err(err);
    }
    match attempt {
        CdpAttempt::Ok(targets) => Ok(map_cdp_targets_to_tabs(targets, browser)),
        // Connection-refused: nothing is listening on the port.
        CdpAttempt::Transport(_) => Ok(Vec::new()),
        CdpAttempt::HttpStatus(_) => unreachable!("status mapped to an error above"),
    }
}

/// Closes a browser tab by its CDP target ID. Returns `true` if the tab was successfully closed.
pub fn cdp_close_tab(base_url: &str, tab_id: &str) -> Result<bool, String> {
    if tab_id.trim().is_empty() {
        return Ok(false);
    }

    // Same rules as every other tab path (#136): the ad-hoc character set
    // here missed "..", control chars, and the length cap.
    sanitize_tab_id(tab_id).map_err(|_| "error_invalid_tab_id".to_string())?;

    validate_cdp_url(base_url)?;

    let runtime = shared_runtime()?;
    let client = shared_loopback_client()?;
    // One retry on timeout (#165 H3): target ids are never reused, so
    // closing twice cannot close another tab. Connection-refused keeps
    // the historical `false`; 404 means "already gone" (`false`); every
    // other status / transport failure is a typed error (#165 H3).
    let first = runtime.block_on(cdp_tab_action_attempt_captured(
        client, base_url, "close", tab_id,
    ));
    let (close_result, retried) = match &first {
        CdpAttempt::Transport(e) if cdp_unanswered(e) => {
            std::thread::sleep(Duration::from_millis(200));
            (
                runtime.block_on(cdp_tab_action_attempt_captured(
                    client, base_url, "close", tab_id,
                )),
                true,
            )
        }
        _ => (first, false),
    };

    match close_result {
        CdpAttempt::Ok(true) => Ok(true),
        // The timed-out request may have closed the tab (retry gets
        // 404/gone): the outcome is unknown, not "could not close".
        _ if retried => Err("error_cdp_timeout".to_string()),
        CdpAttempt::Ok(false) => Ok(false),
        attempt => match cdp_attempt_error(&attempt) {
            Some(err) => Err(err),
            // Connection-refused: nothing is listening on the port.
            None => Ok(false),
        },
    }
}

/// AppleScript sources of the macOS tab provider. Plain text builders with no
/// `cfg`, so their shape is tested on every OS.
///
/// An Apple event sent to a closed app launches it, so every `tell` sits
/// inside `if application .. is running`.
pub mod applescript {
    fn tell_if_running(app_name: &str, body: &str) -> String {
        format!(
            r#"if application "{app_name}" is running then
    tell application "{app_name}"
{body}
    end tell
end if"#
        )
    }

    /// Handler shared by the listing scripts: tabs and newlines become spaces.
    const SANITIZE_HANDLER: &str = r#"on sanitizeText(inputText)
    set t to inputText as text
    set oldDelimiters to AppleScript's text item delimiters
    repeat with ch in {character id 9, character id 13, character id 10}
        set AppleScript's text item delimiters to ch
        set parts to text items of t
        set AppleScript's text item delimiters to " "
        set t to parts as text
    end repeat
    set AppleScript's text item delimiters to oldDelimiters
    return t
end sanitizeText"#;

    fn listing(app_name: &str, body: &str) -> String {
        format!(
            "{SANITIZE_HANDLER}\n\n{}\nreturn \"\"\n",
            tell_if_running(app_name, body)
        )
    }

    fn action(app_name: &str, argument: &str, body: &str) -> String {
        format!(
            "on run argv\n    set {argument} to item 1 of argv\n{}\n    return \"not_found\"\nend run\n",
            tell_if_running(app_name, body)
        )
    }

    /// Lists Chromium tabs (Chrome, Brave, Edge and Arc use `title of t`).
    /// Title/URL sanitization is pure AppleScript (#306): the previous
    /// `do shell script "printf | tr"` forked /bin/sh + tr twice per tab
    /// (4 subprocesses/tab), exhausting the 5 s osascript timeout on real
    /// browser sessions.
    pub fn chromium_tabs(app_name: &str) -> String {
        listing(
            app_name,
            r#"        set sep to (character id 31)
        set output to ""
        repeat with w in windows
            repeat with t in tabs of w
                set tabID to (id of t as text)
                set tabTitle to my sanitizeText(title of t as text)
                set tabURL to my sanitizeText(URL of t as text)
                set output to output & tabID & sep & tabTitle & sep & tabURL & linefeed
            end repeat
        end repeat
        return output"#,
        )
    }

    /// Lists Safari tabs. Safari uses `name of t` instead of `title of t`.
    pub fn safari_tabs() -> String {
        listing(
            "Safari",
            r#"        set sep to (character id 31)
        set output to ""
        set wIdx to 0
        repeat with w in windows
            set wIdx to wIdx + 1
            try
                set tabList to tabs of w
            on error
                -- Skip non-tab windows (Downloads, History, Preferences, etc.)
                set tabList to {}
            end try
            set tIdx to 0
            repeat with t in tabList
                set tIdx to tIdx + 1
                set tabID to ("s" & wIdx & ":" & tIdx) as text
                try
                    set tabTitle to my sanitizeText(name of t as text)
                on error
                    set tabTitle to "(Untitled)"
                end try
                try
                    set tabURL to my sanitizeText(URL of t as text)
                on error
                    set tabURL to ""
                end try
                if tabURL is not "" then
                    set output to output & tabID & sep & tabTitle & sep & tabURL & linefeed
                end if
            end repeat
        end repeat
        return output"#,
        )
    }

    /// Closes a Chromium tab by id.
    pub fn chromium_close(app_name: &str) -> String {
        action(
            app_name,
            "targetID",
            r#"        repeat with w in windows
            repeat with t in tabs of w
                if (id of t as text) is targetID then
                    close t
                    return "closed"
                end if
            end repeat
        end repeat"#,
        )
    }

    /// Focuses a Chromium tab BY ID ONLY (#136). The old
    /// `(id is targetID) or (URL is targetURL)` fallback could focus a
    /// different tab that merely shares the URL: a silent wrong-tab
    /// action. A stale id now reports "not_found" honestly.
    pub fn chromium_focus(app_name: &str) -> String {
        action(
            app_name,
            "targetID",
            r#"        repeat with w in windows
            set tabIdx to 0
            repeat with t in tabs of w
                set tabIdx to tabIdx + 1
                if (id of t as text) is targetID then
                    set active tab index of w to tabIdx
                    set index of w to 1
                    activate
                    return "focused"
                end if
            end repeat
        end repeat"#,
        )
    }

    /// Focuses a Safari tab by URL (Safari tabs have no stable id).
    pub fn safari_focus() -> String {
        action(
            "Safari",
            "targetURL",
            r#"        repeat with w in windows
            repeat with t in tabs of w
                if (URL of t as text) is targetURL then
                    set current tab of w to t
                    set index of w to 1
                    activate
                    return "focused"
                end if
            end repeat
        end repeat"#,
        )
    }

    /// Closes a Safari tab by URL.
    pub fn safari_close() -> String {
        action(
            "Safari",
            "targetURL",
            r#"        repeat with w in windows
            repeat with t in tabs of w
                if (URL of t as text) is targetURL then
                    close t
                    return "closed"
                end if
            end repeat
        end repeat"#,
        )
    }
}

/// Browsers worth asking for tabs on macOS: the ones with a live process, so a
/// poll does not spawn one `osascript` per closed browser. An empty process
/// list means the watcher has not sampled yet: nothing is ruled out then, and
/// the scripts still refuse to launch anything.
pub fn macos_running_browsers(processes: &[CachedProcessInfo]) -> Vec<BrowserKind> {
    BrowserKind::all()
        .iter()
        .copied()
        .filter(|browser| {
            processes.is_empty()
                || browser
                    .applescript_app_name()
                    .is_some_and(|app| processes.iter().any(|p| p.exec_name == app))
        })
        .collect()
}

/// Maximum bytes retained per osascript stream while continuing to drain to EOF.
#[cfg(any(target_os = "macos", test))]
const OSASCRIPT_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// Reads a pipe to EOF so the child never deadlocks on a full pipe buffer,
/// while retaining at most `max_bytes` to bound memory usage (#165 H4).
#[cfg(any(target_os = "macos", test))]
fn read_pipe_bounded<R: std::io::Read>(mut pipe: R, max_bytes: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                if remaining > 0 {
                    buf.extend_from_slice(&chunk[..n.min(remaining)]);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    buf
}

#[cfg(target_os = "macos")]
pub struct NativeTabProvider;

#[cfg(target_os = "macos")]
impl NativeTabProvider {
    /// Timeout for a single osascript invocation (prevents indefinite hangs).
    const OSASCRIPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

    fn terminate_and_join(
        mut child: std::process::Child,
        stdout_handle: Option<std::thread::JoinHandle<Vec<u8>>>,
        stderr_handle: Option<std::thread::JoinHandle<Vec<u8>>>,
    ) {
        let _ = child.kill();
        let _ = child.wait();
        if let Some(h) = stdout_handle {
            let _ = h.join();
        }
        if let Some(h) = stderr_handle {
            let _ = h.join();
        }
    }

    fn run_osascript(script: &str, args: &[&str]) -> Result<String, String> {
        use std::process::{Command, Stdio};

        let mut child = Command::new("osascript")
            .arg("-e")
            .arg(script)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("osascript spawn failed: {e}"))?;

        // Drain both pipes concurrently (#165 H4): with many tabs the
        // output exceeds the 64 KiB pipe buffer, and a parent that only
        // polls try_wait deadlocks the child until the timeout fires,
        // losing all output. Bounded reader threads collect up to
        // OSASCRIPT_MAX_OUTPUT_BYTES while draining any excess to EOF.
        let stdout_handle = child.stdout.take().map(|pipe| {
            std::thread::spawn(move || read_pipe_bounded(pipe, OSASCRIPT_MAX_OUTPUT_BYTES))
        });
        let stderr_handle = child.stderr.take().map(|pipe| {
            std::thread::spawn(move || read_pipe_bounded(pipe, OSASCRIPT_MAX_OUTPUT_BYTES))
        });
        let drain = |handle: Option<std::thread::JoinHandle<Vec<u8>>>| -> String {
            let bytes = handle.and_then(|h| h.join().ok()).unwrap_or_default();
            String::from_utf8_lossy(&bytes).into_owned()
        };

        // Poll for completion with a timeout to avoid indefinite hangs.
        let deadline = std::time::Instant::now() + Self::OSASCRIPT_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let stdout = drain(stdout_handle);
                    let stderr = drain(stderr_handle);

                    if !status.success() {
                        let msg = stderr.trim().to_string();
                        return Err(if msg.is_empty() {
                            "osascript returned non-zero status".to_string()
                        } else {
                            msg
                        });
                    }
                    return Ok(stdout);
                }
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        Self::terminate_and_join(child, stdout_handle, stderr_handle);
                        return Err("osascript timed out (5s)".to_string());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => {
                    Self::terminate_and_join(child, stdout_handle, stderr_handle);
                    return Err(format!("osascript wait failed: {e}"));
                }
            }
        }
    }

    fn parse_lines(raw: &str, browser: BrowserKind) -> Vec<BrowserTab> {
        raw.lines()
            .filter_map(|line| {
                if line.trim().is_empty() {
                    return None;
                }
                let mut parts = line.split('');
                let id = parts.next()?.to_string();
                let title = parts.next().unwrap_or_default().to_string();
                let url = parts.next().unwrap_or_default().to_string();
                Some(BrowserTab {
                    id,
                    title,
                    url,
                    browser,
                })
            })
            .collect()
    }

    /// Generic Chromium tab listing (Chrome, Brave, Edge, Arc all use `title of t`).
    fn list_chromium_tabs(&self, browser: BrowserKind) -> Result<Vec<BrowserTab>, String> {
        let app_name = browser
            .applescript_app_name()
            .ok_or_else(|| format!("{} does not support AppleScript", browser.display_name()))?;
        let script = applescript::chromium_tabs(app_name);
        let out = Self::run_osascript(&script, &[])?;
        Ok(Self::parse_lines(&out, browser))
    }

    /// Safari uses `name of t` instead of `title of t`.
    fn list_safari_tabs(&self) -> Result<Vec<BrowserTab>, String> {
        let out = Self::run_osascript(&applescript::safari_tabs(), &[])?;
        Ok(Self::parse_lines(&out, BrowserKind::Safari))
    }

    /// Generic Chromium close tab (works for Chrome, Brave, Edge, Arc).
    fn close_chromium_tab(&self, browser: BrowserKind, tab: &BrowserTab) -> Result<bool, String> {
        sanitize_tab_id(&tab.id)?;
        sanitize_tab_url(&tab.url)?;
        let app_name = browser
            .applescript_app_name()
            .ok_or_else(|| format!("{} does not support AppleScript", browser.display_name()))?;
        let script = applescript::chromium_close(app_name);
        let out = Self::run_osascript(&script, &[&tab.id])?;
        Ok(out.trim() == "closed")
    }

    /// Generic Chromium focus tab (activate window + switch to tab).
    fn focus_chromium_tab(&self, browser: BrowserKind, tab: &BrowserTab) -> Result<bool, String> {
        sanitize_tab_id(&tab.id)?;
        sanitize_tab_url(&tab.url)?;
        let app_name = browser
            .applescript_app_name()
            .ok_or_else(|| format!("{} does not support AppleScript", browser.display_name()))?;
        let script = applescript::chromium_focus(app_name);
        let out = Self::run_osascript(&script, &[&tab.id])?;
        Ok(out.trim() == "focused")
    }

    fn focus_safari_tab(&self, tab: &BrowserTab) -> Result<bool, String> {
        sanitize_tab_id(&tab.id)?;
        sanitize_tab_url(&tab.url)?;
        let out = Self::run_osascript(&applescript::safari_focus(), &[&tab.url])?;
        Ok(out.trim() == "focused")
    }

    fn close_safari_tab(&self, tab: &BrowserTab) -> Result<bool, String> {
        sanitize_tab_id(&tab.id)?;
        sanitize_tab_url(&tab.url)?;
        let out = Self::run_osascript(&applescript::safari_close(), &[&tab.url])?;
        Ok(out.trim() == "closed")
    }
}

#[cfg(target_os = "macos")]
impl TabProvider for NativeTabProvider {
    fn list_tabs(&self, browser: BrowserKind) -> Result<Vec<BrowserTab>, String> {
        match browser {
            BrowserKind::Safari => self.list_safari_tabs(),
            BrowserKind::Chrome | BrowserKind::Brave | BrowserKind::Edge | BrowserKind::Arc => {
                self.list_chromium_tabs(browser)
            }
            BrowserKind::Firefox => Ok(Vec::new()), // not supported via AppleScript
        }
    }

    fn close_tab(&self, browser: BrowserKind, tab: &BrowserTab) -> Result<bool, String> {
        match browser {
            BrowserKind::Safari => self.close_safari_tab(tab),
            BrowserKind::Chrome | BrowserKind::Brave | BrowserKind::Edge | BrowserKind::Arc => {
                self.close_chromium_tab(browser, tab)
            }
            BrowserKind::Firefox => Err("error_firefox_not_supported".to_string()),
        }
    }

    fn focus_tab(&self, browser: BrowserKind, tab: &BrowserTab) -> Result<bool, String> {
        match browser {
            BrowserKind::Safari => self.focus_safari_tab(tab),
            BrowserKind::Chrome | BrowserKind::Brave | BrowserKind::Edge | BrowserKind::Arc => {
                self.focus_chromium_tab(browser, tab)
            }
            BrowserKind::Firefox => Err("error_firefox_not_supported".to_string()),
        }
    }
}

#[cfg(target_os = "windows")]
pub struct NativeTabProvider;

#[cfg(target_os = "windows")]
impl TabProvider for NativeTabProvider {
    fn list_tabs(&self, browser: BrowserKind) -> Result<Vec<BrowserTab>, String> {
        // 1. Try CDP first (works if user launched with --remote-debugging-port)
        if browser.supports_cdp() {
            let port = browser.cdp_port();
            let base = format!("http://localhost:{}", port);
            if let Ok(tabs) = cdp_list_tabs_for(&base, browser) {
                if !tabs.is_empty() {
                    return Ok(tabs);
                }
            }
        }

        // 2. Use Windows-native UI Automation / window title detection
        let native_tabs = crate::windows_tabs::list_tabs_native(browser);
        if !native_tabs.is_empty() {
            return Ok(native_tabs);
        }

        Ok(Vec::new())
    }

    fn close_tab(&self, browser: BrowserKind, tab: &BrowserTab) -> Result<bool, String> {
        // CDP tabs vs native tabs, by the producer's id prefix (#136).
        if browser.supports_cdp() && !is_native_tab_id(&tab.id) {
            let port = browser.cdp_port();
            let base = format!("http://localhost:{}", port);
            return cdp_close_tab(&base, &tab.id);
        }
        // Native tabs cannot be individually closed without CDP
        Ok(false)
    }

    fn focus_tab(&self, browser: BrowserKind, tab: &BrowserTab) -> Result<bool, String> {
        // Try CDP-based activation first for CDP tabs
        if browser.supports_cdp() && !is_native_tab_id(&tab.id) {
            let port = browser.cdp_port();
            let base = format!("http://localhost:{}", port);
            if let Ok(true) = cdp_activate_tab(&base, &tab.id) {
                return Ok(true);
            }
        }
        // Fall back to native window focus
        crate::windows_tabs::focus_tab_native(browser, tab)
    }
}

#[cfg(target_os = "linux")]
pub struct NativeTabProvider;

#[cfg(target_os = "linux")]
impl TabProvider for NativeTabProvider {
    fn list_tabs(&self, browser: BrowserKind) -> Result<Vec<BrowserTab>, String> {
        if browser.supports_cdp() {
            let port = browser.cdp_port();
            let base = format!("http://localhost:{}", port);
            cdp_list_tabs_for(&base, browser)
        } else {
            Ok(Vec::new())
        }
    }

    fn close_tab(&self, browser: BrowserKind, tab: &BrowserTab) -> Result<bool, String> {
        if browser.supports_cdp() {
            let port = browser.cdp_port();
            let base = format!("http://localhost:{}", port);
            cdp_close_tab(&base, &tab.id)
        } else {
            Ok(false)
        }
    }

    fn focus_tab(&self, browser: BrowserKind, tab: &BrowserTab) -> Result<bool, String> {
        if browser.supports_cdp() {
            let port = browser.cdp_port();
            let base = format!("http://localhost:{}", port);
            cdp_activate_tab(&base, &tab.id)
        } else {
            Ok(false)
        }
    }
}

/// Activate a tab via CDP HTTP endpoint.
pub fn cdp_activate_tab(base_url: &str, tab_id: &str) -> Result<bool, String> {
    if tab_id.trim().is_empty() {
        return Ok(false);
    }
    sanitize_tab_id(tab_id).map_err(|_| "error_invalid_tab_id".to_string())?;
    validate_cdp_url(base_url)?;
    let runtime = shared_runtime()?;
    let client = shared_loopback_client()?;
    // One bounded retry on timeout (#165 H3): activating a tab is
    // idempotent. Connection-refused and 404 map to Ok(false); other
    // non-2xx statuses, persistent timeouts, and non-refused transport
    // failures propagate as typed errors instead of silent Ok(false).
    let first = runtime.block_on(cdp_tab_action_attempt_captured(
        client, base_url, "activate", tab_id,
    ));
    let attempt = match &first {
        CdpAttempt::Transport(e) if cdp_unanswered(e) => {
            std::thread::sleep(Duration::from_millis(200));
            runtime.block_on(cdp_tab_action_attempt_captured(
                client, base_url, "activate", tab_id,
            ))
        }
        _ => first,
    };

    if let Some(err) = cdp_attempt_error(&attempt) {
        return Err(err);
    }
    match attempt {
        CdpAttempt::Ok(ok) => Ok(ok),
        // Connection-refused: nothing is listening on the port.
        CdpAttempt::Transport(_) => Ok(false),
        CdpAttempt::HttpStatus(_) => unreachable!("status mapped to an error above"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockito::Server;
    use std::str::FromStr;

    #[test]
    fn cdp_list_tabs_maps_and_filters_page_targets() {
        let mut server = Server::new();
        let _mock = server
            .mock("GET", "/json/list")
            .with_status(200)
            .with_body(
                r#"[
                    {"id":"a1","type":"page","title":"Tab A","url":"https://a.test"},
                    {"id":"worker1","type":"service_worker","title":"SW","url":""},
                    {"id":"a2","type":"page","title":"Tab B","url":"https://b.test"}
                ]"#,
            )
            .create();

        let tabs = cdp_list_tabs(&server.url()).expect("cdp list should not fail");
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].id, "a1");
        assert_eq!(tabs[1].id, "a2");
        assert_eq!(tabs[0].browser, BrowserKind::Chrome);
    }

    #[test]
    fn cdp_list_tabs_returns_empty_on_connection_error() {
        let tabs = cdp_list_tabs("http://127.0.0.1:9").expect("connection failures map to empty");
        assert!(tabs.is_empty());
    }

    #[test]
    fn cdp_list_tabs_returns_empty_on_non_success() {
        let mut server = Server::new();
        let _mock = server
            .mock("GET", "/json/list")
            .with_status(500)
            .with_body("oops")
            .create();

        // #165 H3: a non-2xx status from a listening endpoint is a
        // typed error, never a silent empty tab list.
        let err = cdp_list_tabs(&server.url()).expect_err("500 must error, not empty");
        assert_eq!(err, "error_cdp_http_status:500");
    }

    #[test]
    fn cdp_list_tabs_reports_http_status_as_typed_error() {
        for status in [404u16, 500] {
            let mut server = Server::new();
            let _mock = server
                .mock("GET", "/json/list")
                .with_status(status as usize)
                .with_body("nope")
                .create();
            let err = cdp_list_tabs(&server.url()).expect_err("non-2xx must error");
            assert_eq!(err, format!("error_cdp_http_status:{status}"));
        }
    }

    #[test]
    fn cdp_close_tab_maps_404_to_false_and_500_to_typed_error() {
        // #165 H3: 404 means "tab already gone" (Ok(false)); every
        // other non-2xx status is a typed error carrying its code.
        let mut server = Server::new();
        let _close_404 = server
            .mock("GET", "/json/close/tab-gone")
            .with_status(404)
            .create();
        let _close_500 = server
            .mock("GET", "/json/close/tab-broken")
            .with_status(500)
            .create();

        assert_eq!(
            cdp_close_tab(&server.url(), "tab-gone"),
            Ok(false),
            "404 must map to Ok(false)"
        );
        assert_eq!(
            cdp_close_tab(&server.url(), "tab-broken"),
            Err("error_cdp_http_status:500".to_string()),
            "500 must surface as a typed error"
        );
    }

    #[test]
    fn cdp_close_tab_maps_non_refused_transport_to_unavailable() {
        // #165 H3: a transport failure that is NOT connection-refused
        // (something answered but the reply could not be read — here a
        // raw socket that answers with non-HTTP garbage, which mockito
        // cannot express) must surface as error_cdp_unavailable,
        // never as a silent Ok(false).
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("local addr"));
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.read(&mut buf);
                // RST-ish close: drop the socket with unread data so the
                // client sees a reset/EOF instead of a clean response.
                let _ = stream.write_all(b"garbage-not-http\r\n\r\n");
                let _ = stream.flush();
            }
        });
        assert_eq!(
            cdp_close_tab(&base, "tab-any"),
            Err("error_cdp_unavailable".to_string())
        );
    }

    #[test]
    fn cdp_close_tab_handles_success_and_failure_paths() {
        let mut server = Server::new();
        let _close_ok = server
            .mock("GET", "/json/close/tab-ok")
            .with_status(200)
            .create();
        let _close_fail = server
            .mock("GET", "/json/close/tab-missing")
            .with_status(404)
            .create();

        let ok = cdp_close_tab(&server.url(), "tab-ok").expect("close should not error");
        let missing = cdp_close_tab(&server.url(), "tab-missing").expect("close should not error");
        let conn_refused =
            cdp_close_tab("http://127.0.0.1:9", "tab-any").expect("refused should map false");

        assert!(ok);
        assert!(!missing);
        assert!(!conn_refused);
    }

    /// Starts a loopback server that accepts connections but never
    /// responds, so every client request runs into its 2s timeout (#165 H3).
    /// Returns the base URL; accepted sockets are held open briefly on
    /// detached threads and die with the test process.
    fn start_silent_server() -> String {
        use std::io::Read;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind silent server");
        let port = listener.local_addr().expect("local addr").port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut sock = stream;
                    let mut buf = [0u8; 512];
                    let _ = sock.read(&mut buf);
                    std::thread::sleep(std::time::Duration::from_secs(3));
                });
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    #[test]
    fn cdp_close_tab_reports_timeout_as_error_not_false() {
        let base = start_silent_server();
        let err = cdp_close_tab(&base, "tab-any").expect_err("persistent timeout must error");
        assert_eq!(err, "error_cdp_timeout");
    }

    #[test]
    fn cdp_close_tab_does_not_report_false_after_an_unanswered_first_attempt() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("local addr"));
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            // First request: read it and never answer.
            let (mut silent, _) = listener.accept().expect("first attempt");
            let _ = silent.read(&mut buf);
            // Retry: the tab is already gone.
            let (mut retry, _) = listener.accept().expect("retry");
            let _ = retry.read(&mut buf);
            let _ = retry.write_all(
                b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            );
        });
        assert_eq!(
            cdp_close_tab(&base, "tab-any"),
            Err("error_cdp_timeout".to_string())
        );
    }

    #[test]
    fn cdp_list_tabs_reports_timeout_as_error_not_empty() {
        let base = start_silent_server();
        let err = cdp_list_tabs(&base).expect_err("persistent timeout must error");
        assert_eq!(err, "error_cdp_timeout");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn run_osascript_drains_output_larger_than_pipe_buffer() {
        // >64 KiB of stdout: without concurrent draining the child blocks
        // on a full pipe and the 5s timeout fires, losing all output (#165 H4).
        let script = "set out to \"\"\nrepeat 7000 times\nset out to out & \"0123456789\"\nend repeat\nreturn out";
        let start = std::time::Instant::now();
        let out = NativeTabProvider::run_osascript(script, &[])
            .expect("large output must be drained, not timed out");
        assert!(
            out.len() > 65_536,
            "expected >64KiB drained, got {}",
            out.len()
        );
        assert!(
            start.elapsed() < NativeTabProvider::OSASCRIPT_TIMEOUT,
            "draining must finish before the timeout"
        );
    }

    /// An Apple event sent to a closed app launches it, so no list, close or
    /// focus script may `tell` a browser outside an `is running` check.
    #[test]
    fn no_tab_script_talks_to_a_browser_that_is_not_running() {
        let mut scripts = vec![
            ("Safari", applescript::safari_tabs()),
            ("Safari", applescript::safari_close()),
            ("Safari", applescript::safari_focus()),
        ];
        for browser in BrowserKind::all().iter().filter(|b| b.supports_cdp()) {
            let app = browser.applescript_app_name().expect("chromium app name");
            scripts.push((app, applescript::chromium_tabs(app)));
            scripts.push((app, applescript::chromium_close(app)));
            scripts.push((app, applescript::chromium_focus(app)));
        }
        assert_eq!(scripts.len(), 15);

        for (app, script) in scripts {
            let lines: Vec<&str> = script.lines().map(str::trim).collect();
            let tells: Vec<usize> = (0..lines.len())
                .filter(|&i| lines[i].starts_with("tell "))
                .collect();
            assert_eq!(tells.len(), 1, "one tell block per script: {script}");
            let tell = tells[0];
            assert_eq!(lines[tell], format!("tell application \"{app}\""));
            assert_eq!(
                lines[tell - 1],
                format!("if application \"{app}\" is running then"),
                "unguarded tell: {script}"
            );
            let end_tell = lines
                .iter()
                .position(|l| *l == "end tell")
                .expect("end tell");
            assert_eq!(lines[end_tell + 1], "end if", "guard not closed: {script}");
        }
    }

    fn process(exec_name: &str) -> CachedProcessInfo {
        CachedProcessInfo {
            exec_name: exec_name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn only_running_browsers_are_asked_for_tabs() {
        // Helpers and Safari's background agents stay alive or look alike:
        // they are not the browser.
        let processes = [
            process("Google Chrome Helper"),
            process("SafariBookmarksSyncAgent"),
            process("Brave Browser"),
            process("Arc"),
        ];
        assert_eq!(
            macos_running_browsers(&processes),
            [BrowserKind::Brave, BrowserKind::Arc]
        );
        assert!(macos_running_browsers(&[process("launchd")]).is_empty());
    }

    #[test]
    fn no_browser_is_ruled_out_before_the_first_process_sample() {
        assert_eq!(macos_running_browsers(&[]), BrowserKind::all());
    }

    #[test]
    fn cdp_close_tab_rejects_empty_tab_id() {
        let closed = cdp_close_tab("http://127.0.0.1:9", "").expect("empty id returns false");
        assert!(!closed);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn parse_lines_extracts_tab_fields_for_macos() {
        let raw =
            "1\u{1f}Tab One\u{1f}https://example.com\n2\u{1f}Tab Two\u{1f}https://example.org\n";
        let tabs = NativeTabProvider::parse_lines(raw, BrowserKind::Chrome);
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].id, "1");
        assert_eq!(tabs[0].title, "Tab One");
        assert_eq!(tabs[0].url, "https://example.com");
    }

    #[test]
    fn chromium_focus_script_matches_by_id_only() {
        // #136: focus must never fall back to URL matching (wrong-tab risk).
        let script = applescript::chromium_focus("Google Chrome");
        assert!(
            script.contains("targetID"),
            "script must take the id: {script}"
        );
        assert!(
            !script.contains("targetURL") && !script.contains("URL of t"),
            "focus script must not match by URL: {script}"
        );
        assert!(script.contains("not_found"));
    }

    // --- AppleScript sanitize + shared CDP runtime/client (#306) ---

    #[test]
    fn generated_tab_scripts_do_not_fork_subshells() {
        let chromium = applescript::chromium_tabs("Google Chrome");
        let safari = applescript::safari_tabs();
        for script in [&chromium, &safari] {
            assert!(
                !script.contains("do shell script"),
                "script must not fork a shell per tab: {script}"
            );
            assert!(script.contains("text item delimiters"));
            assert!(script.contains("sanitizeText"));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn parse_lines_preserves_quotes_unicode_and_spaces() {
        let raw = "7\u{1f}Mi \"Título\" pestaña 🦀\u{1f}https://example.com/a b?q=\"x\"\n";
        let tabs = NativeTabProvider::parse_lines(raw, BrowserKind::Chrome);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].title, "Mi \"Título\" pestaña 🦀");
        assert_eq!(tabs[0].url, "https://example.com/a b?q=\"x\"");
    }

    #[test]
    fn shared_cdp_runtime_and_client_are_singletons() {
        let r1 = shared_runtime().expect("runtime");
        let r2 = shared_runtime().expect("runtime");
        assert!(
            std::ptr::eq(r1, r2),
            "CDP calls must reuse one Tokio runtime"
        );
        let c1 = shared_loopback_client().expect("client");
        let c2 = shared_loopback_client().expect("client");
        assert!(
            std::ptr::eq(c1, c2),
            "CDP calls must reuse one reqwest::Client"
        );
    }

    #[test]
    fn sanitize_tab_id_rejects_empty() {
        assert!(sanitize_tab_id("").is_err());
    }

    #[test]
    fn sanitize_tab_id_rejects_long_input() {
        let long = "a".repeat(513);
        assert!(sanitize_tab_id(&long).is_err());
        assert!(sanitize_tab_id(&"a".repeat(512)).is_ok());
    }

    #[test]
    fn sanitize_tab_id_rejects_control_chars() {
        assert!(sanitize_tab_id("tab\x00id").is_err());
        assert!(sanitize_tab_id("tab\nid").is_err());
    }

    #[test]
    fn sanitize_tab_id_rejects_path_traversal() {
        assert!(sanitize_tab_id("../etc/passwd").is_err());
        assert!(sanitize_tab_id("foo/bar").is_err());
        assert!(sanitize_tab_id("foo\\bar").is_err());
        assert!(sanitize_tab_id("tab?x=1").is_err());
        assert!(sanitize_tab_id("tab#frag").is_err());
    }

    #[test]
    fn sanitize_tab_id_accepts_valid() {
        assert!(sanitize_tab_id("abc-123").is_ok());
        assert!(sanitize_tab_id("F8B3A4D2-1234").is_ok());
    }

    #[test]
    fn sanitize_tab_url_rejects_long_input() {
        let long = format!("https://example.com/{}", "a".repeat(4097));
        assert!(sanitize_tab_url(&long).is_err());
    }

    #[test]
    fn sanitize_tab_url_rejects_control_chars() {
        assert!(sanitize_tab_url("https://example.com/\x00").is_err());
    }

    #[test]
    fn sanitize_tab_url_rejects_disallowed_schemes() {
        assert!(sanitize_tab_url("file:///etc/passwd").is_err());
        assert!(sanitize_tab_url("javascript:alert(1)").is_err());
        assert!(sanitize_tab_url("data:text/html,<h1>hi</h1>").is_err());
    }

    #[test]
    fn sanitize_tab_url_accepts_valid_schemes() {
        assert!(sanitize_tab_url("https://example.com").is_ok());
        assert!(sanitize_tab_url("http://localhost:3000").is_ok());
        assert!(sanitize_tab_url("about:blank").is_ok());
        assert!(sanitize_tab_url("chrome://settings").is_ok());
        assert!(sanitize_tab_url("").is_ok()); // empty is allowed (some tabs have no URL)
    }

    #[test]
    fn browser_kind_methods() {
        assert!(BrowserKind::Chrome.supports_cdp());
        assert!(BrowserKind::Brave.supports_cdp());
        assert!(BrowserKind::Edge.supports_cdp());
        assert!(BrowserKind::Arc.supports_cdp());
        assert!(!BrowserKind::Safari.supports_cdp());
        assert!(!BrowserKind::Firefox.supports_cdp());

        assert_eq!(BrowserKind::Chrome.cdp_port(), 9222);
        assert_eq!(BrowserKind::Brave.cdp_port(), 9223);
        assert_eq!(BrowserKind::Edge.cdp_port(), 9224);
        assert_eq!(BrowserKind::Arc.cdp_port(), 9225);

        assert_eq!(BrowserKind::Chrome.display_name(), "Chrome");
        assert_eq!(BrowserKind::Brave.display_name(), "Brave");

        assert!(BrowserKind::Chrome.applescript_app_name().is_some());
        assert!(BrowserKind::Firefox.applescript_app_name().is_none());
    }

    #[test]
    fn browser_kind_from_str_works() {
        assert_eq!(
            BrowserKind::from_str("Chrome").unwrap(),
            BrowserKind::Chrome
        );
        assert_eq!(BrowserKind::from_str("Brave").unwrap(), BrowserKind::Brave);
        assert_eq!(BrowserKind::from_str("Edge").unwrap(), BrowserKind::Edge);
        assert_eq!(BrowserKind::from_str("Arc").unwrap(), BrowserKind::Arc);
        assert!(BrowserKind::from_str("Unknown").is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn native_provider_osascript_calls_are_non_panicking() {
        // Availability of Chrome/Safari automation varies by host (missing
        // app, AppleEvents authorization), so list results are checked
        // structurally: a success only ever carries tabs tagged with the
        // requested kind, and a failure carries a diagnostic message.
        let provider = NativeTabProvider;
        for kind in [BrowserKind::Chrome, BrowserKind::Safari] {
            match provider.list_tabs(kind) {
                Ok(tabs) => assert!(tabs.iter().all(|tab| tab.browser == kind)),
                Err(err) => assert!(!err.is_empty()),
            }
        }

        // A tab that does not exist can never report a successful close:
        // Ok(true) here would mean we closed somebody else's tab.
        let dummy_tab = BrowserTab {
            id: "non-existent-id".to_string(),
            title: "Dummy".to_string(),
            url: "https://example.invalid".to_string(),
            browser: BrowserKind::Chrome,
        };
        for kind in [BrowserKind::Chrome, BrowserKind::Safari] {
            assert_ne!(provider.close_tab(kind, &dummy_tab), Ok(true));
        }
    }

    #[test]
    fn cdp_list_tabs_for_assigns_correct_browser_kind() {
        let mut server = Server::new();
        let _mock = server
            .mock("GET", "/json/list")
            .with_status(200)
            .with_body(
                r#"[
                    {"id":"b1","type":"page","title":"Brave Tab","url":"https://brave.test"},
                    {"id":"b2","type":"page","title":"Brave Tab 2","url":"https://brave2.test"}
                ]"#,
            )
            .create();

        let tabs = cdp_list_tabs_for(&server.url(), BrowserKind::Brave)
            .expect("cdp_list_tabs_for should not fail");
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].browser, BrowserKind::Brave);
        assert_eq!(tabs[1].browser, BrowserKind::Brave);
        assert_eq!(tabs[0].id, "b1");
        assert_eq!(tabs[1].title, "Brave Tab 2");
    }

    #[test]
    fn cdp_list_tabs_handles_malformed_json() {
        let mut server = Server::new();
        let _mock = server
            .mock("GET", "/json/list")
            .with_status(200)
            .with_body("this is not valid json {{{")
            .create();

        // #165 H3: something answered but could not be decoded — a
        // transport/decode failure, not "no tabs".
        let err = cdp_list_tabs(&server.url()).expect_err("malformed JSON must error");
        assert_eq!(err, "error_cdp_unavailable");
    }

    #[test]
    fn cdp_list_tabs_returns_empty_for_empty_array() {
        let mut server = Server::new();
        let _mock = server
            .mock("GET", "/json/list")
            .with_status(200)
            .with_body("[]")
            .create();

        let tabs = cdp_list_tabs(&server.url()).expect("empty array should return empty vec");
        assert!(tabs.is_empty());
    }

    #[test]
    fn cdp_list_tabs_handles_missing_optional_fields() {
        let mut server = Server::new();
        let _mock = server
            .mock("GET", "/json/list")
            .with_status(200)
            .with_body(
                r#"[
                    {"id":"m1","type":"page"},
                    {"id":"m2","type":"page","title":null,"url":null}
                ]"#,
            )
            .create();

        let tabs =
            cdp_list_tabs(&server.url()).expect("missing optional fields should use defaults");
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].title, "");
        assert_eq!(tabs[0].url, "");
        assert_eq!(tabs[1].title, "");
        assert_eq!(tabs[1].url, "");
    }

    #[test]
    fn cdp_close_tab_rejects_special_chars() {
        let base = "http://127.0.0.1:9";

        let result_question = cdp_close_tab(base, "tab?id");
        assert!(result_question.is_err());
        assert_eq!(result_question.unwrap_err(), "error_invalid_tab_id");

        let result_hash = cdp_close_tab(base, "tab#id");
        assert!(result_hash.is_err());
        assert_eq!(result_hash.unwrap_err(), "error_invalid_tab_id");

        let result_slash = cdp_close_tab(base, "tab/id");
        assert!(result_slash.is_err());
        assert_eq!(result_slash.unwrap_err(), "error_invalid_tab_id");

        let result_backslash = cdp_close_tab(base, "tab\\id");
        assert!(result_backslash.is_err());
        assert_eq!(result_backslash.unwrap_err(), "error_invalid_tab_id");
    }

    #[test]
    fn cdp_close_tab_rejects_whitespace_only() {
        let result = cdp_close_tab("http://127.0.0.1:9", "   ")
            .expect("whitespace-only tab ID should return Ok(false)");
        assert!(!result);

        let result_tab = cdp_close_tab("http://127.0.0.1:9", "\t")
            .expect("tab-only tab ID should return Ok(false)");
        assert!(!result_tab);
    }

    #[test]
    fn map_cdp_targets_filters_all_non_page_types() {
        let targets = vec![
            CdpTabTarget {
                id: "sw1".into(),
                title: None,
                url: None,
                target_type: Some("service_worker".into()),
            },
            CdpTabTarget {
                id: "bg1".into(),
                title: Some("Background".into()),
                url: Some("chrome-extension://abc".into()),
                target_type: Some("background_page".into()),
            },
            CdpTabTarget {
                id: "wv1".into(),
                title: Some("Webview".into()),
                url: None,
                target_type: Some("webview".into()),
            },
            CdpTabTarget {
                id: "ot1".into(),
                title: None,
                url: None,
                target_type: Some("other".into()),
            },
        ];
        let tabs = map_cdp_targets_to_tabs(targets, BrowserKind::Chrome);
        assert!(tabs.is_empty());
    }

    #[test]
    fn browser_kind_all_returns_expected_browsers() {
        let all = BrowserKind::all();
        assert!(all.contains(&BrowserKind::Chrome));
        assert!(all.contains(&BrowserKind::Safari));
        assert!(all.contains(&BrowserKind::Brave));
        assert!(all.contains(&BrowserKind::Edge));
        assert!(all.contains(&BrowserKind::Arc));
    }

    #[test]
    fn is_native_tab_id_matches_only_minted_prefixes() {
        // Prefixes minted by windows_tabs::list_tabs_native.
        assert!(is_native_tab_id("uia-1-2-3"));
        assert!(is_native_tab_id("wt-1-2-3"));
        assert!(is_native_tab_id("win-1-2-3"));
        // CDP target ids (hex-ish, no dashes) are not native.
        assert!(!is_native_tab_id("AB12CD34EF56"));
        assert!(!is_native_tab_id(""));
        // Lookalikes that merely contain the letters/dash must not match.
        assert!(!is_native_tab_id("window-1"));
        assert!(!is_native_tab_id("my-uia-thing"));
    }

    #[test]
    fn browser_kind_from_str_firefox() {
        // Firefox is known (process detection) but unsupported for tab
        // control: FromStr must reject it explicitly (#136), matching
        // all() which excludes it and the close/focus error paths.
        let firefox = BrowserKind::from_str("Firefox");
        assert_eq!(firefox, Err("error_firefox_not_supported".to_string()));
        assert!(!BrowserKind::all().contains(&BrowserKind::Firefox));

        let safari = BrowserKind::from_str("Safari");
        assert!(safari.is_ok());
        assert_eq!(safari.unwrap(), BrowserKind::Safari);
    }

    #[test]
    fn sanitize_tab_url_rejects_ftp() {
        let result = sanitize_tab_url("ftp://files.example.com");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("error_tab_url_scheme"));
    }

    #[test]
    fn cdp_activate_tab_handles_success_failure_and_validation() {
        let mut server = Server::new();
        let _activate_ok = server
            .mock("GET", "/json/activate/tab-ok")
            .with_status(200)
            .create();
        let _activate_missing = server
            .mock("GET", "/json/activate/tab-missing")
            .with_status(404)
            .create();

        let ok = cdp_activate_tab(&server.url(), "tab-ok").expect("activate should not error");
        let missing =
            cdp_activate_tab(&server.url(), "tab-missing").expect("activate should not error");
        let refused = cdp_activate_tab("http://127.0.0.1:9", "tab-any")
            .expect("connection failures map false");

        assert!(ok);
        assert!(!missing);
        assert!(!refused);

        assert!(!cdp_activate_tab("http://127.0.0.1:9", "   ").unwrap());
        assert_eq!(
            cdp_activate_tab("http://127.0.0.1:9", "tab?id").unwrap_err(),
            "error_invalid_tab_id"
        );
        assert_eq!(
            cdp_activate_tab("http://127.0.0.1:9", "tab#id").unwrap_err(),
            "error_invalid_tab_id"
        );
    }

    #[test]
    fn cdp_list_tabs_for_non_success_with_specific_browser_is_empty() {
        let mut server = Server::new();
        let _mock = server
            .mock("GET", "/json/list")
            .with_status(503)
            .with_body("unavailable")
            .create();

        // #165 H3: renamed by contract — the error replaces the old
        // silent empty-vec mapping; only connection-refused is empty.
        let err = cdp_list_tabs_for(&server.url(), BrowserKind::Arc)
            .expect_err("non-2xx must be a typed error");
        assert_eq!(err, "error_cdp_http_status:503");
    }

    #[test]
    fn validate_cdp_url_allows_loopback_and_blocks_ssrf_bypasses() {
        assert!(validate_cdp_url("http://localhost:9222").is_ok());
        assert!(validate_cdp_url("http://127.0.0.1:9222").is_ok());
        assert!(validate_cdp_url("https://[::1]:9222").is_ok());

        for bad in [
            "http://example.com:9222",
            "http://127.0.0.1:80@evil.com",
            "http://localhost@evil.com",
            "http://user:pass@127.0.0.1:9222",
            "ftp://127.0.0.1:9222",
            "127.0.0.1:9222",
        ] {
            assert_eq!(
                validate_cdp_url(bad),
                Err("error_cdp_not_localhost".to_string()),
                "must reject {bad}"
            );
        }
    }

    #[test]
    fn cdp_list_tabs_retries_once_on_timeout_and_succeeds() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("local addr"));
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            // First request: accept and stay silent until the 2s client timeout.
            let (mut silent, _) = listener.accept().expect("first attempt");
            let _ = silent.read(&mut buf);
            // Retry: respond with one page target.
            let (mut retry, _) = listener.accept().expect("retry");
            let _ = retry.read(&mut buf);
            let body = r#"[{"id":"r1","type":"page","title":"Recovered","url":"https://ok.test"}]"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = retry.write_all(resp.as_bytes());
        });

        let tabs = cdp_list_tabs(&base).expect("single timeout must recover on retry");
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].id, "r1");
    }

    #[test]
    fn cdp_activate_tab_distinguishes_timeout_http_status_unavailable_and_404() {
        use std::io::{Read, Write};

        let mut server = Server::new();
        let _activate_404 = server
            .mock("GET", "/json/activate/tab-gone")
            .with_status(404)
            .create();
        let _activate_500 = server
            .mock("GET", "/json/activate/tab-broken")
            .with_status(500)
            .create();
        assert_eq!(cdp_activate_tab(&server.url(), "tab-gone"), Ok(false));
        assert_eq!(
            cdp_activate_tab(&server.url(), "tab-broken"),
            Err("error_cdp_http_status:500".to_string())
        );

        let silent = start_silent_server();
        assert_eq!(
            cdp_activate_tab(&silent, "tab-slow"),
            Err("error_cdp_timeout".to_string())
        );

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let garbage_base = format!("http://{}", listener.local_addr().expect("local addr"));
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"not-http\r\n\r\n");
                let _ = stream.flush();
            }
        });
        assert_eq!(
            cdp_activate_tab(&garbage_base, "tab-bad"),
            Err("error_cdp_unavailable".to_string())
        );
    }

    #[test]
    fn cdp_activate_tab_retries_once_on_timeout_and_succeeds() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("local addr"));
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            let (mut silent, _) = listener.accept().expect("first attempt");
            let _ = silent.read(&mut buf);
            let (mut retry, _) = listener.accept().expect("retry");
            let _ = retry.read(&mut buf);
            let _ = retry
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        });
        assert_eq!(cdp_activate_tab(&base, "tab-retry"), Ok(true));
    }

    #[test]
    fn read_pipe_bounded_drains_all_bytes_while_capping_retention() {
        let total = 200_000usize;
        let payload = vec![b'x'; total];
        struct CountingReader {
            remaining: usize,
            read_total: usize,
        }
        impl std::io::Read for CountingReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.remaining.min(buf.len());
                buf[..n].fill(b'x');
                self.remaining -= n;
                self.read_total += n;
                Ok(n)
            }
        }
        let mut reader = CountingReader {
            remaining: payload.len(),
            read_total: 0,
        };
        let kept = read_pipe_bounded(&mut reader, 65_536);
        assert_eq!(kept.len(), 65_536);
        assert_eq!(
            reader.read_total, total,
            "reader must drain past cap so child pipe never blocks"
        );
    }

    #[test]
    fn sanitize_tab_url_accepts_browser_specific_schemes() {
        assert!(sanitize_tab_url("chrome-extension://abc/index.html").is_ok());
        assert!(sanitize_tab_url("safari-web-extension://bundle/page.html").is_ok());
        assert!(sanitize_tab_url("brave://settings").is_ok());
        assert!(sanitize_tab_url("edge://favorites").is_ok());
        assert!(sanitize_tab_url("arc://bookmarks").is_ok());
    }
}
