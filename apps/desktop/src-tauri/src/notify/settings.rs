//! Notification settings, kept in `notifications.json` in the app's local data folder: the global
//! "Do not disturb" switch and the accounts whose new mail is not announced. New accounts notify
//! by default, so the file lists the accounts turned off.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const SETTINGS_FILE: &str = "notifications.json";
/// Most accounts remembered as muted (a guard against a runaway file).
pub const MAX_MUTED: usize = 256;
/// Longest account id accepted from the UI.
pub const MAX_ACCOUNT_ID: usize = 128;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotifySettings {
    /// No notification at all for new mail.
    pub do_not_disturb: bool,
    /// Accounts whose new mail is not announced.
    pub muted_accounts: Vec<String>,
}

/// An account id as the engine makes them (printable ASCII, bounded).
pub fn valid_account_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ACCOUNT_ID && id.chars().all(|c| c.is_ascii_graphic())
}

impl NotifySettings {
    fn path(dir: &Path) -> PathBuf {
        dir.join(SETTINGS_FILE)
    }

    /// The saved settings; defaults when the file is missing or unreadable.
    pub fn load(dir: &Path) -> Self {
        let mut settings: Self = std::fs::read(Self::path(dir))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        settings.muted_accounts.retain(|id| valid_account_id(id));
        settings.muted_accounts.sort();
        settings.muted_accounts.dedup();
        settings.muted_accounts.truncate(MAX_MUTED);
        settings
    }

    /// Writes the settings (temporary file, then rename).
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = dir.join(format!("{SETTINGS_FILE}.tmp"));
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, Self::path(dir))
    }

    pub fn account_enabled(&self, account: &str) -> bool {
        !self.muted_accounts.iter().any(|id| id == account)
    }

    /// Turns one account's notifications on or off; false when the id is not acceptable.
    pub fn set_account(&mut self, account: &str, enabled: bool) -> bool {
        if !valid_account_id(account) {
            return false;
        }
        self.muted_accounts.retain(|id| id != account);
        if !enabled {
            if self.muted_accounts.len() >= MAX_MUTED {
                return false;
            }
            self.muted_accounts.push(account.to_owned());
            self.muted_accounts.sort();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_notify_every_account() {
        let dir = tempfile::tempdir().unwrap();
        let settings = NotifySettings::load(dir.path());
        assert_eq!(settings, NotifySettings::default());
        assert!(!settings.do_not_disturb);
        assert!(settings.account_enabled("a1"));
    }

    #[test]
    fn round_trips_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = NotifySettings {
            do_not_disturb: true,
            ..Default::default()
        };
        assert!(settings.set_account("a2", false));
        assert!(settings.set_account("a1", false));
        assert!(settings.set_account("a2", true));
        settings.save(dir.path()).unwrap();
        let loaded = NotifySettings::load(dir.path());
        assert_eq!(loaded, settings);
        assert!(loaded.do_not_disturb);
        assert!(!loaded.account_enabled("a1"));
        assert!(loaded.account_enabled("a2"));
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join(SETTINGS_FILE)).unwrap())
                .unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "doNotDisturb": true, "mutedAccounts": ["a1"] })
        );
    }

    #[test]
    fn a_broken_or_hostile_file_falls_back_safely() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SETTINGS_FILE), b"{not json").unwrap();
        assert_eq!(NotifySettings::load(dir.path()), NotifySettings::default());
        std::fs::write(
            dir.path().join(SETTINGS_FILE),
            serde_json::to_vec(&serde_json::json!({
                "mutedAccounts": ["ok", "", "bad id", "x".repeat(200), "ok"]
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(NotifySettings::load(dir.path()).muted_accounts, ["ok"]);
    }

    #[test]
    fn refuses_unacceptable_account_ids() {
        let mut settings = NotifySettings::default();
        for bad in ["", "with space", "tab\t", &"x".repeat(MAX_ACCOUNT_ID + 1)] {
            assert!(!settings.set_account(bad, false), "{bad:?}");
        }
        assert!(settings.muted_accounts.is_empty());
    }
}
