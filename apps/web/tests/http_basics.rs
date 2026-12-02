mod common;

use common::TestHost;
use serde_json::{Value, json};

#[tokio::test]
async fn health_live_answers_ok() {
    let host = TestHost::without_issuer().await;
    let response = host
        .client
        .get(host.url("/health/live"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "ok");
}

#[tokio::test]
async fn health_checks_the_database() {
    let host = TestHost::without_issuer().await;
    let response = host.client.get(host.url("/health")).send().await.unwrap();
    assert_eq!(response.status(), 200);
}

#[tokio::test]
async fn me_without_a_session_is_401_with_the_error_envelope() {
    let host = TestHost::without_issuer().await;
    let response = host.client.get(host.url("/api/me")).send().await.unwrap();
    assert_eq!(response.status(), 401);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        body,
        json!({ "code": 401, "message": "tabUnauthorized", "msn": "tabUnauthorizedException" })
    );
}

#[tokio::test]
async fn unknown_api_routes_are_404_envelopes_not_the_spa() {
    let host = TestHost::without_issuer().await;
    let response = host
        .client
        .get(host.url("/api/does-not-exist"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["message"], "tabNotFound");
}

#[tokio::test]
async fn serves_the_frontend_with_spa_fallback_and_security_headers() {
    let host = TestHost::without_issuer().await;
    for path in ["/", "/app", "/download", "/privacy", "/es/privacy"] {
        let response = host.client.get(host.url(path)).send().await.unwrap();
        assert_eq!(response.status(), 200, "{path}");
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_eq!(response.headers()["x-frame-options"], "DENY");
        assert!(response.text().await.unwrap().contains("fixture index"));
    }
}

#[tokio::test]
async fn downloads_are_served_and_missing_ones_are_real_404s() {
    let host = TestHost::without_issuer().await;
    let manifest = host
        .client
        .get(host.url("/downloads/desktop.json"))
        .send()
        .await
        .unwrap();
    assert_eq!(manifest.status(), 200);
    let body: Value = manifest.json().await.unwrap();
    assert_eq!(body["version"], "0.0.0-test");

    let missing = host
        .client
        .get(host.url("/downloads/missing-setup.exe"))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404, "must not fall back to index.html");
}

#[tokio::test]
async fn sign_in_without_a_provider_redirects_to_an_error() {
    let host = TestHost::without_issuer().await;
    let response = host
        .client
        .get(host.url("/auth/login"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 303);
    assert_eq!(
        common::location(&response),
        "/?authError=tabSignInUnavailable"
    );
}

#[tokio::test]
async fn logout_without_a_session_just_clears_cookies() {
    let host = TestHost::without_issuer().await;
    let response = host
        .client
        .post(host.url("/auth/logout"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body, json!({ "logoutUrl": null }));
}

#[tokio::test]
async fn html_shell_gets_a_fresh_csp_nonce_and_security_headers() {
    let host = TestHost::without_issuer().await;
    let mut nonces = Vec::new();
    for path in ["/", "/admin/stats", "/index.html"] {
        let response = host.client.get(host.url(path)).send().await.unwrap();
        assert_eq!(response.status(), 200, "{path}");
        let headers = response.headers().clone();
        let csp = headers["content-security-policy"]
            .to_str()
            .unwrap()
            .to_owned();
        let body = response.text().await.unwrap();
        let nonce = body
            .split("ngCspNonce=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap()
            .to_owned();
        assert_ne!(nonce, "__CSP_NONCE__", "{path}");
        assert!(
            csp.contains(&format!("style-src 'self' 'nonce-{nonce}'")),
            "{csp}"
        );
        for directive in [
            "default-src 'self'",
            "script-src 'self'",
            "object-src 'none'",
            "base-uri 'self'",
            "form-action 'self'",
            "frame-ancestors 'none'",
            "img-src 'self' data:",
        ] {
            assert!(csp.contains(directive), "{directive} in {csp}");
        }
        assert!(!csp.contains("unsafe-inline"));
        assert!(
            headers["permissions-policy"]
                .to_str()
                .unwrap()
                .contains("camera=()")
        );
        assert!(
            headers.get("strict-transport-security").is_none(),
            "no HSTS over plain http dev"
        );
        nonces.push(nonce);
    }
    nonces.dedup();
    assert_eq!(nonces.len(), 3, "a new nonce per response");

    let api = host.client.get(host.url("/api/me")).send().await.unwrap();
    let csp = api.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("style-src 'self'") && !csp.contains("nonce-"));
}

#[tokio::test]
async fn https_deployments_send_hsts() {
    let host = TestHost::without_issuer_and(&[
        ("OIDC_ISSUER", "https://sso.example.com"),
        ("OIDC_CLIENT_ID", "tabellarius"),
        ("OIDC_CLIENT_SECRET", "secret"),
        (
            "OIDC_REDIRECT_URI",
            "https://tabellarius.example.com/auth/callback",
        ),
    ])
    .await;
    let response = host
        .client
        .get(host.url("/health/live"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.headers()["strict-transport-security"],
        "max-age=31536000; includeSubDomains"
    );
}

#[tokio::test]
async fn sign_in_endpoints_are_rate_limited_per_client() {
    let host = TestHost::without_issuer_and(&[("AUTH_RATE_PER_MINUTE", "2")]).await;
    for _ in 0..2 {
        let r = host
            .client
            .get(host.url("/auth/login"))
            .send()
            .await
            .unwrap();
        assert_eq!(common::location(&r), "/?authError=tabSignInUnavailable");
    }
    let limited = host
        .client
        .get(host.url("/auth/callback?state=x&code=y"))
        .send()
        .await
        .unwrap();
    assert_eq!(common::location(&limited), "/?authError=tabTooManyRequests");
}

#[tokio::test]
async fn operator_details_are_public_and_null_when_unset() {
    let host = TestHost::without_issuer().await;
    let response = host
        .client
        .get(host.url("/api/legal/operator"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        body,
        json!({ "name": null, "email": null, "address": null })
    );

    let host = TestHost::without_issuer_and(&[
        ("SITE_OPERATOR_NAME", "Example Operator"),
        ("SITE_OPERATOR_EMAIL", "privacy@example.com"),
    ])
    .await;
    let body: Value = host
        .client
        .get(host.url("/api/legal/operator"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        body,
        json!({ "name": "Example Operator", "email": "privacy@example.com", "address": null })
    );
}

#[tokio::test]
async fn install_script_is_served_with_this_site_url() {
    let host =
        TestHost::without_issuer_and(&[("PUBLIC_BASE_URL", "https://tabellarius.example.com/")])
            .await;
    let response = host
        .client
        .get(host.url("/install.ps1"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.headers()["content-type"],
        "text/plain; charset=utf-8"
    );
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    let script = response.text().await.unwrap();
    assert!(script.contains("$ServerUrl = 'https://tabellarius.example.com'"));
    assert!(script.contains("/downloads/desktop.json"));
    assert!(script.contains("Add-MpPreference"));
    assert!(!script.contains("ExclusionProcess"));
    assert!(!script.contains("{{SERVER_URL}}"));
}

#[tokio::test]
async fn install_script_falls_back_to_the_request_host() {
    let host = TestHost::without_issuer().await;
    let script = host
        .client
        .get(host.url("/install.ps1"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    // The test host listens on 127.0.0.1: a loopback http URL is allowed.
    assert!(script.contains(&format!("$ServerUrl = '{}'", host.base_url)));
}
