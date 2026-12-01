//! Use case tests for sign-in, sessions and sign-out, over the in-memory adapters.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, TimeZone as _, Utc};
use tabellarius_application::common::clock::Clock;
use tabellarius_application::common::ports::{
    AuthorizationRequest, IdentityProvider, IdentityProviderError, VerifiedIdentity,
};
use tabellarius_application::common::return_url::DEFAULT_RETURN_URL;
use tabellarius_application::features::auth::authenticate::{
    AuthenticateHandler, AuthenticateRequest,
};
use tabellarius_application::features::auth::complete_sign_in::{
    CompleteSignInHandler, CompleteSignInRequest, CompleteSignInResponse,
};
use tabellarius_application::features::auth::purge_expired::PurgeExpiredHandler;
use tabellarius_application::features::auth::sign_out::{SignOutHandler, SignOutRequest};
use tabellarius_application::features::auth::start_sign_in::{
    StartSignInHandler, StartSignInRequest,
};
use tabellarius_application::features::auth::{LOGIN_ATTEMPT_LIFETIME, SESSION_LIFETIME};
use tabellarius_application::features::users::get_me::{GetMeHandler, GetMeRequest};
use tabellarius_application::{AppError, ErrorCode};
use tabellarius_infrastructure_memory::InMemoryDatabase;

struct ManualClock(Mutex<DateTime<Utc>>);

impl ManualClock {
    fn advance(&self, delta: TimeDelta) {
        *self.0.lock().unwrap() += delta;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

/// Provider double: hands out sequential states and accepts only the code `good-code`
/// with the verifier and nonce it issued.
#[derive(Default)]
struct FakeProvider {
    issued: Mutex<Vec<AuthorizationRequest>>,
    identity_name: Mutex<Option<String>>,
}

#[async_trait]
impl IdentityProvider for FakeProvider {
    async fn authorization_request(&self) -> Result<AuthorizationRequest, IdentityProviderError> {
        let mut issued = self.issued.lock().unwrap();
        let n = issued.len();
        let request = AuthorizationRequest {
            url: format!("https://idp.example.com/authorize?state=state-{n}"),
            state: format!("state-{n}"),
            nonce: format!("nonce-{n}"),
            pkce_verifier: format!("verifier-{n}"),
        };
        issued.push(request.clone());
        Ok(request)
    }

    async fn exchange_code(
        &self,
        code: &str,
        pkce_verifier: &str,
        nonce: &str,
    ) -> Result<VerifiedIdentity, IdentityProviderError> {
        let issued = self.issued.lock().unwrap();
        let known = issued
            .iter()
            .any(|r| r.pkce_verifier == pkce_verifier && r.nonce == nonce);
        if code != "good-code" || !known {
            return Err(IdentityProviderError::Rejected("bad code".into()));
        }
        Ok(VerifiedIdentity {
            subject: "0b7e4a52-6f4c-4d0b-9a59-6a8f3b0c1d2e".into(),
            email: Some("ada@example.com".into()),
            email_verified: true,
            name: self.identity_name.lock().unwrap().clone(),
            id_token: "header.payload.signature".into(),
        })
    }

    async fn end_session_url(
        &self,
        id_token_hint: Option<&str>,
    ) -> Result<Option<String>, IdentityProviderError> {
        Ok(Some(format!(
            "https://idp.example.com/logout?id_token_hint={}",
            id_token_hint.unwrap_or_default()
        )))
    }
}

struct Fixture {
    clock: Arc<ManualClock>,
    provider: Arc<FakeProvider>,
    start: StartSignInHandler,
    complete: CompleteSignInHandler,
    authenticate: AuthenticateHandler,
    sign_out: SignOutHandler,
    get_me: GetMeHandler,
    purge: PurgeExpiredHandler,
}

fn fixture() -> Fixture {
    let db = Arc::new(InMemoryDatabase::new());
    let clock = Arc::new(ManualClock(Mutex::new(
        Utc.with_ymd_and_hms(2026, 1, 15, 9, 0, 0).unwrap(),
    )));
    let provider = Arc::new(FakeProvider::default());
    *provider.identity_name.lock().unwrap() = Some("Ada Lovelace".into());
    Fixture {
        start: StartSignInHandler::new(provider.clone(), db.clone(), clock.clone(), 100),
        complete: CompleteSignInHandler::new(
            provider.clone(),
            db.clone(),
            db.clone(),
            db.clone(),
            clock.clone(),
        ),
        authenticate: AuthenticateHandler::new(db.clone(), clock.clone()),
        sign_out: SignOutHandler::new(provider.clone(), db.clone(), clock.clone()),
        get_me: GetMeHandler::new(db.clone()),
        purge: PurgeExpiredHandler::new(db.clone(), db.clone(), clock.clone()),
        clock,
        provider,
    }
}

fn callback(state: &str) -> CompleteSignInRequest {
    CompleteSignInRequest {
        state: Some(state.into()),
        browser_state: Some(state.into()),
        code: Some("good-code".into()),
        ..Default::default()
    }
}

async fn sign_in(f: &Fixture, return_url: Option<&str>) -> CompleteSignInResponse {
    let started = f
        .start
        .execute(StartSignInRequest {
            return_url: return_url.map(Into::into),
        })
        .await
        .unwrap();
    f.complete.execute(callback(&started.state)).await.unwrap()
}

fn assert_code<T: std::fmt::Debug>(result: Result<T, AppError>, expected: ErrorCode) {
    let error = result.expect_err("expected an error");
    assert_eq!(error.code(), expected, "{error:?}");
}

#[tokio::test]
async fn sign_in_creates_the_user_and_a_session() {
    let f = fixture();
    let signed_in = sign_in(&f, Some("/app/inbox")).await;

    assert_eq!(signed_in.return_url, "/app/inbox");
    assert_eq!(signed_in.expires_at, f.clock.now() + SESSION_LIFETIME);
    let caller = f
        .authenticate
        .execute(AuthenticateRequest {
            session_token: Some(signed_in.session_token.clone()),
        })
        .await
        .unwrap();
    assert_eq!(caller.user_id, signed_in.user_id);
    assert_eq!(caller.csrf_token, signed_in.csrf_token);

    let me = f
        .get_me
        .execute(GetMeRequest {
            user_id: caller.user_id,
        })
        .await
        .unwrap();
    assert_eq!(me.email.as_deref(), Some("ada@example.com"));
    assert!(me.email_verified);
    assert_eq!(me.display_name.as_deref(), Some("Ada Lovelace"));
}

#[tokio::test]
async fn signing_in_again_links_the_same_user_and_refreshes_the_profile() {
    let f = fixture();
    let first = sign_in(&f, None).await;
    *f.provider.identity_name.lock().unwrap() = Some("Ada King".into());
    f.clock.advance(TimeDelta::hours(1));
    let second = sign_in(&f, None).await;

    assert_eq!(first.user_id, second.user_id);
    let me = f
        .get_me
        .execute(GetMeRequest {
            user_id: second.user_id,
        })
        .await
        .unwrap();
    assert_eq!(me.display_name.as_deref(), Some("Ada King"));
}

#[tokio::test]
async fn an_unsafe_return_url_falls_back_to_the_default() {
    let f = fixture();
    let signed_in = sign_in(&f, Some("//evil.example.com")).await;
    assert_eq!(signed_in.return_url, DEFAULT_RETURN_URL);
}

#[tokio::test]
async fn the_state_must_match_the_browser_cookie() {
    let f = fixture();
    let started = f
        .start
        .execute(StartSignInRequest::default())
        .await
        .unwrap();

    let mut request = callback(&started.state);
    request.browser_state = Some("another-state".into());
    assert_code(
        f.complete.execute(request).await,
        ErrorCode::SignInStateMismatch,
    );

    let mut request = callback(&started.state);
    request.browser_state = None;
    assert_code(
        f.complete.execute(request).await,
        ErrorCode::SignInStateMismatch,
    );
}

#[tokio::test]
async fn a_callback_cannot_be_replayed() {
    let f = fixture();
    let started = f
        .start
        .execute(StartSignInRequest::default())
        .await
        .unwrap();
    f.complete.execute(callback(&started.state)).await.unwrap();
    assert_code(
        f.complete.execute(callback(&started.state)).await,
        ErrorCode::SignInExpired,
    );
}

#[tokio::test]
async fn a_late_callback_is_expired() {
    let f = fixture();
    let started = f
        .start
        .execute(StartSignInRequest::default())
        .await
        .unwrap();
    f.clock
        .advance(LOGIN_ATTEMPT_LIFETIME + TimeDelta::seconds(1));
    assert_code(
        f.complete.execute(callback(&started.state)).await,
        ErrorCode::SignInExpired,
    );
}

#[tokio::test]
async fn a_provider_error_or_a_bad_code_signs_nobody_in() {
    let f = fixture();
    let started = f
        .start
        .execute(StartSignInRequest::default())
        .await
        .unwrap();
    let mut request = callback(&started.state);
    request.provider_error = Some("access_denied".into());
    assert_code(f.complete.execute(request).await, ErrorCode::SignInDenied);

    let started = f
        .start
        .execute(StartSignInRequest::default())
        .await
        .unwrap();
    let mut request = callback(&started.state);
    request.code = Some("forged".into());
    assert_code(f.complete.execute(request).await, ErrorCode::SignInFailed);
}

#[tokio::test]
async fn signing_in_revokes_the_previous_session() {
    let f = fixture();
    let first = sign_in(&f, None).await;
    let started = f
        .start
        .execute(StartSignInRequest::default())
        .await
        .unwrap();
    let mut request = callback(&started.state);
    request.previous_session_token = Some(first.session_token.clone());
    f.complete.execute(request).await.unwrap();

    assert_code(
        f.authenticate
            .execute(AuthenticateRequest {
                session_token: Some(first.session_token),
            })
            .await,
        ErrorCode::Unauthorized,
    );
}

#[tokio::test]
async fn sessions_expire() {
    let f = fixture();
    let signed_in = sign_in(&f, None).await;
    f.clock.advance(SESSION_LIFETIME);
    assert_code(
        f.authenticate
            .execute(AuthenticateRequest {
                session_token: Some(signed_in.session_token),
            })
            .await,
        ErrorCode::Unauthorized,
    );
    let purged = f.purge.execute().await.unwrap();
    assert_eq!(purged.sessions, 1);
}

#[tokio::test]
async fn sign_out_requires_the_csrf_token_and_ends_the_provider_session() {
    let f = fixture();
    let signed_in = sign_in(&f, None).await;

    assert_code(
        f.sign_out
            .execute(SignOutRequest {
                session_token: Some(signed_in.session_token.clone()),
                csrf_token: Some("wrong".into()),
            })
            .await,
        ErrorCode::CsrfTokenInvalid,
    );

    let signed_out = f
        .sign_out
        .execute(SignOutRequest {
            session_token: Some(signed_in.session_token.clone()),
            csrf_token: Some(signed_in.csrf_token.clone()),
        })
        .await
        .unwrap();
    assert_eq!(
        signed_out.logout_url.as_deref(),
        Some("https://idp.example.com/logout?id_token_hint="),
        "the raw ID token is no longer kept, so no hint is sent"
    );
    assert_code(
        f.authenticate
            .execute(AuthenticateRequest {
                session_token: Some(signed_in.session_token),
            })
            .await,
        ErrorCode::Unauthorized,
    );
}

#[tokio::test]
async fn sign_out_without_a_session_is_a_no_op() {
    let f = fixture();
    let signed_out = f.sign_out.execute(SignOutRequest::default()).await.unwrap();
    assert!(signed_out.logout_url.is_none());
}

#[tokio::test]
async fn idle_sessions_end_after_24_hours_and_activity_keeps_them_alive() {
    use tabellarius_application::features::auth::SESSION_IDLE_TIMEOUT;
    let f = fixture();
    let signed_in = sign_in(&f, None).await;
    let auth = |token: String| {
        f.authenticate.execute(AuthenticateRequest {
            session_token: Some(token),
        })
    };

    f.clock
        .advance(SESSION_IDLE_TIMEOUT - TimeDelta::minutes(1));
    auth(signed_in.session_token.clone()).await.unwrap(); // activity refreshes the idle clock
    f.clock
        .advance(SESSION_IDLE_TIMEOUT - TimeDelta::minutes(1));
    auth(signed_in.session_token.clone()).await.unwrap();
    f.clock
        .advance(SESSION_IDLE_TIMEOUT + TimeDelta::minutes(1));
    assert_code(auth(signed_in.session_token).await, ErrorCode::Unauthorized);
}

#[tokio::test]
async fn too_many_pending_sign_ins_are_refused() {
    let f = fixture();
    let db = Arc::new(InMemoryDatabase::new());
    let start = StartSignInHandler::new(f.provider.clone(), db, f.clock.clone(), 2);
    start.execute(StartSignInRequest::default()).await.unwrap();
    start.execute(StartSignInRequest::default()).await.unwrap();
    assert_code(
        start.execute(StartSignInRequest::default()).await,
        ErrorCode::SignInBusy,
    );
}
