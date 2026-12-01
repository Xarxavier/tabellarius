use std::sync::Arc;

use crate::AppError;
use crate::common::clock::Clock;
use crate::common::ports::{LoginAttemptStore, SessionStore};

use super::SESSION_IDLE_TIMEOUT;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PurgeExpiredResponse {
    pub sessions: u64,
    pub login_attempts: u64,
}

/// Housekeeping run periodically by the host: drops expired sessions and login attempts.
pub struct PurgeExpiredHandler {
    sessions: Arc<dyn SessionStore>,
    attempts: Arc<dyn LoginAttemptStore>,
    clock: Arc<dyn Clock>,
}

impl PurgeExpiredHandler {
    pub fn new(
        sessions: Arc<dyn SessionStore>,
        attempts: Arc<dyn LoginAttemptStore>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            sessions,
            attempts,
            clock,
        }
    }

    pub async fn execute(&self) -> Result<PurgeExpiredResponse, AppError> {
        let now = self.clock.now();
        Ok(PurgeExpiredResponse {
            sessions: self
                .sessions
                .delete_expired(now, now - SESSION_IDLE_TIMEOUT)
                .await?,
            login_attempts: self.attempts.delete_expired(now).await?,
        })
    }
}
