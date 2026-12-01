use std::sync::Arc;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::common::clock::Clock;
use crate::common::entities::Session;
use crate::common::ports::{IdentityProvider, LoginAttemptStore, SessionStore, UserRepository};
use crate::common::tokens::{random_token, secrets_equal, sha256_hex};
use crate::{AppError, ErrorCode};

use super::{SESSION_LIFETIME, map_provider_error};

#[derive(Debug, Clone, Default)]
pub struct CompleteSignInRequest {
    /// `state` query parameter returned by the provider.
    pub state: Option<String>,
    /// `state` remembered by this browser when the sign-in started (cookie).
    pub browser_state: Option<String>,
    pub code: Option<String>,
    /// `error` query parameter, when the provider refused or the user cancelled.
    pub provider_error: Option<String>,
    /// A session the browser already had; it is revoked (no session fixation).
    pub previous_session_token: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CompleteSignInResponse {
    pub user_id: Uuid,
    /// Secret for the session cookie. Only its hash is stored.
    pub session_token: String,
    pub csrf_token: String,
    pub expires_at: DateTime<Utc>,
    pub return_url: String,
}

pub struct CompleteSignInHandler {
    provider: Arc<dyn IdentityProvider>,
    attempts: Arc<dyn LoginAttemptStore>,
    users: Arc<dyn UserRepository>,
    sessions: Arc<dyn SessionStore>,
    clock: Arc<dyn Clock>,
}

impl CompleteSignInHandler {
    pub fn new(
        provider: Arc<dyn IdentityProvider>,
        attempts: Arc<dyn LoginAttemptStore>,
        users: Arc<dyn UserRepository>,
        sessions: Arc<dyn SessionStore>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            provider,
            attempts,
            users,
            sessions,
            clock,
        }
    }

    pub async fn execute(
        &self,
        request: CompleteSignInRequest,
    ) -> Result<CompleteSignInResponse, AppError> {
        // The state must come back to the same browser that started the sign-in (login CSRF).
        let state = match (request.state.as_deref(), request.browser_state.as_deref()) {
            (Some(state), Some(expected))
                if !state.is_empty() && secrets_equal(state, expected) =>
            {
                state
            }
            _ => return Err(AppError::Business(ErrorCode::SignInStateMismatch)),
        };

        // Single use: a replayed callback finds nothing.
        let attempt = self
            .attempts
            .take(&sha256_hex(state), self.clock.now())
            .await?
            .ok_or(AppError::Business(ErrorCode::SignInExpired))?;

        if let Some(error) = request.provider_error.as_deref() {
            tracing::info!(provider_error = %error, "sign-in refused by the provider");
            return Err(AppError::Business(ErrorCode::SignInDenied));
        }
        let code = request
            .code
            .as_deref()
            .filter(|code| !code.is_empty())
            .ok_or(AppError::Business(ErrorCode::SignInFailed))?;

        let identity = self
            .provider
            .exchange_code(code, &attempt.pkce_verifier, &attempt.nonce)
            .await
            .map_err(map_provider_error)?;

        let now = self.clock.now();
        let user = self
            .users
            .upsert_from_identity(&identity, Uuid::now_v7(), now)
            .await?;

        if let Some(previous) = request.previous_session_token.as_deref() {
            self.sessions.delete(&sha256_hex(previous)).await?;
        }

        let session_token = random_token();
        let csrf_token = random_token();
        let expires_at = now + SESSION_LIFETIME;
        self.sessions
            .create(&Session {
                token_hash: sha256_hex(&session_token),
                user_id: user.id,
                csrf_token: csrf_token.clone(),
                // The raw ID token is not kept; logout identifies us by client_id.
                id_token_hint: None,
                created_at: now,
                expires_at,
                last_seen_at: now,
            })
            .await?;

        Ok(CompleteSignInResponse {
            user_id: user.id,
            session_token,
            csrf_token,
            expires_at,
            return_url: attempt.return_url,
        })
    }
}
