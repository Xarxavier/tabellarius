use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use tabellarius_application::features::auth::authenticate::AuthenticateRequest;
use tabellarius_application::features::users::get_me::{GetMeRequest, GetMeResponse};

use crate::cookies;
use crate::errors::ApiError;
use crate::state::AppState;

/// `GET /api/me`: the signed-in user, or `401`.
pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<GetMeResponse>, ApiError> {
    let caller = state
        .authenticate
        .execute(AuthenticateRequest {
            session_token: cookies::read(&headers, state.cookies.session_name()),
        })
        .await?;
    let me = state
        .get_me
        .execute(GetMeRequest {
            user_id: caller.user_id,
        })
        .await?;
    Ok(Json(me))
}
