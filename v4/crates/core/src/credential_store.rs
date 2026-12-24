//! Credential-store wiring for keyring 4 (issue #510).
//!
//! keyring 4 split the platform stores into separate crates behind
//! `keyring-core`; unlike keyring 3, no store is registered automatically.
//! This module installs the platform store as the `keyring-core` default
//! exactly once per process. If a store is already installed (the mock
//! store in tests), installation is skipped so tests stay hermetic.
//!
//! Linux uses `linux-keyutils-keyring-store` — the same kernel-keyutils
//! backend keyring 3's `linux-native` used — so credentials saved by
//! current releases remain readable after the upgrade. macOS and Windows
//! likewise keep the same OS backends as keyring 3 (`apple-native`,
//! `windows-native`).

use std::sync::Once;

static STORE_INIT: Once = Once::new();

/// Install the platform credential store as the `keyring-core` default, once.
///
/// Returns `NoDefaultStore` when no store could be installed (unsupported
/// platform, or store construction failed); entry creation then fails
/// closed instead of silently dropping credentials.
pub fn ensure_credential_store() -> Result<(), keyring_core::Error> {
    STORE_INIT.call_once(|| {
        if keyring_core::get_default_store().is_some() {
            return;
        }
        #[cfg(target_os = "macos")]
        if let Ok(store) = apple_native_keyring_store::keychain::Store::new() {
            keyring_core::set_default_store(store);
        }
        #[cfg(target_os = "windows")]
        if let Ok(store) = windows_native_keyring_store::Store::new() {
            keyring_core::set_default_store(store);
        }
        #[cfg(target_os = "linux")]
        if let Ok(store) = linux_keyutils_keyring_store::Store::new() {
            keyring_core::set_default_store(store);
        }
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
