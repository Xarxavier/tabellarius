//! Real-PostgreSQL tests. Skipped (they pass without doing anything) unless
//! `TABELLARIUS_TEST_DATABASE_URL` points at a disposable database, for example
//! `postgres://postgres:postgres@localhost:5432/tabellarius_test`.

use chrono::{TimeDelta, TimeZone as _, Utc};
use sqlx::postgres::PgPoolOptions;
use tabellarius_application::common::entities::{LoginAttempt, Session};
use tabellarius_application::common::ports::{
    DatabaseHealth as _, LoginAttemptStore, SessionStore, UserRepository as _, VerifiedIdentity,
};
use tabellarius_infrastructure_postgres::PostgresDatabase;
use uuid::Uuid;

pub(crate) async fn database() -> Option<PostgresDatabase> {
    let url = std::env::var("TABELLARIUS_TEST_DATABASE_URL").ok()?;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("cannot connect to TABELLARIUS_TEST_DATABASE_URL");
    let db = PostgresDatabase::from_pool(pool);
    db.migrate().await.expect("migrations failed");
    // Running them again must be a no-op.
    db.migrate().await.expect("migrations are not re-runnable");
    Some(db)
}

fn identity(subject: &str, name: &str) -> VerifiedIdentity {
    VerifiedIdentity {
        subject: subject.into(),
        email: Some("ada@example.com".into()),
        email_verified: true,
        name: Some(name.into()),
        id_token: "a.b.c".into(),
    }
}

#[tokio::test]
async fn postgres_users_sessions_and_login_attempts_round_trip() {
    let Some(db) = database().await else {
        eprintln!("TABELLARIUS_TEST_DATABASE_URL not set: skipping");
        return;
    };
    db.ping().await.unwrap();
    let now = Utc.with_ymd_and_hms(2026, 1, 15, 9, 0, 0).unwrap();
    let subject = Uuid::new_v4().to_string();

    let created = db
        .upsert_from_identity(&identity(&subject, "Ada"), Uuid::now_v7(), now)
        .await
        .unwrap();
    let later = now + TimeDelta::hours(1);
    let updated = db
        .upsert_from_identity(&identity(&subject, "Ada King"), Uuid::now_v7(), later)
        .await
        .unwrap();
    assert_eq!(created.id, updated.id);
    assert_eq!(updated.display_name.as_deref(), Some("Ada King"));
    assert_eq!(updated.created_at, now);
    assert_eq!(updated.last_sign_in_at, later);
    assert_eq!(db.find_by_id(created.id).await.unwrap(), Some(updated));

    let token_hash = format!("hash-{}", Uuid::new_v4());
    let session = Session {
        token_hash: token_hash.clone(),
        user_id: created.id,
        csrf_token: "csrf".into(),
        id_token_hint: Some("a.b.c".into()),
        created_at: now,
        expires_at: now + TimeDelta::days(1),
        last_seen_at: now,
    };
    SessionStore::create(&db, &session).await.unwrap();
    assert_eq!(
        db.find_active(&token_hash, now, now - TimeDelta::hours(24))
            .await
            .unwrap(),
        Some(session.clone())
    );
    assert_eq!(
        db.find_active(&token_hash, now + TimeDelta::days(2), now)
            .await
            .unwrap(),
        None
    );
    SessionStore::delete(&db, &token_hash).await.unwrap();
    assert_eq!(
        db.find_active(&token_hash, now, now - TimeDelta::hours(24))
            .await
            .unwrap(),
        None
    );

    let state_hash = format!("state-{}", Uuid::new_v4());
    let attempt = LoginAttempt {
        state_hash: state_hash.clone(),
        nonce: "nonce".into(),
        pkce_verifier: "verifier".into(),
        return_url: "/app".into(),
        created_at: now,
        expires_at: now + TimeDelta::minutes(10),
    };
    LoginAttemptStore::create(&db, &attempt).await.unwrap();
    assert_eq!(db.take(&state_hash, now).await.unwrap(), Some(attempt));
    assert_eq!(db.take(&state_hash, now).await.unwrap(), None);
}

mod telemetry {
    use std::sync::Arc;

    use chrono::{TimeDelta, Utc};
    use tabellarius_application::common::telemetry::{
        RecordOutcome, SessionState, TelemetryEvent, TelemetryEventKind, TelemetryLimits,
        TelemetryStore as _,
    };
    use uuid::Uuid;

    const LIMITS: TelemetryLimits = TelemetryLimits {
        max_new_installs_per_hour: 1_000_000,
    };

    fn event(install: Uuid, session: Uuid, kind: TelemetryEventKind) -> TelemetryEvent {
        TelemetryEvent {
            install_id: install,
            session_id: session,
            kind,
            version: "0.1.0".into(),
            os: "windows".into(),
        }
    }

    #[tokio::test]
    async fn postgres_telemetry_upserts_races_conflicts_and_purge() {
        let Some(db) = super::database().await else {
            eprintln!("TABELLARIUS_TEST_DATABASE_URL not set: skipping");
            return;
        };
        let db = Arc::new(db);
        let now = Utc::now();
        let install = Uuid::new_v4();
        let session = Uuid::new_v4();

        // Concurrent first opens for the same install and session: no unique-violation errors.
        let tasks: Vec<_> = (0..16)
            .map(|_| {
                let db = db.clone();
                tokio::spawn(async move {
                    db.record(
                        &event(install, session, TelemetryEventKind::Open),
                        now,
                        LIMITS,
                    )
                    .await
                })
            })
            .collect();
        for task in tasks {
            assert_eq!(task.await.unwrap().unwrap(), RecordOutcome::Recorded);
        }

        // Another install cannot take over the session.
        let intruder = Uuid::new_v4();
        assert_eq!(
            db.record(
                &event(intruder, session, TelemetryEventKind::Heartbeat),
                now,
                LIMITS
            )
            .await
            .unwrap(),
            RecordOutcome::SessionOwnedByAnotherInstall
        );
        // Heartbeat/close for unknown sessions or installs are ignored, never stored.
        let ghost = Uuid::new_v4();
        assert_eq!(
            db.record(
                &event(ghost, Uuid::new_v4(), TelemetryEventKind::Close),
                now,
                LIMITS
            )
            .await
            .unwrap(),
            RecordOutcome::Ignored
        );
        assert_eq!(
            db.record(
                &event(install, session, TelemetryEventKind::Close),
                now,
                LIMITS
            )
            .await
            .unwrap(),
            RecordOutcome::Recorded
        );
        let stats = db.stats(now).await.unwrap();
        assert!(
            !stats
                .recent_sessions
                .iter()
                .any(|s| s.install_id == ghost.simple().to_string()[..8])
        );
        let mine = stats
            .recent_sessions
            .iter()
            .find(|s| s.install_id == install.simple().to_string()[..8])
            .unwrap();
        assert_eq!(mine.state, SessionState::Closed);

        // The hourly ceiling drops new installs (but not known ones).
        let tight = TelemetryLimits {
            max_new_installs_per_hour: 0,
        };
        assert_eq!(
            db.record(
                &event(Uuid::new_v4(), Uuid::new_v4(), TelemetryEventKind::Open),
                now,
                tight
            )
            .await
            .unwrap(),
            RecordOutcome::Ignored
        );
        assert_eq!(
            db.record(
                &event(install, Uuid::new_v4(), TelemetryEventKind::Open),
                now,
                tight
            )
            .await
            .unwrap(),
            RecordOutcome::Recorded
        );

        // Retention: sessions after 90 days, installs after 13 months.
        let old = Uuid::new_v4();
        db.record(
            &event(old, Uuid::new_v4(), TelemetryEventKind::Open),
            now - TimeDelta::days(430),
            LIMITS,
        )
        .await
        .unwrap();
        let (sessions, installs) = db
            .purge(now - TimeDelta::days(90), now - TimeDelta::days(396))
            .await
            .unwrap();
        assert!(sessions >= 1 && installs >= 1);
    }
}
