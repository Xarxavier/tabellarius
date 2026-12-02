//! OpenID Connect adapter for the [`IdentityProvider`] port.
//!
//! Server-side confidential client: authorization code flow with PKCE (S256), `state` and
//! `nonce`. The provider is located through OpenID Connect Discovery; its metadata (including
//! the JWKS used to verify ID token signatures) is cached for [`METADATA_TTL`] and refreshed
//! early once when a signature does not verify (key rotation).

use std::time::{Duration, Instant};

use async_trait::async_trait;
use openidconnect::core::{CoreAuthenticationFlow, CoreClient};
use openidconnect::reqwest;
use openidconnect::{
    AuthorizationCode, ClaimsVerificationError, ClientId, ClientSecret, CsrfToken,
    EndpointMaybeSet, EndpointNotSet, EndpointSet, IssuerUrl, Nonce, PkceCodeChallenge,
    PkceCodeVerifier, ProviderMetadataWithLogout, RedirectUrl, Scope, TokenResponse as _,
};
use tabellarius_application::common::ports::{
    AuthorizationRequest, IdentityProvider, IdentityProviderError, VerifiedIdentity,
};
use tokio::sync::RwLock;
use url::Url;

/// How long discovered provider metadata (and its JWKS) is reused.
pub const METADATA_TTL: Duration = Duration::from_secs(60 * 60);

/// After a failed discovery, requests fail fast (or use stale metadata) for this long.
pub const FAILURE_BACKOFF: Duration = Duration::from_secs(30);

/// Stale metadata is still used during an outage for at most this long.
pub const STALE_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

/// Scopes requested on top of `openid`.
const SCOPES: [&str; 2] = ["profile", "email"];

/// Client registration at the provider, from configuration.
#[derive(Debug, Clone)]
pub struct OidcSettings {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub post_logout_redirect_uri: Option<String>,
    /// Production: the issuer and every discovered endpoint must use https.
    pub require_https: bool,
}

type DiscoveredClient = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

struct CachedMetadata {
    metadata: ProviderMetadataWithLogout,
    fetched_at: Instant,
}

pub struct OidcIdentityProvider {
    settings: OidcSettings,
    issuer: IssuerUrl,
    redirect_uri: RedirectUrl,
    http: reqwest::Client,
    cache: RwLock<Option<CachedMetadata>>,
    failed_at: std::sync::Mutex<Option<Instant>>,
}

impl OidcIdentityProvider {
    /// Validates the settings. Nothing is fetched until the first sign-in, so the site starts
    /// even while the provider is unreachable.
    pub fn new(settings: OidcSettings) -> Result<Self, String> {
        if settings.require_https {
            let plain = [
                ("OIDC_ISSUER", Some(&settings.issuer)),
                ("OIDC_REDIRECT_URI", Some(&settings.redirect_uri)),
                (
                    "OIDC_POST_LOGOUT_REDIRECT_URI",
                    settings.post_logout_redirect_uri.as_ref(),
                ),
            ]
            .into_iter()
            .find(|(_, v)| v.is_some_and(|v| !v.starts_with("https://")));
            if let Some((name, _)) = plain {
                return Err(format!("{name} must use https"));
            }
        }
        let issuer = IssuerUrl::new(settings.issuer.clone())
            .map_err(|e| format!("OIDC_ISSUER is not a valid URL: {e}"))?;
        let redirect_uri = RedirectUrl::new(settings.redirect_uri.clone())
            .map_err(|e| format!("OIDC_REDIRECT_URI is not a valid URL: {e}"))?;
        if let Some(uri) = &settings.post_logout_redirect_uri {
            Url::parse(uri)
                .map_err(|e| format!("OIDC_POST_LOGOUT_REDIRECT_URI is not a valid URL: {e}"))?;
        }
        let http = reqwest::Client::builder()
            // Following redirects from the token endpoint would enable SSRF.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(|e| format!("cannot build the HTTP client: {e}"))?;
        Ok(Self {
            settings,
            issuer,
            redirect_uri,
            http,
            cache: RwLock::new(None),
            failed_at: std::sync::Mutex::new(None),
        })
    }

    /// Discovers the provider. Discovery requires the advertised issuer to equal the configured
    /// one exactly, and providers differ on a trailing slash (`https://sso.example.com` vs
    /// `https://sso.example.com/`), so on failure the other spelling is tried once. The
    /// metadata's own issuer is what id tokens are then checked against.
    async fn discover(&self) -> Result<ProviderMetadataWithLogout, String> {
        let first = ProviderMetadataWithLogout::discover_async(self.issuer.clone(), &self.http)
            .await
            .map_err(|e| format!("discovery failed: {e}"));
        if first.is_ok() {
            return first;
        }
        let configured = self.issuer.as_str();
        let alternative = match configured.strip_suffix('/') {
            Some(trimmed) => trimmed.to_owned(),
            None => format!("{configured}/"),
        };
        match IssuerUrl::new(alternative) {
            Ok(issuer) => ProviderMetadataWithLogout::discover_async(issuer, &self.http)
                .await
                .map_err(|_| first.unwrap_err()),
            Err(_) => first,
        }
    }

    async fn metadata(
        &self,
        force_refresh: bool,
    ) -> Result<ProviderMetadataWithLogout, IdentityProviderError> {
        let cached = self
            .cache
            .read()
            .await
            .as_ref()
            .map(|c| (c.metadata.clone(), c.fetched_at));
        if !force_refresh
            && let Some((metadata, fetched_at)) = &cached
            && fetched_at.elapsed() < METADATA_TTL
        {
            return Ok(metadata.clone());
        }
        // After a failed discovery, don't hit the provider again for a while: an outage must
        // not cost every visitor a slow request.
        let recently_failed = self
            .failed_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some_and(|at| at.elapsed() < FAILURE_BACKOFF);
        if recently_failed {
            return match cached {
                Some((metadata, fetched_at)) if fetched_at.elapsed() < STALE_LIMIT => Ok(metadata),
                _ => Err(IdentityProviderError::Unavailable(
                    "provider unavailable (backing off)".into(),
                )),
            };
        }
        let fetched = self
            .discover()
            .await
            .and_then(|m| self.check_endpoints(&m).map(|()| m));
        match fetched {
            Ok(metadata) => {
                *self
                    .failed_at
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                *self.cache.write().await = Some(CachedMetadata {
                    metadata: metadata.clone(),
                    fetched_at: Instant::now(),
                });
                Ok(metadata)
            }
            Err(error) => {
                *self
                    .failed_at
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now());
                match cached {
                    // Keep serving the last good metadata through a short outage.
                    Some((metadata, fetched_at)) if fetched_at.elapsed() < STALE_LIMIT => {
                        tracing::warn!(%error, "OIDC discovery failed; using cached metadata");
                        Ok(metadata)
                    }
                    _ => Err(IdentityProviderError::Unavailable(error)),
                }
            }
        }
    }

    /// In production every endpoint we will call or send the browser to must be https.
    fn check_endpoints(&self, m: &ProviderMetadataWithLogout) -> Result<(), String> {
        if !self.settings.require_https {
            return Ok(());
        }
        let mut urls = vec![
            (
                "authorization_endpoint",
                m.authorization_endpoint().url().as_str().to_owned(),
            ),
            ("jwks_uri", m.jwks_uri().url().as_str().to_owned()),
        ];
        if let Some(token) = m.token_endpoint() {
            urls.push(("token_endpoint", token.url().as_str().to_owned()));
        }
        if let Some(end) = &m.additional_metadata().end_session_endpoint {
            urls.push(("end_session_endpoint", end.url().as_str().to_owned()));
        }
        match urls
            .into_iter()
            .find(|(_, url)| !url.starts_with("https://"))
        {
            Some((name, url)) => Err(format!("discovered {name} is not https: {url}")),
            None => Ok(()),
        }
    }

    fn client(&self, metadata: ProviderMetadataWithLogout) -> DiscoveredClient {
        CoreClient::from_provider_metadata(
            metadata,
            ClientId::new(self.settings.client_id.clone()),
            Some(ClientSecret::new(self.settings.client_secret.clone())),
        )
        .set_redirect_uri(self.redirect_uri.clone())
    }
}

fn rejected(error: impl std::fmt::Display) -> IdentityProviderError {
    IdentityProviderError::Rejected(error.to_string())
}

#[async_trait]
impl IdentityProvider for OidcIdentityProvider {
    async fn authorization_request(&self) -> Result<AuthorizationRequest, IdentityProviderError> {
        let client = self.client(self.metadata(false).await?);
        let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .set_pkce_challenge(pkce_challenge);
        for scope in SCOPES {
            request = request.add_scope(Scope::new(scope.to_owned()));
        }
        let (url, state, nonce) = request.url();
        Ok(AuthorizationRequest {
            url: url.to_string(),
            state: state.secret().clone(),
            nonce: nonce.secret().clone(),
            pkce_verifier: pkce_verifier.secret().clone(),
        })
    }

    async fn exchange_code(
        &self,
        code: &str,
        pkce_verifier: &str,
        nonce: &str,
    ) -> Result<VerifiedIdentity, IdentityProviderError> {
        let client = self.client(self.metadata(false).await?);
        let token_response = client
            .exchange_code(AuthorizationCode::new(code.to_owned()))
            .map_err(rejected)?
            .set_pkce_verifier(PkceCodeVerifier::new(pkce_verifier.to_owned()))
            .request_async(&self.http)
            .await
            .map_err(|e| rejected(format!("token request failed: {e}")))?;
        let id_token = token_response
            .id_token()
            .ok_or_else(|| rejected("the token response has no id_token"))?;
        let nonce = Nonce::new(nonce.to_owned());

        let claims = match id_token.claims(&client.id_token_verifier(), &nonce) {
            Ok(claims) => claims.clone(),
            Err(ClaimsVerificationError::SignatureVerification(first_error)) => {
                // The provider may have rotated its keys since the metadata was cached.
                tracing::info!(%first_error, "ID token signature not verified; refreshing JWKS");
                let client = self.client(self.metadata(true).await?);
                id_token
                    .claims(&client.id_token_verifier(), &nonce)
                    .map_err(|e| rejected(format!("invalid ID token: {e}")))?
                    .clone()
            }
            Err(error) => return Err(rejected(format!("invalid ID token: {error}"))),
        };

        Ok(VerifiedIdentity {
            subject: claims.subject().as_str().to_owned(),
            email: claims.email().map(|email| email.as_str().to_owned()),
            email_verified: claims.email_verified().unwrap_or(false),
            name: claims
                .name()
                .and_then(|name| name.get(None))
                .map(|name| name.as_str().to_owned()),
            id_token: id_token.to_string(),
        })
    }

    async fn end_session_url(
        &self,
        id_token_hint: Option<&str>,
    ) -> Result<Option<String>, IdentityProviderError> {
        let metadata = self.metadata(false).await?;
        let Some(endpoint) = metadata.additional_metadata().end_session_endpoint.as_ref() else {
            return Ok(None);
        };
        let mut url = endpoint.url().clone();
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("client_id", &self.settings.client_id);
            if let Some(hint) = id_token_hint {
                query.append_pair("id_token_hint", hint);
            }
            if let Some(uri) = &self.settings.post_logout_redirect_uri {
                query.append_pair("post_logout_redirect_uri", uri);
            }
        }
        Ok(Some(url.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> OidcSettings {
        OidcSettings {
            issuer: "https://sso.example.com".into(),
            client_id: "tabellarius".into(),
            client_secret: "secret".into(),
            redirect_uri: "http://localhost:5200/auth/callback".into(),
            post_logout_redirect_uri: Some("http://localhost:5200/".into()),
            require_https: false,
        }
    }

    #[test]
    fn accepts_valid_settings() {
        assert!(OidcIdentityProvider::new(settings()).is_ok());
    }

    #[test]
    fn production_requires_https_everywhere() {
        let mut s = settings();
        s.require_https = true;
        s.redirect_uri = "https://tabellarius.example.com/auth/callback".into();
        s.post_logout_redirect_uri = Some("https://tabellarius.example.com/".into());
        assert!(OidcIdentityProvider::new(s.clone()).is_ok());
        let mut plain_issuer = s.clone();
        plain_issuer.issuer = "http://sso.example.com".into();
        assert!(
            OidcIdentityProvider::new(plain_issuer)
                .err()
                .unwrap()
                .contains("OIDC_ISSUER")
        );
        let mut plain_logout = s;
        plain_logout.post_logout_redirect_uri = Some("http://tabellarius.example.com/".into());
        assert!(
            OidcIdentityProvider::new(plain_logout)
                .err()
                .unwrap()
                .contains("OIDC_POST_LOGOUT_REDIRECT_URI")
        );
    }

    #[test]
    fn rejects_invalid_urls() {
        let mut bad = settings();
        bad.redirect_uri = "not a url".into();
        assert!(OidcIdentityProvider::new(bad).is_err());

        let mut bad = settings();
        bad.post_logout_redirect_uri = Some("::".into());
        assert!(OidcIdentityProvider::new(bad).is_err());
    }
}
