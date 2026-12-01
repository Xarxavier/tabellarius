//! Ports implemented by infrastructure adapters.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::entities::{LoginAttempt, Session, User};

/// Failure inside an adapter. Use cases turn it into [`crate::AppError::Infrastructure`].
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct PortError(pub String);

impl PortError {
    pub fn new(error: impl std::fmt::Display) -> Self {
        Self(error.to_string())
    }
}

impl From<PortError> for crate::AppError {
    fn from(error: PortError) -> Self {
        crate::AppError::Infrastructure(error.0)
    }
}

/// Identity attributes of a successfully verified ID token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
    /// The raw ID token, used later as `id_token_hint` for RP-initiated logout.
    pub id_token: String,
}

#[async_trait]
pub trait UserRepository: Send + Sync {
    /// Creates the user for `identity.subject`, or refreshes its profile and sign-in time.
    /// `new_id` is used only when the user does not exist yet.
    async fn upsert_from_identity(
        &self,
        identity: &VerifiedIdentity,
        new_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<User, PortError>;

    async fn find_by_id(&self, id: Uuid) -> Result<Option<User>, PortError>;
}

#[async_trait]
pub trait SessionStore: Send + Sync {
    async fn create(&self, session: &Session) -> Result<(), PortError>;
    /// Returns the session only if it has neither expired nor been idle for longer than
    /// `idle_since` allows (`last_seen_at >= idle_since`).
    async fn find_active(
        &self,
        token_hash: &str,
        now: DateTime<Utc>,
        idle_since: DateTime<Utc>,
    ) -> Result<Option<Session>, PortError>;
    /// Records activity on a session.
    async fn touch(&self, token_hash: &str, now: DateTime<Utc>) -> Result<(), PortError>;
    async fn delete(&self, token_hash: &str) -> Result<(), PortError>;
    /// Removes expired sessions; returns how many were removed.
    /// Removes expired sessions and those idle since before `idle_since`; returns how many.
    async fn delete_expired(
        &self,
        now: DateTime<Utc>,
        idle_since: DateTime<Utc>,
    ) -> Result<u64, PortError>;
}

#[async_trait]
pub trait LoginAttemptStore: Send + Sync {
    async fn create(&self, attempt: &LoginAttempt) -> Result<(), PortError>;
    /// Removes and returns the attempt if it exists and has not expired at `now` (single use).
    async fn take(
        &self,
        state_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<LoginAttempt>, PortError>;
    async fn delete_expired(&self, now: DateTime<Utc>) -> Result<u64, PortError>;
    /// Sign-ins in progress (not expired) at `now`.
    async fn count_active(&self, now: DateTime<Utc>) -> Result<u64, PortError>;
}

/// Liveness of the persistence layer, for `/health`.
#[async_trait]
pub trait DatabaseHealth: Send + Sync {
    async fn ping(&self) -> Result<(), PortError>;
}

/// The URL to send the browser to, plus the secrets to remember until the callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationRequest {
    pub url: String,
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
}

#[derive(Debug, thiserror::Error)]
pub enum IdentityProviderError {
    /// The provider is not configured or its discovery document cannot be loaded.
    #[error("identity provider unavailable: {0}")]
    Unavailable(String),
    /// The code exchange or the ID token validation failed.
    #[error("identity verification failed: {0}")]
    Rejected(String),
}

/// An OpenID Connect provider used as a confidential client (authorization code + PKCE).
#[async_trait]
pub trait IdentityProvider: Send + Sync {
    async fn authorization_request(&self) -> Result<AuthorizationRequest, IdentityProviderError>;

    /// Exchanges the code and validates the ID token (issuer, audience, signature, expiry, nonce).
    async fn exchange_code(
        &self,
        code: &str,
        pkce_verifier: &str,
        nonce: &str,
    ) -> Result<VerifiedIdentity, IdentityProviderError>;

    /// The provider's RP-initiated logout URL, when it advertises an `end_session_endpoint`.
    async fn end_session_url(
        &self,
        id_token_hint: Option<&str>,
    ) -> Result<Option<String>, IdentityProviderError>;
}
