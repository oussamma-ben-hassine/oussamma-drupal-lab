use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};

fn cipher(secret: &str) -> Aes256Gcm {
    let key = Sha256::digest(format!("drupal-lab::secrets::{secret}").as_bytes());
    Aes256Gcm::new_from_slice(&key).expect("32-byte key")
}

/// Encrypts a secret (Coolify API token, sync client secret) with AES-256-GCM.
/// Output = base64(nonce || ciphertext).
pub fn encrypt(secret_key: &str, plaintext: &str) -> String {
    if plaintext.is_empty() {
        return String::new();
    }
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let ct = cipher(secret_key)
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext.as_bytes())
        .unwrap_or_default();
    let mut out = nonce_bytes.to_vec();
    out.extend(ct);
    STANDARD.encode(out)
}

pub fn decrypt(secret_key: &str, encoded: &str) -> Option<String> {
    if encoded.is_empty() {
        return None;
    }
    let raw = STANDARD.decode(encoded).ok()?;
    if raw.len() < 13 {
        return None;
    }
    let (nonce, ct) = raw.split_at(12);
    let pt = cipher(secret_key).decrypt(Nonce::from_slice(nonce), ct).ok()?;
    String::from_utf8(pt).ok()
}
