use std::net::SocketAddr;

use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use tabellarius_application::features::telemetry::record_event::RecordEventRequest;
use tabellarius_application::{AppError, ErrorCode};

use crate::errors::{ApiError, envelope};
use crate::rate_limit::client_ip;
use crate::state::AppState;

/// Largest accepted body. The five fields fit in well under 300 bytes.
pub const MAX_BODY_BYTES: usize = 1024;

/// `POST /api/telemetry/events` (public): one anonymous usage event from the desktop app.
/// `204` on success; invalid → `400 tabInvalidTelemetryEvent`; over 1 KB → `413`; more than
/// the per-IP rate → `429`. The client IP is used for rate limiting only and never stored.
pub async fn post(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !state.telemetry_rate.allow(client_ip(peer, &headers)) {
        return envelope(
            StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::TooManyRequests,
            "tabTooManyRequestsException",
        );
    }
    let Ok(bytes) = to_bytes(body, MAX_BODY_BYTES).await else {
        return envelope(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::PayloadTooLarge,
            "tabPayloadTooLargeException",
        );
    };
    let Ok(request) = serde_json::from_slice::<RecordEventRequest>(&bytes) else {
        return ApiError(AppError::Business(ErrorCode::InvalidTelemetryEvent)).into_response();
    };
    match state.record_telemetry.execute(request).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => ApiError(error).into_response(),
    }
}
