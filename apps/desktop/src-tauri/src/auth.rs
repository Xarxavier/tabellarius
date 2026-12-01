//! Desktop sign-in (STUB). Design in docs/ARCHITECTURE.md, "Desktop sign-in".
//!
//! The desktop app is an OpenID Connect *public* client (it cannot keep a secret): authorization
//! code + PKCE S256 in the system browser (RFC 8252), never an embedded webview. The redirect
//! comes back to a loopback listener on `http://127.0.0.1:<ephemeral port>/callback`, with a
//! registered custom URI scheme as a fallback. Only the pieces below exist so far.

use serde::Serialize;
use tabellarius_application::ErrorCode;
use url::Url;

/// Path the loopback listener answers on.
pub const LOOPBACK_CALLBACK_PATH: &str = "/callback";

/// Redirect URI for a loopback listener bound to `port` on the IPv4 loopback address.
/// RFC 8252 7.3: use the literal IP, not `localhost`; the provider must allow any port.
pub fn loopback_redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}{LOOPBACK_CALLBACK_PATH}")
}

/// Accepts a redirect only if it targets our loopback listener on `port`.
pub fn is_loopback_redirect(candidate: &str, port: u16) -> bool {
    Url::parse(candidate).is_ok_and(|url| {
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port() == Some(port)
            && url.path() == LOOPBACK_CALLBACK_PATH
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInError {
    pub code: &'static str,
    pub message: &'static str,
}

/// Command invoked by the UI. Not implemented yet: always answers `tabSignInUnavailable`.
#[tauri::command]
pub fn sign_in() -> Result<(), SignInError> {
    Err(SignInError {
        code: ErrorCode::SignInUnavailable.as_str(),
        message: "Desktop sign-in is not available yet.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_literal_loopback_redirect() {
        assert_eq!(
            loopback_redirect_uri(49152),
            "http://127.0.0.1:49152/callback"
        );
    }

    #[test]
    fn only_our_loopback_listener_is_accepted() {
        assert!(is_loopback_redirect(
            "http://127.0.0.1:49152/callback?code=x",
            49152
        ));
        assert!(!is_loopback_redirect(
            "http://127.0.0.1:49153/callback",
            49152
        ));
        assert!(!is_loopback_redirect(
            "http://localhost:49152/callback",
            49152
        ));
        assert!(!is_loopback_redirect(
            "https://127.0.0.1:49152/callback",
            49152
        ));
        assert!(!is_loopback_redirect("http://127.0.0.1:49152/other", 49152));
    }

    #[test]
    fn the_stub_reports_sign_in_unavailable() {
        assert_eq!(sign_in().unwrap_err().code, "tabSignInUnavailable");
    }
}
