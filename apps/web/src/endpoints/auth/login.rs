use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use serde::Deserialize;
use tabellarius_application::ErrorCode;
use tabellarius_application::features::auth::LOGIN_ATTEMPT_LIFETIME;
use tabellarius_application::features::auth::start_sign_in::StartSignInRequest;

use super::{error_location, see_other};
use crate::rate_limit::client_ip;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct LoginQuery {
    #[serde(rename = "returnUrl")]
    return_url: Option<String>,
}

/// `GET /auth/login?returnUrl=/app`: redirects to the provider's authorization endpoint and
/// binds the `state` to this browser with a short-lived HttpOnly cookie.
pub async fn get(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<LoginQuery>,
) -> Response {
    if !state.auth_rate.allow(client_ip(peer, &headers)) {
        return see_other(&error_location(ErrorCode::TooManyRequests), Vec::new());
    }
    let result = state
        .start_sign_in
        .execute(StartSignInRequest {
            return_url: query.return_url,
        })
        .await;
    match result {
        Ok(started) => {
            let cookies = state.cookies;
            let login_cookie = cookies.build(
                cookies.login_name(),
                &started.state,
                LOGIN_ATTEMPT_LIFETIME.num_seconds(),
                true,
            );
            see_other(&started.authorization_url, vec![login_cookie])
        }
        Err(error) => {
            tracing::warn!(%error, "cannot start sign-in");
            see_other(&error_location(error.code()), Vec::new())
        }
    }
}
