//! Browser security headers and the per-request CSP nonce for the SPA's `index.html`.
//!
//! Angular inserts component styles as `<style>` elements at runtime; it adds the nonce found in
//! the root element's `ngCspNonce` attribute. The host replaces [`NONCE_PLACEHOLDER`] in
//! `index.html` with a fresh random nonce per response and sends the matching CSP, so no
//! `'unsafe-inline'` is needed. Critical-CSS inlining is disabled in the web build (it relies on
//! an inline `onload` handler that a strict CSP blocks).

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tabellarius_application::common::tokens::random_token;

/// Literal in `FRONT/projects/web/src/index.html` replaced by the nonce.
pub const NONCE_PLACEHOLDER: &str = "__CSP_NONCE__";

/// Directives shared by every response. `base-uri 'self'` (not `'none'`): the SPA needs its
/// `<base href="/">` so assets resolve from deep links such as `/admin/stats`.
const COMMON: &str = "default-src 'self'; script-src 'self'; img-src 'self' data:; font-src 'self'; \
     connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

/// CSP for everything but the HTML shell (assets, API, redirects).
pub fn static_csp() -> String {
    format!("{COMMON}; style-src 'self'")
}

/// CSP for the HTML shell, allowing Angular's runtime styles with this response's nonce.
pub fn page_csp(nonce: &str) -> String {
    format!("{COMMON}; style-src 'self' 'nonce-{nonce}'")
}

pub const PERMISSIONS_POLICY: &str = "accelerometer=(), camera=(), geolocation=(), gyroscope=(), \
     magnetometer=(), microphone=(), payment=(), usb=(), interest-cohort=()";

pub const HSTS: &str = "max-age=31536000; includeSubDomains";

/// Serves `index.html` with a fresh nonce and the matching CSP (never cached).
pub async fn index(web_root: PathBuf) -> Response {
    let path: &Path = &web_root.join("index.html");
    let Ok(html) = tokio::fs::read_to_string(path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let nonce = random_token();
    let body = html.replace(NONCE_PLACEHOLDER, &nonce);
    let mut response = Response::new(Body::from(body));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Ok(csp) = HeaderValue::from_str(&page_csp(&nonce)) {
        headers.insert(header::CONTENT_SECURITY_POLICY, csp);
    }
    response
}
