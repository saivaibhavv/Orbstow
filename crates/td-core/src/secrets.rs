//! At-rest protection for Telegram sessions and drive encryption keys.
//!
//! On Windows the bytes are sealed with DPAPI, so a copied data folder is useless to another
//! Windows user. A short prefix records how a blob was stored.

use std::path::Path;

use crate::error::{TdError, TdResult};
use crate::util::write_atomic_bytes;

#[cfg(windows)]
const SEALED: &[u8] = b"TDDPAPI1";
#[cfg(not(windows))]
const PLAIN: &[u8] = b"TDPLAIN1";

pub fn write_secret(path: &Path, data: &[u8]) -> TdResult<()> {
    write_atomic_bytes(path, &seal(data)?)
}

/// `Ok(None)` means the file does not exist. A file that exists but cannot be opened is an error,
/// so callers never mistake "locked to another user" for "signed out".
pub fn read_secret(path: &Path) -> TdResult<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(raw) => open(&raw).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(windows)]
fn seal(data: &[u8]) -> TdResult<Vec<u8>> {
    let mut out = SEALED.to_vec();
    out.extend(dpapi(data, true)?);
    Ok(out)
}

#[cfg(windows)]
fn open(raw: &[u8]) -> TdResult<Vec<u8>> {
    match raw.strip_prefix(SEALED) {
        Some(sealed) => dpapi(sealed, false),
        None => Err(TdError::Crypto("Unrecognised secret file format".into())),
    }
}

#[cfg(not(windows))]
fn seal(data: &[u8]) -> TdResult<Vec<u8>> {
    let mut out = PLAIN.to_vec();
    out.extend_from_slice(data);
    Ok(out)
}

#[cfg(not(windows))]
fn open(raw: &[u8]) -> TdResult<Vec<u8>> {
    raw.strip_prefix(PLAIN)
        .map(|b| b.to_vec())
        .ok_or_else(|| TdError::Crypto("Unrecognised secret file format".into()))
}

#[cfg(windows)]
fn dpapi(data: &[u8], protect: bool) -> TdResult<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: `input` outlives the call, and `output` is a LocalAlloc buffer that we copy and free.
    unsafe {
        let null = std::ptr::null();
        let ok = if protect {
            CryptProtectData(
                &input,
                null as _,
                null as _,
                null as _,
                null as _,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                null as _,
                null as _,
                null as _,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(TdError::Crypto(format!(
                "Windows data protection failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData as _);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_round_trip_and_never_store_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.dat");
        assert!(read_secret(&file).unwrap().is_none());
        write_secret(&file, b"auth-key-material").unwrap();
        assert_eq!(read_secret(&file).unwrap().unwrap(), b"auth-key-material");
        #[cfg(windows)]
        {
            let raw = std::fs::read(&file).unwrap();
            assert!(!raw.windows(17).any(|w| w == b"auth-key-material"));
        }
        std::fs::write(&file, b"garbage").unwrap();
        assert!(read_secret(&file).is_err());
    }
}
