use std::sync::Arc;

use uuid::Uuid;

use crate::common::clock::Clock;
use crate::common::ports::SessionStore;
use crate::common::tokens::sha256_hex;
use crate::{AppError, ErrorCode};

use super::{SESSION_IDLE_TIMEOUT, SESSION_TOUCH_EVERY};

#[derive(Debug, Clone, Default)]
pub struct AuthenticateRequest {
    pub session_token: Option<String>,
}

/// The authenticated caller of a request.
#[derive(Debug, Clone)]
pub struct AuthenticateResponse {
    pub user_id: Uuid,
    pub csrf_token: String,
}

/// Resolves a session cookie into a user. Missing, unknown or expired sessions are `401`.
pub struct AuthenticateHandler {
    sessions: Arc<dyn SessionStore>,
    clock: Arc<dyn Clock>,
}

impl AuthenticateHandler {
    pub fn new(sessions: Arc<dyn SessionStore>, clock: Arc<dyn Clock>) -> Self {
        Self { sessions, clock }
    }

    pub async fn execute(
        &self,
        request: AuthenticateRequest,
    ) -> Result<AuthenticateResponse, AppError> {
        let token = request
            .session_token
            .filter(|token| !token.is_empty())
            .ok_or(AppError::Unauthorized(ErrorCode::Unauthorized))?;
        let now = self.clock.now();
        let token_hash = sha256_hex(&token);
        let session = self
            .sessions
            .find_active(&token_hash, now, now - SESSION_IDLE_TIMEOUT)
            .await?
            .ok_or(AppError::Unauthorized(ErrorCode::Unauthorized))?;
        if now - session.last_seen_at >= SESSION_TOUCH_EVERY {
            self.sessions.touch(&token_hash, now).await?;
        }
        Ok(AuthenticateResponse {
            user_id: session.user_id,
            csrf_token: session.csrf_token,
        })
    }
}
