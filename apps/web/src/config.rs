//! The only place that reads configuration. Every setting comes from an environment variable;
//! see the configuration table in README.md.

use std::net::SocketAddr;
use std::path::PathBuf;

use serde::Serialize;
use tabellarius_infrastructure_oidc::OidcSettings;
use tabellarius_infrastructure_postgres::{PostgresSettings, ssl_mode_for};

/// Redirect URI used in Development when `OIDC_REDIRECT_URI` is not set.
pub const DEV_REDIRECT_URI: &str = "http://localhost:5200/auth/callback";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    Development,
    Production,
}

#[derive(Debug, Clone)]
pub enum DatabaseConfig {
    /// Volatile storage; Development only.
    InMemory,
    Postgres(PostgresSettings),
}

/// Who runs this deployment, shown on the privacy policy (`/privacy`). Every field is optional:
/// the page shows placeholders for unset ones. Never hardcode these (public repository).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorDetails {
    /// `SITE_OPERATOR_NAME`: person or organization responsible for the deployment.
    pub name: Option<String>,
    /// `SITE_OPERATOR_EMAIL`: privacy contact address.
    pub email: Option<String>,
    /// `SITE_OPERATOR_ADDRESS`: postal address or country, free text.
    pub address: Option<String>,
}

/// Longest accepted operator detail; longer values are ignored (treated as unset).
pub const OPERATOR_DETAIL_MAX_CHARS: usize = 300;

#[derive(Debug, Clone)]
pub struct Config {
    pub environment: Environment,
    pub listen_addr: SocketAddr,
    /// Folder with the built web frontend (`index.html` and assets).
    pub web_root: PathBuf,
    pub database: DatabaseConfig,
    /// `None` when no provider is configured: the site runs, sign-in answers "unavailable".
    pub oidc: Option<OidcSettings>,
    /// Adds `Secure` (and the `__Host-` prefix) to cookies. Off only for plain-http development.
    pub cookie_secure: bool,
    /// Verified emails allowed to read usage statistics (`ADMIN_EMAILS`, comma separated).
    /// Empty = nobody.
    pub admin_emails: Vec<String>,
    /// Provider subjects (`sub`) allowed to read usage statistics (`ADMIN_SUBS`).
    pub admin_subs: Vec<String>,
    /// Telemetry events accepted per client IP and minute.
    pub telemetry_rate_per_minute: u32,
    /// New telemetry installs accepted per hour (`TELEMETRY_MAX_NEW_INSTALLS_PER_HOUR`).
    pub telemetry_max_new_installs_per_hour: u32,
    /// `/auth/login` + `/auth/callback` requests per client IP and minute.
    pub auth_rate_per_minute: u32,
    /// Ceiling of sign-ins in progress (`MAX_PENDING_SIGN_INS`).
    pub max_pending_sign_ins: u64,
    /// Operator identity and contact for the privacy policy (`SITE_OPERATOR_*`).
    pub operator: OperatorDetails,
    /// Public URL of the site, injected into `/install.ps1`: `PUBLIC_BASE_URL`, else the origin of
    /// `OIDC_REDIRECT_URI`; `None` = the request's `Host`.
    pub public_base_url: Option<String>,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Builds the configuration from any variable source (tests pass a map).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let get = |name: &str| {
            lookup(name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };

        let environment = match get("APP_ENVIRONMENT").as_deref() {
            None | Some("Production") => Environment::Production,
            Some("Development") => Environment::Development,
            Some(other) => {
                return Err(format!(
                    "APP_ENVIRONMENT must be Development or Production, not {other:?}"
                ));
            }
        };

        let listen_addr = get("APP_LISTEN_ADDR")
            .unwrap_or_else(|| "127.0.0.1:5200".to_owned())
            .parse()
            .map_err(|e| format!("APP_LISTEN_ADDR is not a socket address: {e}"))?;

        let web_root = PathBuf::from(get("WEB_ROOT").unwrap_or_else(|| "wwwroot".to_owned()));

        let database = match get("DB_PROVIDER").as_deref() {
            Some("InMemory") if environment == Environment::Development => DatabaseConfig::InMemory,
            Some("InMemory") => {
                return Err(
                    "DB_PROVIDER=InMemory is only allowed when APP_ENVIRONMENT=Development".into(),
                );
            }
            None | Some("Postgres") => {
                let require = |name: &str| get(name).ok_or_else(|| format!("{name} is required"));
                let host = require("DB_HOST")?;
                let ssl_mode = ssl_mode_for(&host, get("DB_SSLMODE").as_deref())?;
                DatabaseConfig::Postgres(PostgresSettings {
                    host,
                    port: get("DB_PORT")
                        .unwrap_or_else(|| "5432".to_owned())
                        .parse()
                        .map_err(|e| format!("DB_PORT is not a port number: {e}"))?,
                    database: require("DB_NAME")?,
                    user: require("DB_USER")?,
                    password: require("DB_PASSWORD")?,
                    ssl_mode,
                })
            }
            Some(other) => {
                return Err(format!(
                    "DB_PROVIDER must be Postgres or InMemory, not {other:?}"
                ));
            }
        };

        let oidc = read_oidc(&get, environment)?;

        let cookie_secure = environment == Environment::Production
            || oidc
                .as_ref()
                .is_some_and(|oidc| oidc.redirect_uri.starts_with("https://"));

        let admin_emails = get("ADMIN_EMAILS")
            .map(|v| {
                v.split(',')
                    .map(|e| e.trim().to_owned())
                    .filter(|e| !e.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let admin_subs = get("ADMIN_SUBS")
            .map(|v| {
                v.split(',')
                    .map(|e| e.trim().to_owned())
                    .filter(|e| !e.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let number = |name: &str, default: u64| -> Result<u64, String> {
            get(name)
                .map(|v| {
                    v.parse::<u64>()
                        .map_err(|e| format!("{name} is not a number: {e}"))
                })
                .transpose()
                .map(|v| v.unwrap_or(default))
        };
        let as_u32 =
            |name: &str, v: u64| u32::try_from(v).map_err(|_| format!("{name} is too large"));
        let telemetry_rate_per_minute = as_u32(
            "TELEMETRY_RATE_PER_MINUTE",
            number("TELEMETRY_RATE_PER_MINUTE", 120)?,
        )?;
        let telemetry_max_new_installs_per_hour = as_u32(
            "TELEMETRY_MAX_NEW_INSTALLS_PER_HOUR",
            number("TELEMETRY_MAX_NEW_INSTALLS_PER_HOUR", 1000)?,
        )?;
        let auth_rate_per_minute =
            as_u32("AUTH_RATE_PER_MINUTE", number("AUTH_RATE_PER_MINUTE", 30)?)?;
        let max_pending_sign_ins = number("MAX_PENDING_SIGN_INS", 10_000)?;
        let detail = |name: &str| {
            get(name).filter(|v| {
                v.chars().count() <= OPERATOR_DETAIL_MAX_CHARS && !v.chars().any(char::is_control)
            })
        };
        let operator = OperatorDetails {
            name: detail("SITE_OPERATOR_NAME"),
            email: detail("SITE_OPERATOR_EMAIL")
                .filter(|v| v.contains('@') && !v.chars().any(char::is_whitespace)),
            address: detail("SITE_OPERATOR_ADDRESS"),
        };

        let public_base_url = get("PUBLIC_BASE_URL").or_else(|| {
            oidc.as_ref()
                .and_then(|oidc| url::Url::parse(&oidc.redirect_uri).ok())
                .map(|url| url.origin().ascii_serialization())
        });

        Ok(Self {
            environment,
            listen_addr,
            web_root,
            database,
            oidc,
            cookie_secure,
            admin_emails,
            admin_subs,
            telemetry_rate_per_minute,
            telemetry_max_new_installs_per_hour,
            auth_rate_per_minute,
            max_pending_sign_ins,
            operator,
            public_base_url,
        })
    }
}

fn read_oidc(
    get: &impl Fn(&str) -> Option<String>,
    environment: Environment,
) -> Result<Option<OidcSettings>, String> {
    let issuer = get("OIDC_ISSUER");
    let client_id = get("OIDC_CLIENT_ID");
    let client_secret = get("OIDC_CLIENT_SECRET");
    if issuer.is_none() && client_id.is_none() && client_secret.is_none() {
        return Ok(None);
    }
    let (Some(issuer), Some(client_id), Some(client_secret)) = (issuer, client_id, client_secret)
    else {
        return Err(
            "OIDC_ISSUER, OIDC_CLIENT_ID and OIDC_CLIENT_SECRET must be set together".into(),
        );
    };
    let redirect_uri = match (get("OIDC_REDIRECT_URI"), environment) {
        (Some(uri), _) => uri,
        (None, Environment::Development) => DEV_REDIRECT_URI.to_owned(),
        (None, Environment::Production) => return Err("OIDC_REDIRECT_URI is required".into()),
    };
    let post_logout_redirect_uri = get("OIDC_POST_LOGOUT_REDIRECT_URI");
    if environment == Environment::Production {
        let checks = [
            ("OIDC_ISSUER", Some(&issuer)),
            ("OIDC_REDIRECT_URI", Some(&redirect_uri)),
            (
                "OIDC_POST_LOGOUT_REDIRECT_URI",
                post_logout_redirect_uri.as_ref(),
            ),
        ];
        if let Some((name, _)) = checks
            .into_iter()
            .find(|(_, v)| v.is_some_and(|v| !v.starts_with("https://")))
        {
            return Err(format!("{name} must use https in Production"));
        }
    }
    Ok(Some(OidcSettings {
        issuer,
        client_id,
        client_secret,
        redirect_uri,
        post_logout_redirect_uri,
        require_https: environment == Environment::Production,
    }))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn config(vars: &[(&str, &str)]) -> Result<Config, String> {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Config::from_lookup(|name| map.get(name).cloned())
    }

    const DEV_IN_MEMORY: [(&str, &str); 2] = [
        ("APP_ENVIRONMENT", "Development"),
        ("DB_PROVIDER", "InMemory"),
    ];

    #[test]
    fn development_in_memory_defaults() {
        let config = config(&DEV_IN_MEMORY).unwrap();
        assert_eq!(config.environment, Environment::Development);
        assert_eq!(config.listen_addr.to_string(), "127.0.0.1:5200");
        assert!(matches!(config.database, DatabaseConfig::InMemory));
        assert!(config.oidc.is_none());
        assert!(!config.cookie_secure);
    }

    #[test]
    fn in_memory_is_refused_in_production() {
        assert!(config(&[("DB_PROVIDER", "InMemory")]).is_err());
    }

    #[test]
    fn postgres_requires_its_settings() {
        assert!(config(&[]).is_err());
        let config = config(&[
            ("DB_HOST", "localhost"),
            ("DB_NAME", "tabellarius"),
            ("DB_USER", "tabellarius"),
            ("DB_PASSWORD", "change-me"),
        ])
        .unwrap();
        let DatabaseConfig::Postgres(settings) = config.database else {
            panic!("expected Postgres");
        };
        assert_eq!(settings.port, 5432);
        assert!(config.cookie_secure);
    }

    #[test]
    fn oidc_settings_are_all_or_nothing() {
        let mut vars = DEV_IN_MEMORY.to_vec();
        vars.push(("OIDC_ISSUER", "https://sso.example.com"));
        assert!(config(&vars).is_err());

        vars.push(("OIDC_CLIENT_ID", "tabellarius"));
        vars.push(("OIDC_CLIENT_SECRET", "secret"));
        let oidc = config(&vars).unwrap().oidc.unwrap();
        assert_eq!(oidc.redirect_uri, DEV_REDIRECT_URI);
    }

    #[test]
    fn production_requires_an_https_redirect_uri() {
        let base = [
            ("DB_HOST", "localhost"),
            ("DB_NAME", "tabellarius"),
            ("DB_USER", "tabellarius"),
            ("DB_PASSWORD", "change-me"),
            ("OIDC_ISSUER", "https://sso.example.com"),
            ("OIDC_CLIENT_ID", "tabellarius"),
            ("OIDC_CLIENT_SECRET", "secret"),
        ];
        assert!(config(&base).is_err());

        let mut vars = base.to_vec();
        vars.push((
            "OIDC_REDIRECT_URI",
            "http://tabellarius.example.com/auth/callback",
        ));
        assert!(config(&vars).is_err());

        let mut vars = base.to_vec();
        vars.push((
            "OIDC_REDIRECT_URI",
            "https://tabellarius.example.com/auth/callback",
        ));
        assert!(config(&vars).is_ok());
    }

    /// Exactly the variables the production server has (deploys are CI/CD only): every
    /// setting added later must be optional with a safe default.
    const PRODUCTION_SERVER_ENV: [(&str, &str); 16] = [
        ("APP_ENVIRONMENT", "Production"),
        ("APP_LISTEN_ADDR", "127.0.0.1:5200"),
        ("WEB_ROOT", "/opt/tabellarius/app/wwwroot"),
        ("RUST_LOG", "info"),
        ("DB_PROVIDER", "Postgres"),
        ("DB_HOST", "127.0.0.1"),
        ("DB_PORT", "5432"),
        ("DB_NAME", "tabellarius"),
        ("DB_USER", "tabellarius"),
        ("DB_PASSWORD", "change-me"),
        ("OIDC_ISSUER", "https://sso.example.com"),
        ("OIDC_CLIENT_ID", "tabellarius-web"),
        ("OIDC_CLIENT_SECRET", "change-me"),
        (
            "OIDC_REDIRECT_URI",
            "https://tabellarius.example.com/auth/callback",
        ),
        (
            "OIDC_POST_LOGOUT_REDIRECT_URI",
            "https://tabellarius.example.com/",
        ),
        ("ADMIN_EMAILS", "admin@example.com"),
    ];

    #[test]
    fn production_starts_with_only_the_server_variables() {
        let c = config(&PRODUCTION_SERVER_ENV).expect("production config");
        assert_eq!(c.environment, Environment::Production);
        assert!(c.cookie_secure);
        assert_eq!(c.admin_emails, ["admin@example.com"]);
        assert!(c.admin_subs.is_empty());
        assert_eq!(c.telemetry_rate_per_minute, 120);
        assert_eq!(c.telemetry_max_new_installs_per_hour, 1000);
        assert_eq!(c.auth_rate_per_minute, 30);
        assert_eq!(c.max_pending_sign_ins, 10_000);
        assert_eq!(c.operator, OperatorDetails::default());
        assert_eq!(
            c.public_base_url.as_deref(),
            Some("https://tabellarius.example.com")
        );
        let DatabaseConfig::Postgres(db) = &c.database else {
            panic!("expected Postgres");
        };
        assert!(matches!(
            db.ssl_mode,
            tabellarius_infrastructure_postgres::PgSslMode::Disable
        ));
        let oidc = c.oidc.clone().unwrap();
        assert!(oidc.require_https);
        // The identity provider adapter accepts it too (no network at construction).
        assert!(tabellarius_infrastructure_oidc::OidcIdentityProvider::new(oidc).is_ok());
    }

    #[test]
    fn production_rejects_plain_http_provider_urls() {
        for (name, value) in [
            ("OIDC_ISSUER", "http://sso.example.com"),
            (
                "OIDC_POST_LOGOUT_REDIRECT_URI",
                "http://tabellarius.example.com/",
            ),
        ] {
            let mut vars = PRODUCTION_SERVER_ENV.to_vec();
            for v in &mut vars {
                if v.0 == name {
                    v.1 = value;
                }
            }
            assert!(config(&vars).unwrap_err().contains(name), "{name}");
        }
    }

    #[test]
    fn db_sslmode_is_explicit() {
        let mut vars = PRODUCTION_SERVER_ENV.to_vec();
        vars.push(("DB_SSLMODE", "verify-full"));
        let DatabaseConfig::Postgres(db) = config(&vars).unwrap().database else {
            panic!("expected Postgres");
        };
        assert!(matches!(
            db.ssl_mode,
            tabellarius_infrastructure_postgres::PgSslMode::VerifyFull
        ));
        let mut remote = PRODUCTION_SERVER_ENV.to_vec();
        remote[5] = ("DB_HOST", "db.internal.example.com");
        let DatabaseConfig::Postgres(db) = config(&remote).unwrap().database else {
            panic!("expected Postgres");
        };
        assert!(matches!(
            db.ssl_mode,
            tabellarius_infrastructure_postgres::PgSslMode::Prefer
        ));
        let mut bad = PRODUCTION_SERVER_ENV.to_vec();
        bad.push(("DB_SSLMODE", "sometimes"));
        assert!(config(&bad).is_err());
    }

    #[test]
    fn operator_details_are_optional_and_sanitized() {
        let mut vars = DEV_IN_MEMORY.to_vec();
        vars.push(("SITE_OPERATOR_NAME", "  Example Operator  "));
        vars.push(("SITE_OPERATOR_EMAIL", "privacy@example.com"));
        let long = "x".repeat(OPERATOR_DETAIL_MAX_CHARS + 1);
        vars.push(("SITE_OPERATOR_ADDRESS", &long));
        let operator = config(&vars).unwrap().operator;
        assert_eq!(operator.name.as_deref(), Some("Example Operator"));
        assert_eq!(operator.email.as_deref(), Some("privacy@example.com"));
        assert_eq!(operator.address, None);

        let mut vars = DEV_IN_MEMORY.to_vec();
        vars.push(("SITE_OPERATOR_EMAIL", "not an email"));
        vars.push((
            "SITE_OPERATOR_NAME",
            "line
break",
        ));
        let operator = config(&vars).unwrap().operator;
        assert_eq!(operator, OperatorDetails::default());
    }

    #[test]
    fn rejects_unknown_values() {
        assert!(config(&[("APP_ENVIRONMENT", "Staging")]).is_err());
        let mut vars = DEV_IN_MEMORY.to_vec();
        vars[1] = ("DB_PROVIDER", "Sqlite");
        assert!(config(&vars).is_err());
    }
}
