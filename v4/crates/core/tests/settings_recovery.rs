//! Reading `preferences.json` while another writer is on it, or after it was
//! left broken, must not turn AI privacy mode off.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use core::settings::read_settings_from;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "omnimon-settings-recovery-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn backups(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .expect("read scratch dir")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.to_string_lossy().contains(".corrupt-"))
        .collect()
}

fn saved_preferences() -> String {
    format!(
        r#"{{"aiPrivacyMode":true,"theme":"dark","columns":"{}"}}"#,
        "x".repeat(4096)
    )
}

/// The desktop store plugin writes with `fs::write`: truncate, then write.
#[test]
fn a_write_in_progress_is_not_treated_as_corruption() {
    let dir = scratch("race");
    let path = dir.join("preferences.json");
    let content = saved_preferences();
    std::fs::write(&path, &content).expect("first write");
    let stop = AtomicBool::new(false);

    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                std::fs::write(&path, &content).expect("rewrite");
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let until = Instant::now() + Duration::from_secs(2);
        let mut wrong = 0u32;
        while Instant::now() < until {
            let settings = read_settings_from(&path);
            if settings.ai_privacy_mode != Some(true) || settings.theme.as_deref() != Some("dark") {
                wrong += 1;
            }
        }
        stop.store(true, Ordering::SeqCst);
        assert_eq!(wrong, 0, "reads that lost the saved settings");
    });

    assert_eq!(backups(&dir), Vec::<PathBuf>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A writer rewriting (with different bytes every time) while the reader
/// retries must not be mistaken for stable corruption: no quarantine, the
/// file stays in place, and the last good settings are returned. Unlike the
/// race test above, every write is unique and unparseable, so the old
/// retry-then-quarantine reader failed this deterministically.
#[test]
fn a_file_still_changing_is_not_quarantined() {
    let dir = scratch("changing");
    let path = dir.join("preferences.json");
    std::fs::write(&path, saved_preferences()).expect("good file");
    let good = read_settings_from(&path);
    let stop = AtomicBool::new(false);

    // RAII backstop: if an assert below panics before the explicit
    // `stop.store(true)`, dropping the guard still stops the writer, so
    // `thread::scope` cannot hang forever joining it.
    struct StopOnDrop<'a>(&'a AtomicBool);
    impl Drop for StopOnDrop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let writes = AtomicUsize::new(0);
    let during = std::thread::scope(|scope| {
        let _stop_guard = StopOnDrop(&stop);
        scope.spawn(|| {
            let mut n = 0usize;
            while !stop.load(Ordering::SeqCst) {
                n += 1;
                let partial = format!("{{\"counter\":{},\"pad\":\"{}", n, "y".repeat(n));
                std::fs::write(&path, &partial).expect("rewrite");
                writes.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        // Do not read until the writer has replaced the good file, so the
        // reader only ever sees its changing, unparseable bytes.
        let deadline = Instant::now() + Duration::from_secs(5);
        while writes.load(Ordering::SeqCst) < 5 {
            assert!(
                Instant::now() < deadline,
                "writer thread stalled: fewer than 5 writes in 5s (writer may have died)"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let settings = read_settings_from(&path);
        stop.store(true, Ordering::SeqCst);
        settings
    });

    assert_eq!(during, good);
    assert!(path.exists(), "the writer's file must stay in place");
    assert_eq!(backups(&dir), Vec::<PathBuf>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_file_never_read_before_keeps_privacy_mode_on() {
    let dir = scratch("first");
    let path = dir.join("preferences.json");
    std::fs::write(&path, b"{\"aiPrivacyMode\": tr").expect("broken file");

    assert_eq!(read_settings_from(&path).ai_privacy_mode, Some(true));
    // The next read, as after a restart, finds the replacement.
    assert_eq!(read_settings_from(&path).ai_privacy_mode, Some(true));
    let backups = backups(&dir);
    assert_eq!(backups.len(), 1);
    assert_eq!(
        std::fs::read(&backups[0]).expect("backup"),
        b"{\"aiPrivacyMode\": tr"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_file_is_replaced_with_its_last_good_content() {
    let dir = scratch("last-good");
    let path = dir.join("preferences.json");
    let content = saved_preferences();
    std::fs::write(&path, &content).expect("good file");
    let good = read_settings_from(&path);
    std::fs::write(&path, b"").expect("truncated file");

    assert_eq!(read_settings_from(&path), good);
    assert_eq!(std::fs::read_to_string(&path).expect("restored"), content);
    assert_eq!(backups(&dir).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_keeps_the_last_good_settings_and_stays_in_place() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("unreadable");
    let path = dir.join("preferences.json");
    std::fs::write(&path, saved_preferences()).expect("good file");
    let good = read_settings_from(&path);
    let mode = |bits| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(bits));
    mode(0o000).expect("make unreadable");

    let during = read_settings_from(&path);
    mode(0o600).expect("make readable");

    assert_eq!(during, good);
    assert!(path.exists());
    assert_eq!(backups(&dir), Vec::<PathBuf>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file deleted after this same read already saw it corrupt must not
/// take the `Ok(None)` path: that would clear the last good settings and
/// return privacy-off defaults. The deleter thread watches
/// `/proc/self/fd` until this read opens the target file (its first
/// corrupt read), then deletes it well inside the retry/confirmation
/// window, so corrupt -> missing happens within one call. A clock-based
/// deleter cannot be used: the reader first waits for the global
/// last-good lock, which parallel tests hold for up to ~490 ms, so a
/// fixed delay can fire before the first read. (Deleting before the
/// call would be indistinguishable from a genuinely deleted file,
/// which does go back to the defaults.) The unparseable file is large
/// and only fails at its tail, so each attempt holds it open long
/// enough to observe.
#[cfg(target_os = "linux")]
#[test]
fn a_file_deleted_after_a_failed_read_keeps_the_last_good_settings() {
    fn file_is_open(target: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir("/proc/self/fd") else {
            return false;
        };
        entries
            .flatten()
            .any(|entry| std::fs::read_link(entry.path()).is_ok_and(|open| open == target))
    }

    let dir = scratch("missing-after-corrupt");
    let path = dir.join("preferences.json");
    let pad = "x".repeat(2_000_000);
    let content = format!(r#"{{"aiPrivacyMode":true,"theme":"dark","columns":"{pad}"}}"#);
    std::fs::write(&path, &content).expect("good file");
    let good = read_settings_from(&path);
    let corrupt = format!(r#"{{"columns":"{pad}","aiPrivacyMode":tru}}"#);
    std::fs::write(&path, corrupt).expect("corrupt file");

    let target = std::fs::canonicalize(&path).expect("canonical path");
    let during = std::thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if file_is_open(&target) {
                    std::thread::sleep(Duration::from_millis(20));
                    let _ = std::fs::remove_file(&path);
                    return;
                }
                std::thread::yield_now();
            }
            // Exit quietly on deadline: panicking here would turn a missed
            // observation into a hang + panic at the scope join. The test
            // then fails via its assertions instead (file never deleted).
        });
        read_settings_from(&path)
    });

    assert_eq!(during, good);
    assert!(!path.exists(), "the read must not recreate the file");
    assert_eq!(backups(&dir), Vec::<PathBuf>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_deleted_file_goes_back_to_the_defaults() {
    let dir = scratch("deleted");
    let path = dir.join("preferences.json");
    std::fs::write(&path, saved_preferences()).expect("good file");
    let _ = read_settings_from(&path);
    std::fs::remove_file(&path).expect("reset preferences");

    assert_eq!(read_settings_from(&path).ai_privacy_mode, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A full disk, as far as recovery can tell: renames work, writing bytes does
/// not. `ulimit -f 0` gives that to a child process, so this test runs itself
/// again under it.
#[cfg(unix)]
#[test]
fn a_replacement_that_cannot_be_written_keeps_privacy_mode_on() {
    const NAME: &str = "a_replacement_that_cannot_be_written_keeps_privacy_mode_on";
    const DIR_ENV: &str = "OMNIMON_TEST_NO_SPACE_DIR";
    if let Some(dir) = std::env::var_os(DIR_ENV) {
        return read_broken_files_without_space(Path::new(&dir));
    }

    let dir = scratch("no-space");
    std::fs::write(dir.join("read-before.json"), saved_preferences()).expect("good file");
    std::fs::write(dir.join("never-read.json"), b"{\"aiPrivacyMode\": tr").expect("broken file");
    let child = std::process::Command::new("sh")
        .args(["-c", r#"trap '' XFSZ; ulimit -f 0; exec "$@""#, "sh"])
        .arg(std::env::current_exe().expect("test binary"))
        .args(["--exact", NAME, "--nocapture"])
        .env(DIR_ENV, &dir)
        .output()
        .expect("run the test without disk space");

    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.contains("1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&child.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
fn read_broken_files_without_space(dir: &Path) {
    assert!(
        std::fs::write(dir.join("probe"), b"x").is_err(),
        "writes still succeed"
    );
    let read_before = dir.join("read-before.json");
    let good = read_settings_from(&read_before);
    assert_eq!(good.ai_privacy_mode, Some(true));
    std::fs::write(&read_before, b"").expect("truncate");
    let never_read = dir.join("never-read.json");

    for _ in 0..3 {
        assert_eq!(read_settings_from(&read_before), good);
        assert_eq!(read_settings_from(&never_read).ai_privacy_mode, Some(true));
    }

    assert_eq!(std::fs::read(&read_before).expect("still there"), b"");
    assert_eq!(
        std::fs::read(&never_read).expect("still there"),
        b"{\"aiPrivacyMode\": tr"
    );
    assert_eq!(backups(dir), Vec::<PathBuf>::new());
}
