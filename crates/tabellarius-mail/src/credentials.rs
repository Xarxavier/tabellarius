//! Secret storage port. Passwords and refresh tokens live ONLY here: on Windows in the Credential
//! Manager (protected with DPAPI by the user's logon), never in files or logs.

use std::collections::HashMap;
use std::sync::Mutex;

use zeroize::Zeroizing;

use crate::error::{MailError, MailResult, codes};

/// Service name of every credential Tabellarius stores.
pub const SERVICE: &str = "org.tabellarius.desktop";

/// Stores small secrets by key.
pub trait SecretStore: Send + Sync {
    fn set(&self, key: &str, secret: &str) -> MailResult<()>;
    /// The secret, zeroed in memory when dropped.
    fn get(&self, key: &str) -> MailResult<Option<Zeroizing<String>>>;
    /// Removing a missing secret is not an error.
    fn delete(&self, key: &str) -> MailResult<()>;
}

/// Key of an IMAP/SMTP account's password.
pub fn password_key(account_id: &str) -> String {
    format!("account/{account_id}/password")
}

/// Key of a Microsoft account's OAuth refresh token.
pub fn refresh_token_key(account_id: &str) -> String {
    format!("account/{account_id}/refresh-token")
}

#[cfg_attr(not(windows), allow(dead_code))] // only the Windows credential store uses it
pub(crate) fn credentials_error(detail: impl std::fmt::Display) -> MailError {
    tracing::warn!("credential store error: {detail}");
    MailError::new(
        codes::CREDENTIALS,
        "The Windows Credential Manager could not be used.",
    )
}

/// In-process test double. Never used by the shipped app.
#[derive(Default)]
pub struct MemorySecretStore {
    items: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<_> = self.items.lock().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    }
}

impl SecretStore for MemorySecretStore {
    fn set(&self, key: &str, secret: &str) -> MailResult<()> {
        self.items
            .lock()
            .unwrap()
            .insert(key.to_string(), secret.to_string());
        Ok(())
    }

    fn get(&self, key: &str) -> MailResult<Option<Zeroizing<String>>> {
        Ok(self
            .items
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .map(Zeroizing::new))
    }

    fn delete(&self, key: &str) -> MailResult<()> {
        self.items.lock().unwrap().remove(key);
        Ok(())
    }
}

/// Splits secrets into Credential Manager-sized chunks (blobs are capped at 2,560 bytes; Microsoft
/// refresh tokens can be longer). Chunk 0 is stored under `key` prefixed with the chunk count.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows credential store uses it
pub(crate) const CHUNK_BYTES: usize = 2000;

#[cfg_attr(not(windows), allow(dead_code))] // only the Windows credential store uses it
pub(crate) fn encode_chunks(secret: &str) -> Vec<Vec<u8>> {
    let bytes = secret.as_bytes();
    let pieces: Vec<&[u8]> = if bytes.is_empty() {
        vec![&[][..]]
    } else {
        bytes.chunks(CHUNK_BYTES).collect()
    };
    let count = u8::try_from(pieces.len()).unwrap_or(u8::MAX);
    pieces
        .iter()
        .enumerate()
        .map(|(i, piece)| {
            if i == 0 {
                let mut first = vec![count];
                first.extend_from_slice(piece);
                first
            } else {
                piece.to_vec()
            }
        })
        .collect()
}

#[cfg_attr(not(windows), allow(dead_code))] // only the Windows credential store uses it
pub(crate) fn chunk_key(key: &str, index: usize) -> String {
    if index == 0 {
        key.to_string()
    } else {
        format!("{key}#{index}")
    }
}

#[cfg(windows)]
mod windows_store {
    use std::sync::Arc;

    use keyring_core::{CredentialStore, Entry, Error};

    use super::*;

    /// Windows Credential Manager (generic credentials, target `<key>.org.tabellarius.desktop`).
    pub struct CredentialManagerStore {
        store: Arc<CredentialStore>,
    }

    impl CredentialManagerStore {
        pub fn new() -> MailResult<Self> {
            let store: Arc<CredentialStore> =
                windows_native_keyring_store::Store::new().map_err(credentials_error)?;
            Ok(Self { store })
        }

        fn entry(&self, key: &str) -> MailResult<Entry> {
            Entry::new_in_store(&self.store, SERVICE, key).map_err(credentials_error)
        }

        fn read(&self, key: &str) -> MailResult<Option<Vec<u8>>> {
            match self.entry(key)?.get_secret() {
                Ok(bytes) => Ok(Some(bytes)),
                Err(Error::NoEntry) => Ok(None),
                Err(e) => Err(credentials_error(e)),
            }
        }

        fn remove(&self, key: &str) -> MailResult<()> {
            match self.entry(key)?.delete_credential() {
                Ok(()) | Err(Error::NoEntry) => Ok(()),
                Err(e) => Err(credentials_error(e)),
            }
        }
    }

    impl SecretStore for CredentialManagerStore {
        fn set(&self, key: &str, secret: &str) -> MailResult<()> {
            self.delete(key)?;
            for (i, chunk) in encode_chunks(secret).iter().enumerate() {
                self.entry(&chunk_key(key, i))?
                    .set_secret(chunk)
                    .map_err(credentials_error)?;
            }
            Ok(())
        }

        fn get(&self, key: &str) -> MailResult<Option<Zeroizing<String>>> {
            let Some(first) = self.read(key)? else {
                return Ok(None);
            };
            let Some((&count, rest)) = first.split_first() else {
                return Ok(None);
            };
            let mut bytes = Zeroizing::new(rest.to_vec());
            for i in 1..usize::from(count) {
                match self.read(&chunk_key(key, i))? {
                    Some(more) => bytes.extend_from_slice(&more),
                    None => return Ok(None),
                }
            }
            String::from_utf8(std::mem::take(&mut *bytes))
                .map(|s| Some(Zeroizing::new(s)))
                .map_err(credentials_error)
        }

        fn delete(&self, key: &str) -> MailResult<()> {
            let count = self
                .read(key)?
                .and_then(|first| first.first().copied())
                .unwrap_or(1);
            for i in (0..usize::from(count.max(1))).rev() {
                self.remove(&chunk_key(key, i))?;
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
pub use windows_store::CredentialManagerStore;

/// The platform credential store of the running OS.
pub fn platform_store() -> MailResult<std::sync::Arc<dyn SecretStore>> {
    #[cfg(windows)]
    {
        Ok(std::sync::Arc::new(CredentialManagerStore::new()?))
    }
    #[cfg(not(windows))]
    {
        Err(MailError::new(
            codes::CREDENTIALS,
            "Secure credential storage is only implemented for Windows.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trips_and_deletes() {
        let store = MemorySecretStore::default();
        store.set(&password_key("a"), "pw").unwrap();
        assert_eq!(
            store
                .get(&password_key("a"))
                .unwrap()
                .as_ref()
                .map(|s| s.as_str()),
            Some("pw")
        );
        store.delete(&password_key("a")).unwrap();
        store.delete(&password_key("a")).unwrap();
        assert_eq!(store.get(&password_key("a")).unwrap(), None);
    }

    #[test]
    fn long_secrets_are_chunked_with_a_count_prefix() {
        let secret = "x".repeat(CHUNK_BYTES * 2 + 5);
        let chunks = encode_chunks(&secret);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0][0], 3);
        assert!(chunks.iter().all(|c| c.len() <= 2560));
        let joined: Vec<u8> = chunks
            .iter()
            .enumerate()
            .flat_map(|(i, c)| if i == 0 { c[1..].to_vec() } else { c.clone() })
            .collect();
        assert_eq!(joined, secret.as_bytes());
        assert_eq!(chunk_key("k", 0), "k");
        assert_eq!(chunk_key("k", 2), "k#2");
    }

    /// Real Credential Manager round trip; opt-in because it writes to the user's vault.
    #[cfg(windows)]
    #[test]
    fn credential_manager_round_trip_when_enabled() {
        if std::env::var("TABELLARIUS_TEST_CREDENTIAL_MANAGER").is_err() {
            return;
        }
        let store = CredentialManagerStore::new().unwrap();
        let key = format!("test/{}", uuid::Uuid::new_v4());
        let long = "t".repeat(4500);
        store.set(&key, &long).unwrap();
        assert_eq!(
            store.get(&key).unwrap().as_ref().map(|s| s.as_str()),
            Some(long.as_str())
        );
        store.set(&key, "short").unwrap();
        assert_eq!(
            store.get(&key).unwrap().as_ref().map(|s| s.as_str()),
            Some("short")
        );
        store.delete(&key).unwrap();
        assert_eq!(store.get(&key).unwrap(), None);
    }
}
