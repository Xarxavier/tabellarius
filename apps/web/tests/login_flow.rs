//! The full OpenID Connect sign-in against the mock issuer, over real HTTP.

mod common;

use common::{Browser, TestHost, location, sign_in};
use reqwest::header::COOKIE;
use serde_json::Value;
use tabellarius_mock_oidc::{MockIdentity, Tampering};

const SESSION_COOKIE: &str = "tab_session";
const LOGIN_COOKIE: &str = "tab_login";

async fn me(host: &TestHost, browser: &Browser) -> reqwest::Response {
    host.client
        .get(host.url("/api/me"))
        .header(COOKIE, browser.cookie_header())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn full_sign_in_me_and_sign_out() {
    let host = TestHost::with_issuer().await;
    host.issuer().set_identity(MockIdentity {
        subject: "3f2504e0-4f89-41d3-9a0c-0305e82c3301".into(),
        email: "ada@example.com".into(),
        email_verified: true,
        name: "Ada Lovelace".into(),
    });
    let mut browser = Browser::default();
    assert_eq!(me(&host, &browser).await.status(), 401);

    // Login sets the short-lived state cookie and points at the provider with PKCE S256.
    let login = browser
        .get(
            &host.client,
            &host.url("/auth/login?returnUrl=/app/settings"),
        )
        .await;
    assert_eq!(login.status(), 303);
    let authorize = url::Url::parse(&location(&login)).unwrap();
    let params: std::collections::HashMap<_, _> = authorize.query_pairs().into_owned().collect();
    assert_eq!(params["response_type"], "code");
    assert_eq!(params["client_id"], common::CLIENT_ID);
    assert_eq!(params["code_challenge_method"], "S256");
    assert!(params["scope"].split(' ').any(|s| s == "openid"));
    assert!(params["scope"].contains("email") && params["scope"].contains("profile"));
    assert!(params.contains_key("nonce"));
    assert_eq!(browser.cookies.get(LOGIN_COOKIE), Some(&params["state"]));

    // Provider → callback → session.
    let provider = browser.get(&host.client, authorize.as_str()).await;
    let callback = browser.get(&host.client, &location(&provider)).await;
    assert_eq!(callback.status(), 303);
    assert_eq!(location(&callback), "/app/settings");
    let set_cookies: Vec<_> = callback
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect();
    let session_cookie = set_cookies
        .iter()
        .find(|c| c.starts_with("tab_session="))
        .unwrap();
    assert!(session_cookie.contains("HttpOnly") && session_cookie.contains("SameSite=Lax"));
    assert!(
        !browser.cookies.contains_key(LOGIN_COOKIE),
        "login cookie is single use"
    );
    assert!(browser.cookies.contains_key(SESSION_COOKIE));
    let xsrf = browser.cookies.get("XSRF-TOKEN").cloned().unwrap();

    let response = me(&host, &browser).await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["email"], "ada@example.com");
    assert_eq!(body["emailVerified"], true);
    assert_eq!(body["displayName"], "Ada Lovelace");
    assert!(body["id"].is_string());
    assert!(
        body.get("subject").is_none(),
        "the provider subject is not exposed"
    );

    // Logout is CSRF-protected.
    let forged = host
        .client
        .post(host.url("/auth/logout"))
        .header(COOKIE, browser.cookie_header())
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);
    let body: Value = forged.json().await.unwrap();
    assert_eq!(body["message"], "tabCsrfTokenInvalid");
    assert_eq!(me(&host, &browser).await.status(), 200, "still signed in");

    let logout = host
        .client
        .post(host.url("/auth/logout"))
        .header(COOKIE, browser.cookie_header())
        .header("X-XSRF-TOKEN", xsrf)
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), 200);
    let session_before_logout = browser.cookie_header();
    browser.absorb(logout.headers());
    let body: Value = logout.json().await.unwrap();
    let logout_url = url::Url::parse(body["logoutUrl"].as_str().unwrap()).unwrap();
    assert!(
        logout_url
            .as_str()
            .starts_with(&format!("{}/logout", host.issuer().issuer()))
    );
    let params: std::collections::HashMap<_, _> = logout_url.query_pairs().into_owned().collect();
    assert_eq!(params["client_id"], common::CLIENT_ID);
    assert_eq!(params["post_logout_redirect_uri"], host.url("/"));
    assert!(
        !params.contains_key("id_token_hint"),
        "the raw ID token is not kept; logout identifies the client by client_id"
    );
    assert!(browser.cookies.is_empty());

    // The old session token is dead server-side, not just forgotten by the browser.
    let replay = host
        .client
        .get(host.url("/api/me"))
        .header(COOKIE, session_before_logout)
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 401);
}

#[tokio::test]
async fn signing_in_twice_links_the_same_local_user() {
    let host = TestHost::with_issuer().await;
    let mut first = Browser::default();
    sign_in(&host, &mut first, "/app").await;
    let mut second = Browser::default();
    sign_in(&host, &mut second, "/app").await;

    let first_me: Value = me(&host, &first).await.json().await.unwrap();
    let second_me: Value = me(&host, &second).await.json().await.unwrap();
    assert_eq!(first_me["id"], second_me["id"]);
}

#[tokio::test]
async fn return_url_cannot_leave_the_site() {
    let host = TestHost::with_issuer().await;
    for return_url in [
        "https://evil.example.com",
        "//evil.example.com",
        "/%5Cevil.example.com",
    ] {
        let mut browser = Browser::default();
        let landing = sign_in(&host, &mut browser, return_url).await;
        assert_eq!(landing, "/app", "{return_url}");
    }
}

#[tokio::test]
async fn callback_from_another_browser_is_rejected() {
    let host = TestHost::with_issuer().await;
    let mut victim = Browser::default();
    let login = victim.get(&host.client, &host.url("/auth/login")).await;
    let provider = victim.get(&host.client, &location(&login)).await;
    let callback_url = location(&provider);

    // An attacker-supplied callback link opened in a browser without the state cookie.
    let mut other = Browser::default();
    let callback = other.get(&host.client, &callback_url).await;
    assert_eq!(location(&callback), "/?authError=tabSignInStateMismatch");
    assert!(!other.cookies.contains_key(SESSION_COOKIE));
}

#[tokio::test]
async fn a_callback_cannot_be_replayed() {
    let host = TestHost::with_issuer().await;
    let mut browser = Browser::default();
    let login = browser.get(&host.client, &host.url("/auth/login")).await;
    let state_cookie = browser.cookies[LOGIN_COOKIE].clone();
    let provider = browser.get(&host.client, &location(&login)).await;
    let callback_url = location(&provider);
    let first = browser.get(&host.client, &callback_url).await;
    assert_eq!(location(&first), "/app");

    let mut replayer = Browser::default();
    replayer.cookies.insert(LOGIN_COOKIE.into(), state_cookie);
    let replay = replayer.get(&host.client, &callback_url).await;
    assert_eq!(location(&replay), "/?authError=tabSignInExpired");
}

#[tokio::test]
async fn provider_errors_are_reported_without_a_session() {
    let host = TestHost::with_issuer().await;
    let mut browser = Browser::default();
    let login = browser.get(&host.client, &host.url("/auth/login")).await;
    let state = browser.cookies[LOGIN_COOKIE].clone();
    let callback = browser
        .get(
            &host.client,
            &host.url(&format!("/auth/callback?error=access_denied&state={state}")),
        )
        .await;
    drop(login);
    assert_eq!(location(&callback), "/?authError=tabSignInDenied");
    assert!(!browser.cookies.contains_key(SESSION_COOKIE));
}

#[tokio::test]
async fn invalid_id_tokens_are_rejected() {
    let host = TestHost::with_issuer().await;
    for tampering in [
        Tampering::WrongAudience,
        Tampering::WrongIssuer,
        Tampering::WrongNonce,
        Tampering::Expired,
        Tampering::UnknownKey,
        Tampering::AlgNone,
        Tampering::Hs256,
    ] {
        host.issuer().set_tampering(tampering);
        let mut browser = Browser::default();
        let landing = sign_in(&host, &mut browser, "/app").await;
        assert_eq!(landing, "/?authError=tabSignInFailed", "{tampering:?}");
        assert!(
            !browser.cookies.contains_key(SESSION_COOKIE),
            "{tampering:?}"
        );
    }

    host.issuer().set_tampering(Tampering::None);
    let mut browser = Browser::default();
    assert_eq!(sign_in(&host, &mut browser, "/app").await, "/app");
}
