//! Maps use case errors to HTTP responses with the stable error envelope:
//! `{ "code": <http status>, "message": "tab<Code>", "msn": "tab<Kind>" }`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tabellarius_application::{AppError, ErrorCode};

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ErrorEnvelope {
    pub code: u16,
    pub message: &'static str,
    pub msn: &'static str,
}

pub fn envelope(status: StatusCode, code: ErrorCode, kind: &'static str) -> Response {
    let body = ErrorEnvelope {
        code: status.as_u16(),
        message: code.as_str(),
        msn: kind,
    };
    (status, Json(body)).into_response()
}

pub struct ApiError(pub AppError);

impl From<AppError> for ApiError {
    fn from(error: AppError) -> Self {
        Self(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let code = self.0.code();
        let (status, kind) = match &self.0 {
            AppError::Business(_) => (StatusCode::BAD_REQUEST, "tabBusinessException"),
            AppError::Unauthorized(_) => (StatusCode::UNAUTHORIZED, "tabUnauthorizedException"),
            AppError::Forbidden(_) => (StatusCode::FORBIDDEN, "tabForbiddenException"),
            AppError::NotFound(_) => (StatusCode::NOT_FOUND, "tabNotFoundException"),
            AppError::Conflict(_) => (StatusCode::CONFLICT, "tabConflictException"),
            AppError::Unavailable(_) => {
                (StatusCode::SERVICE_UNAVAILABLE, "tabUnavailableException")
            }
            AppError::Infrastructure(detail) => {
                tracing::error!(%detail, "unexpected infrastructure failure");
                (StatusCode::INTERNAL_SERVER_ERROR, "tabGeneralError")
            }
        };
        envelope(status, code, kind)
    }
}
