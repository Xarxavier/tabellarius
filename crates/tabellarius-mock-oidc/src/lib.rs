//! A tiny OpenID Connect issuer for integration tests and local development.
//!
//! It implements just enough of the protocol to drive a real confidential client end to end:
//! discovery, JWKS (RS256 key generated at startup), an authorization endpoint that signs the
//! configured identity in without any prompt, a token endpoint that enforces client
//! authentication, redirect URI and PKCE S256, and an end-session endpoint. It can also
//! deliberately issue broken ID tokens to prove the client rejects them.
//!
//! NEVER deploy it: anyone reaching it is signed in as the configured identity.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rand::RngCore as _;
use rsa::RsaPrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::sha2::{Digest as _, Sha256};
use rsa::signature::{SignatureEncoding as _, Signer as _};
use rsa::traits::PublicKeyParts as _;
use serde::Deserialize;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// The user the issuer signs in.
#[derive(Debug, Clone)]
pub struct MockIdentity {
    pub subject: String,
    pub email: String,
    pub email_verified: bool,
    pub name: String,
}

impl Default for MockIdentity {
    fn default() -> Self {
        Self {
            subject: "6f1d3c2a-8b7e-4f5a-9c0d-1e2f3a4b5c6d".into(),
            email: "dev.user@example.com".into(),
            email_verified: true,
            name: "Dev User".into(),
        }
    }
}

/// The client registration the issuer accepts.
#[derive(Debug, Clone)]
pub struct MockClient {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
}

/// Ways to break the next ID tokens, to test the client's validation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tampering {
    #[default]
    None,
    WrongAudience,
    WrongIssuer,
    WrongNonce,
    Expired,
    /// Signed with a key that is not in the JWKS.
    UnknownKey,
    /// Unsigned token (`alg: none`).
    AlgNone,
    /// HMAC-SHA256 signed with the client secret (algorithm not advertised by the issuer).
    Hs256,
}

struct PendingCode {
    client_id: String,
    redirect_uri: String,
    nonce: String,
    code_challenge: String,
}

struct Shared {
    issuer: String,
    client: MockClient,
    identity: Mutex<MockIdentity>,
    tampering: Mutex<Tampering>,
    codes: Mutex<HashMap<String, PendingCode>>,
    key: RsaPrivateKey,
    key_id: String,
    rogue_key: RsaPrivateKey,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A running issuer. Dropping it stops the server.
pub struct MockOidcServer {
    shared: Arc<Shared>,
    address: SocketAddr,
    task: JoinHandle<()>,
}

impl MockOidcServer {
    /// Starts on `127.0.0.1` with a random free port.
    pub async fn start(client: MockClient) -> anyhow::Result<Self> {
        Self::start_on("127.0.0.1:0".parse()?, client).await
    }

    pub async fn start_on(address: SocketAddr, client: MockClient) -> anyhow::Result<Self> {
        let listener = TcpListener::bind(address).await?;
        let address = listener.local_addr()?;
        let mut rng = rsa::rand_core::OsRng;
        let shared = Arc::new(Shared {
            issuer: format!("http://{address}"),
            client,
            identity: Mutex::new(MockIdentity::default()),
            tampering: Mutex::new(Tampering::None),
            codes: Mutex::new(HashMap::new()),
            key: RsaPrivateKey::new(&mut rng, 2048)?,
            key_id: random_string(),
            rogue_key: RsaPrivateKey::new(&mut rng, 2048)?,
        });
        let app = router(shared.clone());
        let task = tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, app).await {
                eprintln!("mock OIDC issuer stopped: {error}");
            }
        });
        Ok(Self {
            shared,
            address,
            task,
        })
    }

    /// The issuer URL (`http://127.0.0.1:<port>`), also the discovery base.
    pub fn issuer(&self) -> &str {
        &self.shared.issuer
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn set_identity(&self, identity: MockIdentity) {
        *lock(&self.shared.identity) = identity;
    }

    pub fn set_tampering(&self, tampering: Tampering) {
        *lock(&self.shared.tampering) = tampering;
    }

    /// Waits until the server stops (it only stops on error).
    pub async fn wait(self) {
        let _ = (&mut { self }.task).await;
    }
}

impl Drop for MockOidcServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/jwks", get(jwks))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .route("/logout", get(logout))
        .with_state(shared)
}

fn random_string() -> String {
    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

async fn discovery(State(shared): State<Arc<Shared>>) -> Json<serde_json::Value> {
    let issuer = &shared.issuer;
    Json(json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/jwks"),
        "end_session_endpoint": format!("{issuer}/logout"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "scopes_supported": ["openid", "profile", "email"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
        "code_challenge_methods_supported": ["S256"],
        "claims_supported": ["sub", "email", "email_verified", "name"],
    }))
}

async fn jwks(State(shared): State<Arc<Shared>>) -> Json<serde_json::Value> {
    let public = shared.key.to_public_key();
    Json(json!({
        "keys": [{
            "kty": "RSA",
            "use": "sig",
            "alg": "RS256",
            "kid": shared.key_id,
            "n": URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),
            "e": URL_SAFE_NO_PAD.encode(public.e().to_bytes_be()),
        }]
    }))
}

#[derive(Deserialize)]
struct AuthorizeQuery {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    scope: Option<String>,
    state: Option<String>,
    nonce: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
}

async fn authorize(
    State(shared): State<Arc<Shared>>,
    Query(query): Query<AuthorizeQuery>,
) -> Response {
    let client = &shared.client;
    if query.client_id.as_deref() != Some(&client.client_id)
        || query.redirect_uri.as_deref() != Some(&client.redirect_uri)
    {
        // Never redirect to an unregistered URI.
        return (StatusCode::BAD_REQUEST, "unknown client or redirect_uri").into_response();
    }
    let scopes_ok = query
        .scope
        .as_deref()
        .is_some_and(|scope| scope.split(' ').any(|s| s == "openid"));
    let (Some(state), Some(nonce), Some(code_challenge)) =
        (query.state, query.nonce, query.code_challenge)
    else {
        return (
            StatusCode::BAD_REQUEST,
            "state, nonce and code_challenge are required",
        )
            .into_response();
    };
    if query.response_type.as_deref() != Some("code")
        || query.code_challenge_method.as_deref() != Some("S256")
        || !scopes_ok
    {
        return (StatusCode::BAD_REQUEST, "unsupported request").into_response();
    }

    let code = random_string();
    lock(&shared.codes).insert(
        code.clone(),
        PendingCode {
            client_id: client.client_id.clone(),
            redirect_uri: client.redirect_uri.clone(),
            nonce,
            code_challenge,
        },
    );
    let mut location = url::Url::parse(&client.redirect_uri).expect("registered redirect URI");
    location
        .query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &state);
    Redirect::to(location.as_str()).into_response()
}

#[derive(Deserialize)]
struct TokenForm {
    grant_type: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
}

fn oauth_error(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

/// `client_secret_basic`: base64 of `urlencode(id):urlencode(secret)` (RFC 6749 2.3.1).
fn basic_credentials(headers: &HeaderMap) -> Option<(String, String)> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let encoded = value.strip_prefix("Basic ")?;
    let decoded = String::from_utf8(STANDARD.decode(encoded).ok()?).ok()?;
    let (id, secret) = decoded.split_once(':')?;
    let unescape = |part: &str| -> String {
        url::form_urlencoded::parse(format!("v={part}").as_bytes())
            .next()
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    };
    Some((unescape(id), unescape(secret)))
}

async fn token(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    Form(form): Form<TokenForm>,
) -> Response {
    let credentials = basic_credentials(&headers)
        .or_else(|| Some((form.client_id.clone()?, form.client_secret.clone()?)));
    let client = &shared.client;
    if credentials != Some((client.client_id.clone(), client.client_secret.clone())) {
        return oauth_error(StatusCode::UNAUTHORIZED, "invalid_client");
    }
    if form.grant_type.as_deref() != Some("authorization_code") {
        return oauth_error(StatusCode::BAD_REQUEST, "unsupported_grant_type");
    }
    let Some(pending) = form
        .code
        .as_deref()
        .and_then(|code| lock(&shared.codes).remove(code))
    else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_grant");
    };
    let challenge = form
        .code_verifier
        .as_deref()
        .map(|verifier| URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())));
    if pending.client_id != client.client_id
        || form.redirect_uri.as_deref() != Some(&pending.redirect_uri)
        || challenge.as_deref() != Some(&pending.code_challenge)
    {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_grant");
    }

    let id_token = issue_id_token(&shared, &pending.nonce);
    Json(json!({
        "access_token": random_string(),
        "token_type": "Bearer",
        "expires_in": 300,
        "scope": "openid profile email",
        "id_token": id_token,
    }))
    .into_response()
}

fn issue_id_token(shared: &Shared, nonce: &str) -> String {
    let tampering = *lock(&shared.tampering);
    let identity = lock(&shared.identity).clone();
    let now = unix_now();
    let (issued_at, expires_at) = match tampering {
        Tampering::Expired => (now - 7200, now - 3600),
        _ => (now, now + 300),
    };
    let claims = json!({
        "iss": match tampering {
            Tampering::WrongIssuer => "http://issuer.example.com".to_owned(),
            _ => shared.issuer.clone(),
        },
        "aud": match tampering {
            Tampering::WrongAudience => "another-client".to_owned(),
            _ => shared.client.client_id.clone(),
        },
        "sub": identity.subject,
        "iat": issued_at,
        "exp": expires_at,
        "auth_time": issued_at,
        "nonce": match tampering {
            Tampering::WrongNonce => "not-the-nonce".to_owned(),
            _ => nonce.to_owned(),
        },
        "email": identity.email,
        "email_verified": identity.email_verified,
        "name": identity.name,
    });
    match tampering {
        Tampering::AlgNone => unsigned_jwt(&claims),
        Tampering::Hs256 => hmac_jwt(shared.client.client_secret.as_bytes(), &claims),
        Tampering::UnknownKey => sign_jwt(&shared.rogue_key, &shared.key_id, &claims),
        _ => sign_jwt(&shared.key, &shared.key_id, &claims),
    }
}

fn unsigned_jwt(claims: &serde_json::Value) -> String {
    let header = json!({ "alg": "none", "typ": "JWT" });
    format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    )
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner: Vec<u8> = block
        .iter()
        .map(|b| b ^ 0x36)
        .chain(message.iter().copied())
        .collect();
    let inner_hash = Sha256::digest(&inner);
    let outer: Vec<u8> = block
        .iter()
        .map(|b| b ^ 0x5c)
        .chain(inner_hash.iter().copied())
        .collect();
    Sha256::digest(&outer).to_vec()
}

fn hmac_jwt(secret: &[u8], claims: &serde_json::Value) -> String {
    let header = json!({ "alg": "HS256", "typ": "JWT" });
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let signature = hmac_sha256(secret, signing_input.as_bytes());
    format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature))
}

fn sign_jwt(key: &RsaPrivateKey, key_id: &str, claims: &serde_json::Value) -> String {
    let header = json!({ "alg": "RS256", "typ": "JWT", "kid": key_id });
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let signature = SigningKey::<Sha256>::new(key.clone()).sign(signing_input.as_bytes());
    format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    )
}

#[derive(Deserialize)]
struct LogoutQuery {
    post_logout_redirect_uri: Option<String>,
}

async fn logout(Query(query): Query<LogoutQuery>) -> Response {
    match query.post_logout_redirect_uri {
        Some(uri) => Redirect::to(&uri).into_response(),
        None => (StatusCode::OK, "Signed out.").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc_4231() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
