//! Non-secret account configuration, `accounts.json` in the app's local data folder.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{MailError, MailResult};
use crate::model::AccountConfig;

pub const ACCOUNTS_FILE: &str = "accounts.json";

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountsFile {
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

impl AccountsFile {
    /// Missing file → no accounts. An unreadable file is an error (never silently drop accounts).
    pub fn load(dir: &Path) -> MailResult<Self> {
        match fs::read_to_string(dir.join(ACCOUNTS_FILE)) {
            Ok(text) => serde_json::from_str(&text).map_err(MailError::storage),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(MailError::storage(e)),
        }
    }

    /// Writes atomically (temp file + rename).
    pub fn save(&self, dir: &Path) -> MailResult<()> {
        fs::create_dir_all(dir).map_err(MailError::storage)?;
        let tmp = dir.join(format!("{ACCOUNTS_FILE}.tmp"));
        let json = serde_json::to_vec_pretty(self).map_err(MailError::storage)?;
        fs::write(&tmp, json).map_err(MailError::storage)?;
        fs::rename(tmp, dir.join(ACCOUNTS_FILE)).map_err(MailError::storage)
    }
}

/// Orb colors given to new accounts in turn (the prototype's palette).
pub const ACCOUNT_COLORS: [&str; 6] = [
    "#7aa2ff", "#c39bff", "#6fe0a8", "#ffbf5e", "#5ed4e6", "#ff8fa3",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AccountKind, ImapAccountSettings, Security, ServerSettings};

    #[test]
    fn round_trips_without_secrets() {
        let dir = tempfile::tempdir().unwrap();
        assert!(AccountsFile::load(dir.path()).unwrap().accounts.is_empty());
        let file = AccountsFile {
            accounts: vec![AccountConfig {
                id: "a1".into(),
                label: "Work".into(),
                email: "you@example.com".into(),
                display_name: "You".into(),
                color: ACCOUNT_COLORS[0].into(),
                kind: AccountKind::Imap(ImapAccountSettings {
                    imap: ServerSettings {
                        host: "imap.example.com".into(),
                        port: 993,
                        security: Security::Tls,
                    },
                    smtp: None,
                    username: "you@example.com".into(),
                    save_sent_copy: true,
                    preset_id: None,
                }),
            }],
        };
        file.save(dir.path()).unwrap();
        assert_eq!(AccountsFile::load(dir.path()).unwrap(), file);
        let text = fs::read_to_string(dir.path().join(ACCOUNTS_FILE)).unwrap();
        assert!(!text.to_lowercase().contains("password"));
        fs::write(dir.path().join(ACCOUNTS_FILE), "{ broken").unwrap();
        assert!(AccountsFile::load(dir.path()).is_err());
    }
}
