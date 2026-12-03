//! Update notifications and self-update of the portable install (see "Desktop updates" in
//! docs/ARCHITECTURE.md).
//!
//! The app reads the website's build manifest (`/downloads/desktop.json`, the one
//! `/install.ps1` uses) 30 seconds after start and every 6 hours: a plain HTTPS GET with no
//! identifiers. The address is a build-time setting (`TABELLARIUS_UPDATE_URL`, else derived from
//! `TABELLARIUS_STATS_URL`); builds with neither and Microsoft Store installs never check. A newer
//! version shows a Windows notification (once per version) and a banner. Builds with a public key
//! compiled in (`TABELLARIUS_UPDATE_PUBLIC_KEY`) accept only a manifest whose Ed25519 signature
//! (`desktop.json.sig`) verifies. "Update now" downloads
//! the zip, verifies its size and SHA-256 against the manifest, stages and swaps it into the
//! install folder with a journal (`install.rs`) and hands over to the new version, which must
//! confirm it started (`handoff.rs`) or the previous version is put back.

mod download;
mod error;
mod handoff;
mod install;
mod manifest;
mod platform;
mod service;
mod state;
mod version;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Emitter, Manager, State};

pub use download::{Fetcher, HttpFetcher};
pub use error::{UpdateError, codes};
pub use manifest::{
    Manifest, SignaturePolicy, compiled_manifest_url, compiled_signature_policy, manifest_url,
};
#[cfg(windows)]
pub(crate) use platform::reg_set;
pub use platform::{
    EVENT_FOCUS, PortableInstaller, ToastNotifier, UPDATED_ARG, focus_main_window, is_packaged,
    updated_tag,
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

/// Managed state: the updater of this run, and the update that started it (if any).
pub struct UpdaterState {
    pub updater: Arc<Updater>,
    data_dir: PathBuf,
    updated_tag: Option<String>,
    confirmed: AtomicBool,
}

/// The update that started this run (`--updated <tag>`), if any.
pub fn launched_by_update() -> Option<String> {
    updated_tag(std::env::args_os())
}

/// Builds the updater, finishes or undoes an interrupted update (never waits) and schedules the
/// checks.
pub fn init(app: &AppHandle, data_dir: PathBuf, updated_tag: Option<String>) -> UpdaterState {
    let current_version = app.package_info().version.to_string();
    let installer = Arc::new(PortableInstaller::new(
        app.clone(),
        data_dir.clone(),
        current_version.clone(),
    ));
    let recovery = installer.recover(updated_tag.as_deref());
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
    let manifest_url = compiled_manifest_url();
    let signature = compiled_signature_policy();
    if manifest_url.is_some() && !packaged {
        match signature {
            SignaturePolicy::NotRequired => tracing::info!(
                "update manifest signatures are not checked: no public key compiled in"
            ),
            SignaturePolicy::Unusable => tracing::warn!(
                code = codes::SIGNATURE_INVALID,
                "the compiled-in update public key is unusable: every update is refused"
            ),
            SignaturePolicy::Required(_) => {}
        }
    }
    let updater = Updater::new(
        UpdaterConfig {
            data_dir: data_dir.clone(),
            manifest_url,
            current_version,
            packaged,
            signature,
        },
        fetcher,
        notifier,
        installer,
        Arc::new(TauriSink(app.clone())),
    );
    updater.clean_up();
    match recovery {
        install::Recovery::Failed(error) => updater.report_failure(&error),
        install::Recovery::RolledBack => {
            tracing::info!(code = codes::RESTART_FAILED, "interrupted update undone");
        }
        _ => {}
    }
    let runtime = tauri::async_runtime::block_on(async { tokio::runtime::Handle::current() });
    updater.start_schedule(&runtime, FIRST_CHECK_AFTER, CHECK_EVERY);
    UpdaterState {
        updater,
        data_dir,
        updated_tag,
        confirmed: AtomicBool::new(false),
    }
}

/// The main window finished loading: a run started by an update confirms it started, so the
/// previous version commits the update and exits (once).
pub fn window_loaded(app: &AppHandle) {
    let Some(state) = app.try_state::<UpdaterState>() else {
        return;
    };
    let Some(tag) = state.updated_tag.as_deref() else {
        return;
    };
    if !state.confirmed.swap(true, Ordering::SeqCst)
        && handoff::confirm_started(&state.data_dir, tag).is_err()
    {
        tracing::info!(code = codes::RESTART_FAILED, "update start not confirmed");
    }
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
    state.updater.status()
}

/// `update_dismiss`: "Later" for this version (anything but the offered SemVer version is
/// ignored).
#[tauri::command]
pub fn update_dismiss(version: String, state: State<'_, UpdaterState>) -> UpdateStatus {
    state.updater.dismiss(&version)
}

/// `update_install`: "Update now". Resolves once the new version confirmed it started (this app
/// then exits); progress and errors also arrive as `update://status`.
#[tauri::command]
pub async fn update_install(state: State<'_, UpdaterState>) -> Result<(), UpdateError> {
    let updater = state.updater.clone();
    updater.install().await
}
