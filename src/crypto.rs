use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng, Payload, rand_core::RngCore};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use chrono::Local;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

pub const E2EE_DIR: &str = ".mid-e2ee";
pub const E2EE_MANIFEST_PATH: &str = ".mid-e2ee/manifest.json";
pub const E2EE_FILES_DIR: &str = ".mid-e2ee/f";

const ENVELOPE_MAGIC: &[u8; 6] = b"MIDE1\0";
const KEY_CHECK_PLAINTEXT: &[u8] = b"MiD-E2EE-v1-KeyCheck";
const KEY_CHECK_AAD: &[u8] = b"mid-e2ee-v1:manifest-key-check";

// Strong Argon2id parameters: 32 MiB memory, 3 iterations, 1 lane (~30-45ms in release)
const DEFAULT_ARGON2_M_COST: u32 = 32 * 1024;
const DEFAULT_ARGON2_T_COST: u32 = 3;
const DEFAULT_ARGON2_P_COST: u32 = 1;

/// Non-secret metadata stored on WebDAV at `.mid-e2ee/manifest.json`.
/// Never contains the passphrase or derived keys — only the salt, KDF params,
/// and an authenticated `key_check` ciphertext used to verify passphrases before syncing.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct E2eeManifest {
    pub version: u32,
    pub kdf: String,
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub salt_b64: String,
    pub key_check_b64: String,
    pub cipher: String,
    pub filename_mode: String,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub legacy_plaintext_cleaned: bool,
}

/// Derived domain-separated keys kept strictly in memory during a sync session.
#[derive(Clone)]
pub struct E2eeKeys {
    enc_key: [u8; 32],
    path_key: [u8; 32],
}

impl E2eeKeys {
    /// Create a brand-new E2EE manifest with a fresh OS-random 128-bit salt and strong Argon2id params.
    pub fn create_new(passphrase: &str, device_name: &str) -> Result<(Self, E2eeManifest), String> {
        Self::create_with_params(
            passphrase,
            device_name,
            DEFAULT_ARGON2_M_COST,
            DEFAULT_ARGON2_T_COST,
            DEFAULT_ARGON2_P_COST,
        )
    }

    pub fn create_with_params(
        passphrase: &str,
        device_name: &str,
        m_cost: u32,
        t_cost: u32,
        p_cost: u32,
    ) -> Result<(Self, E2eeManifest), String> {
        if passphrase.is_empty() {
            return Err("WebDAV E2EE passphrase cannot be empty".to_string());
        }
        let mut salt = [0u8; 16];
        OsRng.fill_bytes(&mut salt);

        let keys = derive_keys(passphrase, &salt, m_cost, t_cost, p_cost)?;
        let key_check_blob = aead_encrypt(&keys.enc_key, KEY_CHECK_AAD, KEY_CHECK_PLAINTEXT)?;

        let manifest = E2eeManifest {
            version: 1,
            kdf: "argon2id".to_string(),
            m_cost,
            t_cost,
            p_cost,
            salt_b64: B64.encode(salt),
            key_check_b64: B64.encode(key_check_blob),
            cipher: "xchacha20poly1305".to_string(),
            filename_mode: "hmac_flat_v1".to_string(),
            created_by: device_name.to_string(),
            created_at: Local::now().to_rfc3339(),
            legacy_plaintext_cleaned: false,
        };
        Ok((keys, manifest))
    }

    /// Unlock an existing remote manifest using the user's local passphrase.
    /// Fails immediately if the passphrase does not authenticate `key_check`.
    pub fn unlock(passphrase: &str, manifest: &E2eeManifest) -> Result<Self, String> {
        if passphrase.is_empty() {
            return Err("WebDAV E2EE passphrase is empty — enter it in Settings".to_string());
        }
        if manifest.version != 1 {
            return Err(format!(
                "Unsupported WebDAV E2EE manifest version {}",
                manifest.version
            ));
        }
        if manifest.kdf != "argon2id" || manifest.cipher != "xchacha20poly1305" {
            return Err(format!(
                "Unsupported WebDAV E2EE cipher/kdf ({}/{})",
                manifest.cipher, manifest.kdf
            ));
        }
        let salt = B64
            .decode(manifest.salt_b64.trim())
            .map_err(|_| "Corrupted E2EE manifest salt".to_string())?;
        if salt.len() < 8 {
            return Err("Invalid E2EE manifest salt length".to_string());
        }
        let key_check_blob = B64
            .decode(manifest.key_check_b64.trim())
            .map_err(|_| "Corrupted E2EE manifest key_check".to_string())?;

        let keys = derive_keys(
            passphrase,
            &salt,
            manifest.m_cost,
            manifest.t_cost,
            manifest.p_cost,
        )?;

        let plain = aead_decrypt(&keys.enc_key, KEY_CHECK_AAD, &key_check_blob)
            .map_err(|_| "Invalid WebDAV E2EE passphrase (decryption check failed)".to_string())?;
        if plain.as_slice() != KEY_CHECK_PLAINTEXT {
            return Err("Invalid WebDAV E2EE passphrase".to_string());
        }
        Ok(keys)
    }

    /// Deterministic 32-char lowercase base32 opaque file ID derived via HMAC-SHA256(path_key, rel_path).
    /// Completely hides filenames, Chinese characters, and folder hierarchy from the WebDAV server
    /// while guaranteeing identical paths on A & B map to the exact same remote file (enabling 3-way merge!).
    pub fn remote_id(&self, rel_path: &str) -> String {
        let norm = normalize_rel(rel_path);
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.path_key)
            .expect("HMAC accepts 32-byte key");
        mac.update(norm.as_bytes());
        let tag = mac.finalize().into_bytes();
        base32_lower_encode(&tag[..20])
    }

    /// Full remote WebDAV path under `.mid-e2ee/f/<32-char-id>.mide`.
    pub fn remote_rel_path(&self, rel_path: &str) -> String {
        format!("{}/{}.mide", E2EE_FILES_DIR, self.remote_id(rel_path))
    }

    /// Encrypt both the original relative path and the file content into a binary `.mide` envelope.
    ///
    /// Format: `MIDE1\0` (6B) || `nonce` (24B) || `XChaCha20-Poly1305(AAD=remote_id, [u32_be path_len][path_utf8][content])`.
    pub fn encrypt_file(&self, rel_path: &str, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let norm = normalize_rel(rel_path);
        let id = self.remote_id(&norm);
        let path_bytes = norm.as_bytes();
        let path_len: u32 = path_bytes
            .len()
            .try_into()
            .map_err(|_| "File path too long for E2EE envelope".to_string())?;

        let mut inner = Vec::with_capacity(4 + path_bytes.len() + plaintext.len());
        inner.extend_from_slice(&path_len.to_be_bytes());
        inner.extend_from_slice(path_bytes);
        inner.extend_from_slice(plaintext);

        let sealed = aead_encrypt(&self.enc_key, id.as_bytes(), &inner)?;
        let mut out = Vec::with_capacity(ENVELOPE_MAGIC.len() + sealed.len());
        out.extend_from_slice(ENVELOPE_MAGIC);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    /// Decrypt a `.mide` envelope, verifying both AEAD integrity AND that the decrypted path's
    /// deterministic HMAC matches `expected_remote_id` (preventing server-side file swap attacks).
    pub fn decrypt_file(
        &self,
        expected_remote_id: &str,
        blob: &[u8],
    ) -> Result<(String, Vec<u8>), String> {
        if blob.len() < ENVELOPE_MAGIC.len() + 24 + 16 || &blob[..ENVELOPE_MAGIC.len()] != ENVELOPE_MAGIC {
            return Err(format!(
                "Invalid E2EE file envelope for '{}'",
                expected_remote_id
            ));
        }
        let inner = aead_decrypt(
            &self.enc_key,
            expected_remote_id.as_bytes(),
            &blob[ENVELOPE_MAGIC.len()..],
        )
        .map_err(|_| format!("Failed to decrypt E2EE file '{}'", expected_remote_id))?;

        if inner.len() < 4 {
            return Err("Corrupted E2EE inner header".to_string());
        }
        let path_len = u32::from_be_bytes([inner[0], inner[1], inner[2], inner[3]]) as usize;
        if inner.len() < 4 + path_len {
            return Err("Corrupted E2EE path length".to_string());
        }
        let rel_path = String::from_utf8(inner[4..4 + path_len].to_vec())
            .map_err(|_| "Corrupted UTF-8 path inside E2EE envelope".to_string())?;
        let norm = normalize_rel(&rel_path);

        // Cryptographic anti-swap verification
        let computed_id = self.remote_id(&norm);
        if computed_id != expected_remote_id {
            return Err(format!(
                "E2EE path authenticity mismatch: file '{}' claims path '{}'",
                expected_remote_id, norm
            ));
        }

        let content = inner[4 + path_len..].to_vec();
        Ok((norm, content))
    }
}

fn normalize_rel(rel_path: &str) -> String {
    rel_path.replace('\\', "/").trim_start_matches('/').to_string()
}

fn derive_keys(
    passphrase: &str,
    salt: &[u8],
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<E2eeKeys, String> {
    let params = Params::new(m_cost, t_cost, p_cost, Some(32))
        .map_err(|e| format!("Invalid Argon2id parameters: {}", e))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut master = [0u8; 32];
    argon2
        .hash_password_into(passphrase.as_bytes(), salt, &mut master)
        .map_err(|e| format!("Argon2id key derivation failed: {}", e))?;

    let enc_key = derive_subkey(&master, b"mid-e2ee-v1:content-key");
    let path_key = derive_subkey(&master, b"mid-e2ee-v1:path-key");
    Ok(E2eeKeys { enc_key, path_key })
}

fn derive_subkey(master: &[u8; 32], domain: &[u8]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(master).expect("HMAC accepts 32-byte key");
    mac.update(domain);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes[..32]);
    out
}

/// Encrypts plaintext using XChaCha20-Poly1305 with a fresh 24-byte random nonce prepended.
fn aead_encrypt(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce_bytes = [0u8; 24];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = XNonce::from_slice(&nonce_bytes);
    let ct = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| "AEAD encryption failed".to_string())?;
    let mut out = Vec::with_capacity(24 + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn aead_decrypt(key: &[u8; 32], aad: &[u8], nonce_and_ct: &[u8]) -> Result<Vec<u8>, String> {
    if nonce_and_ct.len() < 24 + 16 {
        return Err("Ciphertext too short".to_string());
    }
    let cipher = XChaCha20Poly1305::new(key.into());
    let nonce = XNonce::from_slice(&nonce_and_ct[..24]);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: &nonce_and_ct[24..],
                aad,
            },
        )
        .map_err(|_| "AEAD authentication failed".to_string())
}

/// RFC 4648 lowercase Base32 encoder (no padding) for 20-byte (160-bit) -> 32-char filenames.
fn base32_lower_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity((data.len() * 8 + 4) / 5);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &b in data {
        acc = (acc << 8) | (b as u32);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((acc >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((acc << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e2ee_encrypt_decrypt_roundtrip_and_anti_swap() {
        let (keys, manifest) =
            E2eeKeys::create_with_params("my-secret-passphrase", "MacBook-A", 8192, 1, 1).unwrap();

        // Unlock with same passphrase succeeds; wrong passphrase fails immediately
        let unlocked = E2eeKeys::unlock("my-secret-passphrase", &manifest).unwrap();
        assert!(E2eeKeys::unlock("wrong-passphrase", &manifest).is_err());

        let path = "日记/2026-12-23 关于端到端加密的测试笔记.md";
        let body = "# 机密笔记\n你好，世界！\n";
        let id = keys.remote_id(path);
        assert_eq!(id.len(), 32);
        assert!(id.chars().all(|c| c.is_ascii_lowercase() || ('2'..='7').contains(&c)));
        assert_eq!(id, unlocked.remote_id(path));

        let blob = keys.encrypt_file(path, body.as_bytes()).unwrap();
        // Ciphertext must not leak filename or plaintext
        assert!(!String::from_utf8_lossy(&blob).contains("机密笔记"));
        assert!(!String::from_utf8_lossy(&blob).contains("日记"));

        let (dec_path, dec_bytes) = unlocked.decrypt_file(&id, &blob).unwrap();
        assert_eq!(dec_path, path);
        assert_eq!(String::from_utf8(dec_bytes).unwrap(), body);

        // Swapping blob under another file's remote_id must fail authentication
        let other_id = keys.remote_id("other.md");
        assert!(unlocked.decrypt_file(&other_id, &blob).is_err());
    }
}
