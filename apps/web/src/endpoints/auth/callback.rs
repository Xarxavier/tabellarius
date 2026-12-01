use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use serde::Deserialize;
use tabellarius_application::ErrorCode;
use tabellarius_application::features::auth::SESSION_LIFETIME;
use tabellarius_application::features::auth::complete_sign_in::CompleteSignInRequest;

use super::{error_location, see_other};
use crate::cookies::{self, XSRF_COOKIE};
use crate::rate_limit::client_ip;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// `GET /auth/callback`: the provider sends the browser back here. On success the browser
/// gets a fresh session cookie plus the `XSRF-TOKEN` cookie and lands on its return URL.
pub async fn get(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Response {
    if !state.auth_rate.allow(client_ip(peer, &headers)) {
        return see_other(&error_location(ErrorCode::TooManyRequests), Vec::new());
    }
    let policy = state.cookies;
    let result = state
        .complete_sign_in
        .execute(CompleteSignInRequest {
            state: query.state,
            browser_state: cookies::read(&headers, policy.login_name()),
            code: query.code,
            provider_error: query.error,
            previous_session_token: cookies::read(&headers, policy.session_name()),
        })
        .await;

    // The login cookie is single use whatever the outcome.
    let clear_login = policy.clear(policy.login_name(), true);
    match result {
        Ok(signed_in) => {
            let max_age = SESSION_LIFETIME.num_seconds();
            see_other(
                &signed_in.return_url,
                vec![
                    clear_login,
                    policy.build(
                        policy.session_name(),
                        &signed_in.session_token,
                        max_age,
                        true,
                    ),
                    // Readable by the frontend on purpose: it echoes it in X-XSRF-TOKEN.
                    policy.build(XSRF_COOKIE, &signed_in.csrf_token, max_age, false),
                ],
            )
        }
        Err(error) => {
            tracing::info!(%error, "sign-in callback rejected");
            see_other(&error_location(error.code()), vec![clear_login])
        }
    }
}
