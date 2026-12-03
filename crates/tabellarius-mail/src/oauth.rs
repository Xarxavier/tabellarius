//! OAuth 2.0 for the Microsoft sign-in (RFC 8252, native public client): authorization code +
//! PKCE S256 in the system browser, loopback redirect `http://localhost:<random port>/`, no client
//! secret. Tokens: the refresh token goes to the credential store; access tokens stay in memory.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

use crate::error::{MailError, MailResult, codes};

/// Default delegated scopes: what the app registration grants today. Mail.ReadWrite (mark
/// read, move, delete) and Mail.Send (send) are added by listing them here or in the build-time
/// variable `TABELLARIUS_GRAPH_SCOPES` (space separated) once the registration has them; the
/// account's capabilities follow the scopes the user actually granted.
pub const DEFAULT_SCOPES: &str = "offline_access User.Read Mail.Read Calendars.ReadWrite";

pub const MICROSOFT_AUTHORITY: &str = "https://login.microsoftonline.com/common";

/// How long the browser sign-in may take.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone)]
pub struct OAuthConfig {
    pub client_id: String,
    /// `https://login.microsoftonline.com/common` (tests: a local mock).
    pub authority: String,
    pub scopes: String,
}

impl OAuthConfig {
    /// The configuration compiled into this build, if a client id was given
    /// (`TABELLARIUS_GRAPH_CLIENT_ID`, a GUID). Without one the Microsoft option is hidden.
    pub fn compiled() -> Option<Self> {
        Self::from_values(
            option_env!("TABELLARIUS_GRAPH_CLIENT_ID"),
            option_env!("TABELLARIUS_GRAPH_SCOPES"),
        )
    }

    pub fn from_values(client_id: Option<&str>, scopes: Option<&str>) -> Option<Self> {
        let client_id = client_id?.trim();
        uuid::Uuid::parse_str(client_id).ok()?;
        let scopes = scopes
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with("$("))
            .unwrap_or(DEFAULT_SCOPES);
        Some(Self {
            client_id: client_id.to_string(),
            authority: MICROSOFT_AUTHORITY.to_string(),
            scopes: scopes.to_string(),
        })
    }

    fn endpoint(&self, path: &str) -> String {
        format!(
            "{}/oauth2/v2.0/{path}",
            self.authority.trim_end_matches('/')
        )
    }

    /// The authorization URL the system browser opens. With a `login_hint` (an address, e.g.
    /// when Windows could not sign in that account) the sign-in page starts at that account;
    /// without one the user picks an account (`prompt=select_account`).
    pub fn authorize_url(
        &self,
        redirect_uri: &str,
        state: &str,
        challenge: &str,
        login_hint: Option<&str>,
    ) -> String {
        let mut url = Url::parse(&self.endpoint("authorize")).expect("authority is a URL");
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("client_id", &self.client_id)
                .append_pair("response_type", "code")
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("response_mode", "query")
                .append_pair("scope", &self.scopes)
                .append_pair("state", state)
                .append_pair("code_challenge", challenge)
                .append_pair("code_challenge_method", "S256");
            match login_hint
                .map(str::trim)
                .filter(|h| crate::model::looks_like_email(h))
            {
                Some(hint) => query.append_pair("login_hint", hint),
                None => query.append_pair("prompt", "select_account"),
            };
        }
        url.to_string()
    }
}

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// PKCE verifier (43 chars) and its S256 challenge.
pub fn pkce() -> (String, String) {
    let verifier = random_token();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

pub fn new_state() -> String {
    random_token()
}

/// Loopback listener on an ephemeral port (IPv4, plus IPv6 when available: `localhost` may
/// resolve to either in the browser).
pub struct Loopback {
    v4: TcpListener,
    v6: Option<TcpListener>,
    port: u16,
}

impl Loopback {
    pub async fn bind() -> MailResult<Self> {
        let v4 = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| sign_in_failed(format!("loopback bind: {e}")))?;
        let port = v4
            .local_addr()
            .map_err(|e| sign_in_failed(format!("loopback addr: {e}")))?
            .port();
        let v6 = TcpListener::bind(("::1", port)).await.ok();
        Ok(Self { v4, v6, port })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// `http://localhost:<port>/` — Microsoft identity accepts any port on `localhost` for
    /// public clients.
    pub fn redirect_uri(&self) -> String {
        format!("http://localhost:{}/", self.port)
    }

    async fn accept(&self) -> std::io::Result<tokio::net::TcpStream> {
        match &self.v6 {
            Some(v6) => tokio::select! {
                r = self.v4.accept() => r.map(|(s, _)| s),
                r = v6.accept() => r.map(|(s, _)| s),
            },
            None => self.v4.accept().await.map(|(s, _)| s),
        }
    }

    /// Waits for the redirect carrying `state` and returns the authorization code. Requests
    /// without our state (favicon, stray tabs) get a 404 and are ignored.
    pub async fn wait_for_code(
        &self,
        expected_state: &str,
        timeout: Duration,
    ) -> MailResult<String> {
        let wait = async {
            loop {
                let Ok(mut stream) = self.accept().await else {
                    continue;
                };
                let Some(target) = read_request_target(&mut stream).await else {
                    continue;
                };
                let Ok(url) = Url::parse(&format!("http://localhost{target}")) else {
                    respond(&mut stream, 400, "Bad request.").await;
                    continue;
                };
                let query: std::collections::HashMap<String, String> =
                    url.query_pairs().into_owned().collect();
                let state_ok = query.get("state").is_some_and(|s| {
                    subtle::ConstantTimeEq::ct_eq(s.as_bytes(), expected_state.as_bytes()).into()
                });
                if !state_ok {
                    respond(&mut stream, 404, "Not found.").await;
                    continue;
                }
                if let Some(error) = query.get("error") {
                    respond(
                        &mut stream,
                        200,
                        "Sign-in was cancelled. You can close this tab and return to Tabellarius.",
                    )
                    .await;
                    return Err(if error == "access_denied" {
                        MailError::new(codes::SIGN_IN_CANCELLED, "Sign-in was cancelled.")
                    } else {
                        sign_in_failed(format!("authorization error {error}"))
                    });
                }
                if let Some(code) = query.get("code").filter(|c| !c.is_empty()) {
                    respond(
                        &mut stream,
                        200,
                        "You are signed in. You can close this tab and return to Tabellarius.",
                    )
                    .await;
                    return Ok(code.clone());
                }
                respond(&mut stream, 400, "Bad request.").await;
            }
        };
        tokio::time::timeout(timeout, wait)
            .await
            .map_err(|_| MailError::new(codes::SIGN_IN_CANCELLED, "Sign-in timed out."))?
    }
}

/// Reads one HTTP request head (max 8 KiB) and returns the request target of a GET.
async fn read_request_target(stream: &mut tokio::net::TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let read = async {
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 8192 {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Some(())
    };
    tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .ok()??;
    let head = String::from_utf8_lossy(&buf);
    let mut parts = head.lines().next()?.split(' ');
    (parts.next()? == "GET").then_some(())?;
    let target = parts.next()?;
    target.starts_with('/').then(|| target.to_string())
}

async fn respond(stream: &mut tokio::net::TcpStream, status: u16, text: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Tabellarius</title><body style=\"font-family:sans-serif;background:#050914;color:#e6ebff;display:grid;place-items:center;height:90vh\"><p>{text}</p></body>"
    );
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn sign_in_failed(detail: impl std::fmt::Display) -> MailError {
    tracing::info!("Microsoft sign-in failed: {detail}");
    MailError::new(
        codes::SIGN_IN_FAILED,
        "The Microsoft sign-in did not complete.",
    )
}

#[derive(Debug, Clone, Deserialize)]
pub struct TokenResponse {
    /// Secrets are zeroed when dropped.
    pub access_token: zeroize::Zeroizing<String>,
    #[serde(default)]
    pub refresh_token: Option<zeroize::Zeroizing<String>>,
    #[serde(default)]
    pub expires_in: Option<u64>,
    #[serde(default)]
    pub scope: Option<String>,
}

impl TokenResponse {
    pub fn granted_scopes(&self) -> Vec<String> {
        self.scope
            .as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_string)
            .collect()
    }
}

#[derive(Deserialize)]
struct TokenError {
    #[serde(default)]
    error: String,
}

async fn token_request(
    http: &reqwest::Client,
    config: &OAuthConfig,
    form: &[(&str, &str)],
) -> MailResult<TokenResponse> {
    let response = http
        .post(config.endpoint("token"))
        .form(form)
        .send()
        .await
        .map_err(|e| sign_in_failed(format!("token endpoint: {}", crate::error::http_detail(e))))?;
    if response.status().is_success() {
        return response
            .json()
            .await
            .map_err(|e| sign_in_failed(format!("token response: {}", crate::error::http_detail(e))));
    }
    let error = response
        .json::<TokenError>()
        .await
        .map(|e| e.error)
        .unwrap_or_default();
    if error == "invalid_grant" || error == "interaction_required" {
        return Err(MailError::new(
            codes::SIGN_IN_REQUIRED,
            "Sign in to this Microsoft account again.",
        ));
    }
    Err(sign_in_failed(format!("token error {error}")))
}

pub async fn exchange_code(
    http: &reqwest::Client,
    config: &OAuthConfig,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> MailResult<TokenResponse> {
    token_request(
        http,
        config,
        &[
            ("client_id", config.client_id.as_str()),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("code_verifier", verifier),
            ("scope", config.scopes.as_str()),
        ],
    )
    .await
}

pub async fn refresh(
    http: &reqwest::Client,
    config: &OAuthConfig,
    refresh_token: &str,
) -> MailResult<TokenResponse> {
    token_request(
        http,
        config,
        &[
            ("client_id", config.client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", config.scopes.as_str()),
        ],
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_is_s256_of_the_verifier() {
        let (verifier, challenge) = pkce();
        assert_eq!(verifier.len(), 43);
        assert_eq!(
            challenge,
            URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
        );
        assert_ne!(pkce().0, verifier);
    }

    #[test]
    fn config_needs_a_guid_client_id() {
        assert!(OAuthConfig::from_values(None, None).is_none());
        assert!(OAuthConfig::from_values(Some("$(TABELLARIUS_GRAPH_CLIENT_ID)"), None).is_none());
        let c =
            OAuthConfig::from_values(Some("00000000-0000-0000-0000-000000000001"), Some("$(X)"))
                .unwrap();
        assert_eq!(c.scopes, DEFAULT_SCOPES);
        let url = c.authorize_url("http://localhost:5000/", "st", "ch", None);
        assert!(url.starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("redirect_uri=http%3A%2F%2Flocalhost%3A5000%2F"));
        assert!(url.contains("prompt=select_account") && !url.contains("login_hint"));
        assert!(!url.contains("client_secret"));
        let hinted = c.authorize_url(
            "http://localhost:5000/",
            "st",
            "ch",
            Some("you@example.com"),
        );
        assert!(hinted.contains("login_hint=you%40example.com") && !hinted.contains("prompt="));
        let junk = c.authorize_url("http://localhost:5000/", "st", "ch", Some("not an address"));
        assert!(!junk.contains("login_hint") && junk.contains("prompt=select_account"));
    }

    #[tokio::test]
    async fn the_loopback_listener_returns_the_code_for_our_state_only() {
        let loopback = Loopback::bind().await.unwrap();
        let port = loopback.port();
        let browser = tokio::spawn(async move {
            let client = reqwest::Client::new();
            let stray = client
                .get(format!("http://127.0.0.1:{port}/favicon.ico"))
                .send()
                .await
                .unwrap();
            assert_eq!(stray.status(), 404);
            let wrong = client
                .get(format!("http://127.0.0.1:{port}/?code=evil&state=other"))
                .send()
                .await
                .unwrap();
            assert_eq!(wrong.status(), 404);
            client
                .get(format!("http://127.0.0.1:{port}/?code=good&state=expected"))
                .send()
                .await
                .unwrap()
                .status()
        });
        let code = loopback
            .wait_for_code("expected", Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(code, "good");
        assert_eq!(browser.await.unwrap(), 200);
    }

    #[tokio::test]
    async fn a_silent_local_client_cannot_block_the_sign_in() {
        let loopback = Loopback::bind().await.unwrap();
        let port = loopback.port();
        // Connects and never sends a request.
        let _silent = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            reqwest::get(format!("http://127.0.0.1:{port}/?code=good&state=s")).await
        });
        let code = loopback
            .wait_for_code("s", Duration::from_secs(8))
            .await
            .unwrap();
        assert_eq!(code, "good");
    }

    #[tokio::test]
    async fn a_denied_consent_is_reported_as_cancelled() {
        let loopback = Loopback::bind().await.unwrap();
        let port = loopback.port();
        tokio::spawn(async move {
            reqwest::get(format!(
                "http://127.0.0.1:{port}/?error=access_denied&state=s"
            ))
            .await
        });
        let err = loopback
            .wait_for_code("s", Duration::from_secs(10))
            .await
            .unwrap_err();
        assert_eq!(err.code, codes::SIGN_IN_CANCELLED);
    }
}
