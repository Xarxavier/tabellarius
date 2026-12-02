//! The key protector of the local mail store (`tabellarius_mail::at_rest`): Windows DPAPI
//! (`CryptProtectData`, current-user scope) with a fixed application entropy. The wrapped key
//! can be unwrapped only by the same Windows user on the same PC (or a domain user's roaming
//! master key); copied to another PC or user, the store cannot be opened and is rebuilt.
//!
//! On other platforms (development builds only) the key is stored unprotected, and a warning
//! is logged.

use std::sync::Arc;

use tabellarius_mail::KeyProtector;

/// Extra entropy mixed into DPAPI: another application of the same user cannot unwrap the key
/// with a plain `CryptUnprotectData` call without knowing it. Never change it: existing keys
/// would no longer unwrap (the store would be rebuilt).
#[cfg_attr(not(windows), allow(dead_code))]
const ENTROPY: &[u8] = b"Tabellarius local mail store key v1";

/// The platform's key protector.
pub fn platform_protector() -> Arc<dyn KeyProtector> {
    #[cfg(windows)]
    {
        Arc::new(DpapiProtector)
    }
    #[cfg(not(windows))]
    {
        tracing::warn!(
            "no user-bound key store on this platform: the local mail store key is kept unprotected (development builds only)"
        );
        Arc::new(tabellarius_mail::UnprotectedDevKeyProtector)
    }
}

/// Windows DPAPI, current-user scope, no UI.
#[cfg(windows)]
pub struct DpapiProtector;

#[cfg(windows)]
impl KeyProtector for DpapiProtector {
    fn protect(&self, secret: &[u8]) -> tabellarius_mail::MailResult<Vec<u8>> {
        native::protect(secret, ENTROPY).map_err(tabellarius_mail::MailError::storage)
    }

    fn unprotect(
        &self,
        wrapped: &[u8],
    ) -> tabellarius_mail::MailResult<zeroize::Zeroizing<Vec<u8>>> {
        native::unprotect(wrapped, ENTROPY).map_err(tabellarius_mail::MailError::storage)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod native {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;
    use zeroize::{Zeroize, Zeroizing};

    fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            // DPAPI only reads the input blobs.
            pbData: bytes.as_ptr().cast_mut(),
        }
    }

    /// Copies a blob DPAPI allocated, wipes it (it may hold the key) and frees it.
    ///
    /// SAFETY: `out` must be a blob filled by a successful DPAPI call (LocalAlloc'd memory).
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
        if out.pbData.is_null() {
            return Zeroizing::new(Vec::new());
        }
        // SAFETY: DPAPI returned `cbData` initialized bytes at `pbData`, owned by us until freed.
        let data = unsafe { std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize) };
        let copy = Zeroizing::new(data.to_vec());
        data.zeroize();
        // SAFETY: the buffer was allocated by DPAPI with LocalAlloc and is freed exactly once.
        unsafe { LocalFree(Some(HLOCAL(out.pbData.cast()))) };
        copy
    }

    pub fn protect(secret: &[u8], entropy: &[u8]) -> windows::core::Result<Vec<u8>> {
        let input = blob(secret);
        let entropy = blob(entropy);
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: the input blobs point to live slices for the duration of the call; `out` is
        // written by DPAPI and handed to `take` only on success.
        unsafe {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                Some(&entropy),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )?;
            Ok(take(out).to_vec())
        }
    }

    pub fn unprotect(wrapped: &[u8], entropy: &[u8]) -> windows::core::Result<Zeroizing<Vec<u8>>> {
        let input = blob(wrapped);
        let entropy = blob(entropy);
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: as in `protect`.
        unsafe {
            CryptUnprotectData(
                &input,
                None,
                Some(&entropy),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )?;
            Ok(take(out))
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trips_and_hides_the_key() {
        let key = [0x42u8; 32];
        let wrapped = DpapiProtector.protect(&key).unwrap();
        assert!(!wrapped.windows(key.len()).any(|w| w == key));
        assert_eq!(DpapiProtector.unprotect(&wrapped).unwrap().as_slice(), key);
    }

    #[test]
    fn a_damaged_blob_or_other_entropy_does_not_unwrap() {
        let wrapped = DpapiProtector.protect(&[7u8; 32]).unwrap();
        let mut damaged = wrapped.clone();
        let last = damaged.len() - 1;
        damaged[last] ^= 0xff;
        assert!(DpapiProtector.unprotect(&damaged).is_err());
        assert!(native::unprotect(&wrapped, b"another application").is_err());
        assert!(DpapiProtector.unprotect(b"not a dpapi blob").is_err());
    }

    #[test]
    fn the_engine_store_opens_with_dpapi() {
        let dir = tempfile::tempdir().unwrap();
        let protector = platform_protector();
        let (_, start) =
            tabellarius_mail::cache::Cache::open(dir.path(), protector.as_ref()).unwrap();
        assert_eq!(start, tabellarius_mail::cache::CacheStart::Created);
        let (_, start) =
            tabellarius_mail::cache::Cache::open(dir.path(), protector.as_ref()).unwrap();
        assert_eq!(start, tabellarius_mail::cache::CacheStart::Opened);
    }
}
