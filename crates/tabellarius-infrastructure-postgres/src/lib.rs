//! PostgreSQL adapters for the persistence ports.
//!
//! The schema is owned by the plain SQL scripts in `migrations/` (schema `tabellarius`),
//! embedded at compile time and applied at startup by [`PostgresDatabase::migrate`]. Scripts are
//! frozen once committed (sqlx records their checksums and refuses an edited one) and written
//! to be idempotent. Queries are plain runtime SQL: no database is needed to build.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::FromRow;
pub use sqlx::postgres::PgSslMode;
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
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

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Connection settings, from configuration.
#[derive(Debug, Clone)]
pub struct PostgresSettings {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password: String,
    /// TLS to the database (`DB_SSLMODE`): disable, prefer, require, verify-ca, verify-full.
    pub ssl_mode: PgSslMode,
}

/// Parses `DB_SSLMODE`. Default: `disable` for a loopback host or a Unix socket, `prefer`
/// otherwise (use `verify-full` for a database reached over a network).
pub fn ssl_mode_for(host: &str, value: Option<&str>) -> Result<PgSslMode, String> {
    match value.map(str::trim) {
        None | Some("") => {
            let local = matches!(host, "localhost" | "127.0.0.1" | "::1") || host.starts_with('/');
            Ok(if local {
                PgSslMode::Disable
            } else {
                PgSslMode::Prefer
            })
        }
        Some("disable") => Ok(PgSslMode::Disable),
        Some("prefer") => Ok(PgSslMode::Prefer),
        Some("require") => Ok(PgSslMode::Require),
        Some("verify-ca") => Ok(PgSslMode::VerifyCa),
        Some("verify-full") => Ok(PgSslMode::VerifyFull),
        Some(other) => Err(format!(
            "DB_SSLMODE must be disable, prefer, require, verify-ca or verify-full, not {other:?}"
        )),
    }
}

#[derive(Clone)]
pub struct PostgresDatabase {
    pool: PgPool,
}

impl PostgresDatabase {
    /// Creates a lazy pool: the site starts even while the database is down (`/health` says so).
    pub fn connect_lazy(settings: &PostgresSettings) -> Self {
        let options = PgConnectOptions::new()
            .host(&settings.host)
            .port(settings.port)
            .database(&settings.database)
            .username(&settings.user)
            .password(&settings.password)
            .ssl_mode(settings.ssl_mode)
            .application_name("tabellarius");
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_lazy_with(options);
        Self { pool }
    }

    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Applies pending migrations.
    pub async fn migrate(&self) -> Result<(), PortError> {
        MIGRATOR.run(&self.pool).await.map_err(PortError::new)
    }
}

#[derive(FromRow)]
struct UserRow {
    id: Uuid,
    subject: String,
    email: Option<String>,
    email_verified: bool,
    display_name: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    last_sign_in_at: DateTime<Utc>,
}

impl From<UserRow> for User {
    fn from(row: UserRow) -> Self {
        Self {
            id: row.id,
            subject: row.subject,
            email: row.email,
            email_verified: row.email_verified,
            display_name: row.display_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
            last_sign_in_at: row.last_sign_in_at,
        }
    }
}

#[derive(FromRow)]
struct SessionRow {
    token_hash: String,
    user_id: Uuid,
    csrf_token: String,
    id_token_hint: Option<String>,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
}

impl From<SessionRow> for Session {
    fn from(row: SessionRow) -> Self {
        Self {
            token_hash: row.token_hash,
            user_id: row.user_id,
            csrf_token: row.csrf_token,
            id_token_hint: row.id_token_hint,
            created_at: row.created_at,
            expires_at: row.expires_at,
            last_seen_at: row.last_seen_at,
        }
    }
}

#[derive(FromRow)]
struct LoginAttemptRow {
    state_hash: String,
    nonce: String,
    pkce_verifier: String,
    return_url: String,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

impl From<LoginAttemptRow> for LoginAttempt {
    fn from(row: LoginAttemptRow) -> Self {
        Self {
            state_hash: row.state_hash,
            nonce: row.nonce,
            pkce_verifier: row.pkce_verifier,
            return_url: row.return_url,
            created_at: row.created_at,
            expires_at: row.expires_at,
        }
    }
}

#[async_trait]
impl UserRepository for PostgresDatabase {
    async fn upsert_from_identity(
        &self,
        identity: &VerifiedIdentity,
        new_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<User, PortError> {
        // One statement, so two first sign-ins racing for the same subject cannot both insert.
        sqlx::query_as::<_, UserRow>(
            "insert into tabellarius.users
                 (id, subject, email, email_verified, display_name, created_at, updated_at, last_sign_in_at)
             values ($1, $2, $3, $4, $5, $6, $6, $6)
             on conflict (subject) do update set
                 email = excluded.email,
                 email_verified = excluded.email_verified,
                 display_name = excluded.display_name,
                 updated_at = excluded.updated_at,
                 last_sign_in_at = excluded.last_sign_in_at
             returning id, subject, email, email_verified, display_name, created_at, updated_at, last_sign_in_at",
        )
        .bind(new_id)
        .bind(&identity.subject)
        .bind(&identity.email)
        .bind(identity.email_verified)
        .bind(&identity.name)
        .bind(now)
        .fetch_one(&self.pool)
        .await
        .map(Into::into)
        .map_err(PortError::new)
    }

    async fn find_by_id(&self, id: Uuid) -> Result<Option<User>, PortError> {
        sqlx::query_as::<_, UserRow>(
            "select id, subject, email, email_verified, display_name, created_at, updated_at, last_sign_in_at
             from tabellarius.users where id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map(|row| row.map(Into::into))
        .map_err(PortError::new)
    }
}

#[async_trait]
impl SessionStore for PostgresDatabase {
    async fn create(&self, session: &Session) -> Result<(), PortError> {
        sqlx::query(
            "insert into tabellarius.sessions
                 (token_hash, user_id, csrf_token, id_token_hint, created_at, expires_at, last_seen_at)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(&session.token_hash)
        .bind(session.user_id)
        .bind(&session.csrf_token)
        .bind(&session.id_token_hint)
        .bind(session.created_at)
        .bind(session.expires_at)
        .bind(session.last_seen_at)
        .execute(&self.pool)
        .await
        .map(|_| ())
        .map_err(PortError::new)
    }

    async fn find_active(
        &self,
        token_hash: &str,
        now: DateTime<Utc>,
        idle_since: DateTime<Utc>,
    ) -> Result<Option<Session>, PortError> {
        sqlx::query_as::<_, SessionRow>(
            "select token_hash, user_id, csrf_token, id_token_hint, created_at, expires_at, last_seen_at
             from tabellarius.sessions
             where token_hash = $1 and expires_at > $2 and last_seen_at >= $3",
        )
        .bind(token_hash)
        .bind(now)
        .bind(idle_since)
        .fetch_optional(&self.pool)
        .await
        .map(|row| row.map(Into::into))
        .map_err(PortError::new)
    }

    async fn delete(&self, token_hash: &str) -> Result<(), PortError> {
        sqlx::query("delete from tabellarius.sessions where token_hash = $1")
            .bind(token_hash)
            .execute(&self.pool)
            .await
            .map(|_| ())
            .map_err(PortError::new)
    }

    async fn touch(&self, token_hash: &str, now: DateTime<Utc>) -> Result<(), PortError> {
        sqlx::query("update tabellarius.sessions set last_seen_at = $2 where token_hash = $1")
            .bind(token_hash)
            .bind(now)
            .execute(&self.pool)
            .await
            .map(|_| ())
            .map_err(PortError::new)
    }

    async fn delete_expired(
        &self,
        now: DateTime<Utc>,
        idle_since: DateTime<Utc>,
    ) -> Result<u64, PortError> {
        sqlx::query("delete from tabellarius.sessions where expires_at <= $1 or last_seen_at < $2")
            .bind(now)
            .bind(idle_since)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected())
            .map_err(PortError::new)
    }
}

#[async_trait]
impl LoginAttemptStore for PostgresDatabase {
    async fn create(&self, attempt: &LoginAttempt) -> Result<(), PortError> {
        sqlx::query(
            "insert into tabellarius.login_attempts
                 (state_hash, nonce, pkce_verifier, return_url, created_at, expires_at)
             values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(&attempt.state_hash)
        .bind(&attempt.nonce)
        .bind(&attempt.pkce_verifier)
        .bind(&attempt.return_url)
        .bind(attempt.created_at)
        .bind(attempt.expires_at)
        .execute(&self.pool)
        .await
        .map(|_| ())
        .map_err(PortError::new)
    }

    async fn take(
        &self,
        state_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<LoginAttempt>, PortError> {
        // delete ... returning: concurrent callbacks with the same state get it at most once.
        let row = sqlx::query_as::<_, LoginAttemptRow>(
            "delete from tabellarius.login_attempts where state_hash = $1
             returning state_hash, nonce, pkce_verifier, return_url, created_at, expires_at",
        )
        .bind(state_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(PortError::new)?;
        Ok(row
            .map(LoginAttempt::from)
            .filter(|attempt| attempt.expires_at > now))
    }

    async fn delete_expired(&self, now: DateTime<Utc>) -> Result<u64, PortError> {
        sqlx::query("delete from tabellarius.login_attempts where expires_at <= $1")
            .bind(now)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected())
            .map_err(PortError::new)
    }

    async fn count_active(&self, now: DateTime<Utc>) -> Result<u64, PortError> {
        sqlx::query_scalar::<_, i64>(
            "select count(*) from tabellarius.login_attempts where expires_at > $1",
        )
        .bind(now)
        .fetch_one(&self.pool)
        .await
        .map(|n| n.max(0) as u64)
        .map_err(PortError::new)
    }
}

#[async_trait]
impl DatabaseHealth for PostgresDatabase {
    async fn ping(&self) -> Result<(), PortError> {
        sqlx::query("select 1")
            .execute(&self.pool)
            .await
            .map(|_| ())
            .map_err(PortError::new)
    }
}

#[derive(FromRow)]
struct RecentSessionRow {
    install_id: Uuid,
    version: String,
    os: String,
    opened_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    closed_at: Option<DateTime<Utc>>,
}

#[derive(FromRow)]
struct CountsRow {
    active_now: i64,
    active_sessions: i64,
    total_installs: i64,
    active_installs_24h: i64,
    active_installs_7d: i64,
    new_installs_7d: i64,
}

#[async_trait]
impl TelemetryStore for PostgresDatabase {
    async fn record(
        &self,
        event: &TelemetryEvent,
        now: DateTime<Utc>,
        limits: TelemetryLimits,
    ) -> Result<RecordOutcome, PortError> {
        let mut tx = self.pool.begin().await.map_err(PortError::new)?;

        if event.kind != TelemetryEventKind::Open {
            // Heartbeat/close only update a session an `open` created, for the same install.
            let close = event.kind == TelemetryEventKind::Close;
            let updated = sqlx::query(
                "update tabellarius.telemetry_sessions set
                     last_seen_at = $3,
                     closed_at = case when $4 then $3 else closed_at end
                 where session_id = $1 and install_id = $2",
            )
            .bind(event.session_id)
            .bind(event.install_id)
            .bind(now)
            .bind(close)
            .execute(&mut *tx)
            .await
            .map_err(PortError::new)?
            .rows_affected();
            if updated == 0 {
                let owned_elsewhere = sqlx::query_scalar::<_, bool>(
                    "select exists(select 1 from tabellarius.telemetry_sessions where session_id = $1)",
                )
                .bind(event.session_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(PortError::new)?;
                tx.rollback().await.map_err(PortError::new)?;
                return Ok(if owned_elsewhere {
                    RecordOutcome::SessionOwnedByAnotherInstall
                } else {
                    RecordOutcome::Ignored
                });
            }
            sqlx::query(
                "update tabellarius.telemetry_installs set last_seen_at = $2 where install_id = $1",
            )
            .bind(event.install_id)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(PortError::new)?;
            tx.commit().await.map_err(PortError::new)?;
            return Ok(RecordOutcome::Recorded);
        }

        // New installs are capped per rolling hour (best effort under concurrency).
        let known = sqlx::query_scalar::<_, bool>(
            "select exists(select 1 from tabellarius.telemetry_installs where install_id = $1)",
        )
        .bind(event.install_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(PortError::new)?;
        if !known {
            let recent = sqlx::query_scalar::<_, i64>(
                "select count(*) from tabellarius.telemetry_installs where first_seen_at >= $1",
            )
            .bind(now - chrono::TimeDelta::hours(1))
            .fetch_one(&mut *tx)
            .await
            .map_err(PortError::new)?;
            if recent >= i64::from(limits.max_new_installs_per_hour) {
                tx.rollback().await.map_err(PortError::new)?;
                return Ok(RecordOutcome::Ignored);
            }
        }

        // Single-statement upserts: concurrent first events for the same install or session
        // cannot both insert (ON CONFLICT resolves the race inside the database).
        sqlx::query(
            "insert into tabellarius.telemetry_installs (install_id, first_seen_at, last_seen_at, version, os)
             values ($1, $2, $2, $3, $4)
             on conflict (install_id) do update set
                 last_seen_at = excluded.last_seen_at,
                 version = excluded.version,
                 os = excluded.os",
        )
        .bind(event.install_id)
        .bind(now)
        .bind(&event.version)
        .bind(&event.os)
        .execute(&mut *tx)
        .await
        .map_err(PortError::new)?;

        // The update only applies to a session of the same install; otherwise no row returns.
        let updated = sqlx::query_scalar::<_, Uuid>(
            "insert into tabellarius.telemetry_sessions
                 (session_id, install_id, version, os, opened_at, last_seen_at, closed_at)
             values ($1, $2, $3, $4, $5, $5, null)
             on conflict (session_id) do update set
                 last_seen_at = excluded.last_seen_at,
                 version = excluded.version,
                 os = excluded.os
             where telemetry_sessions.install_id = excluded.install_id
             returning session_id",
        )
        .bind(event.session_id)
        .bind(event.install_id)
        .bind(&event.version)
        .bind(&event.os)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await
        .map_err(PortError::new)?;

        if updated.is_none() {
            tx.rollback().await.map_err(PortError::new)?;
            return Ok(RecordOutcome::SessionOwnedByAnotherInstall);
        }
        tx.commit().await.map_err(PortError::new)?;
        Ok(RecordOutcome::Recorded)
    }

    async fn stats(&self, now: DateTime<Utc>) -> Result<TelemetryStats, PortError> {
        let active_since = now - chrono::TimeDelta::minutes(ACTIVE_WINDOW_MINUTES);
        let counts = sqlx::query_as::<_, CountsRow>(
            "select
                 (select count(distinct install_id) from tabellarius.telemetry_sessions
                    where closed_at is null and last_seen_at >= $2) as active_now,
                 (select count(*) from tabellarius.telemetry_sessions
                    where closed_at is null and last_seen_at >= $2) as active_sessions,
                 (select count(*) from tabellarius.telemetry_installs) as total_installs,
                 (select count(*) from tabellarius.telemetry_installs where last_seen_at >= $1 - interval '24 hours') as active_installs_24h,
                 (select count(*) from tabellarius.telemetry_installs where last_seen_at >= $1 - interval '7 days') as active_installs_7d,
                 (select count(*) from tabellarius.telemetry_installs where first_seen_at >= $1 - interval '7 days') as new_installs_7d",
        )
        .bind(now)
        .bind(active_since)
        .fetch_one(&self.pool)
        .await
        .map_err(PortError::new)?;

        let versions = sqlx::query_as::<_, (String, i64)>(
            "select version, count(*) from tabellarius.telemetry_installs
             where last_seen_at >= $1 - interval '30 days'
             group by version order by count(*) desc, version",
        )
        .bind(now)
        .fetch_all(&self.pool)
        .await
        .map_err(PortError::new)?
        .into_iter()
        .map(|(version, installs)| VersionCount { version, installs })
        .collect();

        let days = opens_days(now);
        let first_day = days[0];
        let counted: std::collections::HashMap<chrono::NaiveDate, i64> = sqlx::query_as::<_, (chrono::NaiveDate, i64)>(
            "select (opened_at at time zone 'UTC')::date as day, count(*) from tabellarius.telemetry_sessions
             where opened_at >= ($1::date)::timestamp at time zone 'UTC'
             group by day",
        )
        .bind(first_day)
        .fetch_all(&self.pool)
        .await
        .map_err(PortError::new)?
        .into_iter()
        .collect();
        let opens_per_day = days
            .into_iter()
            .map(|day| DailyOpens {
                date: day.to_string(),
                sessions: counted.get(&day).copied().unwrap_or(0),
            })
            .collect();

        let recent_sessions = sqlx::query_as::<_, RecentSessionRow>(
            "select install_id, version, os, opened_at, last_seen_at, closed_at
             from tabellarius.telemetry_sessions order by last_seen_at desc limit $1",
        )
        .bind(RECENT_SESSIONS as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(PortError::new)?
        .into_iter()
        .map(|s| {
            let state = session_state(s.closed_at, s.last_seen_at, now);
            RecentSession {
                install_id: short_install_id(s.install_id),
                version: s.version,
                os: s.os,
                opened_at: s.opened_at,
                last_seen_at: s.last_seen_at,
                closed_at: s.closed_at,
                active: state == SessionState::Open,
                state,
            }
        })
        .collect();

        Ok(TelemetryStats {
            active_now: counts.active_now,
            active_sessions: counts.active_sessions,
            total_installs: counts.total_installs,
            active_installs_24h: counts.active_installs_24h,
            active_installs_7d: counts.active_installs_7d,
            new_installs_7d: counts.new_installs_7d,
            versions,
            opens_per_day,
            recent_sessions,
        })
    }

    async fn purge(
        &self,
        sessions_before: DateTime<Utc>,
        installs_before: DateTime<Utc>,
    ) -> Result<(u64, u64), PortError> {
        let sessions =
            sqlx::query("delete from tabellarius.telemetry_sessions where last_seen_at < $1")
                .bind(sessions_before)
                .execute(&self.pool)
                .await
                .map_err(PortError::new)?
                .rows_affected();
        // Sessions of deleted installs go with them (on delete cascade); they are older than
        // the session cutoff anyway, so they were already counted above.
        let installs =
            sqlx::query("delete from tabellarius.telemetry_installs where last_seen_at < $1")
                .bind(installs_before)
                .execute(&self.pool)
                .await
                .map_err(PortError::new)?
                .rows_affected();
        Ok((sessions, installs))
    }
}
