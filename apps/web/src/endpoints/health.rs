use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use tabellarius_application::ErrorCode;

use crate::errors::envelope;
use crate::state::AppState;

/// `GET /health/live`: the process is up. Never touches the database.
pub async fn live() -> &'static str {
    "ok"
}

/// `GET /health`: the database is reachable, `503` otherwise.
pub async fn ready(State(state): State<AppState>) -> Response {
    match state.database_health.ping().await {
        Ok(()) => "ok".into_response(),
        Err(error) => {
            tracing::warn!(%error, "health check: database unreachable");
            envelope(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::DatabaseUnavailable,
                "tabUnavailableException",
            )
        }
    }
}
