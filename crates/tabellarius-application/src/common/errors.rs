use std::fmt;

/// Stable business error codes. The `tab*` strings are a public contract mirrored by the
/// frontend: never rename one, add a new code instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    BadRequest,
    Unauthorized,
    CsrfTokenInvalid,
    NotFound,
    UserNotFound,
    SignInUnavailable,
    SignInStateMismatch,
    SignInExpired,
    SignInDenied,
    SignInFailed,
    DatabaseUnavailable,
    GeneralError,
    InvalidTelemetryEvent,
    TelemetrySessionConflict,
    TooManyRequests,
    PayloadTooLarge,
    AdminOnly,
    SignInBusy,
}

impl ErrorCode {
    pub const ALL: [ErrorCode; 18] = [
        Self::BadRequest,
        Self::Unauthorized,
        Self::CsrfTokenInvalid,
        Self::NotFound,
        Self::UserNotFound,
        Self::SignInUnavailable,
        Self::SignInStateMismatch,
        Self::SignInExpired,
        Self::SignInDenied,
        Self::SignInFailed,
        Self::DatabaseUnavailable,
        Self::GeneralError,
        Self::InvalidTelemetryEvent,
        Self::TelemetrySessionConflict,
        Self::TooManyRequests,
        Self::PayloadTooLarge,
        Self::AdminOnly,
        Self::SignInBusy,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BadRequest => "tabBadRequest",
            Self::Unauthorized => "tabUnauthorized",
            Self::CsrfTokenInvalid => "tabCsrfTokenInvalid",
            Self::NotFound => "tabNotFound",
            Self::UserNotFound => "tabUserNotFound",
            Self::SignInUnavailable => "tabSignInUnavailable",
            Self::SignInStateMismatch => "tabSignInStateMismatch",
            Self::SignInExpired => "tabSignInExpired",
            Self::SignInDenied => "tabSignInDenied",
            Self::SignInFailed => "tabSignInFailed",
            Self::DatabaseUnavailable => "tabDatabaseUnavailable",
            Self::GeneralError => "tabGeneralError",
            Self::InvalidTelemetryEvent => "tabInvalidTelemetryEvent",
            Self::TelemetrySessionConflict => "tabTelemetrySessionConflict",
            Self::TooManyRequests => "tabTooManyRequests",
            Self::PayloadTooLarge => "tabPayloadTooLarge",
            Self::AdminOnly => "tabAdminOnly",
            Self::SignInBusy => "tabSignInBusy",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned by every use case. The host maps each variant to an HTTP status and the
/// `{ code, message, msn }` envelope.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// The request is invalid for business reasons (400).
    #[error("business rule violated: {0}")]
    Business(ErrorCode),
    /// No authenticated user (401).
    #[error("unauthorized: {0}")]
    Unauthorized(ErrorCode),
    /// Authenticated but not allowed (403).
    #[error("forbidden: {0}")]
    Forbidden(ErrorCode),
    /// The resource does not exist for this user (404).
    #[error("not found: {0}")]
    NotFound(ErrorCode),
    /// The request conflicts with stored state (409).
    #[error("conflict: {0}")]
    Conflict(ErrorCode),
    /// A dependency is not configured or not reachable (503).
    #[error("unavailable: {0}")]
    Unavailable(ErrorCode),
    /// Unexpected adapter failure (500). The detail is logged, never sent to the client.
    #[error("infrastructure failure: {0}")]
    Infrastructure(String),
}

impl AppError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Business(code)
            | Self::Unauthorized(code)
            | Self::Forbidden(code)
            | Self::NotFound(code)
            | Self::Conflict(code)
            | Self::Unavailable(code) => *code,
            Self::Infrastructure(_) => ErrorCode::GeneralError,
        }
    }

    pub fn infrastructure(error: impl fmt::Display) -> Self {
        Self::Infrastructure(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn codes_are_unique_and_use_the_tab_prefix() {
        let mut seen = HashSet::new();
        for code in ErrorCode::ALL {
            assert!(code.as_str().starts_with("tab"), "{code}");
            assert!(seen.insert(code.as_str()), "duplicate {code}");
        }
    }

    #[test]
    fn infrastructure_errors_hide_details_behind_the_general_code() {
        let error = AppError::infrastructure("connection refused");
        assert_eq!(error.code(), ErrorCode::GeneralError);
    }
}
