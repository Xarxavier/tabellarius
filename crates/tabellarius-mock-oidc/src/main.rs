//! Runs the mock OpenID Connect issuer for local development of the website, so sign-in works
//! without access to the real provider. NEVER deploy it.
//!
//! Environment (all optional): `MOCK_OIDC_ADDR` (default `127.0.0.1:5201`),
//! `MOCK_OIDC_CLIENT_ID`, `MOCK_OIDC_CLIENT_SECRET`, `MOCK_OIDC_REDIRECT_URI`.

use tabellarius_mock_oidc::{MockClient, MockOidcServer};

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let address = env_or("MOCK_OIDC_ADDR", "127.0.0.1:5201").parse()?;
    let client = MockClient {
        client_id: env_or("MOCK_OIDC_CLIENT_ID", "tabellarius-dev"),
        client_secret: env_or("MOCK_OIDC_CLIENT_SECRET", "dev-secret"),
        redirect_uri: env_or(
            "MOCK_OIDC_REDIRECT_URI",
            "http://localhost:5200/auth/callback",
        ),
    };
    let server = MockOidcServer::start_on(address, client.clone()).await?;
    println!(
        "Mock OIDC issuer (development only) listening at {}",
        server.issuer()
    );
    println!("Point the website at it with:");
    println!("  OIDC_ISSUER={}", server.issuer());
    println!("  OIDC_CLIENT_ID={}", client.client_id);
    println!("  OIDC_CLIENT_SECRET={}", client.client_secret);
    println!("  OIDC_REDIRECT_URI={}", client.redirect_uri);
    server.wait().await;
    Ok(())
}
