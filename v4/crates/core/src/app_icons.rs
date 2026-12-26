use base64::Engine;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use std::time::Instant;
use std::time::{Duration, SystemTime};

const MAX_ICON_CACHE_ENTRIES: usize = 2048;
#[cfg(any(target_os = "macos", target_os = "windows"))]
const ICON_SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Default)]
struct IconCacheState {
    entries: HashMap<String, Option<String>>,
    order: VecDeque<String>,
}

impl IconCacheState {
    fn get(&self, key: &str) -> Option<&Option<String>> {
        self.entries.get(key)
    }

    fn insert(&mut self, key: String, value: Option<String>) {
        if self.entries.contains_key(&key) {
            self.order.retain(|existing| existing != &key);
            self.order.push_back(key.clone());
            self.entries.insert(key, value);
            return;
        }
        while self.entries.len() >= MAX_ICON_CACHE_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
    }
}

/// File-name prefixes of the on-disk icon cache in the temp dir
/// (`omnimon-win-icon-<hash>.png`, `omnimon-icon-<hash>-<px>.png`).
const ORPHAN_ICON_PREFIXES: [&str; 2] = ["omnimon-win-icon-", "omnimon-icon-"];
/// On-disk icons older than this are treated as orphans (#160): the
/// in-memory cache evicts by LRU, but the files it materialized were
/// never reaped, so the temp dir grew without bound.
const ORPHAN_ICON_MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;

fn is_orphan_icon_name(name: &str) -> bool {
    name.ends_with(".png")
        && ORPHAN_ICON_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

fn cleanup_orphan_icons_in(dir: &Path, max_age: Duration, now: SystemTime) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        if !is_orphan_icon_name(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Ok(mtime) = metadata.modified() else {
            continue;
        };
        // A future mtime (clock skew) yields age 0 and is kept.
        let age = now.duration_since(mtime).unwrap_or_default();
        if age > max_age && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Delete stale on-disk icon cache files from the temp dir. Best-effort:
/// per-entry failures are skipped and the number removed is returned.
pub fn cleanup_orphan_icons() -> usize {
    cleanup_orphan_icons_in(
        &std::env::temp_dir(),
        Duration::from_secs(ORPHAN_ICON_MAX_AGE_SECS),
        SystemTime::now(),
    )
}

type InFlightSignal = Arc<(Mutex<bool>, Condvar)>;

static ICON_CACHE: OnceLock<RwLock<IconCacheState>> = OnceLock::new();
static IN_FLIGHT_ICONS: OnceLock<Mutex<HashMap<String, InFlightSignal>>> = OnceLock::new();

fn icon_cache() -> &'static RwLock<IconCacheState> {
    ICON_CACHE.get_or_init(|| RwLock::new(IconCacheState::default()))
}

fn in_flight_map() -> &'static Mutex<HashMap<String, InFlightSignal>> {
    IN_FLIGHT_ICONS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct InFlightGuard<'a> {
    map: &'a Mutex<HashMap<String, InFlightSignal>>,
    key: String,
    signal: InFlightSignal,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.map.lock() {
            map.remove(&self.key);
        }
        let (done_lock, cvar) = &*self.signal;
        if let Ok(mut done) = done_lock.lock() {
            *done = true;
            cvar.notify_all();
        }
    }
}

pub fn resolve_process_icon_data_url(
    exe_path: Option<&str>,
    bundle_id: Option<&str>,
    process_name: &str,
    exec_name: &str,
) -> Option<String> {
    let cache_key = bundle_id
        .map(|value| format!("bundle:{value}"))
        .or_else(|| exe_path.map(|value| format!("path:{value}")))
        .unwrap_or_else(|| format!("name:{}:{}", process_name, exec_name));

    resolve_with_singleflight(icon_cache(), in_flight_map(), cache_key, || {
        resolve_native_icon_data_url(exe_path, bundle_id, process_name, exec_name)
    })
}

fn resolve_with_singleflight<F>(
    cache_lock: &RwLock<IconCacheState>,
    flight_lock: &Mutex<HashMap<String, InFlightSignal>>,
    cache_key: String,
    resolver: F,
) -> Option<String>
where
    F: FnOnce() -> Option<String>,
{
    if let Some(cached) = cache_lock
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .get(&cache_key)
    {
        return cached.clone();
    }

    loop {
        let existing_signal = {
            let mut flights = flight_lock.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(cached) = cache_lock
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .get(&cache_key)
            {
                return cached.clone();
            }
            if let Some(signal) = flights.get(&cache_key) {
                Some(Arc::clone(signal))
            } else {
                let signal = Arc::new((Mutex::new(false), Condvar::new()));
                flights.insert(cache_key.clone(), Arc::clone(&signal));
                drop(flights);

                let _guard = InFlightGuard {
                    map: flight_lock,
                    key: cache_key.clone(),
                    signal,
                };
                let resolved = resolver();
                cache_lock
                    .write()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(cache_key, resolved.clone());
                return resolved;
            }
        };

        if let Some(signal) = existing_signal {
            let (done_lock, cvar) = &*signal;
            let mut done = done_lock.lock().unwrap_or_else(|p| p.into_inner());
            while !*done {
                done = cvar.wait(done).unwrap_or_else(|p| p.into_inner());
            }
            if let Some(cached) = cache_lock
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .get(&cache_key)
            {
                return cached.clone();
            }
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn run_command_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
) -> Option<std::process::ExitStatus> {
    let mut child = cmd
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn resolve_native_icon_data_url(
    exe_path: Option<&str>,
    bundle_id: Option<&str>,
    process_name: &str,
    exec_name: &str,
) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        if let Some(data) = macos_icon_data_url(exe_path, bundle_id) {
            return Some(data);
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(data) = linux_icon_data_url(exe_path, process_name, exec_name) {
            return Some(data);
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(data) = windows_icon_data_url(exe_path) {
            return Some(data);
        }
    }

    let _ = (exe_path, bundle_id, process_name, exec_name);
    None
}

/// Largest icon file accepted before it is base64-encoded into IPC payloads.
const MAX_ICON_BYTES: u64 = 512 * 1024;

/// Longest side, in pixels, of icons exported from macOS `.icns` bundles. The
/// process list draws them at 12px and every metrics update carries them.
#[cfg(target_os = "macos")]
const MACOS_ICON_MAX_PX: u32 = 64;

/// Icon directories on Linux, relative to `/`, smallest theme size first: the
/// icon travels base64 encoded with every process that uses it (#160).
#[cfg(target_os = "linux")]
const LINUX_ICON_DIRS: [&str; 5] = [
    "usr/share/icons/hicolor/64x64/apps",
    "usr/share/icons/hicolor/128x128/apps",
    "usr/share/icons/hicolor/256x256/apps",
    "usr/share/pixmaps",
    "var/lib/flatpak/exports/share/icons/hicolor/256x256/apps",
];

/// Detect the image type from magic bytes. The file extension is never
/// trusted, and SVG (script-capable) is intentionally not accepted.
fn sniff_icon_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        Some("image/x-icon")
    } else {
        None
    }
}

fn file_to_data_url(path: &Path) -> Option<String> {
    use std::io::Read;

    let file = fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_ICON_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_ICON_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_ICON_BYTES {
        return None;
    }
    let mime = sniff_icon_mime(&bytes)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{mime};base64,{encoded}"))
}

#[cfg(target_os = "macos")]
fn macos_icon_data_url(exe_path: Option<&str>, bundle_id: Option<&str>) -> Option<String> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::process::Command;

    let app_root = macos_app_root(exe_path, bundle_id)?;

    let icon_source = macos_bundle_icon_file(&app_root)
        .or_else(|| first_matching_file(&app_root.join("Contents/Resources"), &["icns", "png"]))?;

    if icon_source.extension().and_then(|ext| ext.to_str()) == Some("png") {
        if let Some(data) = file_to_data_url(&icon_source) {
            return Some(data);
        }
        // Oversized PNG: fall through and let sips downscale it.
    }

    let mut hasher = DefaultHasher::new();
    icon_source.hash(&mut hasher);
    // `-Z` caps the longest side so the PNG stays well under
    // MAX_ICON_BYTES (a full 1024px icns export often exceeds 512 KiB).
    // The size is part of the cache name so older full-size exports are
    // not reused.
    let output_path = std::env::temp_dir().join(format!(
        "omnimon-icon-{}-{MACOS_ICON_MAX_PX}.png",
        hasher.finish()
    ));

    if !output_path.exists() {
        let max_px = MACOS_ICON_MAX_PX.to_string();
        let mut cmd = Command::new("sips");
        cmd.args([
            "-Z",
            &max_px,
            "-s",
            "format",
            "png",
            &icon_source.to_string_lossy(),
            "--out",
            &output_path.to_string_lossy(),
        ]);
        let status = run_command_with_timeout(&mut cmd, ICON_SUBPROCESS_TIMEOUT)?;
        if !status.success() {
            return None;
        }
    }

    file_to_data_url(&output_path)
}

/// Bundle root of a process. `exe_path` wins because it keeps the real case of
/// the volume; `bundle_id` is lowercased by `process_identity` and does not
/// resolve on case-sensitive APFS (#311).
#[cfg(target_os = "macos")]
fn macos_app_root(exe_path: Option<&str>, bundle_id: Option<&str>) -> Option<PathBuf> {
    exe_path
        .and_then(app_bundle_root_from_exe)
        .or_else(|| bundle_id.map(PathBuf::from))
}

#[cfg(target_os = "macos")]
fn app_bundle_root_from_exe(exe_path: &str) -> Option<PathBuf> {
    let marker = ".app/";
    let pos = exe_path.find(marker)?;
    Some(PathBuf::from(&exe_path[..pos + 4]))
}

#[cfg(target_os = "macos")]
fn macos_bundle_icon_file(app_root: &Path) -> Option<PathBuf> {
    let info = fs::read(app_root.join("Contents/Info.plist")).ok()?;
    let icon_name = if info.starts_with(b"bplist00") {
        // Binary property list: what Xcode emits for most native apps (#311).
        plist::Value::from_reader(std::io::Cursor::new(info))
            .ok()?
            .as_dictionary()?
            .get("CFBundleIconFile")?
            .as_string()?
            .trim()
            .to_string()
    } else {
        plist_value(std::str::from_utf8(&info).ok()?, "CFBundleIconFile")?
    };
    let mut path = app_root.join("Contents/Resources").join(&icon_name);
    if path.extension().is_none() {
        path.set_extension("icns");
    }
    path.exists().then_some(path)
}

#[cfg(target_os = "macos")]
fn plist_value(contents: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let start = contents.find(&needle)?;
    let tail = &contents[start + needle.len()..];
    let string_open = tail.find("<string>")? + "<string>".len();
    let string_close = tail[string_open..].find("</string>")?;
    Some(
        tail[string_open..string_open + string_close]
            .trim()
            .to_string(),
    )
}

#[cfg(target_os = "linux")]
fn linux_icon_data_url(
    exe_path: Option<&str>,
    process_name: &str,
    exec_name: &str,
) -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(path) = exe_path {
        if let Some(stem) = Path::new(path).file_stem().and_then(|stem| stem.to_str()) {
            candidates.push(stem.to_string());
        }
    }
    candidates.push(exec_name.to_string());
    candidates.push(process_name.to_string());
    candidates.push(crate::process_identity::normalize_process_name(
        process_name,
    ));

    linux_icon_in(Path::new("/"), &candidates)
}

#[cfg(target_os = "linux")]
fn linux_icon_in(root: &Path, candidates: &[String]) -> Option<String> {
    for candidate in candidates {
        if candidate.is_empty() {
            continue;
        }
        let variants = [candidate.clone(), candidate.to_ascii_lowercase()];
        for dir in LINUX_ICON_DIRS {
            for variant in &variants {
                for ext in ["png", "svg", "jpg", "jpeg"] {
                    let path = root.join(dir).join(format!("{variant}.{ext}"));
                    if path.exists() {
                        if let Some(data) = file_to_data_url(&path) {
                            return Some(data);
                        }
                    }
                }
            }
        }
    }

    None
}

/// PowerShell script for the Windows icon extraction (#299).
///
/// The source and destination paths are read from environment variables,
/// never interpolated into the script text: `exe_path` comes from the OS
/// for arbitrary running processes and may contain Unicode quote
/// characters (U+2018..U+201B) that PowerShell's lexer treats as string
/// delimiters, which would let a crafted path break out of a quoted
/// literal and execute arbitrary commands. Environment values are data,
/// not code, so no escaping is needed.
#[cfg(any(target_os = "windows", test))]
fn windows_icon_script() -> &'static str {
    "$src = $env:OMNIMON_ICON_SRC; $dst = $env:OMNIMON_ICON_DST; Add-Type -AssemblyName System.Drawing; $icon = [System.Drawing.Icon]::ExtractAssociatedIcon($src); if ($icon -ne $null) { $icon.ToBitmap().Save($dst, [System.Drawing.Imaging.ImageFormat]::Png) }"
}

#[cfg(target_os = "windows")]
fn windows_icon_data_url(exe_path: Option<&str>) -> Option<String> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let exe_path = exe_path?;
    let mut hasher = DefaultHasher::new();
    exe_path.hash(&mut hasher);
    if let Ok(meta) = fs::metadata(exe_path) {
        meta.len().hash(&mut hasher);
        if let Ok(modified) = meta.modified() {
            modified.hash(&mut hasher);
        }
    }
    let output =
        std::env::temp_dir().join(format!("omnimon-win-icon-{:016x}.png", hasher.finish()));

    if !output.exists() {
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-Command", windows_icon_script()]);
        cmd.env("OMNIMON_ICON_SRC", exe_path);
        cmd.env("OMNIMON_ICON_DST", output.as_os_str());

        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let status = run_command_with_timeout(&mut cmd, ICON_SUBPROCESS_TIMEOUT)?;
        if !status.success() {
            return None;
        }
    }

    file_to_data_url(&output)
}

#[cfg(target_os = "macos")]
fn first_matching_file(dir: &Path, extensions: &[&str]) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        // Sin extensión o con extensión no UTF-8: saltar la entrada, no
        // abortar la búsqueda (#311).
        let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
            continue;
        };
        if extensions
            .iter()
            .any(|candidate| ext.eq_ignore_ascii_case(candidate))
            && path.is_file()
        {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn first_matching_file_skips_extensionless_entries() {
        // #311: una entrada sin extensión (o con extensión no UTF-8) en
        // Contents/Resources no debe abortar la búsqueda del icono.
        // Se repite con nombres distintos porque el orden de read_dir no
        // está garantizado: con el `?` original, el round falla en cuanto
        // una entrada mala se itera antes que el .icns.
        // El .icns se crea el último y su nombre ordena tras toda la
        // basura: cualquier orden de iteración razonable (creación,
        // alfabético o por hash) pone antes una entrada sin extensión.
        for round in 0..12 {
            let dir =
                std::env::temp_dir().join(format!("omnimon-fmf-{round}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            for i in 0..60 {
                let junk = format!("junk-{round}-{i}");
                std::fs::write(dir.join(junk), b"x").unwrap();
            }
            std::fs::write(dir.join("README"), b"x").unwrap();
            // Un directorio con la extensión buscada tampoco es un icono.
            std::fs::create_dir_all(dir.join("aaa-folder.icns")).unwrap();
            let icns = dir.join("zzz-icon.icns");
            std::fs::write(&icns, b"x").unwrap();
            let found = first_matching_file(&dir, &["icns", "png"]);
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!(found, Some(icns), "round {round}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_app_root_prefers_exe_path_case_over_lowercased_bundle_id() {
        assert_eq!(
            macos_app_root(
                Some("/Applications/Warp.app/Contents/MacOS/stable"),
                Some("/applications/warp.app"),
            ),
            Some(PathBuf::from("/Applications/Warp.app"))
        );
        assert_eq!(
            macos_app_root(None, Some("/applications/warp.app")),
            Some(PathBuf::from("/applications/warp.app"))
        );
        assert_eq!(macos_app_root(Some("/usr/bin/true"), None), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_bundle_icon_file_reads_xml_and_binary_plists() {
        let root = std::env::temp_dir().join(format!("omnimon-plist-{}.app", std::process::id()));
        let resources = root.join("Contents/Resources");
        std::fs::create_dir_all(&resources).unwrap();
        let icon = resources.join("AppIcon.icns");
        std::fs::write(&icon, b"x").unwrap();
        let info = root.join("Contents/Info.plist");

        std::fs::write(
            &info,
            "<plist><dict><key>CFBundleIconFile</key><string>AppIcon</string></dict></plist>",
        )
        .unwrap();
        let from_xml = macos_bundle_icon_file(&root);

        let mut dict = plist::Dictionary::new();
        dict.insert(
            "CFBundleIconFile".to_string(),
            plist::Value::String("AppIcon".to_string()),
        );
        let mut binary = Vec::new();
        plist::Value::Dictionary(dict)
            .to_writer_binary(&mut binary)
            .unwrap();
        assert!(binary.starts_with(b"bplist00"));
        std::fs::write(&info, &binary).unwrap();
        let from_binary = macos_bundle_icon_file(&root);

        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(from_xml.as_ref(), Some(&icon));
        assert_eq!(from_binary.as_ref(), Some(&icon));
    }

    #[test]
    fn cleanup_orphan_icons_removes_only_stale_prefixed_files() {
        let dir =
            std::env::temp_dir().join(format!("omnimon-icon-cleanup-test-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create cleanup test dir");
        let stale = dir.join("omnimon-win-icon-0123456789abcdef.png");
        let fresh = dir.join("omnimon-icon-abc-256.png");
        let unrelated = dir.join("unrelated-0123456789abcdef.png");
        let not_png = dir.join("omnimon-icon-notes.txt");
        for path in [&stale, &fresh, &unrelated, &not_png] {
            fs::write(path, b"png").expect("write test icon");
        }

        // With the production 7-day horizon nothing just written is stale.
        let now = SystemTime::now();
        let removed_now = cleanup_orphan_icons_in(&dir, Duration::from_secs(7 * 24 * 3600), now);
        assert_eq!(removed_now, 0);
        assert!(fresh.exists() && stale.exists() && unrelated.exists());

        // Eight days later every file qualifies by age, so only the name
        // decides: both icons go, everything else stays.
        let later = now + Duration::from_secs(8 * 24 * 3600);
        let removed_expired =
            cleanup_orphan_icons_in(&dir, Duration::from_secs(7 * 24 * 3600), later);
        assert_eq!(removed_expired, 2);
        assert!(!stale.exists() && !fresh.exists());
        assert!(unrelated.exists(), "non-icon temp files must be kept");
        assert!(not_png.exists(), "only PNG files are icon cache entries");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_icon_cache_hit_after_miss() {
        let name = format!("cov-icon-{}", std::process::id());
        let first = resolve_process_icon_data_url(None, None, &name, &name);
        let second = resolve_process_icon_data_url(None, None, &name, &name);
        assert_eq!(first, second);
    }

    #[test]
    fn resolve_icon_uses_bundle_cache_key() {
        let bundle = format!("bundle-cov-{}", std::process::id());
        let first = resolve_process_icon_data_url(None, Some(&bundle), "proc", "proc");
        let second = resolve_process_icon_data_url(None, Some(&bundle), "other", "other");
        assert_eq!(first, second);
    }

    #[test]
    fn file_to_data_url_encodes_png() {
        let path = std::env::temp_dir().join(format!("omnimon-icon-{}.png", std::process::id()));
        std::fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();
        let url = file_to_data_url(&path).expect("png data url");
        assert!(url.starts_with("data:image/png;base64,"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn windows_icon_script_never_interpolates_paths() {
        // #299: exe_path comes from the OS for arbitrary running processes.
        // Interpolating it into a PowerShell -Command string allowed command
        // injection via Unicode quotes (U+2018..U+201B). The script must
        // read both paths from environment variables and contain no quoted
        // string literal a path could break out of.
        let script = windows_icon_script();
        assert!(script.contains("$env:OMNIMON_ICON_SRC"));
        assert!(script.contains("$env:OMNIMON_ICON_DST"));
        assert!(script.contains("ExtractAssociatedIcon($src)"));
        assert!(script.contains("Save($dst"));
        assert!(!script.contains('\''));
    }

    fn scratch_file(tag: &str, ext: &str, body: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "omnimon-icon-test-{tag}-{}.{ext}",
            std::process::id()
        ));
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn file_to_data_url_trusts_content_not_extension() {
        // Script-bearing SVG renamed to .png must not become an image.
        let svg = scratch_file(
            "svg",
            "png",
            b"<svg xmlns='http://www.w3.org/2000/svg'><script>1</script></svg>",
        );
        assert!(file_to_data_url(&svg).is_none());
        // Real PNG bytes under a misleading extension get the real MIME.
        let png = scratch_file("realpng", "ico", b"\x89PNG\r\n\x1a\nrest");
        assert!(file_to_data_url(&png)
            .unwrap()
            .starts_with("data:image/png;base64,"));
        // SVG by extension is rejected.
        let svg2 = scratch_file("svg2", "svg", b"<svg/>");
        assert!(file_to_data_url(&svg2).is_none());
        for p in [svg, png, svg2] {
            let _ = std::fs::remove_file(p);
        }
    }

    /// A full-size macOS app icon (1024px) routinely exports to a PNG larger
    /// than MAX_ICON_BYTES; it must be downscaled, not dropped.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_oversized_bundle_icon_is_downscaled_not_dropped() {
        use rand::RngCore;
        let root =
            std::env::temp_dir().join(format!("omnimon-icon-bundle-{}.app", std::process::id()));
        let res = root.join("Contents/Resources");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&res).unwrap();
        // 1024x1024 24-bit BMP of noise: incompressible, so the PNG is ~3 MiB.
        let (w, h) = (1024u32, 1024u32);
        let pixels = (w * h * 3) as usize;
        let mut bmp = Vec::with_capacity(54 + pixels);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(54 + pixels as u32).to_le_bytes());
        bmp.extend_from_slice(&[0, 0, 0, 0]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&w.to_le_bytes());
        bmp.extend_from_slice(&h.to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&[0u8; 24]);
        let mut noise = vec![0u8; pixels];
        rand::thread_rng().fill_bytes(&mut noise);
        bmp.extend_from_slice(&noise);
        let bmp_path = root.join("noise.bmp");
        std::fs::write(&bmp_path, &bmp).unwrap();
        let png_path = res.join("AppIcon.png");
        let ok = std::process::Command::new("sips")
            .args(["-s", "format", "png"])
            .arg(&bmp_path)
            .arg("--out")
            .arg(&png_path)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok);
        assert!(std::fs::metadata(&png_path).unwrap().len() > MAX_ICON_BYTES);

        let exe = root.join("Contents/MacOS/demo");
        let url = macos_icon_data_url(Some(&exe.to_string_lossy()), None);
        assert!(
            url.as_deref()
                .is_some_and(|u| u.starts_with("data:image/png;base64,")),
            "oversized bundle icon must be downscaled, got none"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn file_to_data_url_rejects_oversized_icon() {
        let mut body = b"\x89PNG\r\n\x1a\n".to_vec();
        body.resize(MAX_ICON_BYTES as usize + 1, 0);
        let big = scratch_file("big", "png", &body);
        assert!(file_to_data_url(&big).is_none());
        let _ = std::fs::remove_file(big);
    }

    #[test]
    fn file_to_data_url_rejects_unknown_extension() {
        let path = std::env::temp_dir().join(format!("omnimon-icon-{}.bin", std::process::id()));
        std::fs::write(&path, b"data").unwrap();
        assert!(file_to_data_url(&path).is_none());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_icon_lookup_exercises_system_search_paths() {
        // A name that cannot exist on any host must resolve to None, never
        // to a fabricated icon.
        assert!(resolve_process_icon_data_url(
            None,
            None,
            "definitely-not-a-real-process-name-xyz",
            "definitely-not-a-real-process-name-xyz",
        )
        .is_none());
        // /usr/bin/bash may or may not have an icon-theme entry depending
        // on the host; when found it must be a well-formed data URL.
        if let Some(found) =
            resolve_process_icon_data_url(Some("/usr/bin/bash"), None, "bash", "bash")
        {
            assert!(found.starts_with("data:image/"), "{found}");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_icon_lookup_takes_the_smallest_theme_size() {
        let root = std::env::temp_dir().join(format!("omnimon-icon-sizes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |size: &str, marker: u8| {
            let dir = root.join(format!("usr/share/icons/hicolor/{size}/apps"));
            std::fs::create_dir_all(&dir).unwrap();
            let mut body = b"\x89PNG\r\n\x1a\n".to_vec();
            body.push(marker);
            std::fs::write(dir.join("demo.png"), body).unwrap();
            dir.join("demo.png")
        };
        let large = put("256x256", 3);
        let names = [String::from("demo")];

        // Only a large icon installed: it is still used.
        assert_eq!(linux_icon_in(&root, &names), file_to_data_url(&large));

        let small = put("64x64", 1);
        put("128x128", 2);
        assert_eq!(linux_icon_in(&root, &names), file_to_data_url(&small));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn singleflight_runs_resolver_once_for_concurrent_waiters() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let cache = Arc::new(RwLock::new(IconCacheState::default()));
        let flights = Arc::new(Mutex::new(HashMap::new()));
        let calls = Arc::new(AtomicUsize::new(0));

        let c1 = Arc::clone(&cache);
        let f1 = Arc::clone(&flights);
        let calls1 = Arc::clone(&calls);
        let t1 = std::thread::spawn(move || {
            resolve_with_singleflight(&c1, &f1, "same-key".into(), || {
                calls1.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(80));
                Some("data:image/png;base64,AA==".into())
            })
        });

        std::thread::sleep(Duration::from_millis(15));
        let c2 = Arc::clone(&cache);
        let f2 = Arc::clone(&flights);
        let calls2 = Arc::clone(&calls);
        let t2 = std::thread::spawn(move || {
            resolve_with_singleflight(&c2, &f2, "same-key".into(), || {
                calls2.fetch_add(1, Ordering::SeqCst);
                Some("data:image/png;base64,BB==".into())
            })
        });

        let r1 = t1.join().unwrap();
        let r2 = t2.join().unwrap();
        assert_eq!(r1.as_deref(), Some("data:image/png;base64,AA=="));
        assert_eq!(r2, r1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn cache_evicts_oldest_without_clearing_entire_cache() {
        let mut cache = IconCacheState::default();
        for idx in 0..MAX_ICON_CACHE_ENTRIES {
            cache.insert(format!("k-{idx}"), Some(format!("v-{idx}")));
        }
        assert_eq!(cache.entries.len(), MAX_ICON_CACHE_ENTRIES);

        cache.insert("k-overflow".into(), Some("v-overflow".into()));
        assert_eq!(cache.entries.len(), MAX_ICON_CACHE_ENTRIES);
        assert!(cache.get("k-0").is_none());
        assert!(cache.get("k-1").is_some());
        assert!(cache.get("k-overflow").is_some());
    }

    #[cfg(unix)]
    #[test]
    fn subprocess_timeout_kills_slow_icon_command() {
        let mut cmd = Command::new("sleep");
        cmd.arg("5");
        let start = Instant::now();
        let status = run_command_with_timeout(&mut cmd, Duration::from_millis(80));
        assert!(status.is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
