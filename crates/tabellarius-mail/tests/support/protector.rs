//! A fake key protector for engine tests (the desktop app uses Windows DPAPI) and a reader of the
//! account settings as stored in the encrypted local store.

#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use tabellarius_mail::cache::Cache;
use tabellarius_mail::{KeyProtector, MailError, MailResult};
use zeroize::Zeroizing;

const PREFIX: &[u8] = b"test-wrap:";

pub struct FakeProtector;

impl KeyProtector for FakeProtector {
    fn protect(&self, secret: &[u8]) -> MailResult<Vec<u8>> {
        Ok([PREFIX, secret].concat())
    }

    fn unprotect(&self, wrapped: &[u8]) -> MailResult<Zeroizing<Vec<u8>>> {
        wrapped
            .strip_prefix(PREFIX)
            .map(|key| Zeroizing::new(key.to_vec()))
            .ok_or_else(|| MailError::storage("not a test key"))
    }
}

pub fn protector() -> Arc<dyn KeyProtector> {
    Arc::new(FakeProtector)
}

/// The stored account settings as JSON, read from the encrypted store with the test key.
pub fn stored_accounts(dir: &Path) -> String {
    let (cache, _) = Cache::open(dir, &FakeProtector).unwrap();
    serde_json::to_string(&cache.load_accounts().unwrap()).unwrap()
}
