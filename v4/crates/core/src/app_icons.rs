use base64::Engine;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

static ICON_CACHE: OnceLock<RwLock<HashMap<String, Option<String>>>> = OnceLock::new();

fn icon_cache() -> &'static RwLock<HashMap<String, Option<String>>> {
    ICON_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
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

    if let Ok(cache) = icon_cache().read() {
        if let Some(cached) = cache.get(&cache_key) {
            return cached.clone();
        }
    }

    let resolved = resolve_native_icon_data_url(exe_path, bundle_id, process_name, exec_name);

    if let Ok(mut cache) = icon_cache().write() {
        // Cap cache at 2048 entries to prevent unbounded memory growth
        // in long-running sessions with high process churn.
        if cache.len() >= 2048 {
            cache.clear();
        }
        cache.insert(cache_key, resolved.clone());
    }

    resolved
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

/// Longest side, in pixels, of icons exported from macOS `.icns` bundles.
#[cfg(target_os = "macos")]
const MACOS_ICON_MAX_PX: u32 = 256;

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

    let app_root = bundle_id
        .map(PathBuf::from)
        .or_else(|| exe_path.and_then(app_bundle_root_from_exe))?;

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
        let status = Command::new("sips")
            .args([
                "-Z",
                &max_px,
                "-s",
                "format",
                "png",
                &icon_source.to_string_lossy(),
                "--out",
                &output_path.to_string_lossy(),
            ])
            .status()
            .ok()?;
        if !status.success() {
            return None;
        }
    }

    file_to_data_url(&output_path)
}

#[cfg(target_os = "macos")]
fn app_bundle_root_from_exe(exe_path: &str) -> Option<PathBuf> {
    let marker = ".app/";
    let pos = exe_path.find(marker)?;
    Some(PathBuf::from(&exe_path[..pos + 4]))
}

#[cfg(target_os = "macos")]
fn macos_bundle_icon_file(app_root: &Path) -> Option<PathBuf> {
    let plist = fs::read_to_string(app_root.join("Contents/Info.plist")).ok()?;
    let icon_name = plist_value(&plist, "CFBundleIconFile")?;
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

    let dirs = [
        "/usr/share/icons/hicolor/256x256/apps",
        "/usr/share/icons/hicolor/128x128/apps",
        "/usr/share/icons/hicolor/64x64/apps",
        "/usr/share/pixmaps",
        "/var/lib/flatpak/exports/share/icons/hicolor/256x256/apps",
    ];

    for candidate in candidates {
        if candidate.is_empty() {
            continue;
        }
        let variants = [candidate.clone(), candidate.to_ascii_lowercase()];
        for dir in dirs {
            for variant in &variants {
                for ext in ["png", "svg", "jpg", "jpeg"] {
                    let path = Path::new(dir).join(format!("{variant}.{ext}"));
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
    use std::process::Command;

    let exe_path = exe_path?;
    let output = std::env::temp_dir().join(format!(
        "omnimon-win-icon-{}.png",
        exe_path.replace(['\\', ':'], "_")
    ));

    if !output.exists() {
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-Command", windows_icon_script()]);
        cmd.env("OMNIMON_ICON_SRC", exe_path);
        cmd.env("OMNIMON_ICON_DST", output.as_os_str());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let status = cmd.status().ok()?;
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
        let ext = path.extension().and_then(|ext| ext.to_str())?;
        if extensions
            .iter()
            .any(|candidate| ext.eq_ignore_ascii_case(candidate))
        {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let _ = resolve_process_icon_data_url(Some("/usr/bin/bash"), None, "bash", "bash");
        let _ = resolve_process_icon_data_url(
            None,
            None,
            "definitely-not-a-real-process-name-xyz",
            "definitely-not-a-real-process-name-xyz",
        );
    }
}
