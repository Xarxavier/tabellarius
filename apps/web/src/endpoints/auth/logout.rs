use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tabellarius_application::features::auth::sign_out::SignOutRequest;

use crate::cookies::{self, XSRF_COOKIE, XSRF_HEADER};
use crate::errors::ApiError;
use crate::state::AppState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogoutResponse {
    /// Navigate here to end the provider session too; `null` when there is nothing to end.
    logout_url: Option<String>,
}

/// `POST /auth/logout` (header `X-XSRF-TOKEN` required when signed in): deletes the session,
/// clears the cookies and answers the provider's RP-initiated logout URL.
pub async fn post(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let policy = state.cookies;
    let result = state
        .sign_out
        .execute(SignOutRequest {
            session_token: cookies::read(&headers, policy.session_name()),
            csrf_token: headers
                .get(XSRF_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
        })
        .await;
    match result {
        Ok(signed_out) => {
            let mut response = Json(LogoutResponse {
                logout_url: signed_out.logout_url,
            })
            .into_response();
            let response_headers = response.headers_mut();
            response_headers.append(
                header::SET_COOKIE,
                policy.clear(policy.session_name(), true),
            );
            response_headers.append(header::SET_COOKIE, policy.clear(XSRF_COOKIE, false));
            response
        }
        Err(error) => ApiError(error).into_response(),
    }
}
