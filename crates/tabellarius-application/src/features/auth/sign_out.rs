use std::sync::Arc;

use crate::common::clock::Clock;
use crate::common::ports::{IdentityProvider, SessionStore};
use crate::common::tokens::{secrets_equal, sha256_hex};
use crate::{AppError, ErrorCode};

use super::SESSION_IDLE_TIMEOUT;

#[derive(Debug, Clone, Default)]
pub struct SignOutRequest {
    pub session_token: Option<String>,
    /// Anti-CSRF token echoed by the browser; must match the session's.
    pub csrf_token: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SignOutResponse {
    /// Where to send the browser to end the provider session too (RP-initiated logout).
    /// `None` when there was no session or the provider has no logout endpoint.
    pub logout_url: Option<String>,
}

pub struct SignOutHandler {
    provider: Arc<dyn IdentityProvider>,
    sessions: Arc<dyn SessionStore>,
    clock: Arc<dyn Clock>,
}

impl SignOutHandler {
    pub fn new(
        provider: Arc<dyn IdentityProvider>,
        sessions: Arc<dyn SessionStore>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            provider,
            sessions,
            clock,
        }
    }

    pub async fn execute(&self, request: SignOutRequest) -> Result<SignOutResponse, AppError> {
        let Some(token) = request.session_token.filter(|token| !token.is_empty()) else {
            return Ok(SignOutResponse::default());
        };
        let token_hash = sha256_hex(&token);
        let Some(session) = self
            .sessions
            .find_active(
                &token_hash,
                self.clock.now(),
                self.clock.now() - SESSION_IDLE_TIMEOUT,
            )
            .await?
        else {
            return Ok(SignOutResponse::default());
        };

        let csrf_ok = request
            .csrf_token
            .as_deref()
            .is_some_and(|csrf| secrets_equal(csrf, &session.csrf_token));
        if !csrf_ok {
            return Err(AppError::Forbidden(ErrorCode::CsrfTokenInvalid));
        }

        self.sessions.delete(&token_hash).await?;

        // The local session is gone either way; a provider outage only skips the provider logout.
        let logout_url = match self
            .provider
            .end_session_url(session.id_token_hint.as_deref())
            .await
        {
            Ok(url) => url,
            Err(error) => {
                tracing::warn!(%error, "provider logout URL unavailable");
                None
            }
        };
        Ok(SignOutResponse { logout_url })
    }
}
