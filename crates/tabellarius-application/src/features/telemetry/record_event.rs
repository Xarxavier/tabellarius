use std::sync::Arc;

use serde::Deserialize;
use uuid::Uuid;

use super::validation::{is_semver, is_valid_os};
use crate::common::clock::Clock;
use crate::common::telemetry::{
    RecordOutcome, TelemetryEvent, TelemetryEventKind, TelemetryLimits, TelemetryStore,
};
use crate::{AppError, ErrorCode};

/// The request body: exactly the five fields the client sends. Unknown fields are refused.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordEventRequest {
    pub install_id: String,
    pub session_id: String,
    pub event: String,
    pub version: String,
    pub os: String,
}

fn invalid() -> AppError {
    AppError::Business(ErrorCode::InvalidTelemetryEvent)
}

fn parse_id(value: &str) -> Result<Uuid, AppError> {
    match Uuid::parse_str(value.trim()) {
        Ok(id) if !id.is_nil() => Ok(id),
        _ => Err(invalid()),
    }
}

impl RecordEventRequest {
    pub fn validate(&self) -> Result<TelemetryEvent, AppError> {
        let kind = TelemetryEventKind::parse(&self.event).ok_or_else(invalid)?;
        let version = self.version.trim();
        let os = self.os.trim();
        if !is_semver(version) || !is_valid_os(os) {
            return Err(invalid());
        }
        Ok(TelemetryEvent {
            install_id: parse_id(&self.install_id)?,
            session_id: parse_id(&self.session_id)?,
            kind,
            version: version.to_owned(),
            os: os.to_owned(),
        })
    }
}

pub struct RecordEventHandler {
    store: Arc<dyn TelemetryStore>,
    clock: Arc<dyn Clock>,
    limits: TelemetryLimits,
}

impl RecordEventHandler {
    pub fn new(
        store: Arc<dyn TelemetryStore>,
        clock: Arc<dyn Clock>,
        limits: TelemetryLimits,
    ) -> Self {
        Self {
            store,
            clock,
            limits,
        }
    }

    pub async fn execute(&self, request: RecordEventRequest) -> Result<(), AppError> {
        let event = request.validate()?;
        match self
            .store
            .record(&event, self.clock.now(), self.limits)
            .await?
        {
            // Ignored events are answered like successes: no signal for abusers.
            RecordOutcome::Recorded | RecordOutcome::Ignored => Ok(()),
            RecordOutcome::SessionOwnedByAnotherInstall => {
                Err(AppError::Conflict(ErrorCode::TelemetrySessionConflict))
            }
        }
    }
}
