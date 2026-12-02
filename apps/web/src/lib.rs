//! Tabellarius website host: the landing page and download page (static Angular build),
//! sign-in through an OpenID Connect provider, `/api/**` and health endpoints.

pub mod config;
mod cookies;
mod endpoints;
mod errors;
pub mod rate_limit;
pub mod security_headers;
pub mod state;

use std::path::Path;
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use tabellarius_application::ErrorCode;
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;

pub use config::Config;
pub use state::AppState;

/// Builds the HTTP application. `web_root` holds the built frontend; unknown non-API paths
/// fall back to its `index.html` so client-side routes (`/app`, `/download`) load.
pub fn router(state: AppState, web_root: &Path) -> Router {
    let no_store = SetResponseHeaderLayer::overriding(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );

    let api = Router::new()
        .route("/me", get(endpoints::me::get))
        .route(
            "/telemetry/events",
            post(endpoints::telemetry::events::post),
        )
        .route("/admin/stats", get(endpoints::admin::stats::get))
        .route("/legal/operator", get(endpoints::legal::operator::get))
        .fallback(api_not_found)
        .layer(no_store.clone());

    let auth = Router::new()
        .route("/login", get(endpoints::auth::login::get))
        .route("/callback", get(endpoints::auth::callback::get))
        .route("/logout", post(endpoints::auth::logout::post))
        .layer(no_store);

    // Installers and their manifest: a real 404 when missing, never the SPA's index.html.
    let downloads = ServeDir::new(web_root.join("downloads"));

    // Static files as they are; every other path (client-side routes, "/") gets the HTML shell
    // with a per-request CSP nonce.
    let root = web_root.to_path_buf();
    let shell = {
        let root = root.clone();
        move || security_headers::index(root.clone())
    };
    let site = ServeDir::new(web_root)
        .append_index_html_on_directories(false)
        .fallback(get(shell.clone()));
    let strict_transport = state.strict_transport;

    Router::new()
        .route("/health/live", get(endpoints::health::live))
        .route("/health", get(endpoints::health::ready))
        .route("/install.ps1", get(endpoints::install::get))
        .nest("/api", api)
        .nest("/auth", auth)
        .nest_service("/downloads", downloads)
        .route("/index.html", get(shell))
        .fallback_service(site)
        .with_state(state)
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_str(&security_headers::static_csp()).expect("valid CSP"),
        ))
        .layer(security_header(
            "permissions-policy",
            security_headers::PERMISSIONS_POLICY,
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::STRICT_TRANSPORT_SECURITY,
            strict_transport.then(|| HeaderValue::from_static(security_headers::HSTS)),
        ))
        .layer(security_header("x-content-type-options", "nosniff"))
        .layer(security_header("x-frame-options", "DENY"))
        .layer(security_header("referrer-policy", "no-referrer"))
        .layer(TraceLayer::new_for_http())
}

fn security_header(name: &'static str, value: &'static str) -> SetResponseHeaderLayer<HeaderValue> {
    SetResponseHeaderLayer::if_not_present(
        HeaderName::from_static(name),
        HeaderValue::from_static(value),
    )
}

async fn api_not_found() -> Response {
    errors::envelope(
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "tabNotFoundException",
    )
}

/// Periodically removes expired sessions and login attempts, and once a day applies the
/// usage-statistics retention.
pub fn spawn_housekeeping(state: AppState, every: Duration) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(every);
        let mut last_telemetry_purge: Option<std::time::Instant> = None;
        loop {
            interval.tick().await;
            match state.purge_expired.execute().await {
                Ok(purged) => tracing::debug!(?purged, "expired sessions purged"),
                Err(error) => tracing::warn!(%error, "housekeeping failed"),
            }
            if last_telemetry_purge.is_none_or(|at| at.elapsed() >= Duration::from_secs(24 * 3600))
            {
                last_telemetry_purge = Some(std::time::Instant::now());
                match state.purge_telemetry.execute().await {
                    Ok(purged) => tracing::info!(?purged, "usage statistics retention applied"),
                    Err(error) => tracing::warn!(%error, "usage statistics retention failed"),
                }
            }
        }
    })
}
