//! `omnimon doctor` diagnostics and `omnimon release` signing/manifest commands.

use super::args::{ReleaseCommands, EXIT_CRYPTO, EXIT_IO, EXIT_NOT_FOUND, EXIT_USAGE};
use core::crypto;

/// Doctor line for the Windows network-capture probe (#200).
///
/// Windows builds of desktop/CLI/TUI compile `macmon_core` **without** the
/// `network-capture` feature (see the `cfg(not(target_os = "windows"))`
/// dependency tables), and no WinDivert DLL/driver is bundled, so packet
/// capture is unsupported there regardless of any stray local install.
pub(super) fn windows_capture_status_line(windivert_present: bool) -> String {
    if windivert_present {
        "⚠️ WinDivert present, but packet capture is not supported in Windows builds (network-capture disabled; WinDivert not bundled).".to_string()
    } else {
        "⚠️ Packet capture not supported in Windows builds (network-capture disabled; WinDivert not bundled).".to_string()
    }
}

/// Doctor line for the Linux eBPF object probe (#201).
///
/// No BPF object ships with the app yet, so the collector falls back
/// unless an operator-provided object exists at the configured path.
/// Even then, loading/attaching kprobes requires CAP_BPF/CAP_PERFMON at
/// runtime. The line must never claim eBPF is "enabled" from presence
/// alone.
pub(super) fn linux_ebpf_status_line(object_path: &str, object_exists: bool) -> String {
    if object_exists {
        format!(
            "✅ eBPF object ({object_path}) found (load still requires CAP_BPF/CAP_PERFMON at runtime)."
        )
    } else {
        format!(
            "⚠️ eBPF object ({object_path}) not found or not allowed: eBPF capture unavailable (object not bundled with the app; falling back to /proc/net). Loading eBPF also requires CAP_BPF/CAP_PERFMON."
        )
    }
}

pub(super) fn run_doctor_with<F>(keyring_probe: F) -> Result<(), i32>
where
    F: FnOnce() -> Result<(), String>,
{
    println!("🩺 OmniMon System Health Check\n");

    let os = std::env::consts::OS;
    println!("Operating System: {}", os);
    println!("Architecture:   {}", std::env::consts::ARCH);
    println!("CLI Version:    {}", env!("CARGO_PKG_VERSION"));
    // Resolved data dir (#150): OMNIMON_DATA_DIR override > XDG/dirs, so
    // support reports show which settings this command reads.
    println!(
        "Data directory: {}",
        core::settings::omnimon_data_dir().display()
    );

    println!("\n[Drivers & Network Capture]");
    match os {
        "macos" => {
            let pcap_exists = std::path::Path::new("/usr/lib/libpcap.dylib").exists()
                || std::path::Path::new("/usr/lib/libpcap.A.dylib").exists()
                || std::path::Path::new("/opt/homebrew/lib/libpcap.dylib").exists();
            let bpf_readable = std::fs::OpenOptions::new()
                .read(true)
                .open("/dev/bpf0")
                .is_ok();
            if pcap_exists {
                println!("✅ libpcap (macOS native packet capture) found.");
            } else {
                println!("⚠️ libpcap dylib not found at standard paths (relying on dyld cache).");
            }
            if bpf_readable {
                println!("✅ /dev/bpf0 is readable (ChmodBPF/root active).");
            } else {
                println!("⚠️ /dev/bpf0 not readable by current user (packet capture requires ChmodBPF or sudo).");
            }
        }
        "windows" => {
            let windivert_present = std::path::Path::new("WinDivert.dll").exists()
                || std::path::Path::new("C:\\Windows\\System32\\drivers\\WinDivert64.sys").exists();
            println!("{}", windows_capture_status_line(windivert_present));
        }
        "linux" => {
            let btf_exists = std::path::Path::new("/sys/kernel/btf/vmlinux").exists();
            let ebpf_obj = std::env::var("OMNIMON_EBPF_OBJECT")
                .unwrap_or_else(|_| "/opt/omnimon/tcp_udp_sendmsg.bpf.o".to_string());
            let obj_exists = core::network::validate_ebpf_object_path(
                &ebpf_obj,
                std::path::Path::new(core::network::EBPF_OBJECT_DIR),
            )
            .is_ok();
            println!(
                "{} Kernel BTF: {}",
                if btf_exists { "✅" } else { "⚠️" },
                if btf_exists {
                    "available"
                } else {
                    "missing (/sys/kernel/btf/vmlinux)"
                }
            );
            println!("{}", linux_ebpf_status_line(&ebpf_obj, obj_exists));
        }
        _ => println!("⚠️ Unknown OS driver status."),
    }

    println!("\n[Security & Keyring]");
    if let Err(e) = keyring_probe() {
        eprintln!("❌ Native OS Keyring probe failed: {}", e);
        return Err(EXIT_CRYPTO);
    }
    println!("✅ Native OS Keyring roundtrip successful.");
    println!("\nHealth check complete.");
    Ok(())
}

/// Loads the Ed25519 signing key from a file or from the OS keyring.
pub(super) fn load_signing_key(key_file: Option<&str>) -> Result<crypto::SigningKey, i32> {
    if let Some(path) = key_file {
        let content = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("Error reading key file '{}': {}", path, e);
                return Err(EXIT_IO);
            }
        };
        match crypto::import_signing_key(content.trim()) {
            Ok(k) => Ok(k),
            Err(e) => {
                eprintln!("Error parsing signing key: {}", e);
                Err(EXIT_CRYPTO)
            }
        }
    } else {
        signing_key_from_keyring(
            || core::credential_store::keyring_entry("omnimon_release", "ed25519_signing_key"),
            &mut std::io::stderr(),
        )
    }
}

/// How to create the signing key. No download installs an `omnimon` command,
/// so the hints name the source build.
const GENERATE_KEY_HINT: &str = "'cargo run -p cli -- release generate-keypair' from the v4 folder";

/// Reads the Ed25519 signing key from the keyring entry `open` returns and
/// writes what went wrong, and what to run next, to `err`.
pub(super) fn signing_key_from_keyring(
    open: impl FnOnce() -> Result<keyring_core::Entry, keyring_core::Error>,
    err: &mut impl std::io::Write,
) -> Result<crypto::SigningKey, i32> {
    let entry = match open() {
        Ok(e) => e,
        Err(e) => {
            let _ = writeln!(err, "Error: cannot access OS keyring: {}", e);
            let _ = writeln!(
                err,
                "Hint: run {GENERATE_KEY_HINT} first, or use --key-file"
            );
            return Err(EXIT_CRYPTO);
        }
    };
    let stored = match entry.get_password() {
        Ok(s) => s,
        Err(_) => {
            let _ = writeln!(err, "Error: no signing key found in OS keyring.");
            let _ = writeln!(err, "Run {GENERATE_KEY_HINT}, or provide --key-file");
            return Err(EXIT_NOT_FOUND);
        }
    };
    match crypto::import_signing_key(&stored) {
        Ok(k) => Ok(k),
        Err(e) => {
            let _ = writeln!(err, "Error: signing key in keyring is corrupted: {}", e);
            Err(EXIT_CRYPTO)
        }
    }
}

/// Best-effort platform/arch detection from filename conventions.
pub(super) fn detect_platform_arch(filename: &str) -> (String, String) {
    let lower = filename.to_lowercase();
    let platform = if lower.contains("linux") {
        "linux"
    } else if lower.contains("macos") || lower.contains("darwin") || lower.contains(".dmg") {
        "macos"
    } else if lower.contains("windows") || lower.contains(".msi") || lower.contains(".exe") {
        "windows"
    } else {
        "unknown"
    };

    let arch = if lower.contains("universal") {
        "universal"
    } else if lower.contains("aarch64") || lower.contains("arm64") {
        "aarch64"
    } else if lower.contains("x86_64") || lower.contains("amd64") {
        "x86_64"
    } else {
        "unknown"
    };

    (platform.to_string(), arch.to_string())
}

/// Returns today's date as YYYY-MM-DD without pulling in the chrono crate.
pub(super) fn chrono_date_today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    // Simple date calculation
    let days = now / 86400;
    let mut y = 1970i64;
    let mut remaining = days as i64;
    loop {
        let days_in_year = if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) {
            366
        } else {
            365
        };
        if remaining < days_in_year {
            break;
        }
        remaining -= days_in_year;
        y += 1;
    }
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut m = 0;
    for (i, &md) in month_days.iter().enumerate() {
        if remaining < md {
            m = i + 1;
            break;
        }
        remaining -= md;
    }
    let d = remaining + 1;
    format!("{:04}-{:02}-{:02}", y, m, d)
}

pub(super) fn handle_doctor() -> Result<(), i32> {
    run_doctor_with(|| {
        let entry = core::credential_store::keyring_entry("omnimon_crabnebula", "doctor_probe")
            .map_err(|e| e.to_string())?;
        entry.set_password("probe").map_err(|e| e.to_string())?;
        let got = entry.get_password().map_err(|e| e.to_string())?;
        let _ = entry.delete_credential();
        if got != "probe" {
            return Err("keyring roundtrip mismatch".to_string());
        }
        Ok(())
    })?;
    Ok(())
}

pub(super) fn handle_release(command: &ReleaseCommands) -> Result<(), i32> {
    match command {
        ReleaseCommands::GenerateKeypair => {
            let (signing_key, verifying_key) = crypto::generate_ed25519_keypair();

            // Store private key in OS keyring
            let entry = match core::credential_store::keyring_entry(
                "omnimon_release",
                "ed25519_signing_key",
            ) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("Error: cannot access OS keyring: {}", e);
                    return Err(EXIT_CRYPTO);
                }
            };

            let private_b64 = crypto::export_signing_key(&signing_key);
            match entry.set_password(&private_b64) {
                Ok(_) => {
                    println!("Ed25519 signing key stored in OS keyring.");
                }
                Err(e) => {
                    eprintln!("Error: failed to store signing key: {}", e);
                    return Err(EXIT_CRYPTO);
                }
            }

            let public_b64 = crypto::export_public_key(&verifying_key);
            println!("Public key (base64):");
            println!("{}", public_b64);
            println!();
            println!("Add this to tauri.conf.json plugins.updater.pubkey");
            println!("and distribute it with your application.");
        }
        ReleaseCommands::Sign {
            file,
            version,
            key_file,
        } => {
            let signing_key = load_signing_key(key_file.as_deref())?;

            let data = match std::fs::read(file) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("Error reading '{}': {}", file, e);
                    return Err(EXIT_IO);
                }
            };

            let sig = crypto::sign_release(&signing_key, &data, version);
            let sig_json = match serde_json::to_string_pretty(&sig) {
                Ok(j) => j,
                Err(e) => {
                    eprintln!("Error serializing signature: {}", e);
                    return Err(EXIT_USAGE);
                }
            };

            let sig_path = format!("{}.sig.json", file);
            if let Err(e) = std::fs::write(&sig_path, &sig_json) {
                eprintln!("Error writing signature: {}", e);
                return Err(EXIT_IO);
            }

            println!("SHA-256:   {}", sig.sha256);
            println!("Signature: {}", sig_path);
            println!("Version:   {}", sig.version);
        }
        ReleaseCommands::Verify { file, sig, pubkey } => {
            let data = match std::fs::read(file) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("Error reading '{}': {}", file, e);
                    return Err(EXIT_IO);
                }
            };

            let sig_content = match std::fs::read_to_string(sig) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("Error reading signature '{}': {}", sig, e);
                    return Err(EXIT_IO);
                }
            };

            let release_sig: crypto::ReleaseSignature = match serde_json::from_str(&sig_content) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("Error parsing signature JSON: {}", e);
                    return Err(EXIT_USAGE);
                }
            };

            // Trust only the key pinned in this build unless --pubkey is given.
            // The public key inside the .sig.json is never trusted by itself.
            match crypto::verify_release_pinned(
                &data,
                &release_sig,
                pubkey.as_deref(),
                crypto::RELEASE_SIGNING_PUBLIC_KEY_B64,
            ) {
                Ok(()) => {
                    println!("Verification PASSED");
                    println!("  SHA-256:   {}", release_sig.sha256);
                    println!("  Version:   {}", release_sig.version);
                }
                Err(e) => {
                    eprintln!("Verification FAILED: {}", e);
                    return Err(EXIT_CRYPTO);
                }
            }
        }
        ReleaseCommands::Checksum { file } => {
            let data = match std::fs::read(file) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("Error reading '{}': {}", file, e);
                    return Err(EXIT_IO);
                }
            };
            let hash = crypto::sha256_hex(&data);
            println!("{}  {}", hash, file);
        }
        ReleaseCommands::Manifest {
            version,
            dir,
            output,
            key_file,
        } => {
            let signing_key = load_signing_key(key_file.as_deref())?;

            let dir_path = std::path::Path::new(dir.as_str());
            if !dir_path.is_dir() {
                eprintln!("Error: '{}' is not a directory", dir);
                return Err(EXIT_NOT_FOUND);
            }

            let entries = match std::fs::read_dir(dir_path) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("Error reading directory: {}", e);
                    return Err(EXIT_IO);
                }
            };

            let mut artifacts = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let filename = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();

                // Skip manifest itself and signature files
                if filename == "releases.json"
                    || filename.ends_with(".sig.json")
                    || filename.ends_with(".sha256")
                {
                    continue;
                }

                let data = match std::fs::read(&path) {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("Warning: cannot read '{}': {}", filename, e);
                        continue;
                    }
                };

                let (platform, arch) = detect_platform_arch(&filename);
                let artifact =
                    crypto::sign_artifact(&signing_key, &data, &filename, &platform, &arch);
                println!(
                    "  Signed: {} ({}/{}, {} bytes)",
                    filename, platform, arch, artifact.size_bytes
                );
                artifacts.push(artifact);
            }

            if artifacts.is_empty() {
                eprintln!("No artifacts found in '{}'", dir);
                return Err(EXIT_NOT_FOUND);
            }

            let date = chrono_date_today();
            let manifest = crypto::build_release_manifest(&signing_key, version, &date, artifacts);

            let manifest_json = match serde_json::to_string_pretty(&manifest) {
                Ok(j) => j,
                Err(e) => {
                    eprintln!("Error serializing manifest: {}", e);
                    return Err(EXIT_USAGE);
                }
            };

            let output_path = output
                .clone()
                .unwrap_or_else(|| format!("{}/releases.json", dir));
            if let Err(e) = std::fs::write(&output_path, &manifest_json) {
                eprintln!("Error writing manifest: {}", e);
                return Err(EXIT_IO);
            }
            println!(
                "Release manifest written to {} ({} artifacts)",
                output_path,
                manifest.artifacts.len()
            );
        }
        ReleaseCommands::VerifyManifest { file, pubkey } => {
            let content = match std::fs::read_to_string(file) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("Error reading '{}': {}", file, e);
                    return Err(EXIT_IO);
                }
            };

            let manifest: crypto::ReleaseManifest = match serde_json::from_str(&content) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("Error parsing manifest JSON: {}", e);
                    return Err(EXIT_USAGE);
                }
            };

            let pubkey_b64 = match pubkey {
                Some(k) => k.clone(),
                None => {
                    eprintln!("Error: --pubkey is required to verify a manifest");
                    return Err(EXIT_USAGE);
                }
            };

            let verifying_key = match crypto::import_public_key(&pubkey_b64) {
                Ok(k) => k,
                Err(e) => {
                    eprintln!("Error loading public key: {}", e);
                    return Err(EXIT_CRYPTO);
                }
            };

            match crypto::verify_release_manifest(&manifest, &verifying_key) {
                Ok(()) => {
                    println!("Manifest verification PASSED");
                    println!("  Version:   {}", manifest.version);
                    println!("  Date:      {}", manifest.date);
                    println!("  Artifacts: {}", manifest.artifacts.len());
                    for a in &manifest.artifacts {
                        println!(
                            "    {} ({}/{}, {} bytes)",
                            a.filename, a.platform, a.arch, a.size_bytes
                        );
                    }
                }
                Err(e) => {
                    eprintln!("Manifest verification FAILED: {}", e);
                    return Err(EXIT_CRYPTO);
                }
            }
        }
    }
    Ok(())
}
