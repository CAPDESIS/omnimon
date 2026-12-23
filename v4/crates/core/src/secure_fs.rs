//! Private, durable file helpers for local state (settings, audit logs).
//!
//! - Files are created `0600` and directories `0700` on Unix.
//! - Whole-file writes go through a unique temp file in the same directory,
//!   are fsynced, then renamed over the target, so a crash never leaves a
//!   half-written JSON file.
//! - Corrupt files are moved aside as `<name>.corrupt-<unix>.bak` instead of
//!   being silently replaced by defaults.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Create `dir` (and parents), restricting the leaf to `0700` on Unix only
/// when this call created it. Pre-existing directories (for example the
/// system temp dir) are never re-permissioned.
pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    let existed = dir.is_dir();
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Create `dir` (and parents) and always restrict the leaf to `0700` on
/// Unix, including when it already existed with looser permissions (#149).
/// Only for directories this app owns (the data dir and below), never for
/// shared system paths.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Open `path` for append, creating it `0600` on Unix and tightening an
/// existing file to `0600`.
pub fn open_private_append(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Atomically replace `path` with `bytes` (temp file + fsync + rename +
/// directory fsync). The result is `0600` on Unix.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    let dir: PathBuf = parent.map(Path::to_path_buf).unwrap_or_else(|| ".".into());
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let nonce = format!(
        "{}-{}-{}",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed),
        unix_secs()
    );
    let tmp = dir.join(format!(".{name}.{nonce}.tmp"));

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| {
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace_file(&tmp, path)?;
        sync_dir(&dir);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Rename `from` over `to`. Windows refuses the replacement for a moment while
/// another thread, the desktop app or an antivirus holds the target open, so
/// the attempt is repeated there for up to 200 ms.
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    for _ in 0..20 {
        match fs::rename(from, to) {
            // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => return other,
        }
    }
    fs::rename(from, to)
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Move a corrupt file aside as `<name>.corrupt-<unix>.bak` and return the
/// backup path so callers can report it.
pub fn quarantine_corrupt(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let mut bak = path.with_file_name(format!("{name}.corrupt-{}.bak", unix_secs()));
    let mut n = 1;
    while bak.exists() {
        bak = path.with_file_name(format!("{name}.corrupt-{}-{n}.bak", unix_secs()));
        n += 1;
    }
    fs::rename(path, &bak)?;
    Ok(bak)
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "omnimon-secure-fs-{tag}-{}-{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        create_private_dir(&d).unwrap();
        d
    }

    #[cfg(unix)]
    #[test]
    fn files_are_0600_and_dirs_0700() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir("perm");
        let f = d.join("a.json");
        write_atomic(&f, b"{}").unwrap();
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&d).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let log = d.join("a.log");
        drop(open_private_append(&log).unwrap());
        assert_eq!(
            fs::metadata(&log).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn concurrent_atomic_writes_always_leave_valid_json() {
        let d = tmpdir("conc");
        let f = Arc::new(d.join("p.json"));
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let f = Arc::clone(&f);
                std::thread::spawn(move || {
                    for i in 0..50 {
                        let body =
                            format!("{{\"t\":{t},\"i\":{i},\"pad\":\"{}\"}}", "x".repeat(2048));
                        write_atomic(&f, body.as_bytes()).unwrap();
                        let read = fs::read_to_string(&*f).unwrap();
                        serde_json::from_str::<serde_json::Value>(&read).expect("never torn");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let leftovers = fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_tightens_preexisting_loose_file() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir("tighten");
        let f = d.join("report.enc");
        fs::write(&f, b"old").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
        write_atomic(&f, b"new-secret").unwrap();
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read(&f).unwrap(), b"new-secret");
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_private_dir_tightens_preexisting_loose_dir() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir("ensure-private");
        let sub = d.join("data");
        fs::create_dir_all(&sub).unwrap();
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
        ensure_private_dir(&sub).unwrap();
        assert_eq!(
            fs::metadata(&sub).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn quarantine_preserves_corrupt_bytes() {
        let d = tmpdir("corrupt");
        let f = d.join("p.json");
        fs::write(&f, b"{ truncated").unwrap();
        let bak = quarantine_corrupt(&f).unwrap();
        assert!(!f.exists());
        assert_eq!(fs::read(&bak).unwrap(), b"{ truncated");
        assert!(bak.to_string_lossy().contains(".corrupt-"));
        let _ = fs::remove_dir_all(&d);
    }
}
