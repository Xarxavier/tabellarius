//! Sign-in through an external OpenID Connect provider and browser sessions.
//!
//! Tabellarius owns no passwords. `start_sign_in` and `complete_sign_in` implement the
//! authorization code flow with PKCE as a confidential client; a successful callback creates
//! a local user (keyed by `sub`) and a server-side session.

pub mod authenticate;
pub mod complete_sign_in;
pub mod purge_expired;
pub mod sign_out;
pub mod start_sign_in;

use chrono::TimeDelta;

use crate::common::ports::IdentityProviderError;
use crate::{AppError, ErrorCode};

/// How long a browser has to come back from the provider.
pub const LOGIN_ATTEMPT_LIFETIME: TimeDelta = TimeDelta::minutes(10);

/// Absolute lifetime of a browser session.
pub const SESSION_LIFETIME: TimeDelta = TimeDelta::days(7);

/// A session unused for this long is ended.
pub const SESSION_IDLE_TIMEOUT: TimeDelta = TimeDelta::hours(24);

/// Activity is written at most this often per session.
pub const SESSION_TOUCH_EVERY: TimeDelta = TimeDelta::minutes(5);

/// Default ceiling of sign-ins in progress across all users.
pub const DEFAULT_MAX_PENDING_SIGN_INS: u64 = 10_000;

fn map_provider_error(error: IdentityProviderError) -> AppError {
    match error {
        IdentityProviderError::Unavailable(detail) => {
            tracing::warn!(%detail, "identity provider unavailable");
            AppError::Unavailable(ErrorCode::SignInUnavailable)
        }
        IdentityProviderError::Rejected(detail) => {
            tracing::warn!(%detail, "identity verification failed");
            AppError::Business(ErrorCode::SignInFailed)
        }
    }
}
