//! Composition root: picks the adapters from configuration and wires the use case handlers.

use std::sync::Arc;

use async_trait::async_trait;
use tabellarius_application::common::clock::{Clock, SystemClock};
use tabellarius_application::common::ports::{
    AuthorizationRequest, DatabaseHealth, IdentityProvider, IdentityProviderError,
    LoginAttemptStore, SessionStore, UserRepository, VerifiedIdentity,
};
use tabellarius_application::common::telemetry::{TelemetryLimits, TelemetryStore};
use tabellarius_application::features::auth::authenticate::AuthenticateHandler;
use tabellarius_application::features::auth::complete_sign_in::CompleteSignInHandler;
use tabellarius_application::features::auth::purge_expired::PurgeExpiredHandler;
use tabellarius_application::features::auth::sign_out::SignOutHandler;
use tabellarius_application::features::auth::start_sign_in::StartSignInHandler;
use tabellarius_application::features::telemetry::get_usage_stats::{
    AdminPolicy, GetUsageStatsHandler,
};
use tabellarius_application::features::telemetry::purge_telemetry::PurgeTelemetryHandler;
use tabellarius_application::features::telemetry::record_event::RecordEventHandler;
use tabellarius_application::features::users::get_me::GetMeHandler;
use tabellarius_infrastructure_memory::InMemoryDatabase;
use tabellarius_infrastructure_oidc::OidcIdentityProvider;
use tabellarius_infrastructure_postgres::PostgresDatabase;

use crate::config::{Config, DatabaseConfig, OperatorDetails};
use crate::cookies::CookiePolicy;
use crate::rate_limit::RateLimiter;

/// Every handler the endpoints need. Cloning is cheap.
#[derive(Clone)]
pub struct AppState(Arc<Services>);

pub struct Services {
    pub start_sign_in: StartSignInHandler,
    pub complete_sign_in: CompleteSignInHandler,
    pub authenticate: AuthenticateHandler,
    pub sign_out: SignOutHandler,
    pub get_me: GetMeHandler,
    pub purge_expired: PurgeExpiredHandler,
    pub record_telemetry: RecordEventHandler,
    pub get_usage_stats: GetUsageStatsHandler,
    pub purge_telemetry: PurgeTelemetryHandler,
    pub telemetry_rate: RateLimiter,
    pub auth_rate: RateLimiter,
    /// Send HSTS (https deployments).
    pub strict_transport: bool,
    pub database_health: Arc<dyn DatabaseHealth>,
    pub cookies: CookiePolicy,
    /// Shown on the privacy policy; from `SITE_OPERATOR_*`.
    pub operator: OperatorDetails,
    /// Injected into `/install.ps1`.
    pub public_base_url: Option<String>,
}

impl std::ops::Deref for AppState {
    type Target = Services;

    fn deref(&self) -> &Services {
        &self.0
    }
}

/// Persistence adapters behind every port, from one database.
struct Persistence {
    users: Arc<dyn UserRepository>,
    sessions: Arc<dyn SessionStore>,
    attempts: Arc<dyn LoginAttemptStore>,
    telemetry: Arc<dyn TelemetryStore>,
    health: Arc<dyn DatabaseHealth>,
}

impl Persistence {
    fn from<T>(db: Arc<T>) -> Self
    where
        T: UserRepository
            + SessionStore
            + LoginAttemptStore
            + TelemetryStore
            + DatabaseHealth
            + 'static,
    {
        Self {
            users: db.clone(),
            sessions: db.clone(),
            attempts: db.clone(),
            telemetry: db.clone(),
            health: db,
        }
    }
}

impl AppState {
    /// Connects the adapters and applies database migrations.
    pub async fn build(config: &Config) -> anyhow::Result<Self> {
        let persistence = match &config.database {
            DatabaseConfig::InMemory => {
                tracing::warn!("DB_PROVIDER=InMemory: data is lost on restart");
                Persistence::from(Arc::new(InMemoryDatabase::new()))
            }
            DatabaseConfig::Postgres(settings) => {
                let db = PostgresDatabase::connect_lazy(settings);
                db.migrate()
                    .await
                    .map_err(|e| anyhow::anyhow!("database migration failed: {e}"))?;
                Persistence::from(Arc::new(db))
            }
        };

        let provider: Arc<dyn IdentityProvider> = match &config.oidc {
            Some(settings) => Arc::new(
                OidcIdentityProvider::new(settings.clone()).map_err(|e| anyhow::anyhow!(e))?,
            ),
            None => {
                tracing::warn!("no OpenID Connect provider configured: sign-in is unavailable");
                Arc::new(NoIdentityProvider)
            }
        };

        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let Persistence {
            users,
            sessions,
            attempts,
            telemetry,
            health,
        } = persistence;
        Ok(Self(Arc::new(Services {
            start_sign_in: StartSignInHandler::new(
                provider.clone(),
                attempts.clone(),
                clock.clone(),
                config.max_pending_sign_ins,
            ),
            complete_sign_in: CompleteSignInHandler::new(
                provider.clone(),
                attempts.clone(),
                users.clone(),
                sessions.clone(),
                clock.clone(),
            ),
            authenticate: AuthenticateHandler::new(sessions.clone(), clock.clone()),
            sign_out: SignOutHandler::new(provider, sessions.clone(), clock.clone()),
            get_me: GetMeHandler::new(users.clone()),
            purge_expired: PurgeExpiredHandler::new(sessions, attempts, clock.clone()),
            record_telemetry: RecordEventHandler::new(
                telemetry.clone(),
                clock.clone(),
                TelemetryLimits {
                    max_new_installs_per_hour: config.telemetry_max_new_installs_per_hour,
                },
            ),
            get_usage_stats: GetUsageStatsHandler::new(
                telemetry.clone(),
                users,
                AdminPolicy::new(&config.admin_emails).with_subjects(&config.admin_subs),
                clock.clone(),
            ),
            purge_telemetry: PurgeTelemetryHandler::new(telemetry, clock),
            telemetry_rate: RateLimiter::per_minute(config.telemetry_rate_per_minute),
            auth_rate: RateLimiter::per_minute(config.auth_rate_per_minute),
            strict_transport: config.cookie_secure,
            database_health: health,
            cookies: CookiePolicy {
                secure: config.cookie_secure,
            },
            operator: config.operator.clone(),
            public_base_url: config.public_base_url.clone(),
        })))
    }
}

/// Stands in for the provider when none is configured.
struct NoIdentityProvider;

fn not_configured() -> IdentityProviderError {
    IdentityProviderError::Unavailable("no OpenID Connect provider configured".into())
}

#[async_trait]
impl IdentityProvider for NoIdentityProvider {
    async fn authorization_request(&self) -> Result<AuthorizationRequest, IdentityProviderError> {
        Err(not_configured())
    }

    async fn exchange_code(
        &self,
        _code: &str,
        _pkce_verifier: &str,
        _nonce: &str,
    ) -> Result<VerifiedIdentity, IdentityProviderError> {
        Err(not_configured())
    }

    async fn end_session_url(
        &self,
        _id_token_hint: Option<&str>,
    ) -> Result<Option<String>, IdentityProviderError> {
        Ok(None)
    }
}
