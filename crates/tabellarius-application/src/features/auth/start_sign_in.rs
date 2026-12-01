use std::sync::Arc;

use crate::common::clock::Clock;
use crate::common::entities::LoginAttempt;
use crate::common::ports::{IdentityProvider, LoginAttemptStore};
use crate::common::return_url::sanitize_return_url;
use crate::common::tokens::sha256_hex;
use crate::{AppError, ErrorCode};

use super::{LOGIN_ATTEMPT_LIFETIME, map_provider_error};

#[derive(Debug, Clone, Default)]
pub struct StartSignInRequest {
    /// Relative path to land on after signing in. Anything else is replaced by the default.
    pub return_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StartSignInResponse {
    /// The provider's authorization endpoint with every parameter set.
    pub authorization_url: String,
    /// The `state` value, to bind to the browser (cookie) until the callback.
    pub state: String,
}

pub struct StartSignInHandler {
    provider: Arc<dyn IdentityProvider>,
    attempts: Arc<dyn LoginAttemptStore>,
    clock: Arc<dyn Clock>,
    max_pending: u64,
}

impl StartSignInHandler {
    pub fn new(
        provider: Arc<dyn IdentityProvider>,
        attempts: Arc<dyn LoginAttemptStore>,
        clock: Arc<dyn Clock>,
        max_pending: u64,
    ) -> Self {
        Self {
            provider,
            attempts,
            clock,
            max_pending,
        }
    }

    pub async fn execute(
        &self,
        request: StartSignInRequest,
    ) -> Result<StartSignInResponse, AppError> {
        // Bounded state: refuse new sign-ins while too many are in progress.
        if self.attempts.count_active(self.clock.now()).await? >= self.max_pending {
            return Err(AppError::Unavailable(ErrorCode::SignInBusy));
        }
        let return_url = sanitize_return_url(request.return_url.as_deref());
        let authorization = self
            .provider
            .authorization_request()
            .await
            .map_err(map_provider_error)?;

        let now = self.clock.now();
        self.attempts
            .create(&LoginAttempt {
                state_hash: sha256_hex(&authorization.state),
                nonce: authorization.nonce,
                pkce_verifier: authorization.pkce_verifier,
                return_url,
                created_at: now,
                expires_at: now + LOGIN_ATTEMPT_LIFETIME,
            })
            .await?;

        Ok(StartSignInResponse {
            authorization_url: authorization.url,
            state: authorization.state,
        })
    }
}
