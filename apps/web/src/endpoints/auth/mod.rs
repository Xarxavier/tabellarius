//! Browser sign-in through the OpenID Connect provider (see "Sign-in" in docs/ARCHITECTURE.md).
//!
//! `/auth/login` and `/auth/callback` are top-level navigations, so their failures redirect to
//! `/?authError=<tab code>` (shown by the landing page) instead of answering JSON.

pub mod callback;
pub mod login;
pub mod logout;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tabellarius_application::ErrorCode;

/// `303 See Other` to `location`, with extra `Set-Cookie` headers.
fn see_other(location: &str, cookies: Vec<HeaderValue>) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(location) {
        headers.insert(header::LOCATION, value);
    }
    for cookie in cookies {
        headers.append(header::SET_COOKIE, cookie);
    }
    response
}

fn error_location(code: ErrorCode) -> String {
    format!("/?authError={}", code.as_str())
}
