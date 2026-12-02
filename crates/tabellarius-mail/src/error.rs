use serde::Serialize;

/// An error the UI can show. `code` is stable (`tabMail*`, never renamed); `message` is plain
/// English for people and never contains secrets or raw server responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{code}: {message}")]
pub struct MailError {
    pub code: &'static str,
    pub message: String,
}

pub type MailResult<T> = Result<T, MailError>;

impl MailError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(codes::INVALID_INPUT, message)
    }

    pub fn not_found(what: &str) -> Self {
        Self::new(codes::NOT_FOUND, format!("{what} was not found."))
    }

    pub fn storage(detail: impl std::fmt::Display) -> Self {
        tracing::warn!("mail cache error: {detail}");
        Self::new(
            codes::STORAGE,
            "The local mail cache could not be read or written.",
        )
    }

    pub fn connect(detail: impl std::fmt::Display) -> Self {
        tracing::info!("mail server connection failed: {detail}");
        Self::new(
            codes::CONNECT_FAILED,
            "Could not reach the mail server. Check the server name, port and your connection.",
        )
    }

    pub fn protocol(detail: impl std::fmt::Display) -> Self {
        tracing::info!("mail server error: {detail}");
        Self::new(
            codes::SERVER_ERROR,
            "The mail server answered with an error.",
        )
    }
}

/// Stable error codes shared with the desktop UI.
pub mod codes {
    pub const INVALID_INPUT: &str = "tabMailInvalidInput";
    pub const NOT_FOUND: &str = "tabMailNotFound";
    pub const STORAGE: &str = "tabMailStorage";
    pub const CREDENTIALS: &str = "tabMailCredentials";
    pub const CONNECT_FAILED: &str = "tabMailConnectFailed";
    pub const AUTH_FAILED: &str = "tabMailAuthFailed";
    pub const SERVER_ERROR: &str = "tabMailServerError";
    pub const SIGN_IN_REQUIRED: &str = "tabMailSignInRequired";
    pub const SIGN_IN_UNAVAILABLE: &str = "tabMailSignInUnavailable";
    pub const SIGN_IN_CANCELLED: &str = "tabMailSignInCancelled";
    pub const SIGN_IN_FAILED: &str = "tabMailSignInFailed";
    pub const PERMISSION_MISSING: &str = "tabMailPermissionMissing";
    pub const READ_ONLY: &str = "tabMailReadOnly";
    pub const SEND_FAILED: &str = "tabMailSendFailed";
    pub const ATTACHMENT_BLOCKED: &str = "tabMailAttachmentBlocked";
    pub const DUPLICATE_ACCOUNT: &str = "tabMailDuplicateAccount";
    pub const TOO_LARGE: &str = "tabMailTooLarge";
}
