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

/// One destination candidate for `quarantine_corrupt`: index 0 is the bare
/// timestamp name, index `n > 0` is its `-n` sibling. Kept in one place so
/// the reservation loop and the tests agree on the naming scheme.
fn quarantine_candidate(path: &Path, name: &str, index: u64) -> PathBuf {
    if index == 0 {
        path.with_file_name(format!("{name}.corrupt-{}.bak", unix_secs()))
    } else {
        path.with_file_name(format!("{name}.corrupt-{}-{index}.bak", unix_secs()))
    }
}

/// Move a corrupt file aside as `<name>.corrupt-<unix>.bak` and return the
/// backup path so callers can report it.
///
/// Contract (#553): every `Ok` return owns a backup file holding exactly
/// the bytes that were at `path` when the winning rename ran, and no
/// quarantine ever overwrites another quarantine's backup — even when
/// concurrent callers race on the same source within the same second
/// (settings recovery is serialized by `LAST_GOOD`, and the automations /
/// plugin engines construct once via `OnceLock`, but the helper is public
/// and its callers' single-init guards are not in this crate). The
/// destination is reserved with `create_new` before the rename, so two
/// callers can never both believe they own the same backup path; the loser
/// of a same-source race gets `NotFound` from the rename, never a silent
/// overwrite. On any failure after reserving, the empty reservation is
/// removed so a failed quarantine leaves no stray backup behind.
pub fn quarantine_corrupt(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    for index in 0.. {
        let bak = quarantine_candidate(path, &name, index);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&bak) {
            Ok(reservation) => {
                drop(reservation);
                return match fs::rename(path, &bak) {
                    Ok(()) => Ok(bak),
                    Err(e) => {
                        let _ = fs::remove_file(&bak);
                        Err(e)
                    }
                };
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("the candidate loop only ends via return")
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

    /// #553 contract, written down: concurrent quarantines never lose a
    /// distinct corrupt payload and never overwrite each other's backup.
    ///
    /// Determinism: no sleeps. Distinct paths are quarantined from threads
    /// released by one barrier in the same wall-clock second, so every
    /// destination starts from the same-second bare name; same-path racers
    /// are released by the same barrier so exactly one rename can win.
    /// Pre-creating the bare and `-1` destinations for the current second
    /// forces the reservation loop past them deterministically (the serial
    /// suffix path), which is the branch the old `exists()`+rename skipped
    /// only when no racer intervened.
    #[test]
    fn concurrent_quarantines_never_lose_distinct_payloads() {
        use std::collections::BTreeMap;
        use std::sync::Barrier;

        let d = tmpdir("conc-quarantine");
        // Force the suffix branch deterministically: occupy the bare and
        // -1 slots for the current and next two seconds on a sentinel
        // name (covering a second boundary during setup, no sleeps).
        let now = unix_secs();
        let sentinel = "sentinel.json";
        for t in now..now + 3 {
            for suffix in ["", "-1"] {
                let name = format!("{sentinel}.corrupt-{t}{suffix}.bak");
                fs::write(d.join(&name), format!("precreated{suffix}")).unwrap();
            }
        }
        fs::write(d.join(sentinel), b"{ sentinel").unwrap();
        let sentinel_bak = quarantine_corrupt(&d.join(sentinel)).unwrap();
        assert!(
            sentinel_bak.to_string_lossy().contains("-2.bak"),
            "occupied slots must be skipped, got {sentinel_bak:?}"
        );
        assert_eq!(fs::read(&sentinel_bak).unwrap(), b"{ sentinel");
        for suffix in ["", "-1"] {
            let name = format!("{sentinel}.corrupt-{now}{suffix}.bak");
            assert_eq!(
                fs::read(d.join(name)).unwrap(),
                format!("precreated{suffix}").into_bytes(),
                "pre-existing backup must survive quarantine untouched"
            );
        }

        // Distinct paths, one barrier, one second: four distinct payloads,
        // four backups, exact multiset.
        let payloads: Vec<Vec<u8>> = (0..4u32)
            .map(|i| {
                format!(
                    "{{\"broken\":{i},\"pad\":\"{}\"}}",
                    "z".repeat(32 + i as usize * 8)
                )
                .into_bytes()
            })
            .collect();
        let paths: Vec<PathBuf> = payloads
            .iter()
            .enumerate()
            .map(|(i, bytes)| {
                let p = d.join(format!("file{i}.json"));
                fs::write(&p, bytes).unwrap();
                p
            })
            .collect();
        let barrier = Arc::new(Barrier::new(4));
        let handles: Vec<_> = paths
            .iter()
            .cloned()
            .map(|p| {
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    quarantine_corrupt(&p)
                })
            })
            .collect();
        let returned: Vec<PathBuf> = handles
            .into_iter()
            .map(|h| h.join().unwrap().expect("distinct-path quarantine"))
            .collect();
        assert_eq!(returned.len(), 4);
        let mut got: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
        for bak in &returned {
            assert!(bak.exists(), "returned backup must exist: {bak:?}");
            *got.entry(fs::read(bak).unwrap()).or_insert(0) += 1;
        }
        let mut want: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
        for payload in &payloads {
            *want.entry(payload.clone()).or_insert(0) += 1;
        }
        assert_eq!(got, want, "every distinct payload preserved exactly once");

        // Same path, two racers: exactly one Ok owns the payload; the loser
        // fails (NotFound) and must not clobber the winner's backup. Repeated
        // rounds cover both interleavings without any timing assumption.
        for round in 0..8u32 {
            let f = d.join("race.json");
            let payload = format!("{{\"race\":{round}}}").into_bytes();
            fs::write(&f, &payload).unwrap();
            let barrier = Arc::new(Barrier::new(2));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let barrier = Arc::clone(&barrier);
                    let p = f.clone();
                    std::thread::spawn(move || {
                        barrier.wait();
                        quarantine_corrupt(&p)
                    })
                })
                .collect();
            let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
            let oks: Vec<&PathBuf> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
            assert_eq!(
                oks.len(),
                1,
                "round {round}: exactly one winner, results={results:?}"
            );
            assert_eq!(
                fs::read(oks[0]).unwrap(),
                payload,
                "round {round}: winner's backup holds the payload"
            );
            assert!(
                results
                    .iter()
                    .filter(|r| r.is_err())
                    .all(|r| { r.as_ref().unwrap_err().kind() == std::io::ErrorKind::NotFound }),
                "round {round}: loser must fail NotFound, got {results:?}"
            );
        }
        // The loser of every same-source race must leave no empty
        // reservation behind: no zero-byte `.bak` from a failed quarantine.
        let leftovers: Vec<PathBuf> = fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.to_string_lossy().contains(".corrupt-")
                    && fs::metadata(p).map(|m| m.len() == 0).unwrap_or(false)
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "failed quarantines must not leave empty reservations: {leftovers:?}"
        );
        let _ = fs::remove_dir_all(&d);
    }
}
