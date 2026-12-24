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

use keyring_core::api::CredentialStoreApi;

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

#[cfg(test)]
mod tests {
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
