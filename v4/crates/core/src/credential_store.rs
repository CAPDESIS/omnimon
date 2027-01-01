//! Credential-store wiring for keyring 4 (issue #510).
//!
//! keyring 4 split the platform stores into separate crates behind
//! `keyring-core`; unlike keyring 3, no store is registered automatically.
//! This module installs the platform store as the `keyring-core` default
//! exactly once per process. If a store is already installed (the mock
//! store in tests), installation is skipped so tests stay hermetic.
//!
//! Credentials saved by keyring 3.6.3 must stay readable, so each store keeps
//! the key naming keyring 3 used:
//!
//! - Linux (`linux-keyutils-keyring-store`): keyring 3 wrote the keyutils
//!   description `keyring-rs:{user}@{service}`, but the new store defaults to
//!   `keyring:{user}@{service}`. A default store would stop finding every
//!   saved credential, so the prefix is set to [`LINUX_KEYUTILS_PREFIX`].
//! - macOS (`apple-native-keyring-store`, generic password: service = service,
//!   account = user) and Windows (`windows-native-keyring-store`, target name
//!   `{user}.{service}`) already default to the keyring 3 naming.

use std::sync::{Arc, Once};
use std::time::Duration;

use keyring_core::api::CredentialStoreApi;

/// Wall-clock deadline for a single OS keyring operation so a locked keychain
/// prompt can never freeze the caller indefinitely (#165 H12).
pub const KEYRING_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum retries after a transient (non-timeout) OS keyring error (#165 H12).
pub const KEYRING_MAX_RETRIES: usize = 1;
/// Short backoff between keyring retry attempts.
const KEYRING_RETRY_BACKOFF: Duration = Duration::from_millis(150);

/// Marker error for keyring operations that exceeded [`KEYRING_TIMEOUT`].
#[derive(Debug)]
struct KeyringTimeoutError {
    op: &'static str,
    timeout: Duration,
}

impl std::fmt::Display for KeyringTimeoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "OS keyring {op} timed out after {ms}ms",
            op = self.op,
            ms = self.timeout.as_millis()
        )
    }
}

impl std::error::Error for KeyringTimeoutError {}

/// Marker error for a keyring worker thread that exited/panicked without sending a result.
#[derive(Debug)]
struct KeyringWorkerError {
    op: &'static str,
}

impl std::fmt::Display for KeyringWorkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "OS keyring {op} worker panicked or exited without a result",
            op = self.op
        )
    }
}

impl std::error::Error for KeyringWorkerError {}

static STORE_INIT: Once = Once::new();

/// keyutils description prefix keyring 3.6.3 wrote on Linux
/// (`keyring-rs:{user}@{service}`); keyring 4 defaults to `keyring:`.
#[cfg(target_os = "linux")]
pub(crate) const LINUX_KEYUTILS_PREFIX: &str = "keyring-rs:";

/// The Linux store with keyring 3 compatible key descriptions.
#[cfg(target_os = "linux")]
fn linux_store() -> keyring_core::Result<Arc<linux_keyutils_keyring_store::Store>> {
    linux_keyutils_keyring_store::Store::new_with_configuration(&std::collections::HashMap::from([
        ("prefix", LINUX_KEYUTILS_PREFIX),
    ]))
}

/// Install `built` as the default store, or log why it could not be built
/// (the error carries no credential material) so a missing store is
/// diagnosable instead of silently becoming `NoDefaultStore`.
fn install<S>(platform: &str, built: keyring_core::Result<Arc<S>>)
where
    S: CredentialStoreApi + Send + Sync + 'static,
{
    match built {
        Ok(store) => keyring_core::set_default_store(store),
        Err(e) => tracing::warn!(error = %e, platform, "credential store unavailable"),
    }
}

/// Install the platform credential store as the `keyring-core` default, once.
///
/// Returns `NoDefaultStore` when no store could be installed (unsupported
/// platform, or store construction failed and was logged); entry creation
/// then fails closed instead of silently dropping credentials.
pub fn ensure_credential_store() -> Result<(), keyring_core::Error> {
    STORE_INIT.call_once(|| {
        if keyring_core::get_default_store().is_some() {
            return;
        }
        #[cfg(target_os = "macos")]
        install("macos", apple_native_keyring_store::keychain::Store::new());
        #[cfg(target_os = "windows")]
        install("windows", windows_native_keyring_store::Store::new());
        #[cfg(target_os = "linux")]
        install("linux", linux_store());
    });
    if keyring_core::get_default_store().is_some() {
        Ok(())
    } else {
        Err(keyring_core::Error::NoDefaultStore)
    }
}

/// Create a keyring entry in the default store, installing the store first.
///
/// Single entry point for every keyring user in the fleet (core, CLI, TUI,
/// desktop) so the platform store is always the same one.
pub fn keyring_entry(
    service: &str,
    user: &str,
) -> Result<keyring_core::Entry, keyring_core::Error> {
    ensure_credential_store()?;
    keyring_core::Entry::new(service, user)
}

fn is_retryable_keyring_error(err: &keyring_core::Error) -> bool {
    match err {
        keyring_core::Error::PlatformFailure(inner) => {
            inner.downcast_ref::<KeyringWorkerError>().is_none()
        }
        keyring_core::Error::NoStorageAccess(inner) => {
            inner.downcast_ref::<KeyringTimeoutError>().is_none()
        }
        _ => false,
    }
}

fn run_with_timeout<T, F>(
    op: &'static str,
    timeout: Duration,
    f: F,
) -> Result<T, keyring_core::Error>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, keyring_core::Error> + Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let spawn_res = std::thread::Builder::new()
        .name(format!("keyring-{op}"))
        .spawn(move || {
            let _ = tx.send(f());
        });
    if let Err(e) = spawn_res {
        return Err(keyring_core::Error::PlatformFailure(Box::new(e)));
    }
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            tracing::warn!(
                op,
                timeout_ms = timeout.as_millis() as u64,
                "OS keyring operation timed out"
            );
            Err(keyring_core::Error::NoStorageAccess(Box::new(
                KeyringTimeoutError { op, timeout },
            )))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            tracing::warn!(op, "OS keyring worker exited without sending a result");
            Err(keyring_core::Error::PlatformFailure(Box::new(
                KeyringWorkerError { op },
            )))
        }
    }
}

pub(crate) fn run_with_timeout_and_retry<T, F>(
    op: &'static str,
    timeout: Duration,
    max_retries: usize,
    backoff: Duration,
    f: F,
) -> Result<T, keyring_core::Error>
where
    T: Send + 'static,
    F: Fn() -> Result<T, keyring_core::Error> + Send + Sync + 'static,
{
    let f = Arc::new(f);
    let mut attempt = 0usize;
    loop {
        let f = Arc::clone(&f);
        match run_with_timeout(op, timeout, move || f()) {
            Ok(val) => return Ok(val),
            Err(err) if attempt < max_retries && is_retryable_keyring_error(&err) => {
                tracing::warn!(
                    op,
                    attempt = attempt + 1,
                    error = %err,
                    "transient OS keyring failure; retrying"
                );
                attempt += 1;
                if !backoff.is_zero() {
                    std::thread::sleep(backoff);
                }
            }
            Err(err) => return Err(err),
        }
    }
}

/// Read a password from the OS keyring with [`KEYRING_TIMEOUT`] and up to
/// [`KEYRING_MAX_RETRIES`] retry on transient failures (#165 H12).
pub fn get_password(service: &str, user: &str) -> Result<String, keyring_core::Error> {
    let service = service.to_string();
    let user = user.to_string();
    run_with_timeout_and_retry(
        "get",
        KEYRING_TIMEOUT,
        KEYRING_MAX_RETRIES,
        KEYRING_RETRY_BACKOFF,
        move || {
            let entry = keyring_entry(&service, &user)?;
            entry.get_password()
        },
    )
}

/// Persist a password in the OS keyring with [`KEYRING_TIMEOUT`] and up to
/// [`KEYRING_MAX_RETRIES`] retry on transient failures (#165 H12).
pub fn set_password(service: &str, user: &str, password: &str) -> Result<(), keyring_core::Error> {
    let service = service.to_string();
    let user = user.to_string();
    let password = password.to_string();
    run_with_timeout_and_retry(
        "set",
        KEYRING_TIMEOUT,
        KEYRING_MAX_RETRIES,
        KEYRING_RETRY_BACKOFF,
        move || {
            let entry = keyring_entry(&service, &user)?;
            entry.set_password(&password)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::run_with_timeout_and_retry;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn timeout_retry_returns_ok_on_first_attempt() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let res = run_with_timeout_and_retry(
            "get",
            Duration::from_millis(500),
            1,
            Duration::ZERO,
            move || {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                Ok("ok".to_string())
            },
        );
        assert_eq!(res.expect("should succeed"), "ok");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn timeout_retry_retries_transient_platform_failure_once() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let res = run_with_timeout_and_retry(
            "get",
            Duration::from_millis(500),
            1,
            Duration::ZERO,
            move || {
                let n = calls_ref.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    Err(keyring_core::Error::PlatformFailure("transient".into()))
                } else {
                    Ok("recovered".to_string())
                }
            },
        );
        assert_eq!(res.expect("should recover on retry"), "recovered");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn timeout_retry_stops_after_max_retries_on_no_storage_access() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let res: Result<(), _> = run_with_timeout_and_retry(
            "set",
            Duration::from_millis(500),
            1,
            Duration::ZERO,
            move || {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                Err(keyring_core::Error::NoStorageAccess("locked".into()))
            },
        );
        assert!(matches!(res, Err(keyring_core::Error::NoStorageAccess(_))));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn timeout_retry_does_not_retry_no_entry() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let res: Result<String, _> = run_with_timeout_and_retry(
            "get",
            Duration::from_millis(500),
            1,
            Duration::ZERO,
            move || {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                Err(keyring_core::Error::NoEntry)
            },
        );
        assert!(matches!(res, Err(keyring_core::Error::NoEntry)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn timeout_retry_does_not_retry_invalid_error() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let res: Result<(), _> = run_with_timeout_and_retry(
            "set",
            Duration::from_millis(500),
            1,
            Duration::ZERO,
            move || {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                Err(keyring_core::Error::Invalid("service".into(), "bad".into()))
            },
        );
        assert!(matches!(res, Err(keyring_core::Error::Invalid(_, _))));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn timeout_retry_times_out_promptly_without_retrying() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let started = Instant::now();
        let res: Result<String, _> = run_with_timeout_and_retry(
            "get",
            Duration::from_millis(80),
            1,
            Duration::ZERO,
            move || {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(400));
                Ok("late".to_string())
            },
        );
        let elapsed = started.elapsed();
        let err = res.expect_err("must time out");
        assert!(matches!(err, keyring_core::Error::NoStorageAccess(_)));
        assert!(
            err.to_string().contains("timed out"),
            "unexpected error: {err}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(
            elapsed < Duration::from_millis(350),
            "timeout took too long: {elapsed:?}"
        );
    }

    #[test]
    fn timeout_retry_does_not_retry_worker_panic() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let res: Result<String, _> = run_with_timeout_and_retry(
            "get",
            Duration::from_millis(500),
            1,
            Duration::ZERO,
            move || {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                panic!("simulated worker panic");
            },
        );
        let err = res.expect_err("panic must surface as PlatformFailure");
        assert!(matches!(err, keyring_core::Error::PlatformFailure(_)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::super::{linux_store, LINUX_KEYUTILS_PREFIX};
        use keyring_core::api::CredentialStoreApi;
        use linux_keyutils::{KeyRing, KeyRingIdentifier};

        /// What keyring 3.6.3 passed to keyutils (`keyutils.rs`:
        /// `format!("keyring-rs:{user}@{service}")`).
        fn legacy_description(service: &str, user: &str) -> String {
            format!("keyring-rs:{user}@{service}")
        }

        fn unique(tag: &str) -> (String, String) {
            let id = format!("{}-{}", std::process::id(), tag);
            (
                format!("omnimon-test-svc-{id}"),
                format!("omnimon-test-user-{id}"),
            )
        }

        fn session() -> KeyRing {
            KeyRing::from_special_id(KeyRingIdentifier::Session, false)
                .expect("kernel keyutils session keyring must be usable on the Linux test host")
        }

        /// Name contract; needs no keyutils access, so it also holds on hosts
        /// without a usable keyring.
        #[test]
        fn store_uses_the_keyring_3_description_format() {
            let store = linux_store().expect("store");
            assert_eq!(LINUX_KEYUTILS_PREFIX, "keyring-rs:");
            assert_eq!(
                store.delimiters,
                ["keyring-rs:".to_string(), "@".to_string(), String::new()]
            );
        }

        #[test]
        fn reads_a_secret_written_by_keyring_3() {
            let (service, user) = unique("read");
            let desc = legacy_description(&service, &user);
            let key = session().add_key(&desc, b"legacy-secret").expect("add key");
            let entry = linux_store().unwrap().build(&service, &user, None).unwrap();
            let got = entry.get_password();
            key.invalidate().ok();
            assert_eq!(got.expect("read legacy credential"), "legacy-secret");
        }

        #[test]
        fn writes_where_keyring_3_looks() {
            let (service, user) = unique("write");
            let entry = linux_store().unwrap().build(&service, &user, None).unwrap();
            entry.set_password("new-secret").expect("save");
            let found = session().search(&legacy_description(&service, &user));
            let value = found.as_ref().ok().and_then(|k| k.read_to_vec().ok());
            if let Ok(k) = found {
                k.invalidate().ok();
            }
            assert_eq!(value.as_deref(), Some(&b"new-secret"[..]));
        }
    }

    /// macOS finds a credential by keychain, service and account, which are the
    /// ones keyring 3 used; building the entry does not touch the keychain.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_store_uses_the_keyring_3_service_and_account() {
        use apple_native_keyring_store::keychain::{Cred, MacKeychainDomain, Store};
        use keyring_core::api::CredentialStoreApi;

        let entry = Store::new().unwrap().build("svc", "user", None).unwrap();
        let cred = entry
            .as_any()
            .downcast_ref::<Cred>()
            .expect("keychain item");
        assert!(matches!(cred.domain, MacKeychainDomain::User));
        assert_eq!(
            (cred.service.as_str(), cred.account.as_str()),
            ("svc", "user")
        );
    }

    /// Windows keeps keyring 3's target name `{user}.{service}` (empty prefix
    /// and suffix, `.` divider); no credential is touched.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_store_uses_the_keyring_3_target_name() {
        let store = windows_native_keyring_store::Store::new().expect("store");
        assert_eq!(
            store.delimiters,
            [String::new(), ".".to_string(), String::new()]
        );
    }
}
