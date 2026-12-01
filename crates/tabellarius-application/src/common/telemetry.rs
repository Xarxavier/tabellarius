//! Anonymous usage statistics sent by desktop installs (on by default, one switch to turn
//! off). Exactly five fields arrive; the server adds only its own timestamps. No IP address,
//! User-Agent, account or mail data is ever stored.
//!
//! The endpoint is public and unauthenticated, so the figures are best-effort: anyone can send
//! well-formed events. The store limits the damage: only `open` creates installs and sessions,
//! new installs per hour are capped, and old data expires.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use super::ports::PortError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TelemetryEventKind {
    Open,
    Heartbeat,
    Close,
}

impl TelemetryEventKind {
    /// Trimmed, case-insensitive.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "open" => Some(Self::Open),
            "heartbeat" => Some(Self::Heartbeat),
            "close" => Some(Self::Close),
            _ => None,
        }
    }
}

/// A validated event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryEvent {
    pub install_id: Uuid,
    pub session_id: Uuid,
    pub kind: TelemetryEventKind,
    pub version: String,
    pub os: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordOutcome {
    Recorded,
    /// Accepted but not stored: a heartbeat/close for an unknown session or install, or a new
    /// install over the hourly ceiling. Answered like a success (no feedback to abusers).
    Ignored,
    /// The session id is already used by another install.
    SessionOwnedByAnotherInstall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Open,
    Closed,
    /// No close received and no heartbeat for longer than the activity window.
    Lost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentSession {
    /// First 8 characters only.
    pub install_id: String,
    pub version: String,
    pub os: String,
    pub opened_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
    pub active: bool,
    pub state: SessionState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionCount {
    pub version: String,
    pub installs: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryStats {
    pub active_now: i64,
    pub active_sessions: i64,
    pub total_installs: i64,
    pub active_installs_24h: i64,
    pub active_installs_7d: i64,
    pub new_installs_7d: i64,
    pub versions: Vec<VersionCount>,
    /// Sessions opened per UTC day, oldest first, for the last 30 days (including days with 0).
    pub opens_per_day: Vec<DailyOpens>,
    pub recent_sessions: Vec<RecentSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyOpens {
    /// UTC date, YYYY-MM-DD.
    pub date: String,
    pub sessions: i64,
}

/// Days in the opens-per-day series.
pub const OPENS_DAYS: i64 = 30;

/// The 30 UTC dates ending today, oldest first.
pub fn opens_days(now: DateTime<Utc>) -> Vec<chrono::NaiveDate> {
    let today = now.date_naive();
    (0..OPENS_DAYS)
        .rev()
        .map(|d| today - chrono::TimeDelta::days(d))
        .collect()
}

/// A session counts as active while open and seen within this window (heartbeats are 30 min).
pub const ACTIVE_WINDOW_MINUTES: i64 = 45;
/// Sessions shown in the admin page.
pub const RECENT_SESSIONS: usize = 50;
/// Retention of install aggregates: installs not seen for this many months are deleted.
pub const RETENTION_MONTHS: u32 = 13;
/// Retention of individual sessions, in days.
pub const SESSION_RETENTION_DAYS: i64 = 90;

/// Abuse limits applied by the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelemetryLimits {
    /// New installs accepted per rolling hour; more are dropped silently.
    pub max_new_installs_per_hour: u32,
}

impl Default for TelemetryLimits {
    fn default() -> Self {
        Self {
            max_new_installs_per_hour: 1000,
        }
    }
}

#[async_trait]
pub trait TelemetryStore: Send + Sync {
    /// `open` creates or refreshes the install (subject to `limits`) and the session.
    /// `heartbeat`/`close` only update a known session of the same install (`close` sets
    /// `closed_at`); unknown ones are ignored. Server time only.
    async fn record(
        &self,
        event: &TelemetryEvent,
        now: DateTime<Utc>,
        limits: TelemetryLimits,
    ) -> Result<RecordOutcome, PortError>;
    async fn stats(&self, now: DateTime<Utc>) -> Result<TelemetryStats, PortError>;
    /// Deletes sessions last seen before `sessions_before` and installs last seen before
    /// `installs_before` (with their sessions); returns (sessions, installs).
    async fn purge(
        &self,
        sessions_before: DateTime<Utc>,
        installs_before: DateTime<Utc>,
    ) -> Result<(u64, u64), PortError>;
}

/// The state of a session at `now`.
pub fn session_state(
    closed_at: Option<DateTime<Utc>>,
    last_seen_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> SessionState {
    if closed_at.is_some() {
        SessionState::Closed
    } else if now - last_seen_at <= chrono::TimeDelta::minutes(ACTIVE_WINDOW_MINUTES) {
        SessionState::Open
    } else {
        SessionState::Lost
    }
}

/// First 8 characters of an install id, for display.
pub fn short_install_id(id: Uuid) -> String {
    id.simple().to_string()[..8].to_owned()
}
