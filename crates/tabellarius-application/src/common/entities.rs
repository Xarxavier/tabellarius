use chrono::{DateTime, Utc};
use uuid::Uuid;

/// A local user, created on first sign-in and keyed by the identity provider's `sub` claim.
/// Tabellarius owns no passwords: the provider is the source of truth for the identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub display_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_sign_in_at: DateTime<Utc>,
}

/// A browser session. Only the SHA-256 hash of the cookie token is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub token_hash: String,
    pub user_id: Uuid,
    /// Anti-CSRF token bound to this session (echoed by the browser in a header).
    pub csrf_token: String,
    /// Always `None` for new sessions: the raw ID token is not kept (logout sends `client_id`).
    /// The field remains for sessions stored by earlier versions.
    pub id_token_hint: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Absolute expiry.
    pub expires_at: DateTime<Utc>,
    /// Last authenticated request (idle timeout).
    pub last_seen_at: DateTime<Utc>,
}

/// An authorization request in flight, between `/auth/login` and `/auth/callback`.
/// Keyed by the hash of the `state` value; single use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginAttempt {
    pub state_hash: String,
    pub nonce: String,
    pub pkce_verifier: String,
    pub return_url: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}
