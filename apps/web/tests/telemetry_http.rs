//! Usage statistics over HTTP: the public event endpoint (validation, size and rate limits) and
//! the admin statistics endpoint (authorization, aggregation).

mod common;

use common::{Browser, TestHost, sign_in};
use reqwest::header::COOKIE;
use serde_json::{Value, json};
use tabellarius_mock_oidc::MockIdentity;
use uuid::Uuid;

fn event(install: &str, session: &str, kind: &str) -> Value {
    json!({ "installId": install, "sessionId": session, "event": kind, "version": "0.1.0", "os": "windows" })
}

async fn post(host: &TestHost, body: impl Into<reqwest::Body>) -> reqwest::Response {
    host.client
        .post(host.url("/api/telemetry/events"))
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn accepts_valid_events_with_204() {
    let host = TestHost::without_issuer().await;
    let install = Uuid::new_v4().to_string();
    let session = Uuid::new_v4().to_string();
    for kind in ["open", "heartbeat", "close"] {
        let response = post(&host, event(&install, &session, kind).to_string()).await;
        assert_eq!(response.status(), 204, "{kind}");
    }
}

#[tokio::test]
async fn rejects_invalid_events_with_a_stable_code() {
    let host = TestHost::without_issuer().await;
    let install = Uuid::new_v4().to_string();
    let cases = [
        json!({ "installId": install, "sessionId": "", "event": "open", "version": "0.1.0", "os": "windows" }).to_string(),
        event(&install, &Uuid::new_v4().to_string(), "explode").to_string(),
        json!({ "installId": install, "sessionId": Uuid::new_v4(), "event": "open", "version": "latest", "os": "windows" }).to_string(),
        // A sixth field is refused: the payload is exactly five fields.
        json!({ "installId": install, "sessionId": Uuid::new_v4(), "event": "open", "version": "0.1.0", "os": "windows", "hostname": "pc" }).to_string(),
        "not json".to_owned(),
    ];
    for body in cases {
        let response = post(&host, body.clone()).await;
        assert_eq!(response.status(), 400, "{body}");
        let envelope: Value = response.json().await.unwrap();
        assert_eq!(envelope["message"], "tabInvalidTelemetryEvent", "{body}");
    }
}

#[tokio::test]
async fn rejects_bodies_over_1_kb() {
    let host = TestHost::without_issuer().await;
    let mut body = event(
        &Uuid::new_v4().to_string(),
        &Uuid::new_v4().to_string(),
        "open",
    );
    body["os"] = json!("x".repeat(1100));
    let response = post(&host, body.to_string()).await;
    assert_eq!(response.status(), 413);
    let envelope: Value = response.json().await.unwrap();
    assert_eq!(envelope["message"], "tabPayloadTooLarge");
}

#[tokio::test]
async fn rate_limits_each_client() {
    let host = TestHost::without_issuer_and(&[("TELEMETRY_RATE_PER_MINUTE", "3")]).await;
    let install = Uuid::new_v4().to_string();
    let session = Uuid::new_v4().to_string();
    for _ in 0..3 {
        assert_eq!(
            post(&host, event(&install, &session, "heartbeat").to_string())
                .await
                .status(),
            204
        );
    }
    let limited = post(&host, event(&install, &session, "heartbeat").to_string()).await;
    assert_eq!(limited.status(), 429);
    let envelope: Value = limited.json().await.unwrap();
    assert_eq!(envelope["message"], "tabTooManyRequests");
}

#[tokio::test]
async fn a_session_cannot_move_to_another_install() {
    let host = TestHost::without_issuer().await;
    let session = Uuid::new_v4().to_string();
    assert_eq!(
        post(
            &host,
            event(&Uuid::new_v4().to_string(), &session, "open").to_string()
        )
        .await
        .status(),
        204
    );
    let response = post(
        &host,
        event(&Uuid::new_v4().to_string(), &session, "heartbeat").to_string(),
    )
    .await;
    assert_eq!(response.status(), 409);
    let envelope: Value = response.json().await.unwrap();
    assert_eq!(envelope["message"], "tabTelemetrySessionConflict");
}

async fn stats(host: &TestHost, browser: &Browser) -> reqwest::Response {
    host.client
        .get(host.url("/api/admin/stats"))
        .header(COOKIE, browser.cookie_header())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn admin_stats_require_an_admin() {
    let host = TestHost::with_issuer_and(&[("ADMIN_EMAILS", "admin@example.com")]).await;
    assert_eq!(stats(&host, &Browser::default()).await.status(), 401);

    let mut someone = Browser::default();
    sign_in(&host, &mut someone, "/app").await; // default mock identity, not an admin
    let forbidden = stats(&host, &someone).await;
    assert_eq!(forbidden.status(), 403);
    let envelope: Value = forbidden.json().await.unwrap();
    assert_eq!(envelope["message"], "tabAdminOnly");

    host.issuer().set_identity(MockIdentity {
        subject: Uuid::new_v4().to_string(),
        email: "admin@example.com".into(),
        email_verified: true,
        name: "Admin".into(),
    });
    let mut admin = Browser::default();
    sign_in(&host, &mut admin, "/app").await;

    let install = Uuid::new_v4().to_string();
    let session = Uuid::new_v4().to_string();
    // Two sessions opened; the second one closed. A close for an unknown session is ignored.
    let closed = Uuid::new_v4().to_string();
    post(&host, event(&install, &session, "open").to_string()).await;
    post(&host, event(&install, &closed, "open").to_string()).await;
    post(&host, event(&install, &closed, "close").to_string()).await;
    let ignored = post(
        &host,
        event(
            &Uuid::new_v4().to_string(),
            &Uuid::new_v4().to_string(),
            "close",
        )
        .to_string(),
    )
    .await;
    assert_eq!(ignored.status(), 204);

    let response = stats(&host, &admin).await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["totalInstalls"], 1);
    assert_eq!(body["newInstalls7d"], 1);
    assert_eq!(body["activeNow"], 1);
    assert_eq!(body["activeSessions"], 1);
    assert_eq!(
        body["versions"],
        json!([{ "version": "0.1.0", "installs": 1 }])
    );
    assert_eq!(body["opensPerDay"].as_array().unwrap().len(), 30);
    assert_eq!(
        body["opensPerDay"].as_array().unwrap().last().unwrap()["sessions"],
        2
    );
    let recent = body["recentSessions"].as_array().unwrap();
    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0]["installId"].as_str().unwrap().len(), 8);
    let mut states: Vec<_> = recent
        .iter()
        .map(|s| s["state"].as_str().unwrap().to_owned())
        .collect();
    states.sort();
    assert_eq!(states, ["closed", "open"]);
}
