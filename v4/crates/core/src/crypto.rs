//! Cryptographic utilities. Provides AES-256-GCM encryption, Ed25519 digital signatures,
//! SHA-256 hashing, HKDF key derivation, and secure payload handling for release integrity
//! verification. All key material is zeroized on drop to prevent memory-resident secrets.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, Verifier};
pub use ed25519_dalek::{SigningKey, VerifyingKey};
use hkdf::Hkdf;
use rand::{Rng, TryRng};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop};

const NONCE_LEN: usize = 12;

// ---------------------------------------------------------------------------
// HKDF Key Derivation (NIST SP 800-56C)
// ---------------------------------------------------------------------------

/// Domain separation contexts for HKDF key derivation.
pub mod kdf_context {
    pub const DATA_ENCRYPTION: &[u8] = b"omnimon-data-encryption";
    pub const API_KEY_STORAGE: &[u8] = b"omnimon-api-key-storage";
    pub const CONFIG_ENCRYPTION: &[u8] = b"omnimon-config-encryption";
}

/// A 256-bit key that is automatically zeroized when dropped.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct DerivedKey([u8; 32]);

impl DerivedKey {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Derives a 256-bit key from `master_key` using HKDF-SHA256 with the given `context`.
/// Different contexts produce cryptographically independent keys from the same master.
pub fn derive_key(master_key: &[u8], context: &[u8]) -> DerivedKey {
    let hk = Hkdf::<Sha256>::new(None, master_key);
    let mut okm = [0u8; 32];
    hk.expand(context, &mut okm)
        .expect("32 bytes is a valid length for HKDF-SHA256");
    DerivedKey(okm)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedPayload {
    pub algorithm: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

pub fn encrypt_bytes(key: &[u8; 32], plaintext: &[u8]) -> Result<EncryptedPayload, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("invalid key: {e}"))?;

    let mut nonce = [0u8; NONCE_LEN];
    rand::rngs::SysRng
        .try_fill_bytes(&mut nonce)
        .map_err(|e| format!("os rng failed: {e}"))?;

    let ciphertext = cipher
        .encrypt(&Nonce::from(nonce), plaintext)
        .map_err(|_| "encryption failed".to_string())?;

    Ok(EncryptedPayload {
        algorithm: "AES-256-GCM".to_string(),
        nonce_b64: STANDARD.encode(nonce),
        ciphertext_b64: STANDARD.encode(ciphertext),
    })
}

/// Encrypts bytes using a [`DerivedKey`] (HKDF-derived, zeroized on drop).
pub fn encrypt_bytes_derived(
    key: &DerivedKey,
    plaintext: &[u8],
) -> Result<EncryptedPayload, String> {
    encrypt_bytes(key.as_bytes(), plaintext)
}

/// Decrypts bytes using a [`DerivedKey`].
pub fn decrypt_bytes_derived(
    key: &DerivedKey,
    encrypted: &EncryptedPayload,
) -> Result<Vec<u8>, String> {
    decrypt_bytes(key.as_bytes(), encrypted)
}

pub fn decrypt_bytes(key: &[u8; 32], encrypted: &EncryptedPayload) -> Result<Vec<u8>, String> {
    if encrypted.algorithm != "AES-256-GCM" {
        return Err(format!("unsupported algorithm: {}", encrypted.algorithm));
    }

    let nonce = STANDARD
        .decode(&encrypted.nonce_b64)
        .map_err(|e| format!("invalid nonce b64: {e}"))?;
    if nonce.len() != NONCE_LEN {
        return Err("invalid nonce length".to_string());
    }

    let ciphertext = STANDARD
        .decode(&encrypted.ciphertext_b64)
        .map_err(|e| format!("invalid ciphertext b64: {e}"))?;

    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("invalid key: {e}"))?;
    let nonce =
        Nonce::try_from(nonce.as_slice()).map_err(|_| "invalid nonce length".to_string())?;
    cipher
        .decrypt(&nonce, ciphertext.as_ref())
        .map_err(|_| "decryption failed".to_string())
}

pub fn encrypt_json<T: Serialize>(key: &[u8; 32], value: &T) -> Result<EncryptedPayload, String> {
    let plaintext = serde_json::to_vec(value).map_err(|e| format!("serialize failed: {e}"))?;
    encrypt_bytes(key, &plaintext)
}

pub fn decrypt_json<T: DeserializeOwned>(
    key: &[u8; 32],
    encrypted: &EncryptedPayload,
) -> Result<T, String> {
    let plaintext = decrypt_bytes(key, encrypted)?;
    serde_json::from_slice(&plaintext).map_err(|e| format!("deserialize failed: {e}"))
}

// ---------------------------------------------------------------------------
// Ed25519 Digital Signatures (NIST FIPS 186-5)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseSignature {
    pub version: String,
    pub sha256: String,
    pub signature_b64: String,
    pub public_key_b64: String,
}

pub fn generate_ed25519_keypair() -> (SigningKey, VerifyingKey) {
    let mut seed = [0u8; 32];
    rand::rng().fill_bytes(&mut seed);
    let signing_key = SigningKey::from_bytes(&seed);
    seed.zeroize();
    let verifying_key = signing_key.verifying_key();
    (signing_key, verifying_key)
}

pub fn export_public_key(verifying_key: &VerifyingKey) -> String {
    STANDARD.encode(verifying_key.to_bytes())
}

pub fn import_public_key(b64: &str) -> Result<VerifyingKey, String> {
    let bytes = STANDARD
        .decode(b64)
        .map_err(|e| format!("invalid base64: {e}"))?;
    let key_bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "public key must be 32 bytes".to_string())?;
    VerifyingKey::from_bytes(&key_bytes).map_err(|e| format!("invalid Ed25519 public key: {e}"))
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

pub fn sign_release(
    signing_key: &SigningKey,
    release_bytes: &[u8],
    version: &str,
) -> ReleaseSignature {
    let hash = sha256_hex(release_bytes);
    let signature = signing_key.sign(release_bytes);
    ReleaseSignature {
        version: version.to_string(),
        sha256: hash,
        signature_b64: STANDARD.encode(signature.to_bytes()),
        public_key_b64: export_public_key(&signing_key.verifying_key()),
    }
}

pub fn verify_release(
    release_bytes: &[u8],
    release_sig: &ReleaseSignature,
    trusted_public_key: &VerifyingKey,
) -> Result<(), String> {
    // 1. Verify SHA-256 hash
    let computed_hash = sha256_hex(release_bytes);
    if computed_hash != release_sig.sha256 {
        return Err(format!(
            "SHA-256 mismatch: expected {}, got {}",
            release_sig.sha256, computed_hash
        ));
    }

    // 2. Verify Ed25519 signature
    let sig_bytes = STANDARD
        .decode(&release_sig.signature_b64)
        .map_err(|e| format!("invalid signature base64: {e}"))?;
    let sig_array: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "signature must be 64 bytes".to_string())?;
    let signature = Signature::from_bytes(&sig_array);

    trusted_public_key
        .verify(release_bytes, &signature)
        .map_err(|_| "Ed25519 signature verification failed".to_string())
}

/// Release public key pinned into this build. It stays empty until the release
/// signing key is provisioned and its public half is committed to this file.
pub const RELEASE_SIGNING_PUBLIC_KEY_B64: &str = include_str!("release-signing.pub");

/// Verifies a release signature against the key this build trusts.
///
/// An explicit `pubkey_override` (the CLI `--pubkey` flag) is used as given.
/// Otherwise the only trusted key is `pinned_b64`, and the `public_key_b64`
/// stored inside the signature file is merely compared with it. A signature
/// file must never vouch for its own key.
pub fn verify_release_pinned(
    release_bytes: &[u8],
    release_sig: &ReleaseSignature,
    pubkey_override: Option<&str>,
    pinned_b64: &str,
) -> Result<(), String> {
    let key_b64 = match pubkey_override {
        Some(explicit) => explicit.trim().to_string(),
        None => {
            let pinned = pinned_b64.trim();
            if pinned.is_empty() {
                return Err(
                    "no release public key is pinned in this build; pass --pubkey explicitly"
                        .to_string(),
                );
            }
            if release_sig.public_key_b64.trim() != pinned {
                return Err(
                    "signature was made with a key that is not the pinned release key".to_string(),
                );
            }
            pinned.to_string()
        }
    };
    let trusted = import_public_key(&key_b64)?;
    verify_release(release_bytes, release_sig, &trusted)
}

// ---------------------------------------------------------------------------
// Update Manifest (served by update endpoint)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub sha256: String,
    pub signature_b64: String,
    pub download_url: String,
}

pub fn verify_update(
    downloaded_bytes: &[u8],
    manifest: &UpdateManifest,
    trusted_public_key: &VerifyingKey,
) -> Result<(), String> {
    let release_sig = ReleaseSignature {
        version: manifest.version.clone(),
        sha256: manifest.sha256.clone(),
        signature_b64: manifest.signature_b64.clone(),
        public_key_b64: export_public_key(trusted_public_key),
    };
    verify_release(downloaded_bytes, &release_sig, trusted_public_key)
}

// ---------------------------------------------------------------------------
// Release Manifest (structured release metadata with per-artifact signatures)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseManifest {
    #[serde(default = "legacy_manifest_version")]
    pub schema_version: u32,
    pub version: String,
    pub date: String,
    pub artifacts: Vec<ReleaseArtifact>,
    pub manifest_signature: String,
}

fn legacy_manifest_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseArtifact {
    pub filename: String,
    pub platform: String,
    pub arch: String,
    pub sha256: String,
    pub signature_b64: String,
    pub size_bytes: u64,
}

/// Builds the canonical bytes used for signing a [`ReleaseManifest`].
/// The signature covers version + date + every artifact hash/signature so that
/// signed field modifications are detectable; v1 does not cover platform or arch.
fn legacy_manifest_signing_payload(
    version: &str,
    date: &str,
    artifacts: &[ReleaseArtifact],
) -> Vec<u8> {
    let mut payload = format!("omnimon-manifest:{}:{}", version, date);
    for a in artifacts {
        payload.push_str(&format!(
            "\n{}:{}:{}:{}",
            a.filename, a.sha256, a.signature_b64, a.size_bytes
        ));
    }
    payload.into_bytes()
}

/// V2 uses UTF-8 byte-length-prefixed fields, so delimiters in metadata cannot
/// create ambiguous encodings. Field order is part of the format contract.
pub fn manifest_v2_signing_payload(
    version: &str,
    date: &str,
    artifacts: &[ReleaseArtifact],
) -> Vec<u8> {
    let mut out = b"omnimon-manifest:v2\n".to_vec();
    fn field(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(value.len().to_string().as_bytes());
        out.push(b'#');
        out.extend_from_slice(value.as_bytes());
    }
    field(&mut out, version);
    field(&mut out, date);
    field(&mut out, &artifacts.len().to_string());
    for a in artifacts {
        field(&mut out, &a.filename);
        field(&mut out, &a.platform);
        field(&mut out, &a.arch);
        field(&mut out, &a.sha256);
        field(&mut out, &a.signature_b64);
        field(&mut out, &a.size_bytes.to_string());
    }
    out
}

/// Creates a [`ReleaseManifest`] from a list of artifacts, signing the whole
/// manifest with the provided Ed25519 key.
pub fn build_release_manifest(
    signing_key: &SigningKey,
    version: &str,
    date: &str,
    artifacts: Vec<ReleaseArtifact>,
) -> ReleaseManifest {
    let payload = manifest_v2_signing_payload(version, date, &artifacts);
    let sig = signing_key.sign(&payload);
    ReleaseManifest {
        schema_version: 2,
        version: version.to_string(),
        date: date.to_string(),
        artifacts,
        manifest_signature: STANDARD.encode(sig.to_bytes()),
    }
}

/// Verifies the top-level signature of a [`ReleaseManifest`].
pub fn verify_release_manifest(
    manifest: &ReleaseManifest,
    trusted_public_key: &VerifyingKey,
) -> Result<(), String> {
    let payload = match manifest.schema_version {
        1 => {
            legacy_manifest_signing_payload(&manifest.version, &manifest.date, &manifest.artifacts)
        }
        2 => manifest_v2_signing_payload(&manifest.version, &manifest.date, &manifest.artifacts),
        n => return Err(format!("unsupported release manifest schema_version: {n}")),
    };
    let sig_bytes = STANDARD
        .decode(&manifest.manifest_signature)
        .map_err(|e| format!("invalid manifest signature base64: {e}"))?;
    let sig_array: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "manifest signature must be 64 bytes".to_string())?;
    let signature = Signature::from_bytes(&sig_array);
    trusted_public_key
        .verify(&payload, &signature)
        .map_err(|_| "manifest signature verification failed".to_string())
}

/// Signs a single file's bytes and returns a [`ReleaseArtifact`].
pub fn sign_artifact(
    signing_key: &SigningKey,
    data: &[u8],
    filename: &str,
    platform: &str,
    arch: &str,
) -> ReleaseArtifact {
    let hash = sha256_hex(data);
    let sig = signing_key.sign(data);
    ReleaseArtifact {
        filename: filename.to_string(),
        platform: platform.to_string(),
        arch: arch.to_string(),
        sha256: hash,
        signature_b64: STANDARD.encode(sig.to_bytes()),
        size_bytes: data.len() as u64,
    }
}

/// Verifies a single [`ReleaseArtifact`] against file bytes.
pub fn verify_artifact(
    data: &[u8],
    artifact: &ReleaseArtifact,
    trusted_public_key: &VerifyingKey,
) -> Result<(), String> {
    let computed_hash = sha256_hex(data);
    if computed_hash != artifact.sha256 {
        return Err(format!(
            "SHA-256 mismatch for {}: expected {}, got {}",
            artifact.filename, artifact.sha256, computed_hash
        ));
    }
    let sig_bytes = STANDARD
        .decode(&artifact.signature_b64)
        .map_err(|e| format!("invalid artifact signature base64: {e}"))?;
    let sig_array: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "artifact signature must be 64 bytes".to_string())?;
    let signature = Signature::from_bytes(&sig_array);
    trusted_public_key.verify(data, &signature).map_err(|e| {
        format!(
            "artifact signature verification failed for {}: {e}",
            artifact.filename
        )
    })
}

/// Exports an Ed25519 signing key as base64 (for secure storage).
pub fn export_signing_key(signing_key: &SigningKey) -> String {
    STANDARD.encode(signing_key.to_bytes())
}

/// Imports an Ed25519 signing key from base64.
pub fn import_signing_key(b64: &str) -> Result<SigningKey, String> {
    let bytes = STANDARD
        .decode(b64)
        .map_err(|e| format!("invalid signing key base64: {e}"))?;
    let key_bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "signing key must be 32 bytes".to_string())?;
    Ok(SigningKey::from_bytes(&key_bytes))
}

// ---------------------------------------------------------------------------
// Integrity Verification (NIST SI-7, internal test helper)
// ---------------------------------------------------------------------------

#[cfg(test)]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct IntegrityCheck {
    pub binary_path: String,
    pub expected_hash: String,
    pub actual_hash: String,
    pub signature_valid: bool,
    pub passed: bool,
}

/// Verifies the integrity of a file by checking its SHA-256 hash and Ed25519
/// signature against a trusted public key.
#[cfg(test)]
fn verify_binary_integrity(
    data: &[u8],
    binary_path: &str,
    expected_hash: &str,
    signature_b64: &str,
    trusted_public_key: &VerifyingKey,
) -> IntegrityCheck {
    let actual_hash = sha256_hex(data);
    let hash_matches = actual_hash == expected_hash;

    let sig_valid = (|| -> Result<(), String> {
        let sig_bytes = STANDARD
            .decode(signature_b64)
            .map_err(|e| format!("invalid base64: {e}"))?;
        let sig_array: [u8; 64] = sig_bytes
            .try_into()
            .map_err(|_| "signature must be 64 bytes".to_string())?;
        let signature = Signature::from_bytes(&sig_array);
        trusted_public_key
            .verify(data, &signature)
            .map_err(|_| "signature verification failed".to_string())
    })()
    .is_ok();

    IntegrityCheck {
        binary_path: binary_path.to_string(),
        expected_hash: expected_hash.to_string(),
        actual_hash,
        signature_valid: sig_valid,
        passed: hash_matches && sig_valid,
    }
}

// ---------------------------------------------------------------------------
// Key Rotation (NIST SC-12)
// ---------------------------------------------------------------------------

/// Generates a fresh 256-bit encryption key using the OS CSPRNG.
///
/// The key is returned in a [`DerivedKey`], so its material is zeroized
/// on drop instead of lingering as a plain array in memory (#356). The
/// intermediate buffer used to fill it is zeroized as well.
pub fn generate_encryption_key() -> DerivedKey {
    let mut key = [0u8; 32];
    rand::rng().fill_bytes(&mut key);
    let derived = DerivedKey(key);
    key.zeroize();
    derived
}

/// Rotates an encryption key: generates a new key, re-encrypts `existing_payload`
/// from `old_key` to the new key, and returns `(new_key, re_encrypted_payload)`.
/// The caller is responsible for persisting the new key to the keyring.
/// The intermediate plaintext is held in a [`zeroize::Zeroizing`] buffer
/// and wiped when this function returns (#356).
pub fn rotate_key(
    old_key: &[u8; 32],
    existing_payload: &EncryptedPayload,
) -> Result<(DerivedKey, EncryptedPayload), String> {
    let plaintext = zeroize::Zeroizing::new(decrypt_bytes(old_key, existing_payload)?);
    let new_key = generate_encryption_key();
    let new_payload = encrypt_bytes(new_key.as_bytes(), &plaintext)?;
    Ok((new_key, new_payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trip_json_encryption() {
        let key = [7u8; 32];
        let input = json!({"profile": "balanced", "refresh_ms": 1500});

        let encrypted = encrypt_json(&key, &input).expect("encrypt");
        let decrypted: serde_json::Value = decrypt_json(&key, &encrypted).expect("decrypt");

        assert_eq!(decrypted, input);
        assert_eq!(encrypted.algorithm, "AES-256-GCM");
    }

    #[test]
    fn wrong_key_fails_decryption() {
        let key_ok = [1u8; 32];
        let key_bad = [2u8; 32];
        let encrypted = encrypt_bytes(&key_ok, b"secret-data").expect("encrypt");

        let decrypted = decrypt_bytes(&key_bad, &encrypted);
        assert!(decrypted.is_err());
    }

    #[test]
    fn decrypt_rejects_nonce_of_wrong_length_without_panicking() {
        let key = [3u8; 32];
        let mut encrypted = encrypt_bytes(&key, b"secret-data").expect("encrypt");
        for bad_len in [0usize, 11, 13, 16] {
            encrypted.nonce_b64 = STANDARD.encode(vec![0u8; bad_len]);
            let result = decrypt_bytes(&key, &encrypted);
            assert_eq!(
                result,
                Err("invalid nonce length".to_string()),
                "nonce of {bad_len} bytes"
            );
        }
    }

    #[test]
    fn derive_key_matches_known_hkdf_sha256_output() {
        // Known answer computed outside this crate (HMAC-SHA256 extract with a zero-filled
        // salt, one expand block). Pins the HKDF output so a crate upgrade cannot silently
        // change every derived key.
        let expected: [u8; 32] = [
            0xcc, 0x15, 0xbd, 0x31, 0xa9, 0xa7, 0xf2, 0xc7, 0xca, 0x58, 0x43, 0xdb, 0x8f, 0x01,
            0x0e, 0xf9, 0xa3, 0xc0, 0x6e, 0x56, 0x44, 0x24, 0x0a, 0x07, 0x69, 0x04, 0xce, 0x2b,
            0xc8, 0x1d, 0x9d, 0x27,
        ];
        let derived = derive_key(b"omnimon-kat-master", b"omnimon/kat/v1");
        assert_eq!(derived.as_bytes(), &expected);
    }

    // --- Ed25519 Tests ---

    #[test]
    fn ed25519_keypair_generation_and_export_import() {
        let (_, verifying_key) = generate_ed25519_keypair();
        let exported = export_public_key(&verifying_key);
        let imported = import_public_key(&exported).expect("import");
        assert_eq!(verifying_key.to_bytes(), imported.to_bytes());
    }

    #[test]
    fn import_invalid_public_key_fails() {
        assert!(import_public_key("not-valid-base64!!!").is_err());
        assert!(import_public_key(&STANDARD.encode([0u8; 16])).is_err());
    }

    #[test]
    fn sha256_produces_correct_hex() {
        let hash = sha256_hex(b"hello world");
        assert_eq!(
            hash,
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
    }

    #[test]
    fn sign_and_verify_release() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let payload = b"OmniMon v4.2.0 release binary content";

        let sig = sign_release(&signing_key, payload, "v4.2.0");
        assert_eq!(sig.version, "v4.2.0");

        let result = verify_release(payload, &sig, &verifying_key);
        assert!(result.is_ok());
    }

    #[test]
    fn tampered_payload_fails_verification() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let payload = b"legitimate binary";

        let sig = sign_release(&signing_key, payload, "v4.2.0");

        let tampered = b"malicious binary";
        let result = verify_release(tampered, &sig, &verifying_key);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("SHA-256 mismatch"));
    }

    #[test]
    fn wrong_key_fails_signature_verification() {
        let (signing_key, _) = generate_ed25519_keypair();
        let (_, wrong_verifying_key) = generate_ed25519_keypair();
        let payload = b"release binary";

        let sig = sign_release(&signing_key, payload, "v4.2.0");

        let result = verify_release(payload, &sig, &wrong_verifying_key);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .contains("signature verification failed"));
    }

    #[test]
    fn verify_update_manifest() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let payload = b"update payload";
        let sig = sign_release(&signing_key, payload, "v4.3.0");

        let manifest = UpdateManifest {
            version: sig.version,
            sha256: sig.sha256,
            signature_b64: sig.signature_b64,
            download_url: "https://github.com/omnimon/releases/v4.3.0".to_string(),
        };

        assert!(verify_update(payload, &manifest, &verifying_key).is_ok());
    }

    // --- HKDF Key Derivation Tests ---

    #[test]
    fn derive_key_is_deterministic() {
        let master = [42u8; 32];
        let k1 = derive_key(&master, kdf_context::DATA_ENCRYPTION);
        let k2 = derive_key(&master, kdf_context::DATA_ENCRYPTION);
        assert_eq!(k1.as_bytes(), k2.as_bytes());
    }

    #[test]
    fn derive_key_different_contexts_produce_different_keys() {
        let master = [42u8; 32];
        let k_data = derive_key(&master, kdf_context::DATA_ENCRYPTION);
        let k_api = derive_key(&master, kdf_context::API_KEY_STORAGE);
        let k_cfg = derive_key(&master, kdf_context::CONFIG_ENCRYPTION);
        assert_ne!(k_data.as_bytes(), k_api.as_bytes());
        assert_ne!(k_data.as_bytes(), k_cfg.as_bytes());
        assert_ne!(k_api.as_bytes(), k_cfg.as_bytes());
    }

    #[test]
    fn derive_key_output_is_32_bytes() {
        let master = [1u8; 16];
        let derived = derive_key(&master, b"test-context");
        assert_eq!(derived.as_bytes().len(), 32);
    }

    #[test]
    fn derived_key_encrypt_decrypt_round_trip() {
        let master = [99u8; 32];
        let key = derive_key(&master, kdf_context::DATA_ENCRYPTION);
        let plaintext = b"sensitive data for derived key test";
        let encrypted = encrypt_bytes_derived(&key, plaintext).expect("encrypt");
        let decrypted = decrypt_bytes_derived(&key, &encrypted).expect("decrypt");
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn derived_key_wrong_context_fails_decryption() {
        let master = [99u8; 32];
        let key_enc = derive_key(&master, kdf_context::DATA_ENCRYPTION);
        let key_dec = derive_key(&master, kdf_context::CONFIG_ENCRYPTION);
        let encrypted = encrypt_bytes_derived(&key_enc, b"secret").expect("encrypt");
        assert!(decrypt_bytes_derived(&key_dec, &encrypted).is_err());
    }

    #[test]
    fn derived_key_compiles_with_zeroize() {
        let master = [0u8; 32];
        let mut key = derive_key(&master, b"zeroize-test");
        // Verify manual zeroize works
        key.zeroize();
        assert_eq!(key.as_bytes(), &[0u8; 32]);
    }

    // --- Key Rotation Tests (NIST SC-12) ---

    #[test]
    fn rotate_key_preserves_plaintext() {
        let old_key = [1u8; 32];
        let plaintext = b"data to survive rotation";
        let encrypted = encrypt_bytes(&old_key, plaintext).expect("encrypt");

        let (new_key, new_encrypted) = rotate_key(&old_key, &encrypted).expect("rotate");
        assert_ne!(old_key, *new_key.as_bytes());

        let decrypted = decrypt_bytes(new_key.as_bytes(), &new_encrypted).expect("decrypt");
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn rotate_key_old_key_cannot_decrypt_new_payload() {
        let old_key = [1u8; 32];
        let encrypted = encrypt_bytes(&old_key, b"secret").expect("encrypt");

        let (_, new_encrypted) = rotate_key(&old_key, &encrypted).expect("rotate");
        assert!(decrypt_bytes(&old_key, &new_encrypted).is_err());
    }

    #[test]
    fn generate_encryption_key_is_random() {
        let k1 = generate_encryption_key();
        let k2 = generate_encryption_key();
        assert_ne!(k1.as_bytes(), k2.as_bytes());
    }

    // --- Zeroize guarantees (#356) ---

    #[test]
    fn generated_key_zeroizes_on_drop() {
        // Observe the backing bytes through a raw pointer. The value is
        // dropped in place (its Drop runs, the allocation is kept), so
        // the bytes read afterwards are exactly what the drop left --
        // no allocator metadata can scribble over them. DerivedKey is
        // a single-field tuple struct over [u8; 32], so the array sits
        // at offset 0. The 32-byte allocation is intentionally leaked.
        let boxed = Box::into_raw(Box::new(generate_encryption_key()));
        let raw = boxed as *const u8;
        let before: [u8; 32] = unsafe { std::ptr::read(raw.cast::<[u8; 32]>()) };
        assert!(
            before.iter().any(|b| *b != 0),
            "fresh key must not be all zeros"
        );
        unsafe { std::ptr::drop_in_place(boxed) };
        let after: [u8; 32] = unsafe { std::ptr::read(raw.cast::<[u8; 32]>()) };
        assert_eq!(after, [0u8; 32], "dropped key material must be zeroized");
    }

    // --- Signing Key Import/Export Tests ---

    #[test]
    fn export_import_signing_key_round_trip() {
        let (signing_key, _) = generate_ed25519_keypair();
        let exported = export_signing_key(&signing_key);
        let imported = import_signing_key(&exported).expect("import");
        assert_eq!(signing_key.to_bytes(), imported.to_bytes());
    }

    #[test]
    fn import_invalid_signing_key_fails() {
        assert!(import_signing_key("not-valid!!!").is_err());
        assert!(import_signing_key(&STANDARD.encode([0u8; 16])).is_err());
    }

    // --- Release Artifact Tests ---

    #[test]
    fn sign_and_verify_artifact() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let data = b"binary content for artifact test";
        let artifact = sign_artifact(&signing_key, data, "omnimon-linux", "linux", "x86_64");

        assert_eq!(artifact.filename, "omnimon-linux");
        assert_eq!(artifact.platform, "linux");
        assert_eq!(artifact.size_bytes, data.len() as u64);

        assert!(verify_artifact(data, &artifact, &verifying_key).is_ok());
    }

    #[test]
    fn tampered_artifact_fails_verification() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let data = b"original binary";
        let artifact = sign_artifact(&signing_key, data, "app.dmg", "macos", "aarch64");

        let tampered = b"tampered binary";
        let result = verify_artifact(tampered, &artifact, &verifying_key);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("SHA-256 mismatch"));
    }

    #[test]
    fn artifact_wrong_key_fails() {
        let (signing_key, _) = generate_ed25519_keypair();
        let (_, wrong_key) = generate_ed25519_keypair();
        let data = b"binary content";
        let artifact = sign_artifact(&signing_key, data, "app.exe", "windows", "x86_64");

        let result = verify_artifact(data, &artifact, &wrong_key);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .contains("signature verification failed"));
    }

    // --- Release Manifest Tests ---

    #[test]
    fn shared_manifest_vector_and_published_release() {
        let fixture: ReleaseManifest =
            serde_json::from_str(include_str!("../tests/fixtures/manifest-v2.json")).unwrap();
        let payload =
            manifest_v2_signing_payload(&fixture.version, &fixture.date, &fixture.artifacts);
        assert_eq!(
            payload.as_slice(),
            include_bytes!("../tests/fixtures/manifest-v2.payload")
        );
        let published: ReleaseManifest =
            serde_json::from_str(include_str!("../tests/fixtures/releases-6.8.2.json")).unwrap();
        let key = import_public_key(RELEASE_SIGNING_PUBLIC_KEY_B64.trim()).unwrap();
        assert!(verify_release_manifest(&published, &key).is_ok());
        let mut value = serde_json::to_value(&fixture).unwrap();
        value["extra"] = json!(1);
        assert!(serde_json::from_value::<ReleaseManifest>(value).is_err());
        let mut value = serde_json::to_value(&fixture).unwrap();
        value["artifacts"][0]["extra"] = json!(1);
        assert!(serde_json::from_value::<ReleaseManifest>(value).is_err());
    }

    #[test]
    fn build_and_verify_manifest() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let data1 = b"binary-linux";
        let data2 = b"binary-macos";

        let artifacts = vec![
            sign_artifact(&signing_key, data1, "omnimon-linux", "linux", "x86_64"),
            sign_artifact(&signing_key, data2, "omnimon-macos", "macos", "aarch64"),
        ];

        let manifest = build_release_manifest(&signing_key, "6.0.1", "2026-03-08", artifacts);
        assert_eq!(manifest.version, "6.0.1");
        assert_eq!(manifest.artifacts.len(), 2);

        assert!(verify_release_manifest(&manifest, &verifying_key).is_ok());
    }

    #[test]
    fn manifest_v2_covers_platform_and_arch_and_legacy_v1_remains_verifiable() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let artifact = sign_artifact(&signing_key, b"binary", "file-ü", "linux", "x86_64");
        let manifest = build_release_manifest(&signing_key, "6.8.3", "2026-12-06", vec![artifact]);
        assert_eq!(manifest.schema_version, 2);
        assert!(verify_release_manifest(&manifest, &verifying_key).is_ok());

        let mut changed = manifest.clone();
        changed.artifacts[0].platform = "windows".into();
        assert!(verify_release_manifest(&changed, &verifying_key).is_err());
        let mut changed = manifest.clone();
        changed.artifacts[0].arch = "aarch64".into();
        assert!(verify_release_manifest(&changed, &verifying_key).is_err());
        let mut changed = manifest.clone();
        changed.artifacts[0].size_bytes += 1;
        assert!(verify_release_manifest(&changed, &verifying_key).is_err());
        let mut changed = manifest.clone();
        changed.version = "6.8.4".into();
        assert!(verify_release_manifest(&changed, &verifying_key).is_err());
        for field in ["date", "filename", "sha256", "signature_b64"] {
            let mut changed = manifest.clone();
            match field {
                "date" => changed.date.push('x'),
                "filename" => changed.artifacts[0].filename.push('x'),
                "sha256" => changed.artifacts[0].sha256.push('x'),
                "signature_b64" => changed.artifacts[0].signature_b64.push('x'),
                _ => unreachable!(),
            }
            assert!(
                verify_release_manifest(&changed, &verifying_key).is_err(),
                "{field}"
            );
        }
        let mut changed = manifest.clone();
        changed.schema_version = 3;
        assert!(verify_release_manifest(&changed, &verifying_key)
            .unwrap_err()
            .contains("unsupported release manifest schema_version"));

        // Historical releases omitted schema_version and signed this exact v1 payload.
        let legacy_artifact = manifest.artifacts.clone();
        let payload = legacy_manifest_signing_payload("6.8.2", "2026-11-05", &legacy_artifact);
        let legacy_json = serde_json::json!({
            "version": "6.8.2", "date": "2026-11-05", "artifacts": legacy_artifact,
            "manifest_signature": STANDARD.encode(signing_key.sign(&payload).to_bytes())
        });
        let legacy: ReleaseManifest = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(legacy.schema_version, 1);
        assert!(verify_release_manifest(&legacy, &verifying_key).is_ok());
    }

    #[test]
    fn manifest_tampered_signature_fails() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let artifacts = vec![sign_artifact(
            &signing_key,
            b"binary",
            "app",
            "linux",
            "x86_64",
        )];

        let mut manifest = build_release_manifest(&signing_key, "6.0.1", "2026-03-08", artifacts);
        // Tamper with version after signing
        manifest.version = "6.0.2".to_string();

        let result = verify_release_manifest(&manifest, &verifying_key);
        assert!(result.is_err());
    }

    #[test]
    fn manifest_tampered_artifact_fails() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let artifacts = vec![sign_artifact(
            &signing_key,
            b"binary",
            "app",
            "linux",
            "x86_64",
        )];

        let mut manifest = build_release_manifest(&signing_key, "6.0.1", "2026-03-08", artifacts);
        // Tamper with artifact hash after signing
        manifest.artifacts[0].sha256 =
            "0000000000000000000000000000000000000000000000000000000000000000".to_string();

        let result = verify_release_manifest(&manifest, &verifying_key);
        assert!(result.is_err());
    }

    // --- Integrity Check Tests (NIST SI-7) ---

    #[test]
    fn integrity_check_passes_with_valid_data() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let data = b"valid binary content";
        let hash = sha256_hex(data);
        let sig = signing_key.sign(data);
        let sig_b64 = STANDARD.encode(sig.to_bytes());

        let check =
            verify_binary_integrity(data, "/path/to/binary", &hash, &sig_b64, &verifying_key);
        assert!(check.passed);
        assert!(check.signature_valid);
        assert_eq!(check.actual_hash, check.expected_hash);
    }

    #[test]
    fn integrity_check_fails_with_wrong_hash() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let data = b"binary content";
        let sig = signing_key.sign(data);
        let sig_b64 = STANDARD.encode(sig.to_bytes());

        let check =
            verify_binary_integrity(data, "/path/to/binary", "badhash", &sig_b64, &verifying_key);
        assert!(!check.passed);
        assert_ne!(check.actual_hash, check.expected_hash);
    }

    #[test]
    fn integrity_check_fails_with_wrong_signature() {
        let (_, verifying_key) = generate_ed25519_keypair();
        let (other_key, _) = generate_ed25519_keypair();
        let data = b"binary content";
        let hash = sha256_hex(data);
        let bad_sig = other_key.sign(data);
        let bad_sig_b64 = STANDARD.encode(bad_sig.to_bytes());

        let check =
            verify_binary_integrity(data, "/path/to/binary", &hash, &bad_sig_b64, &verifying_key);
        assert!(!check.passed);
        assert!(!check.signature_valid);
    }

    #[test]
    fn integrity_check_fails_with_tampered_data() {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let original = b"original binary";
        let hash = sha256_hex(original);
        let sig = signing_key.sign(original);
        let sig_b64 = STANDARD.encode(sig.to_bytes());

        let tampered = b"tampered binary";
        let check =
            verify_binary_integrity(tampered, "/path/to/binary", &hash, &sig_b64, &verifying_key);
        assert!(!check.passed);
    }

    // --- Pinned release key verification ---

    fn signed_release(payload: &[u8]) -> (ReleaseSignature, VerifyingKey) {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        (sign_release(&signing_key, payload, "6.8.0"), verifying_key)
    }

    #[test]
    fn pinned_verify_accepts_signature_from_pinned_key() {
        let payload = b"omnimon release bytes";
        let (sig, verifying_key) = signed_release(payload);
        let pinned = export_public_key(&verifying_key);
        assert!(verify_release_pinned(payload, &sig, None, &pinned).is_ok());
    }

    #[test]
    fn pinned_verify_rejects_signature_from_other_key() {
        // Attacker signs with their own key and embeds that key in the .sig.json.
        // Only the pinned key may be trusted, so this must fail.
        let payload = b"omnimon release bytes";
        let (sig, _attacker_key) = signed_release(payload);
        let (_other_signing, other_verifying) = generate_ed25519_keypair();
        let pinned = export_public_key(&other_verifying);
        let err = verify_release_pinned(payload, &sig, None, &pinned)
            .expect_err("a self-signed release must not verify against the pinned key");
        assert!(err.contains("not the pinned release key"), "{err}");
    }

    #[test]
    fn pinned_verify_fails_closed_when_no_key_is_pinned() {
        let payload = b"omnimon release bytes";
        let (sig, _verifying_key) = signed_release(payload);
        let err = verify_release_pinned(payload, &sig, None, "   \n")
            .expect_err("an empty pin must not fall back to the embedded key");
        assert!(err.contains("no release public key is pinned"), "{err}");
    }

    #[test]
    fn pinned_verify_explicit_override_is_used_as_given() {
        let payload = b"omnimon release bytes";
        let (sig, verifying_key) = signed_release(payload);
        let explicit = export_public_key(&verifying_key);
        // Even with nothing pinned, an explicit --pubkey is honoured.
        assert!(verify_release_pinned(payload, &sig, Some(&explicit), "").is_ok());
        let (_s, wrong) = generate_ed25519_keypair();
        let wrong_b64 = export_public_key(&wrong);
        assert!(verify_release_pinned(payload, &sig, Some(&wrong_b64), "").is_err());
    }

    #[test]
    fn embedded_release_pin_is_a_canonical_ed25519_key() {
        // The committed pin must be a real 32-byte Ed25519 public key in canonical
        // base64. An empty or malformed pin would make every signed release unverifiable.
        let pin = RELEASE_SIGNING_PUBLIC_KEY_B64.trim();
        assert!(
            !pin.is_empty(),
            "release-signing.pub must hold the release public key"
        );
        let key = import_public_key(pin).expect("pin must import as an Ed25519 public key");
        assert_eq!(
            export_public_key(&key),
            pin,
            "pin must be in canonical base64"
        );
    }

    #[test]
    fn pinned_verify_rejects_tampered_payload_with_pinned_key() {
        let payload = b"omnimon release bytes";
        let (sig, verifying_key) = signed_release(payload);
        let pinned = export_public_key(&verifying_key);
        assert!(verify_release_pinned(b"tampered bytes", &sig, None, &pinned).is_err());
    }
}
