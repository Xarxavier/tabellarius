use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use tabellarius_application::common::telemetry::TelemetryStats;
use tabellarius_application::features::auth::authenticate::AuthenticateRequest;
use tabellarius_application::features::telemetry::get_usage_stats::GetUsageStatsRequest;

use crate::cookies;
use crate::errors::ApiError;
use crate::state::AppState;

/// `GET /api/admin/stats`: usage statistics for administrators (`ADMIN_EMAILS`), `401` when
/// signed out, `403 tabAdminOnly` otherwise.
pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<TelemetryStats>, ApiError> {
    let caller = state
        .authenticate
        .execute(AuthenticateRequest {
            session_token: cookies::read(&headers, state.cookies.session_name()),
        })
        .await?;
    let stats = state
        .get_usage_stats
        .execute(GetUsageStatsRequest {
            user_id: caller.user_id,
        })
        .await?;
    Ok(Json(stats))
}
