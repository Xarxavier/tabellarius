//! Test host: the real router on a random local port, in-memory storage, and (optionally) the
//! mock OpenID Connect issuer, so tests drive real HTTP end to end.

#![allow(dead_code)]

use std::collections::HashMap;
use std::path::PathBuf;

use reqwest::header::{COOKIE, HeaderMap, LOCATION, SET_COOKIE};
use reqwest::redirect::Policy;
use tabellarius_mock_oidc::{MockClient, MockOidcServer};
use tabellarius_web::{AppState, Config, router};
use tokio::net::TcpListener;

pub const CLIENT_ID: &str = "tabellarius-test";
pub const CLIENT_SECRET: &str = "test-secret";

pub struct TestHost {
    pub base_url: String,
    pub client: reqwest::Client,
    pub issuer: Option<MockOidcServer>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for TestHost {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn web_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/wwwroot")
}

impl TestHost {
    /// A host with sign-in wired to a fresh mock issuer.
    pub async fn with_issuer() -> Self {
        Self::start(true).await
    }

    /// A host with no OpenID Connect provider configured.
    pub async fn without_issuer() -> Self {
        Self::start(false).await
    }

    /// A host with a mock issuer and extra configuration variables.
    pub async fn with_issuer_and(vars: &[(&'static str, &str)]) -> Self {
        Self::start_with(true, vars).await
    }

    /// A host without a provider and with extra configuration variables.
    pub async fn without_issuer_and(vars: &[(&'static str, &str)]) -> Self {
        Self::start_with(false, vars).await
    }

    async fn start(with_issuer: bool) -> Self {
        Self::start_with(with_issuer, &[]).await
    }

    async fn start_with(with_issuer: bool, extra: &[(&'static str, &str)]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let redirect_uri = format!("{base_url}/auth/callback");

        let issuer = if with_issuer {
            Some(
                MockOidcServer::start(MockClient {
                    client_id: CLIENT_ID.into(),
                    client_secret: CLIENT_SECRET.into(),
                    redirect_uri: redirect_uri.clone(),
                })
                .await
                .unwrap(),
            )
        } else {
            None
        };

        let mut vars: HashMap<&str, String> = HashMap::from([
            ("APP_ENVIRONMENT", "Development".to_owned()),
            ("DB_PROVIDER", "InMemory".to_owned()),
        ]);
        if let Some(issuer) = &issuer {
            vars.insert("OIDC_ISSUER", issuer.issuer().to_owned());
            vars.insert("OIDC_CLIENT_ID", CLIENT_ID.to_owned());
            vars.insert("OIDC_CLIENT_SECRET", CLIENT_SECRET.to_owned());
            vars.insert("OIDC_REDIRECT_URI", redirect_uri);
            vars.insert("OIDC_POST_LOGOUT_REDIRECT_URI", format!("{base_url}/"));
        }
        for (name, value) in extra {
            vars.insert(name, (*value).to_owned());
        }
        let config = Config::from_lookup(|name| vars.get(name).cloned()).unwrap();
        let state = AppState::build(&config).await.unwrap();
        let app = router(state, &web_root());
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
            .unwrap();
        });

        let client = reqwest::Client::builder()
            .redirect(Policy::none())
            .build()
            .unwrap();
        Self {
            base_url,
            client,
            issuer,
            server,
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    pub fn issuer(&self) -> &MockOidcServer {
        self.issuer
            .as_ref()
            .expect("host started without an issuer")
    }
}

/// A minimal browser cookie jar (the hosts are plain http, so no Secure handling is needed).
#[derive(Default, Debug)]
pub struct Browser {
    pub cookies: HashMap<String, String>,
}

impl Browser {
    pub fn cookie_header(&self) -> String {
        self.cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    pub fn absorb(&mut self, headers: &HeaderMap) {
        for value in headers.get_all(SET_COOKIE) {
            let raw = value.to_str().unwrap();
            let pair = raw.split(';').next().unwrap();
            let (name, value) = pair.split_once('=').unwrap();
            if value.is_empty() || raw.contains("Max-Age=0") {
                self.cookies.remove(name);
            } else {
                self.cookies.insert(name.to_owned(), value.to_owned());
            }
        }
    }

    pub async fn get(&mut self, client: &reqwest::Client, url: &str) -> reqwest::Response {
        let response = client
            .get(url)
            .header(COOKIE, self.cookie_header())
            .send()
            .await
            .unwrap();
        self.absorb(response.headers());
        response
    }
}

pub fn location(response: &reqwest::Response) -> String {
    response
        .headers()
        .get(LOCATION)
        .unwrap_or_else(|| panic!("no Location header, status {}", response.status()))
        .to_str()
        .unwrap()
        .to_owned()
}

/// Runs `/auth/login` → provider → `/auth/callback`; returns the final redirect target.
pub async fn sign_in(host: &TestHost, browser: &mut Browser, return_url: &str) -> String {
    let login = browser
        .get(
            &host.client,
            &host.url(&format!("/auth/login?returnUrl={return_url}")),
        )
        .await;
    assert_eq!(login.status(), 303, "login should redirect to the provider");
    let authorize_url = location(&login);
    assert!(authorize_url.starts_with(host.issuer().issuer()));

    let authorize = browser.get(&host.client, &authorize_url).await;
    assert_eq!(authorize.status(), 303, "provider should redirect back");
    let callback_url = location(&authorize);
    assert!(callback_url.starts_with(&host.url("/auth/callback")));

    let callback = browser.get(&host.client, &callback_url).await;
    assert_eq!(callback.status(), 303);
    location(&callback)
}
