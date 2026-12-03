//! Update notifications and self-update of the portable install (see "Desktop updates" in
//! docs/ARCHITECTURE.md).
//!
//! The app reads the website's build manifest (`/downloads/desktop.json`, the one
//! `/install.ps1` uses) 30 seconds after start and every 6 hours: a plain HTTPS GET with no
//! identifiers. The address is a build-time setting (`TABELLARIUS_UPDATE_URL`, else derived from
//! `TABELLARIUS_STATS_URL`); builds with neither and Microsoft Store installs never check. A newer
//! version shows a Windows notification (once per version) and a banner; "Update now" downloads
//! the zip, verifies its size and SHA-256 against the manifest, swaps it into the install folder
//! and restarts.

mod download;
mod error;
mod install;
mod manifest;
mod platform;
mod service;
mod state;
mod version;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::{AppHandle, Emitter, State};

pub use download::{Fetcher, HttpFetcher};
pub use error::{UpdateError, codes};
pub use manifest::{Manifest, compiled_manifest_url, manifest_url};
pub use platform::{
    EVENT_FOCUS, PortableInstaller, ToastNotifier, UPDATED_ARG, focus_main_window, is_packaged,
};
pub use service::{
    CHECK_EVERY, FIRST_CHECK_AFTER, Installer, Notifier, Phase, StatusSink, UpdateStatus, Updater,
    UpdaterConfig,
};
pub use state::{STATE_FILE, UpdateState};
pub use version::is_update;

/// Every status change, for the banner.
pub const EVENT_STATUS: &str = "update://status";

/// Forwards status changes to the UI.
struct TauriSink(AppHandle);

impl StatusSink for TauriSink {
    fn status_changed(&self, status: &UpdateStatus) {
        let _ = self.0.emit(EVENT_STATUS, status);
    }
}

/// Managed state: the updater of this run.
pub struct UpdaterState(pub Arc<Updater>);

/// Whether this run was started by an update (it then waits for the previous process to exit).
pub fn started_after_update() -> bool {
    std::env::args_os().skip(1).any(|a| a == UPDATED_ARG)
}

/// Builds the updater, cleans up after an earlier update and schedules the checks.
pub fn init(app: &AppHandle, data_dir: PathBuf, after_update: bool) -> Arc<Updater> {
    let installer = Arc::new(PortableInstaller::new(app.clone()));
    installer.clean_up(after_update);
    let spanish =
        sys_locale::get_locale().is_some_and(|tag| tag.to_ascii_lowercase().starts_with("es"));
    let notifier = Arc::new(ToastNotifier {
        app: app.clone(),
        app_id: app.config().identifier.clone(),
        spanish,
    });
    let packaged = is_packaged();
    let fetcher: Arc<dyn Fetcher> = match HttpFetcher::new() {
        Ok(fetcher) => Arc::new(fetcher),
        Err(_) => Arc::new(NoFetcher),
    };
    let updater = Updater::new(
        UpdaterConfig {
            data_dir,
            manifest_url: compiled_manifest_url(),
            current_version: app.package_info().version.to_string(),
            packaged,
        },
        fetcher,
        notifier,
        installer,
        Arc::new(TauriSink(app.clone())),
    );
    updater.clean_up();
    let runtime = tauri::async_runtime::block_on(async { tokio::runtime::Handle::current() });
    updater.start_schedule(&runtime, FIRST_CHECK_AFTER, CHECK_EVERY);
    updater
}

/// Used only if no HTTPS client can be built: every check fails quietly.
struct NoFetcher;

#[async_trait::async_trait]
impl Fetcher for NoFetcher {
    async fn get(
        &self,
        _url: &url::Url,
        _max_bytes: u64,
        _sink: download::Sink<'_>,
    ) -> Result<(), UpdateError> {
        Err(UpdateError::new(codes::NETWORK, "No HTTPS client"))
    }
}

/// `update_status`: what the banner shows.
#[tauri::command]
pub fn update_status(state: State<'_, UpdaterState>) -> UpdateStatus {
    state.0.status()
}

/// `update_dismiss`: "Later" for this version.
#[tauri::command]
pub fn update_dismiss(version: String, state: State<'_, UpdaterState>) -> UpdateStatus {
    state.0.dismiss(&version)
}

/// `update_install`: "Update now". Resolves once the new version is starting (this app then
/// exits); progress and errors also arrive as `update://status`.
#[tauri::command]
pub async fn update_install(state: State<'_, UpdaterState>) -> Result<(), UpdateError> {
    let updater = state.0.clone();
    updater.install().await
}
