use std::collections::HashSet;
use std::sync::Arc;

use uuid::Uuid;

use crate::common::clock::Clock;
use crate::common::ports::UserRepository;
use crate::common::telemetry::{TelemetryStats, TelemetryStore};
use crate::{AppError, ErrorCode};

/// Who may read usage statistics: users whose provider subject (sub claim) is listed, or whose
/// *verified* email is listed. Both lists empty = nobody (default deny). Checked on every
/// request against the stored user (refreshed at each sign-in).
#[derive(Debug, Clone, Default)]
pub struct AdminPolicy {
    emails: HashSet<String>,
    subjects: HashSet<String>,
}

fn normalized<I: IntoIterator<Item = S>, S: AsRef<str>>(
    values: I,
    lowercase: bool,
) -> HashSet<String> {
    values
        .into_iter()
        .map(|v| {
            let v = v.as_ref().trim();
            if lowercase {
                v.to_ascii_lowercase()
            } else {
                v.to_owned()
            }
        })
        .filter(|v| !v.is_empty())
        .collect()
}

impl AdminPolicy {
    pub fn new<I: IntoIterator<Item = S>, S: AsRef<str>>(emails: I) -> Self {
        Self {
            emails: normalized(emails, true),
            subjects: HashSet::new(),
        }
    }

    /// Adds the ADMIN_SUBS allow-list (case-insensitive, for GUID subjects).
    pub fn with_subjects<I: IntoIterator<Item = S>, S: AsRef<str>>(mut self, subjects: I) -> Self {
        self.subjects = normalized(subjects, true);
        self
    }

    pub fn allows(&self, email: Option<&str>, email_verified: bool) -> bool {
        email_verified
            && email.is_some_and(|e| self.emails.contains(&e.trim().to_ascii_lowercase()))
    }

    pub fn allows_user(&self, subject: &str, email: Option<&str>, email_verified: bool) -> bool {
        self.subjects.contains(&subject.trim().to_ascii_lowercase())
            || self.allows(email, email_verified)
    }
}

#[derive(Debug, Clone)]
pub struct GetUsageStatsRequest {
    pub user_id: Uuid,
}

pub struct GetUsageStatsHandler {
    store: Arc<dyn TelemetryStore>,
    users: Arc<dyn UserRepository>,
    policy: AdminPolicy,
    clock: Arc<dyn Clock>,
}

impl GetUsageStatsHandler {
    pub fn new(
        store: Arc<dyn TelemetryStore>,
        users: Arc<dyn UserRepository>,
        policy: AdminPolicy,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            store,
            users,
            policy,
            clock,
        }
    }

    pub async fn execute(&self, request: GetUsageStatsRequest) -> Result<TelemetryStats, AppError> {
        let user = self
            .users
            .find_by_id(request.user_id)
            .await?
            .ok_or(AppError::Unauthorized(ErrorCode::Unauthorized))?;
        if !self
            .policy
            .allows_user(&user.subject, user.email.as_deref(), user.email_verified)
        {
            return Err(AppError::Forbidden(ErrorCode::AdminOnly));
        }
        Ok(self.store.stats(self.clock.now()).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_requires_a_listed_verified_email() {
        let policy = AdminPolicy::new(["ADMIN@example.com", " "]);
        assert!(policy.allows(Some("admin@example.com"), true));
        assert!(!policy.allows(Some("admin@example.com"), false));
        assert!(!policy.allows(Some("someone@example.com"), true));
        assert!(!policy.allows(None, true));
        assert!(!AdminPolicy::default().allows(Some("admin@example.com"), true));
        let by_sub = AdminPolicy::default().with_subjects(["6F1D3C2A-8B7E-4F5A-9C0D-1E2F3A4B5C6D"]);
        assert!(by_sub.allows_user("6f1d3c2a-8b7e-4f5a-9c0d-1e2f3a4b5c6d", None, false));
        assert!(!by_sub.allows_user("7f1d3c2a-8b7e-4f5a-9c0d-1e2f3a4b5c6d", None, false));
    }
}
