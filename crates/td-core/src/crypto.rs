use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::error::{TdError, TdResult};

/// Magic prefix identifying an AES-256-GCM encrypted Telegram chunk.
const MAGIC: &[u8; 4] = b"TDG1";
const NONCE_LEN: usize = 12;
const PBKDF2_ITERS: u32 = 120_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CryptoMetadata {
    pub salt_b64: String,
    pub iterations: u32,
    pub updated_at: i64,
}

#[derive(Clone)]
pub struct ChunkCipher {
    key: [u8; 32],
    pub meta: CryptoMetadata,
}

impl ChunkCipher {
    /// Creates a new cipher + random salt from a user passphrase.
    pub fn from_new_passphrase(passphrase: &str) -> TdResult<Self> {
        let mut salt = [0u8; 16];
        rand::rng().fill_bytes(&mut salt);
        let meta = CryptoMetadata {
            salt_b64: B64.encode(salt),
            iterations: PBKDF2_ITERS,
            updated_at: crate::util::now_ms(),
        };
        Self::from_passphrase_and_meta(passphrase, meta)
    }

    pub fn from_passphrase_and_meta(passphrase: &str, meta: CryptoMetadata) -> TdResult<Self> {
        let salt = B64
            .decode(&meta.salt_b64)
            .map_err(|e| TdError::Crypto(format!("invalid salt: {e}")))?;
        let mut key = [0u8; 32];
        pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), &salt, meta.iterations.max(10_000), &mut key);
        Ok(Self { key, meta })
    }

    /// Overhead added by MAGIC (4) + nonce (12) + GCM tag (16).
    pub const fn overhead() -> usize {
        MAGIC.len() + NONCE_LEN + 16
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> TdResult<Vec<u8>> {
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| TdError::Crypto(e.to_string()))?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        rand::rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, plaintext)
            .map_err(|e| TdError::Crypto(e.to_string()))?;

        let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + ciphertext.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    pub fn decrypt(&self, blob: &[u8]) -> TdResult<Vec<u8>> {
        if blob.len() < Self::overhead() || &blob[..4] != MAGIC {
            return Err(TdError::Crypto("invalid encrypted chunk header".into()));
        }
        let nonce = Nonce::from_slice(&blob[4..4 + NONCE_LEN]);
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| TdError::Crypto(e.to_string()))?;
        cipher
            .decrypt(nonce, &blob[4 + NONCE_LEN..])
            .map_err(|_| TdError::Crypto("decryption failed (wrong passphrase or corrupted chunk)".into()))
    }

    pub fn is_encrypted(blob: &[u8]) -> bool {
        blob.len() >= Self::overhead() && &blob[..4] == MAGIC
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_decrypt_round_trip() {
        let c = ChunkCipher::from_new_passphrase("correct-horse-battery-staple").unwrap();
        let data = b"hello telegram drive chunk!";
        let enc = c.encrypt(data).unwrap();
        assert!(ChunkCipher::is_encrypted(&enc));
        assert_ne!(&enc[..], &data[..]);
        let dec = c.decrypt(&enc).unwrap();
        assert_eq!(dec, data);

        let wrong = ChunkCipher::from_passphrase_and_meta("wrong-pass", c.meta.clone()).unwrap();
        assert!(wrong.decrypt(&enc).is_err());
    }
}
