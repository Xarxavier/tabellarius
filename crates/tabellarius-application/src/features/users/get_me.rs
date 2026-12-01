use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::common::ports::UserRepository;
use crate::{AppError, ErrorCode};

#[derive(Debug, Clone)]
pub struct GetMeRequest {
    /// Always the authenticated user; never taken from the request body.
    pub user_id: Uuid,
}

/// `Me` in the API contract (docs/ARCHITECTURE.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetMeResponse {
    pub id: Uuid,
    pub email: Option<String>,
    pub email_verified: bool,
    pub display_name: Option<String>,
    pub created_at: DateTime<Utc>,
}

pub struct GetMeHandler {
    users: Arc<dyn UserRepository>,
}

impl GetMeHandler {
    pub fn new(users: Arc<dyn UserRepository>) -> Self {
        Self { users }
    }

    pub async fn execute(&self, request: GetMeRequest) -> Result<GetMeResponse, AppError> {
        let user = self
            .users
            .find_by_id(request.user_id)
            .await?
            .ok_or(AppError::NotFound(ErrorCode::UserNotFound))?;
        Ok(GetMeResponse {
            id: user.id,
            email: user.email,
            email_verified: user.email_verified,
            display_name: user.display_name,
            created_at: user.created_at,
        })
    }
}
