use serde::Serialize;

/// Stable codes (logged, and mapped to translated text by the UI).
pub mod codes {
    pub const NETWORK: &str = "tabUpdateNetwork";
    pub const HTTP_STATUS: &str = "tabUpdateHttpStatus";
    pub const TOO_LARGE: &str = "tabUpdateTooLarge";
    pub const MALFORMED: &str = "tabUpdateMalformed";
    pub const SIZE_MISMATCH: &str = "tabUpdateSizeMismatch";
    pub const HASH_MISMATCH: &str = "tabUpdateHashMismatch";
    pub const BAD_PACKAGE: &str = "tabUpdateBadPackage";
    pub const NOT_AVAILABLE: &str = "tabUpdateNotAvailable";
    pub const NOT_INSTALLED: &str = "tabUpdateNotInstalled";
    pub const BUSY: &str = "tabUpdateBusy";
    pub const INSTALL_FAILED: &str = "tabUpdateInstallFailed";
    /// The new version did not start (or never confirmed it did); the previous one was put back.
    pub const RESTART_FAILED: &str = "tabUpdateRestartFailed";
    /// An interrupted update could not be undone; the journal is kept for the next start.
    pub const ROLLBACK_FAILED: &str = "tabUpdateRollbackFailed";
    pub const NO_SPACE: &str = "tabUpdateNoSpace";
}

/// How update commands reject: `{ code, message }`, like the mail commands. Messages never carry
/// paths, URLs or server answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateError {
    pub code: &'static str,
    pub message: String,
}

impl UpdateError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for UpdateError {}
