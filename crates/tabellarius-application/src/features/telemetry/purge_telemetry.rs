use std::sync::Arc;

use chrono::Months;

use crate::AppError;
use crate::common::clock::Clock;
use crate::common::telemetry::{RETENTION_MONTHS, SESSION_RETENTION_DAYS, TelemetryStore};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PurgeTelemetryResponse {
    pub sessions: u64,
    pub installs: u64,
}

/// Daily retention job: sessions older than 90 days, installs not seen for 13 months.
pub struct PurgeTelemetryHandler {
    store: Arc<dyn TelemetryStore>,
    clock: Arc<dyn Clock>,
}

impl PurgeTelemetryHandler {
    pub fn new(store: Arc<dyn TelemetryStore>, clock: Arc<dyn Clock>) -> Self {
        Self { store, clock }
    }

    pub async fn execute(&self) -> Result<PurgeTelemetryResponse, AppError> {
        let now = self.clock.now();
        let installs_before = now
            .checked_sub_months(Months::new(RETENTION_MONTHS))
            .unwrap_or(now);
        let sessions_before = now - chrono::TimeDelta::days(SESSION_RETENTION_DAYS);
        let (sessions, installs) = self.store.purge(sessions_before, installs_before).await?;
        Ok(PurgeTelemetryResponse { sessions, installs })
    }
}
