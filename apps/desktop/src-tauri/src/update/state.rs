//! What the updater remembers between runs (`update.json` in the app's local data folder):
//! the last version announced with a Windows notification, the version whose banner the user
//! dismissed and how many checks in a row failed. Nothing else, and nothing that is ever sent.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const STATE_FILE: &str = "update.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    /// The last version a Windows notification announced (one notification per version).
    pub notified: Option<String>,
    /// The version whose banner the user put off with "Later".
    pub dismissed: Option<String>,
    /// Consecutive failed checks (reset by a successful one).
    pub failed_checks: u32,
}

impl UpdateState {
    /// Missing or unreadable state reads as empty (worst case: one more notification).
    pub fn load(dir: &Path) -> Self {
        fs::read_to_string(dir.join(STATE_FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes atomically (temp file + rename).
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{STATE_FILE}.tmp"));
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).expect("state serializes"),
        )?;
        fs::rename(tmp, dir.join(STATE_FILE))
    }

    /// Whether `version` still needs its one notification.
    pub fn should_notify(&self, version: &str) -> bool {
        self.notified.as_deref() != Some(version)
    }

    pub fn is_dismissed(&self, version: &str) -> bool {
        self.dismissed.as_deref() == Some(version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_notification_per_version() {
        let mut state = UpdateState::default();
        assert!(state.should_notify("0.3.0"));
        state.notified = Some("0.3.0".into());
        assert!(!state.should_notify("0.3.0"));
        assert!(
            state.should_notify("0.3.1"),
            "a newer version is announced again"
        );
    }

    #[test]
    fn dismissal_is_per_version() {
        let state = UpdateState {
            dismissed: Some("0.3.0".into()),
            ..Default::default()
        };
        assert!(state.is_dismissed("0.3.0"));
        assert!(!state.is_dismissed("0.3.1"));
    }

    #[test]
    fn round_trips_and_tolerates_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(UpdateState::load(dir.path()), UpdateState::default());
        let state = UpdateState {
            notified: Some("0.3.0".into()),
            dismissed: None,
            failed_checks: 2,
        };
        state.save(dir.path()).unwrap();
        assert_eq!(UpdateState::load(dir.path()), state);
        fs::write(dir.path().join(STATE_FILE), "{ broken").unwrap();
        assert_eq!(UpdateState::load(dir.path()), UpdateState::default());
    }
}
