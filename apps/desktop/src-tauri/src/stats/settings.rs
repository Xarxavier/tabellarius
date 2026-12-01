use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const SETTINGS_FILE: &str = "settings.json";

/// Whether usage statistics are sent before the user has chosen.
///
/// Current policy (B): on by default, one switch in Settings turns it off. To switch to opt-in
/// (A), set this to `false` and mount the first-run prompt (`tab-stats-prompt`, shown while
/// `asked` is false); nothing else changes.
pub const DEFAULT_USAGE_STATS: bool = true;

/// Desktop settings stored on disk. Missing or unreadable settings fall back to defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The user's choice; `None` until they make one.
    pub usage_stats: Option<bool>,
}

impl Settings {
    /// The effective setting: the user's choice, or the default.
    pub fn usage_stats_enabled(&self) -> bool {
        self.usage_stats.unwrap_or(DEFAULT_USAGE_STATS)
    }

    pub fn load(dir: &Path) -> Self {
        fs::read_to_string(dir.join(SETTINGS_FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes atomically (temp file + rename).
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{SETTINGS_FILE}.tmp"));
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).expect("settings serialize"),
        )?;
        fs::rename(tmp, dir.join(SETTINGS_FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_on_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()).usage_stats, None);
        assert_eq!(
            Settings::load(dir.path()).usage_stats_enabled(),
            DEFAULT_USAGE_STATS
        );
        Settings {
            usage_stats: Some(false),
        }
        .save(dir.path())
        .unwrap();
        assert!(!Settings::load(dir.path()).usage_stats_enabled());
        fs::write(dir.path().join(SETTINGS_FILE), "{ broken").unwrap();
        assert_eq!(Settings::load(dir.path()).usage_stats, None);
        let text = fs::read_to_string(dir.path().join(SETTINGS_FILE)).unwrap();
        assert!(
            !text.contains("install"),
            "the install id never lives in settings"
        );
    }
}
