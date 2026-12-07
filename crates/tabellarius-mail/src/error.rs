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

    /// An HTTP transport failure. Logged without its URL: upload sessions carry a capability
    /// token in the URL, and delta links carry sync state.
    pub fn http_connect(error: reqwest::Error) -> Self {
        Self::connect(http_detail(error))
    }

    /// An HTTP answer that could not be read or decoded; logged without its URL.
    pub fn http_protocol(error: reqwest::Error) -> Self {
        Self::protocol(http_detail(error))
    }
}

/// What is logged about a `reqwest` error: its text without the request URL.
pub fn http_detail(error: reqwest::Error) -> reqwest::Error {
    error.without_url()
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
    /// The item changed elsewhere since it was read (HTTP 412 on a conditional write).
    pub const CONFLICT: &str = "tabMailConflict";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn http_failures_are_logged_and_returned_without_the_url() {
        // Nothing listens on the discard port: the request fails before any answer.
        let url = "http://127.0.0.1:9/upload?tempauth=capability-secret";
        let send = || reqwest::Client::new().put(url).send();
        let error = send().await.unwrap_err();
        assert!(
            error.to_string().contains("capability-secret"),
            "reqwest's own text carries the URL"
        );
        // What `http_connect`/`http_protocol` log is `http_detail` of the error.
        let logged = http_detail(error).to_string();
        assert!(logged.contains("error sending request"), "{logged}");
        let mail = MailError::http_connect(send().await.unwrap_err());
        assert_eq!(mail.code, codes::CONNECT_FAILED);
        let protocol = MailError::http_protocol(send().await.unwrap_err());
        for text in [
            &logged,
            &mail.message,
            &mail.to_string(),
            &protocol.to_string(),
        ] {
            assert!(!text.contains("capability-secret"), "{text}");
            assert!(!text.contains("tempauth"), "{text}");
            assert!(!text.contains("127.0.0.1"), "{text}");
        }
    }
}
