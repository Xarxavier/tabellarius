//! Usage-statistics use cases over the in-memory adapters: validation, upserts, retention,
//! aggregation and admin authorization.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, TimeDelta, TimeZone as _, Utc};
use tabellarius_application::ErrorCode;
use tabellarius_application::common::clock::Clock;
use tabellarius_application::common::ports::{UserRepository as _, VerifiedIdentity};
use tabellarius_application::common::telemetry::{
    SessionState, TelemetryLimits, TelemetryStore as _,
};
use tabellarius_application::features::telemetry::get_usage_stats::{
    AdminPolicy, GetUsageStatsHandler, GetUsageStatsRequest,
};
use tabellarius_application::features::telemetry::purge_telemetry::PurgeTelemetryHandler;
use tabellarius_application::features::telemetry::record_event::{
    RecordEventHandler, RecordEventRequest,
};
use tabellarius_infrastructure_memory::InMemoryDatabase;
use uuid::Uuid;

struct ManualClock(Mutex<DateTime<Utc>>);

impl ManualClock {
    fn set(&self, t: DateTime<Utc>) {
        *self.0.lock().unwrap() = t;
    }
    fn advance(&self, d: TimeDelta) {
        *self.0.lock().unwrap() += d;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

const INSTALL_A: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
const INSTALL_B: &str = "7c9e6679-7425-40de-944b-e07fc1f90ae7";

fn request(install: &str, session: &str, event: &str) -> RecordEventRequest {
    RecordEventRequest {
        install_id: install.into(),
        session_id: session.into(),
        event: event.into(),
        version: "0.1.0".into(),
        os: "windows".into(),
    }
}

struct Fixture {
    db: Arc<InMemoryDatabase>,
    clock: Arc<ManualClock>,
    record: RecordEventHandler,
}

fn fixture() -> Fixture {
    let db = Arc::new(InMemoryDatabase::new());
    let clock = Arc::new(ManualClock(Mutex::new(
        Utc.with_ymd_and_hms(2026, 11, 18, 12, 0, 0).unwrap(),
    )));
    Fixture {
        record: RecordEventHandler::new(db.clone(), clock.clone(), TelemetryLimits::default()),
        db,
        clock,
    }
}

#[tokio::test]
async fn validates_every_field() {
    let f = fixture();
    let session = Uuid::new_v4().to_string();
    let bad = [
        RecordEventRequest {
            install_id: String::new(),
            ..request(INSTALL_A, &session, "open")
        },
        RecordEventRequest {
            install_id: Uuid::nil().to_string(),
            ..request(INSTALL_A, &session, "open")
        },
        RecordEventRequest {
            session_id: "not-a-guid".into(),
            ..request(INSTALL_A, &session, "open")
        },
        request(INSTALL_A, &session, "crash"),
        RecordEventRequest {
            version: "1.2".into(),
            ..request(INSTALL_A, &session, "open")
        },
        RecordEventRequest {
            version: format!("1.2.3-{}", "x".repeat(64)),
            ..request(INSTALL_A, &session, "open")
        },
        RecordEventRequest {
            os: "Windows 11".into(),
            ..request(INSTALL_A, &session, "open")
        },
        RecordEventRequest {
            os: "a".repeat(17),
            ..request(INSTALL_A, &session, "open")
        },
    ];
    for r in bad {
        let error = f
            .record
            .execute(r.clone())
            .await
            .expect_err(&format!("{r:?}"));
        assert_eq!(error.code(), ErrorCode::InvalidTelemetryEvent);
    }
    // Event names are trimmed and case-insensitive.
    f.record
        .execute(request(INSTALL_A, &session, "  OPEN "))
        .await
        .unwrap();
}

#[tokio::test]
async fn only_open_creates_and_a_session_cannot_change_install() {
    let f = fixture();
    let s1 = Uuid::new_v4().to_string();
    let s2 = Uuid::new_v4().to_string();
    // Heartbeat/close for unknown installs or sessions: accepted (204) but nothing is stored.
    f.record
        .execute(request(INSTALL_A, &s2, "heartbeat"))
        .await
        .unwrap();
    f.record
        .execute(request(INSTALL_B, &s2, "close"))
        .await
        .unwrap();
    assert_eq!(f.db.stats(f.clock.now()).await.unwrap().total_installs, 0);

    f.record
        .execute(request(INSTALL_A, &s1, "open"))
        .await
        .unwrap();
    f.clock.advance(TimeDelta::minutes(5));
    f.record
        .execute(request(INSTALL_A, &s1, "close"))
        .await
        .unwrap();

    let error = f
        .record
        .execute(request(INSTALL_B, &s1, "heartbeat"))
        .await
        .unwrap_err();
    assert_eq!(error.code(), ErrorCode::TelemetrySessionConflict);

    let stats = f.db.stats(f.clock.now()).await.unwrap();
    assert_eq!(stats.total_installs, 1, "only the open created an install");
    assert_eq!(stats.recent_sessions.len(), 1);
    let closed = &stats.recent_sessions[0];
    assert_eq!(closed.state, SessionState::Closed);
    assert_eq!(closed.closed_at, Some(f.clock.now()));
    assert_eq!(closed.install_id, &INSTALL_A.replace('-', "")[..8]);
}

#[tokio::test]
async fn new_installs_over_the_hourly_ceiling_are_dropped() {
    let f = fixture();
    let record = RecordEventHandler::new(
        f.db.clone(),
        f.clock.clone(),
        TelemetryLimits {
            max_new_installs_per_hour: 2,
        },
    );
    for _ in 0..5 {
        // Still answered as success (no signal to abusers).
        record
            .execute(request(
                &Uuid::new_v4().to_string(),
                &Uuid::new_v4().to_string(),
                "open",
            ))
            .await
            .unwrap();
    }
    assert_eq!(f.db.stats(f.clock.now()).await.unwrap().total_installs, 2);
    f.clock.advance(TimeDelta::minutes(61));
    record
        .execute(request(
            &Uuid::new_v4().to_string(),
            &Uuid::new_v4().to_string(),
            "open",
        ))
        .await
        .unwrap();
    assert_eq!(f.db.stats(f.clock.now()).await.unwrap().total_installs, 3);
}

#[tokio::test]
async fn aggregates_installs_sessions_versions_and_opens_per_day() {
    let f = fixture();
    let now = f.clock.now();
    // Install A: seen 10 days ago (old version), and now (new version, open session).
    f.clock.set(now - TimeDelta::days(10));
    f.record
        .execute(request(INSTALL_A, &Uuid::new_v4().to_string(), "open"))
        .await
        .unwrap();
    f.clock.set(now - TimeDelta::minutes(10));
    let open_session = Uuid::new_v4().to_string();
    f.record
        .execute(RecordEventRequest {
            version: "0.2.0".into(),
            ..request(INSTALL_A, &open_session, "open")
        })
        .await
        .unwrap();
    // Install B: new 2 days ago, session lost (no close, no heartbeat for 2 days).
    f.clock.set(now - TimeDelta::days(2));
    f.record
        .execute(request(INSTALL_B, &Uuid::new_v4().to_string(), "open"))
        .await
        .unwrap();
    // A third install, 40 days ago only.
    f.clock.set(now - TimeDelta::days(40));
    f.record
        .execute(request(
            "9b2e4bde-2a5e-4b8c-9d61-3f6c0b7a1e21",
            &Uuid::new_v4().to_string(),
            "open",
        ))
        .await
        .unwrap();
    f.clock.set(now);

    let stats = f.db.stats(now).await.unwrap();
    assert_eq!(stats.total_installs, 3);
    assert_eq!(stats.active_now, 1);
    assert_eq!(stats.active_sessions, 1);
    assert_eq!(stats.active_installs_24h, 1);
    assert_eq!(stats.active_installs_7d, 2);
    assert_eq!(
        stats.new_installs_7d, 1,
        "A was first seen 10 days ago, B 2 days ago"
    );
    let versions: Vec<_> = stats
        .versions
        .iter()
        .map(|v| (v.version.as_str(), v.installs))
        .collect();
    assert_eq!(versions, vec![("0.1.0", 1), ("0.2.0", 1)]);

    assert_eq!(stats.opens_per_day.len(), 30);
    assert_eq!(stats.opens_per_day.last().unwrap().date, "2026-11-18");
    assert_eq!(stats.opens_per_day.last().unwrap().sessions, 1);
    assert_eq!(
        stats.opens_per_day.iter().map(|d| d.sessions).sum::<i64>(),
        3,
        "the 40-day-old one is outside"
    );

    let states: Vec<_> = stats.recent_sessions.iter().map(|s| s.state).collect();
    assert_eq!(states[0], SessionState::Open);
    assert!(stats.recent_sessions[0].active);
    assert!(states.contains(&SessionState::Lost));
}

#[tokio::test]
async fn retention_keeps_sessions_90_days_and_installs_13_months() {
    let f = fixture();
    let now = f.clock.now();
    f.clock.set(now - TimeDelta::days(400));
    f.record
        .execute(request(INSTALL_B, &Uuid::new_v4().to_string(), "open"))
        .await
        .unwrap();
    f.clock.set(now - TimeDelta::days(120));
    f.record
        .execute(request(INSTALL_A, &Uuid::new_v4().to_string(), "open"))
        .await
        .unwrap();
    f.clock.set(now - TimeDelta::days(10));
    f.record
        .execute(request(INSTALL_A, &Uuid::new_v4().to_string(), "open"))
        .await
        .unwrap();
    f.clock.set(now);

    let purge = PurgeTelemetryHandler::new(f.db.clone(), f.clock.clone());
    let purged = purge.execute().await.unwrap();
    // B's session and install (400 days) and A's 120-day-old session go; A's install stays.
    assert_eq!((purged.sessions, purged.installs), (2, 1));
    let stats = f.db.stats(now).await.unwrap();
    assert_eq!(stats.total_installs, 1);
    assert_eq!(stats.recent_sessions.len(), 1);
}

#[tokio::test]
async fn only_listed_verified_admins_can_read_stats() {
    let f = fixture();
    let user = |email: &str, verified: bool| VerifiedIdentity {
        subject: Uuid::new_v4().to_string(),
        email: Some(email.into()),
        email_verified: verified,
        name: None,
        id_token: "x.y.z".into(),
    };
    let admin =
        f.db.upsert_from_identity(
            &user("admin@example.com", true),
            Uuid::now_v7(),
            f.clock.now(),
        )
        .await
        .unwrap();
    let unverified =
        f.db.upsert_from_identity(
            &user("admin2@example.com", false),
            Uuid::now_v7(),
            f.clock.now(),
        )
        .await
        .unwrap();
    let other =
        f.db.upsert_from_identity(
            &user("someone@example.com", true),
            Uuid::now_v7(),
            f.clock.now(),
        )
        .await
        .unwrap();

    let handler = GetUsageStatsHandler::new(
        f.db.clone(),
        f.db.clone(),
        AdminPolicy::new(["admin@example.com", "admin2@example.com"]),
        f.clock.clone(),
    );
    assert!(
        handler
            .execute(GetUsageStatsRequest { user_id: admin.id })
            .await
            .is_ok()
    );
    for id in [unverified.id, other.id] {
        let error = handler
            .execute(GetUsageStatsRequest { user_id: id })
            .await
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::AdminOnly);
    }
    let error = handler
        .execute(GetUsageStatsRequest {
            user_id: Uuid::now_v7(),
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), ErrorCode::Unauthorized);
}
