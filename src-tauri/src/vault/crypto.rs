//! Authenticated encryption for vault passwords using AES-256-GCM (`ring`)
//! backed by a single master key stored in the OS Keychain.

use anyhow::{anyhow, bail, Result};
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};

use crate::credentials::{CredentialSecretReader, CredentialVault, SystemCredentialVault};

const VAULT_KEYCHAIN_NAMESPACE: &str = "vault";
const VAULT_MASTER_KEY_PROVIDER: &str = "master_key";
const MASTER_KEY_LEN: usize = 32;
const CIPHERTEXT_PREFIX: &str = "v1:";

/// Supplies the 32-byte AES-256 master key used to encrypt vault passwords at rest.
pub trait MasterKeyProvider: Send + Sync {
    fn get_or_create_key(&self) -> Result<[u8; MASTER_KEY_LEN]>;
}

/// Default production key provider backed by the OS Keychain (`Voice Input MVP` service)
/// using a single cached Keychain entry (`vault:master_key`).
#[derive(Default)]
pub struct KeychainMasterKeyProvider;

impl MasterKeyProvider for KeychainMasterKeyProvider {
    fn get_or_create_key(&self) -> Result<[u8; MASTER_KEY_LEN]> {
        let vault = SystemCredentialVault;
        if let Some(encoded) =
            vault.get_secret(VAULT_KEYCHAIN_NAMESPACE, VAULT_MASTER_KEY_PROVIDER)?
        {
            return decode_master_key(&encoded);
        }

        let rng = SystemRandom::new();
        let mut raw = [0u8; MASTER_KEY_LEN];
        rng.fill(&mut raw)
            .map_err(|_| anyhow!("Failed to generate vault master key bytes"))?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
        vault.set_secret(
            VAULT_KEYCHAIN_NAMESPACE,
            VAULT_MASTER_KEY_PROVIDER,
            &encoded,
        )?;
        Ok(raw)
    }
}

fn decode_master_key(encoded: &str) -> Result<[u8; MASTER_KEY_LEN]> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|e| anyhow!("Vault master key is malformed: {e}"))?;
    if bytes.len() != MASTER_KEY_LEN {
        bail!("Vault master key has unexpected length");
    }
    let mut key = [0u8; MASTER_KEY_LEN];
    key.copy_from_slice(&bytes);
    Ok(key)
}

fn aad_for_entry(entry_id: i64) -> String {
    format!("penfall:vault:v1:entry:{entry_id}")
}

/// Encrypts `plaintext` with AES-256-GCM bound to `entry_id` via AAD.
pub fn encrypt_secret(
    key_bytes: &[u8; MASTER_KEY_LEN],
    entry_id: i64,
    plaintext: &str,
) -> Result<String> {
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| anyhow!("Failed to initialize AES-256-GCM key"))?;
    let key = LessSafeKey::new(unbound);

    let rng = SystemRandom::new();
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rng.fill(&mut nonce_bytes)
        .map_err(|_| anyhow!("Failed to generate AES-GCM nonce"))?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);

    let mut in_out = plaintext.as_bytes().to_vec();
    let aad_str = aad_for_entry(entry_id);
    key.seal_in_place_append_tag(nonce, Aad::from(aad_str.as_bytes()), &mut in_out)
        .map_err(|_| anyhow!("Failed to encrypt vault secret"))?;

    let mut payload = Vec::with_capacity(NONCE_LEN + in_out.len());
    payload.extend_from_slice(&nonce_bytes);
    payload.extend_from_slice(&in_out);
    Ok(format!(
        "{CIPHERTEXT_PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(payload)
    ))
}

/// Decrypts a `v1:<base64>` ciphertext bound to `entry_id`.
pub fn decrypt_secret(
    key_bytes: &[u8; MASTER_KEY_LEN],
    entry_id: i64,
    ciphertext: &str,
) -> Result<String> {
    let encoded = ciphertext
        .strip_prefix(CIPHERTEXT_PREFIX)
        .ok_or_else(|| anyhow!("Unsupported vault ciphertext format"))?;
    let payload = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|e| anyhow!("Invalid vault ciphertext encoding: {e}"))?;
    if payload.len() <= NONCE_LEN {
        bail!("Vault ciphertext is truncated");
    }

    let (nonce_slice, cipher_slice) = payload.split_at(NONCE_LEN);
    let mut nonce_bytes = [0u8; NONCE_LEN];
    nonce_bytes.copy_from_slice(nonce_slice);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);

    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| anyhow!("Failed to initialize AES-256-GCM key"))?;
    let key = LessSafeKey::new(unbound);

    let mut buf = cipher_slice.to_vec();
    let aad_str = aad_for_entry(entry_id);
    let plain_bytes = key
        .open_in_place(nonce, Aad::from(aad_str.as_bytes()), &mut buf)
        .map_err(|_| anyhow!("Vault secret decryption failed"))?;
    String::from_utf8(plain_bytes.to_vec())
        .map_err(|e| anyhow!("Decrypted vault secret is not valid UTF-8: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_gcm_round_trip_and_tamper_detection() {
        let key = [0x42u8; MASTER_KEY_LEN];
        let wrong_key = [0x24u8; MASTER_KEY_LEN];

        let enc1 = encrypt_secret(&key, 7, "P@ssw0rd!中文").unwrap();
        let enc2 = encrypt_secret(&key, 7, "P@ssw0rd!中文").unwrap();
        assert!(enc1.starts_with(CIPHERTEXT_PREFIX));
        // Random nonce guarantees distinct ciphertexts for identical plaintexts.
        assert_ne!(enc1, enc2);

        assert_eq!(decrypt_secret(&key, 7, &enc1).unwrap(), "P@ssw0rd!中文");
        assert_eq!(decrypt_secret(&key, 7, &enc2).unwrap(), "P@ssw0rd!中文");

        // Wrong key fails authentication.
        assert!(decrypt_secret(&wrong_key, 7, &enc1).is_err());
        // Row-swap tampering (wrong entry_id AAD) fails authentication.
        assert!(decrypt_secret(&key, 8, &enc1).is_err());
    }
}
