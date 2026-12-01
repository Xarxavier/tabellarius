//! In-memory implementations of the persistence ports (`DB_PROVIDER=InMemory`).
//! Data is lost on restart: for local development and tests only.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tabellarius_application::common::entities::{LoginAttempt, Session, User};
use tabellarius_application::common::ports::{
    DatabaseHealth, LoginAttemptStore, PortError, SessionStore, UserRepository, VerifiedIdentity,
};
use tabellarius_application::common::telemetry::{
    ACTIVE_WINDOW_MINUTES, DailyOpens, RECENT_SESSIONS, RecentSession, RecordOutcome, SessionState,
    TelemetryEvent, TelemetryEventKind, TelemetryLimits, TelemetryStats, TelemetryStore,
    VersionCount, opens_days, session_state, short_install_id,
};
use uuid::Uuid;

#[derive(Default)]
struct State {
    users: HashMap<Uuid, User>,
    sessions: HashMap<String, Session>,
    login_attempts: HashMap<String, LoginAttempt>,
    installs: HashMap<Uuid, InstallRow>,
    telemetry_sessions: HashMap<Uuid, TelemetrySessionRow>,
}

struct InstallRow {
    first_seen_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    version: String,
}

struct TelemetrySessionRow {
    install_id: Uuid,
    version: String,
    os: String,
    opened_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    closed_at: Option<DateTime<Utc>>,
}

/// One store implementing every persistence port, like a single database.
#[derive(Default)]
pub struct InMemoryDatabase {
    state: Mutex<State>,
}

impl InMemoryDatabase {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock cannot leave these maps half-updated.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl UserRepository for InMemoryDatabase {
    async fn upsert_from_identity(
        &self,
        identity: &VerifiedIdentity,
        new_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<User, PortError> {
        let mut state = self.state();
        let existing = state
            .users
            .values_mut()
            .find(|user| user.subject == identity.subject);
        let user = match existing {
            Some(user) => {
                user.email.clone_from(&identity.email);
                user.email_verified = identity.email_verified;
                user.display_name.clone_from(&identity.name);
                user.updated_at = now;
                user.last_sign_in_at = now;
                user.clone()
            }
            None => {
                let user = User {
                    id: new_id,
                    subject: identity.subject.clone(),
                    email: identity.email.clone(),
                    email_verified: identity.email_verified,
                    display_name: identity.name.clone(),
                    created_at: now,
                    updated_at: now,
                    last_sign_in_at: now,
                };
                state.users.insert(user.id, user.clone());
                user
            }
        };
        Ok(user)
    }

    async fn find_by_id(&self, id: Uuid) -> Result<Option<User>, PortError> {
        Ok(self.state().users.get(&id).cloned())
    }
}

#[async_trait]
impl SessionStore for InMemoryDatabase {
    async fn create(&self, session: &Session) -> Result<(), PortError> {
        self.state()
            .sessions
            .insert(session.token_hash.clone(), session.clone());
        Ok(())
    }

    async fn find_active(
        &self,
        token_hash: &str,
        now: DateTime<Utc>,
        idle_since: DateTime<Utc>,
    ) -> Result<Option<Session>, PortError> {
        Ok(self
            .state()
            .sessions
            .get(token_hash)
            .filter(|session| session.expires_at > now && session.last_seen_at >= idle_since)
            .cloned())
    }

    async fn touch(&self, token_hash: &str, now: DateTime<Utc>) -> Result<(), PortError> {
        if let Some(session) = self.state().sessions.get_mut(token_hash) {
            session.last_seen_at = now;
        }
        Ok(())
    }

    async fn delete(&self, token_hash: &str) -> Result<(), PortError> {
        self.state().sessions.remove(token_hash);
        Ok(())
    }

    async fn delete_expired(
        &self,
        now: DateTime<Utc>,
        idle_since: DateTime<Utc>,
    ) -> Result<u64, PortError> {
        let mut state = self.state();
        let before = state.sessions.len();
        state
            .sessions
            .retain(|_, session| session.expires_at > now && session.last_seen_at >= idle_since);
        Ok((before - state.sessions.len()) as u64)
    }
}

#[async_trait]
impl LoginAttemptStore for InMemoryDatabase {
    async fn create(&self, attempt: &LoginAttempt) -> Result<(), PortError> {
        self.state()
            .login_attempts
            .insert(attempt.state_hash.clone(), attempt.clone());
        Ok(())
    }

    async fn take(
        &self,
        state_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<LoginAttempt>, PortError> {
        Ok(self
            .state()
            .login_attempts
            .remove(state_hash)
            .filter(|attempt| attempt.expires_at > now))
    }

    async fn delete_expired(&self, now: DateTime<Utc>) -> Result<u64, PortError> {
        let mut state = self.state();
        let before = state.login_attempts.len();
        state
            .login_attempts
            .retain(|_, attempt| attempt.expires_at > now);
        Ok((before - state.login_attempts.len()) as u64)
    }

    async fn count_active(&self, now: DateTime<Utc>) -> Result<u64, PortError> {
        Ok(self
            .state()
            .login_attempts
            .values()
            .filter(|a| a.expires_at > now)
            .count() as u64)
    }
}

#[async_trait]
impl DatabaseHealth for InMemoryDatabase {
    async fn ping(&self) -> Result<(), PortError> {
        Ok(())
    }
}

#[async_trait]
impl TelemetryStore for InMemoryDatabase {
    async fn record(
        &self,
        event: &TelemetryEvent,
        now: DateTime<Utc>,
        limits: TelemetryLimits,
    ) -> Result<RecordOutcome, PortError> {
        let mut state = self.state();
        if let Some(session) = state.telemetry_sessions.get(&event.session_id)
            && session.install_id != event.install_id
        {
            return Ok(RecordOutcome::SessionOwnedByAnotherInstall);
        }
        if event.kind != TelemetryEventKind::Open {
            // Heartbeat/close only touch a session (and install) that an open created.
            let Some(session) = state.telemetry_sessions.get_mut(&event.session_id) else {
                return Ok(RecordOutcome::Ignored);
            };
            session.last_seen_at = now;
            if event.kind == TelemetryEventKind::Close {
                session.closed_at = Some(now);
            }
            if let Some(install) = state.installs.get_mut(&event.install_id) {
                install.last_seen_at = now;
            }
            return Ok(RecordOutcome::Recorded);
        }
        if !state.installs.contains_key(&event.install_id) {
            let hour_ago = now - chrono::TimeDelta::hours(1);
            let recent = state
                .installs
                .values()
                .filter(|i| i.first_seen_at >= hour_ago)
                .count();
            if recent >= limits.max_new_installs_per_hour as usize {
                return Ok(RecordOutcome::Ignored);
            }
        }
        let install = state
            .installs
            .entry(event.install_id)
            .or_insert(InstallRow {
                first_seen_at: now,
                last_seen_at: now,
                version: event.version.clone(),
            });
        install.last_seen_at = now;
        install.version.clone_from(&event.version);
        let session =
            state
                .telemetry_sessions
                .entry(event.session_id)
                .or_insert(TelemetrySessionRow {
                    install_id: event.install_id,
                    version: event.version.clone(),
                    os: event.os.clone(),
                    opened_at: now,
                    last_seen_at: now,
                    closed_at: None,
                });
        session.last_seen_at = now;
        session.version.clone_from(&event.version);
        session.os.clone_from(&event.os);
        Ok(RecordOutcome::Recorded)
    }

    async fn stats(&self, now: DateTime<Utc>) -> Result<TelemetryStats, PortError> {
        let state = self.state();
        let active_since = now - chrono::TimeDelta::minutes(ACTIVE_WINDOW_MINUTES);
        let open: Vec<&TelemetrySessionRow> = state
            .telemetry_sessions
            .values()
            .filter(|s| s.closed_at.is_none() && s.last_seen_at >= active_since)
            .collect();
        let active_now = open
            .iter()
            .map(|s| s.install_id)
            .collect::<std::collections::HashSet<_>>()
            .len() as i64;
        let seen_since = |days: i64| {
            state
                .installs
                .values()
                .filter(|i| i.last_seen_at >= now - chrono::TimeDelta::days(days))
                .count() as i64
        };
        let mut versions: HashMap<&str, i64> = HashMap::new();
        for install in state
            .installs
            .values()
            .filter(|i| i.last_seen_at >= now - chrono::TimeDelta::days(30))
        {
            *versions.entry(install.version.as_str()).or_default() += 1;
        }
        let mut versions: Vec<VersionCount> = versions
            .into_iter()
            .map(|(version, installs)| VersionCount {
                version: version.to_owned(),
                installs,
            })
            .collect();
        versions.sort_by(|a, b| {
            b.installs
                .cmp(&a.installs)
                .then_with(|| a.version.cmp(&b.version))
        });
        let mut recent: Vec<_> = state.telemetry_sessions.values().collect();
        recent.sort_by_key(|s| std::cmp::Reverse(s.last_seen_at));
        let recent_sessions = recent
            .into_iter()
            .take(RECENT_SESSIONS)
            .map(|s| {
                let state = session_state(s.closed_at, s.last_seen_at, now);
                RecentSession {
                    install_id: short_install_id(s.install_id),
                    version: s.version.clone(),
                    os: s.os.clone(),
                    opened_at: s.opened_at,
                    last_seen_at: s.last_seen_at,
                    closed_at: s.closed_at,
                    active: state == SessionState::Open,
                    state,
                }
            })
            .collect();
        Ok(TelemetryStats {
            active_now,
            active_sessions: open.len() as i64,
            total_installs: state.installs.len() as i64,
            active_installs_24h: seen_since(1),
            active_installs_7d: seen_since(7),
            new_installs_7d: state
                .installs
                .values()
                .filter(|i| i.first_seen_at >= now - chrono::TimeDelta::days(7))
                .count() as i64,
            versions,
            opens_per_day: opens_days(now)
                .into_iter()
                .map(|day| DailyOpens {
                    date: day.to_string(),
                    sessions: state
                        .telemetry_sessions
                        .values()
                        .filter(|s| s.opened_at.date_naive() == day)
                        .count() as i64,
                })
                .collect(),
            recent_sessions,
        })
    }

    async fn purge(
        &self,
        sessions_before: DateTime<Utc>,
        installs_before: DateTime<Utc>,
    ) -> Result<(u64, u64), PortError> {
        let mut state = self.state();
        let sessions = state.telemetry_sessions.len();
        state
            .telemetry_sessions
            .retain(|_, s| s.last_seen_at >= sessions_before);
        let installs = state.installs.len();
        state
            .installs
            .retain(|_, i| i.last_seen_at >= installs_before);
        // Sessions of removed installs go with them (foreign key cascade in Postgres).
        let remaining: std::collections::HashSet<Uuid> = state.installs.keys().copied().collect();
        state
            .telemetry_sessions
            .retain(|_, s| remaining.contains(&s.install_id));
        Ok((
            (sessions - state.telemetry_sessions.len()) as u64,
            (installs - state.installs.len()) as u64,
        ))
    }
}
