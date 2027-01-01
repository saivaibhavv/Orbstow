//! Client-side encryption for drives that opt in.
//!
//! Every stored part is a 32-byte header followed by independently sealed 1 MiB frames, so any
//! byte range can be read without downloading or decrypting the whole part, and memory use stays
//! constant. Each part has its own key derived from the drive key and the salt in its header.

use aes_gcm::{
    aead::{AeadInPlace, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hmac::{Hmac, Mac};
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::error::{TdError, TdResult};

const MAGIC: &[u8; 4] = b"TDE1";
pub const HEADER_LEN: u64 = 32;
pub const SALT_LEN: usize = 24;
const TAG_LEN: u64 = 16;
/// Plaintext bytes per frame.
pub const FRAME_LEN: u64 = 1024 * 1024;
const SEALED_FRAME_LEN: u64 = FRAME_LEN + TAG_LEN;
const PBKDF2_ITERS: u32 = 600_000;

/// Public parameters needed to re-derive the key from the passphrase on another PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CryptoMetadata {
    pub salt_b64: String,
    pub iterations: u32,
    /// Lets us reject a wrong passphrase immediately instead of failing on the first read.
    #[serde(default)]
    pub verifier_b64: String,
    pub updated_at: i64,
}

/// The per-drive master key.
#[derive(Clone)]
pub struct DriveKey {
    key: [u8; 32],
}

fn mac(key: &[u8], label: &[u8], data: &[u8]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    m.update(label);
    m.update(data);
    m.finalize().into_bytes().into()
}

impl DriveKey {
    pub fn create(passphrase: &str) -> TdResult<(Self, CryptoMetadata)> {
        if passphrase.chars().count() < 8 {
            return Err(TdError::InvalidInput(
                "Use an encryption passphrase of at least 8 characters.".into(),
            ));
        }
        let mut salt = [0u8; 16];
        rand::rng().fill_bytes(&mut salt);
        let key = Self::derive(passphrase, &salt, PBKDF2_ITERS);
        let meta = CryptoMetadata {
            salt_b64: B64.encode(salt),
            iterations: PBKDF2_ITERS,
            verifier_b64: B64.encode(key.verifier()),
            updated_at: crate::util::now_ms(),
        };
        Ok((key, meta))
    }

    pub fn unlock(passphrase: &str, meta: &CryptoMetadata) -> TdResult<Self> {
        let salt = B64
            .decode(&meta.salt_b64)
            .map_err(|e| TdError::Crypto(format!("Invalid key salt: {e}")))?;
        let key = Self::derive(passphrase, &salt, meta.iterations.clamp(10_000, 10_000_000));
        if !key.matches(meta) {
            return Err(TdError::InvalidInput(
                "That passphrase is not correct for this drive.".into(),
            ));
        }
        Ok(key)
    }

    fn derive(passphrase: &str, salt: &[u8], iterations: u32) -> Self {
        let mut key = [0u8; 32];
        pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), salt, iterations, &mut key);
        Self { key }
    }

    /// For messages between two PCs. The code is random, so the same salt for everyone is enough.
    pub fn from_code(code: &str) -> Self {
        Self::derive(code, b"orbstow pairing", PBKDF2_ITERS)
    }

    /// Where the messages are left. Says nothing about the key.
    pub fn room(&self) -> String {
        hex::encode(&mac(&self.key, b"td-room", b"")[..16])
    }

    fn verifier(&self) -> [u8; 32] {
        mac(&self.key, b"td-verify", b"")
    }

    pub fn matches(&self, meta: &CryptoMetadata) -> bool {
        B64.decode(&meta.verifier_b64)
            .map(|v| v == self.verifier())
            .unwrap_or(false)
    }

    pub fn to_bytes(&self) -> [u8; 32] {
        self.key
    }

    pub fn from_bytes(raw: &[u8]) -> TdResult<Self> {
        raw.try_into()
            .map(|key| Self { key })
            .map_err(|_| TdError::Crypto("Stored drive key is damaged".into()))
    }

    /// Salt for a given upload. Derived, not random, so a resumed upload produces identical bytes.
    pub fn part_salt(&self, upload_id: &str) -> [u8; SALT_LEN] {
        let full = mac(&self.key, b"td-salt", upload_id.as_bytes());
        full[..SALT_LEN].try_into().expect("slice length is fixed")
    }

    pub fn part_cipher(&self, salt: &[u8; SALT_LEN]) -> PartCipher {
        let key = mac(&self.key, b"td-part", salt);
        PartCipher {
            aead: Aes256Gcm::new_from_slice(&key).expect("key is 32 bytes"),
            salt: *salt,
        }
    }

    /// Seals a small metadata string (used for captions, so names stay private).
    pub fn seal_text(&self, text: &str) -> String {
        let key = mac(&self.key, b"td-text", b"");
        let aead = Aes256Gcm::new_from_slice(&key).expect("key is 32 bytes");
        let mut nonce = [0u8; 12];
        rand::rng().fill_bytes(&mut nonce);
        let mut buf = text.as_bytes().to_vec();
        let tag = aead
            .encrypt_in_place_detached(Nonce::from_slice(&nonce), b"", &mut buf)
            .expect("caption fits in one GCM message");
        let mut out = nonce.to_vec();
        out.extend_from_slice(&buf);
        out.extend_from_slice(&tag);
        B64.encode(out)
    }

    pub fn open_text(&self, sealed: &str) -> Option<String> {
        let raw = B64.decode(sealed).ok()?;
        if raw.len() < 28 {
            return None;
        }
        let key = mac(&self.key, b"td-text", b"");
        let aead = Aes256Gcm::new_from_slice(&key).expect("key is 32 bytes");
        let mut body = raw[12..raw.len() - 16].to_vec();
        aead.decrypt_in_place_detached(
            Nonce::from_slice(&raw[..12]),
            b"",
            &mut body,
            raw[raw.len() - 16..].into(),
        )
        .ok()?;
        String::from_utf8(body).ok()
    }

    /// Seals a whole in-memory blob with the same framing as file parts.
    pub fn seal_blob(&self, plain: &[u8]) -> TdResult<Vec<u8>> {
        let mut salt = [0u8; SALT_LEN];
        rand::rng().fill_bytes(&mut salt);
        let cipher = self.part_cipher(&salt);
        let mut out = cipher.header().to_vec();
        let frames = (plain.len() as u64).div_ceil(FRAME_LEN);
        for i in 0..frames {
            let s = (i * FRAME_LEN) as usize;
            let e = (s + FRAME_LEN as usize).min(plain.len());
            out.extend(cipher.seal_frame(i, i + 1 == frames, &plain[s..e])?);
        }
        Ok(out)
    }

    pub fn open_blob(&self, wire: &[u8]) -> TdResult<Vec<u8>> {
        let salt = parse_header(wire)?;
        let cipher = self.part_cipher(&salt);
        let body = &wire[HEADER_LEN as usize..];
        let frames = (body.len() as u64).div_ceil(SEALED_FRAME_LEN);
        let mut out = Vec::with_capacity(body.len());
        for (i, frame) in body.chunks(SEALED_FRAME_LEN as usize).enumerate() {
            out.extend(cipher.open_frame(i as u64, i as u64 + 1 == frames, frame)?);
        }
        Ok(out)
    }
}

pub fn parse_header(wire: &[u8]) -> TdResult<[u8; SALT_LEN]> {
    if wire.len() < HEADER_LEN as usize || &wire[..4] != MAGIC {
        return Err(TdError::Crypto("This part was not encrypted by Orbstow".into()));
    }
    Ok(wire[8..HEADER_LEN as usize].try_into().expect("header length is fixed"))
}

/// Size on Telegram of a part holding `plain` bytes.
pub fn wire_len(plain: u64) -> u64 {
    HEADER_LEN + plain + plain.div_ceil(FRAME_LEN) * TAG_LEN
}

/// Wire range holding every frame that overlaps plaintext `[start, end)`, plus the first frame index.
pub fn wire_range(start: u64, end: u64, plain_len: u64) -> (u64, u64, u64) {
    let first = start / FRAME_LEN;
    let last = end.saturating_sub(1).max(start) / FRAME_LEN;
    let from = HEADER_LEN + first * SEALED_FRAME_LEN;
    let to = (HEADER_LEN + (last + 1) * SEALED_FRAME_LEN).min(wire_len(plain_len));
    (from, to, first)
}

pub struct PartCipher {
    aead: Aes256Gcm,
    salt: [u8; SALT_LEN],
}

impl PartCipher {
    pub fn header(&self) -> [u8; HEADER_LEN as usize] {
        let mut h = [0u8; HEADER_LEN as usize];
        h[..4].copy_from_slice(MAGIC);
        h[8..].copy_from_slice(&self.salt);
        h
    }

    /// The part key is unique per upload, so a frame counter is a safe nonce. The final frame is
    /// marked, which makes a truncated part fail authentication.
    fn nonce(frame: u64, last: bool) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[0] = last as u8;
        n[4..].copy_from_slice(&frame.to_be_bytes());
        n
    }

    pub fn seal_frame(&self, frame: u64, last: bool, plain: &[u8]) -> TdResult<Vec<u8>> {
        let mut buf = Vec::with_capacity(plain.len() + TAG_LEN as usize);
        buf.extend_from_slice(plain);
        self.aead
            .encrypt_in_place(Nonce::from_slice(&Self::nonce(frame, last)), b"", &mut buf)
            .map_err(|e| TdError::Crypto(e.to_string()))?;
        Ok(buf)
    }

    pub fn open_frame(&self, frame: u64, last: bool, sealed: &[u8]) -> TdResult<Vec<u8>> {
        let mut buf = sealed.to_vec();
        self.aead
            .decrypt_in_place(Nonce::from_slice(&Self::nonce(frame, last)), b"", &mut buf)
            .map_err(|_| TdError::Crypto("Decryption failed: wrong passphrase or damaged data".into()))?;
        Ok(buf)
    }

    /// Decrypts the wire bytes returned for [`wire_range`] and trims them to `[start, end)`.
    pub fn open_range(&self, wire: &[u8], first_frame: u64, start: u64, end: u64, plain_len: u64) -> TdResult<Vec<u8>> {
        let total_frames = plain_len.div_ceil(FRAME_LEN);
        let mut plain = Vec::with_capacity(wire.len());
        for (i, frame) in wire.chunks(SEALED_FRAME_LEN as usize).enumerate() {
            let n = first_frame + i as u64;
            plain.extend(self.open_frame(n, n + 1 == total_frames, frame)?);
        }
        let base = first_frame * FRAME_LEN;
        let s = (start - base) as usize;
        let e = (end - base) as usize;
        if e > plain.len() {
            return Err(TdError::Crypto("Encrypted part is shorter than expected".into()));
        }
        Ok(plain[s..e].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_support_random_access_and_detect_tampering() {
        let key = DriveKey::from_bytes(&[7u8; 32]).unwrap();
        let plain: Vec<u8> = (0..(FRAME_LEN * 2 + 777)).map(|i| (i % 251) as u8).collect();
        let wire = key.seal_blob(&plain).unwrap();
        assert_eq!(wire.len() as u64, wire_len(plain.len() as u64));
        assert_eq!(key.open_blob(&wire).unwrap(), plain);

        let salt = parse_header(&wire).unwrap();
        let c = key.part_cipher(&salt);
        let len = plain.len() as u64;
        for (s, e) in [
            (0, 10),
            (FRAME_LEN - 5, FRAME_LEN + 5),
            (FRAME_LEN * 2, len),
            (0, len),
            (len - 1, len),
        ] {
            let (from, to, first) = wire_range(s, e, len);
            let got = c
                .open_range(&wire[from as usize..to as usize], first, s, e, len)
                .unwrap();
            assert_eq!(got, &plain[s as usize..e as usize]);
        }

        let mut bad = wire.clone();
        bad[100] ^= 1;
        assert!(key.open_blob(&bad).is_err());
        // Dropping whole trailing frames must not pass as a shorter file.
        let cut = (HEADER_LEN + SEALED_FRAME_LEN) as usize;
        assert!(key.open_blob(&wire[..cut]).is_err());
    }

    #[test]
    fn passphrase_is_verified_before_use() {
        let (key, meta) = DriveKey::create("correct horse").unwrap();
        assert!(DriveKey::unlock("correct horse", &meta).is_ok());
        assert!(DriveKey::unlock("wrong horse!", &meta).is_err());
        assert!(DriveKey::create("short").is_err());
        let sealed = key.seal_text("/Private/tax.pdf");
        assert!(!sealed.contains("tax"));
        assert_eq!(key.open_text(&sealed).unwrap(), "/Private/tax.pdf");
    }

    #[test]
    fn upload_salt_is_stable_per_upload() {
        let key = DriveKey::from_bytes(&[1u8; 32]).unwrap();
        assert_eq!(key.part_salt("job:0"), key.part_salt("job:0"));
        assert_ne!(key.part_salt("job:0"), key.part_salt("job:1"));
    }
}
