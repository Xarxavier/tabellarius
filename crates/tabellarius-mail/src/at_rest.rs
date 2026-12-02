//! Encryption at rest of the local mail store (`cache.rs`).
//!
//! The store is a SQLCipher database (AES-256). Its key is 32 random bytes generated on first run
//! and kept on disk only wrapped by a [`KeyProtector`]: in the desktop app, Windows DPAPI bound to
//! the signed-in Windows user (`apps/desktop/src-tauri/src/dpapi.rs`). Copying the data folder to
//! another PC or Windows user is useless: the key cannot be unwrapped there, so the store cannot be
//! read. The raw key never touches the disk and is wiped from memory when dropped.
//!
//! When the key cannot be unwrapped (another user or PC, damaged key file), a new key is generated
//! and the store is rebuilt empty; the next sync downloads the mail again.

use std::fs;
use std::io::Write;
use std::path::Path;

use rand::RngCore;
use zeroize::Zeroizing;

use crate::error::{MailError, MailResult};

/// The wrapped store key, next to the store in the app's local data folder.
pub const KEY_FILE: &str = "cache.key";
/// Length of the SQLCipher raw key (AES-256).
pub const KEY_LEN: usize = 32;
/// Key file header (format version); the protector's blob follows it.
const KEY_FILE_MAGIC: &[u8] = b"TABKEY1\n";

/// Wraps and unwraps the store key so that only the owner (the Windows user, with DPAPI) can
/// unwrap it. Injected through `EngineConfig::key_protector`.
pub trait KeyProtector: Send + Sync {
    /// Wraps `secret`; the result is safe to write to disk.
    fn protect(&self, secret: &[u8]) -> MailResult<Vec<u8>>;
    /// Unwraps a blob made by [`KeyProtector::protect`]. Fails for a blob made by another user or
    /// PC, or a damaged one.
    fn unprotect(&self, wrapped: &[u8]) -> MailResult<Zeroizing<Vec<u8>>>;
}

/// Development fallback for platforms without a user-bound key store (non-Windows builds of the
/// desktop app). **It protects nothing**: the key file then opens the store on any machine. Never
/// used by Windows builds.
pub struct UnprotectedDevKeyProtector;

const DEV_PREFIX: &[u8] = b"UNPROTECTED-DEV-KEY:";

impl KeyProtector for UnprotectedDevKeyProtector {
    fn protect(&self, secret: &[u8]) -> MailResult<Vec<u8>> {
        Ok([DEV_PREFIX, secret].concat())
    }

    fn unprotect(&self, wrapped: &[u8]) -> MailResult<Zeroizing<Vec<u8>>> {
        wrapped
            .strip_prefix(DEV_PREFIX)
            .map(|key| Zeroizing::new(key.to_vec()))
            .ok_or_else(|| MailError::storage("not a development key file"))
    }
}

/// The store key in memory (wiped on drop).
pub type StoreKey = Zeroizing<[u8; KEY_LEN]>;

/// How the store key was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    /// Unwrapped from the key file.
    Existing,
    /// No key file yet: a new key was generated.
    Created,
    /// The key file could not be unwrapped (another Windows user or PC, or damaged): a new key
    /// replaced it. Whatever the old key encrypted is unreadable.
    Replaced,
}

/// Unwraps the store key from `dir/cache.key`, or generates and stores a new one.
pub fn load_or_create_key(
    dir: &Path,
    protector: &dyn KeyProtector,
) -> MailResult<(StoreKey, KeyState)> {
    let path = dir.join(KEY_FILE);
    let state = match fs::read(&path) {
        Ok(bytes) => match unwrap_key(&bytes, protector) {
            Some(key) => return Ok((key, KeyState::Existing)),
            None => {
                tracing::info!(
                    "the local mail store key could not be unlocked for this Windows user (copied from another user or PC, or damaged); a new key is created and the local mail store is rebuilt"
                );
                KeyState::Replaced
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => KeyState::Created,
        // An unreadable key file (permissions, I/O) is an error: never replace a key that may
        // still be fine.
        Err(e) => return Err(MailError::storage(e)),
    };
    let mut key: StoreKey = Zeroizing::new([0u8; KEY_LEN]);
    rand::rng().fill_bytes(key.as_mut());
    let wrapped = protector.protect(key.as_ref())?;
    let tmp = dir.join(format!("{KEY_FILE}.tmp"));
    fs::write(&tmp, [KEY_FILE_MAGIC, &wrapped].concat()).map_err(MailError::storage)?;
    fs::rename(&tmp, &path).map_err(MailError::storage)?;
    Ok((key, state))
}

fn unwrap_key(file: &[u8], protector: &dyn KeyProtector) -> Option<StoreKey> {
    let wrapped = file.strip_prefix(KEY_FILE_MAGIC)?;
    let raw = protector.unprotect(wrapped).ok()?;
    let bytes: [u8; KEY_LEN] = raw.as_slice().try_into().ok()?;
    Some(Zeroizing::new(bytes))
}

/// Overwrites a file with zeros, then deletes it. Best effort: on SSDs and copy-on-write or
/// journaling file systems the old blocks may survive; full-disk encryption covers those.
pub fn remove_file_scrubbed(path: &Path) {
    if let Ok(meta) = fs::metadata(path)
        && meta.is_file()
        && let Ok(mut file) = fs::OpenOptions::new().write(true).open(path)
    {
        let zeros = [0u8; 64 * 1024];
        let mut left = meta.len();
        while left > 0 {
            let n = left.min(zeros.len() as u64) as usize;
            if file.write_all(&zeros[..n]).is_err() {
                break;
            }
            left -= n as u64;
        }
        let _ = file.sync_all();
    }
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("could not delete an old local mail file: {e}"),
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A fake protector bound to a "user": blobs from another user fail to unwrap.
    pub struct FakeProtector(pub u8);

    impl KeyProtector for FakeProtector {
        fn protect(&self, secret: &[u8]) -> MailResult<Vec<u8>> {
            let mut out = vec![b'F', self.0];
            out.extend(secret.iter().map(|b| b ^ self.0));
            Ok(out)
        }

        fn unprotect(&self, wrapped: &[u8]) -> MailResult<Zeroizing<Vec<u8>>> {
            match wrapped {
                [b'F', user, rest @ ..] if *user == self.0 => {
                    Ok(Zeroizing::new(rest.iter().map(|b| b ^ self.0).collect()))
                }
                _ => Err(MailError::storage("wrapped by another user")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::FakeProtector;
    use super::*;

    #[test]
    fn the_key_is_created_once_and_never_stored_raw() {
        let dir = tempfile::tempdir().unwrap();
        let (key, state) = load_or_create_key(dir.path(), &FakeProtector(7)).unwrap();
        assert_eq!(state, KeyState::Created);
        let file = fs::read(dir.path().join(KEY_FILE)).unwrap();
        assert!(!file.windows(KEY_LEN).any(|w| w == key.as_ref()));
        let (again, state) = load_or_create_key(dir.path(), &FakeProtector(7)).unwrap();
        assert_eq!((state, again.as_ref()), (KeyState::Existing, key.as_ref()));
    }

    #[test]
    fn another_user_or_a_damaged_file_gets_a_new_key() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = load_or_create_key(dir.path(), &FakeProtector(1)).unwrap();
        let (other, state) = load_or_create_key(dir.path(), &FakeProtector(2)).unwrap();
        assert_eq!(state, KeyState::Replaced);
        assert_ne!(other.as_ref(), key.as_ref());
        fs::write(dir.path().join(KEY_FILE), b"garbage").unwrap();
        let (_, state) = load_or_create_key(dir.path(), &FakeProtector(2)).unwrap();
        assert_eq!(state, KeyState::Replaced);
    }

    #[test]
    fn the_dev_protector_round_trips_and_says_what_it_is() {
        let wrapped = UnprotectedDevKeyProtector.protect(b"k").unwrap();
        assert!(wrapped.starts_with(b"UNPROTECTED"));
        assert_eq!(
            UnprotectedDevKeyProtector
                .unprotect(&wrapped)
                .unwrap()
                .as_slice(),
            b"k"
        );
        assert!(UnprotectedDevKeyProtector.unprotect(b"k").is_err());
    }

    #[test]
    fn scrubbed_files_are_gone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old");
        fs::write(&path, b"secret subject").unwrap();
        remove_file_scrubbed(&path);
        assert!(!path.exists());
        remove_file_scrubbed(&path);
    }
}
