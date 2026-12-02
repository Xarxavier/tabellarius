//! Account settings (no secrets) live in the encrypted store (`Cache::load_accounts` /
//! `Cache::save_accounts`). Earlier versions kept them in a plain `accounts.json` in the app's
//! local data folder; [`import_legacy_file`] moves that file into the store and deletes it.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::at_rest::remove_file_scrubbed;
use crate::cache::Cache;
use crate::error::{MailError, MailResult};
use crate::model::AccountConfig;

/// The plain account file of earlier versions (read once, then deleted).
pub const LEGACY_ACCOUNTS_FILE: &str = "accounts.json";

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyAccountsFile {
    #[serde(default)]
    accounts: Vec<AccountConfig>,
}

/// Imports a plain `accounts.json` from an earlier version into the encrypted store (unless the
/// store already has accounts: an interrupted earlier import), then overwrites and deletes it.
/// An unreadable file is an error and is kept (accounts are never dropped silently).
pub fn import_legacy_file(dir: &Path, cache: &Cache) -> MailResult<()> {
    let path = dir.join(LEGACY_ACCOUNTS_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(MailError::storage(e)),
    };
    let legacy: LegacyAccountsFile = serde_json::from_str(&text).map_err(MailError::storage)?;
    if cache.load_accounts()?.is_empty() && !legacy.accounts.is_empty() {
        cache.save_accounts(&legacy.accounts)?;
        tracing::info!(
            "moved {} account(s) from the plain settings file into the encrypted store",
            legacy.accounts.len()
        );
    }
    remove_file_scrubbed(&path);
    remove_file_scrubbed(&dir.join(format!("{LEGACY_ACCOUNTS_FILE}.tmp")));
    Ok(())
}

/// Orb colors given to new accounts in turn (the prototype's palette).
pub const ACCOUNT_COLORS: [&str; 6] = [
    "#7aa2ff", "#c39bff", "#6fe0a8", "#ffbf5e", "#5ed4e6", "#ff8fa3",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::at_rest::testing::FakeProtector;
    use crate::model::{AccountKind, ImapAccountSettings, Security, ServerSettings};

    fn account(id: &str, email: &str) -> AccountConfig {
        AccountConfig {
            id: id.into(),
            label: "Work".into(),
            email: email.into(),
            display_name: "You".into(),
            color: ACCOUNT_COLORS[0].into(),
            kind: AccountKind::Imap(ImapAccountSettings {
                imap: ServerSettings {
                    host: "imap.example.com".into(),
                    port: 993,
                    security: Security::Tls,
                },
                smtp: None,
                username: email.into(),
                save_sent_copy: true,
                preset_id: None,
            }),
        }
    }

    fn write_legacy(dir: &Path, accounts: Vec<AccountConfig>) {
        let json = serde_json::to_vec_pretty(&LegacyAccountsFile { accounts }).unwrap();
        fs::write(dir.join(LEGACY_ACCOUNTS_FILE), json).unwrap();
    }

    #[test]
    fn a_legacy_file_moves_into_the_encrypted_store_and_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = vec![
            account("a1", "you@example.com"),
            account("a2", "other@example.com"),
        ];
        write_legacy(dir.path(), accounts.clone());
        let (cache, _) = Cache::open(dir.path(), &FakeProtector(1)).unwrap();
        import_legacy_file(dir.path(), &cache).unwrap();
        assert_eq!(cache.load_accounts().unwrap(), accounts);
        assert!(!dir.path().join(LEGACY_ACCOUNTS_FILE).exists());
        drop(cache);
        for entry in fs::read_dir(dir.path()).unwrap() {
            let bytes = fs::read(entry.unwrap().path()).unwrap();
            assert!(!bytes.windows(15).any(|w| w == b"you@example.com"));
        }
        // Reopened: the accounts are there, read from the encrypted store.
        let (cache, _) = Cache::open(dir.path(), &FakeProtector(1)).unwrap();
        import_legacy_file(dir.path(), &cache).unwrap();
        assert_eq!(cache.load_accounts().unwrap(), accounts);
    }

    #[test]
    fn the_store_wins_over_a_leftover_legacy_file() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, _) = Cache::open(dir.path(), &FakeProtector(1)).unwrap();
        let current = vec![account("a1", "you@example.com")];
        cache.save_accounts(&current).unwrap();
        write_legacy(dir.path(), vec![account("old", "old@example.com")]);
        import_legacy_file(dir.path(), &cache).unwrap();
        assert_eq!(cache.load_accounts().unwrap(), current);
        assert!(!dir.path().join(LEGACY_ACCOUNTS_FILE).exists());
    }

    #[test]
    fn an_unreadable_legacy_file_is_an_error_and_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, _) = Cache::open(dir.path(), &FakeProtector(1)).unwrap();
        import_legacy_file(dir.path(), &cache).unwrap();
        fs::write(dir.path().join(LEGACY_ACCOUNTS_FILE), "{ broken").unwrap();
        assert!(import_legacy_file(dir.path(), &cache).is_err());
        assert!(dir.path().join(LEGACY_ACCOUNTS_FILE).exists());
    }

    #[test]
    fn stored_settings_hold_no_secrets() {
        let cache = Cache::in_memory().unwrap();
        cache
            .save_accounts(&[account("a1", "you@example.com")])
            .unwrap();
        let json = serde_json::to_string(&cache.load_accounts().unwrap()).unwrap();
        assert!(!json.to_lowercase().contains("password"));
    }
}
