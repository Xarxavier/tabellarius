//! The updater: periodic checks, the one notification per version, the banner's state and
//! "Update now". Platform pieces (Windows notification, file swap, restart) come in through
//! the [`Notifier`] and [`Installer`] ports so the flow is tested without them.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tokio::runtime::Handle;
use url::Url;

use super::download::{Fetcher, download_verified, fetch_manifest};
use super::error::{UpdateError, codes};
use super::manifest::Manifest;
use super::state::UpdateState;
use super::version::is_update;

/// First check after start, so it never competes with start-up.
pub const FIRST_CHECK_AFTER: Duration = Duration::from_secs(30);
/// Then every six hours while the app runs.
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Work folder under the app's local data folder (download and unpacked files).
pub const WORK_DIR: &str = "updates";

/// Shows the Windows notification for a new version.
pub trait Notifier: Send + Sync + 'static {
    fn notify(&self, version: &str);
}

/// Puts a verified build in place and restarts into it.
pub trait Installer: Send + Sync + 'static {
    /// Whether this copy can replace itself (it is the copy `/install.ps1` installed).
    fn can_install(&self) -> bool;
    /// Unpacks `zip` (already verified) into `work` and swaps it into the install folder.
    fn install(
        &self,
        zip: &std::path::Path,
        work: &std::path::Path,
        version: &str,
    ) -> Result<(), UpdateError>;
    /// Starts the new version and closes this one.
    fn restart(&self) -> Result<(), UpdateError>;
}

/// Receives every status change (the Tauri side forwards it to the UI).
pub trait StatusSink: Send + Sync + 'static {
    fn status_changed(&self, status: &UpdateStatus);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Phase {
    Idle,
    #[serde(rename_all = "camelCase")]
    Downloading {
        received: u64,
        total: u64,
    },
    Installing,
    Restarting,
    Failed {
        code: &'static str,
        message: String,
    },
}

/// What the banner shows (`update_status` and the `update://status` event).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// This build checks for updates (an update address is compiled in, not a Store package).
    pub enabled: bool,
    pub current: String,
    /// The newer version published, if any.
    pub available: Option<String>,
    /// The user put this version off with "Later".
    pub dismissed: bool,
    /// "Update now" can replace this copy (else the banner says to run the installer again).
    pub can_install: bool,
    pub phase: Phase,
}

pub struct UpdaterConfig {
    /// The app's local data folder (state file and work folder).
    pub data_dir: PathBuf,
    /// `None`: this build has no update address and never checks.
    pub manifest_url: Option<Url>,
    pub current_version: String,
    /// Installed from the Microsoft Store (package identity): the Store updates it.
    pub packaged: bool,
}

struct Inner {
    state: UpdateState,
    available: Option<Manifest>,
    phase: Phase,
}

pub struct Updater {
    config: UpdaterConfig,
    fetcher: Arc<dyn Fetcher>,
    notifier: Arc<dyn Notifier>,
    installer: Arc<dyn Installer>,
    sink: Arc<dyn StatusSink>,
    inner: Mutex<Inner>,
}

impl Updater {
    pub fn new(
        config: UpdaterConfig,
        fetcher: Arc<dyn Fetcher>,
        notifier: Arc<dyn Notifier>,
        installer: Arc<dyn Installer>,
        sink: Arc<dyn StatusSink>,
    ) -> Arc<Self> {
        let state = UpdateState::load(&config.data_dir);
        Arc::new(Self {
            config,
            fetcher,
            notifier,
            installer,
            sink,
            inner: Mutex::new(Inner {
                state,
                available: None,
                phase: Phase::Idle,
            }),
        })
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Checks happen only with an update address and outside the Store.
    pub fn enabled(&self) -> bool {
        self.config.manifest_url.is_some() && !self.config.packaged
    }

    pub fn status(&self) -> UpdateStatus {
        let inner = self.inner();
        self.status_of(&inner)
    }

    fn status_of(&self, inner: &Inner) -> UpdateStatus {
        let available = inner.available.as_ref().map(|m| m.version.clone());
        UpdateStatus {
            enabled: self.enabled(),
            current: self.config.current_version.clone(),
            dismissed: available
                .as_deref()
                .is_some_and(|v| inner.state.is_dismissed(v)),
            available,
            can_install: self.enabled() && self.installer.can_install(),
            phase: inner.phase.clone(),
        }
    }

    fn publish(&self, inner: &Inner) {
        self.sink.status_changed(&self.status_of(inner));
    }

    fn save(&self, inner: &Inner) {
        if inner.state.save(&self.config.data_dir).is_err() {
            tracing::info!(code = codes::INSTALL_FAILED, "update state not saved");
        }
    }

    fn work_dir(&self) -> PathBuf {
        self.config.data_dir.join(WORK_DIR)
    }

    /// Removes what an earlier update left behind (work folder, replaced files).
    pub fn clean_up(&self) {
        let _ = std::fs::remove_dir_all(self.work_dir());
    }

    /// One check: fetches the manifest and, when it announces a newer version, shows it (and
    /// notifies once per version). Failures are returned and logged as a code only.
    pub async fn check(&self) -> Result<Option<String>, UpdateError> {
        let Some(url) = self.config.manifest_url.as_ref().filter(|_| self.enabled()) else {
            return Ok(None);
        };
        let manifest = match fetch_manifest(self.fetcher.as_ref(), url).await {
            Ok(manifest) => manifest,
            Err(error) => {
                tracing::info!(code = error.code, "update check failed");
                return Err(error);
            }
        };
        let newer = is_update(&self.config.current_version, &manifest.version);
        let mut inner = self.inner();
        if matches!(
            inner.phase,
            Phase::Downloading { .. } | Phase::Installing | Phase::Restarting
        ) {
            // An update is under way: keep its manifest.
            return Ok(inner.available.as_ref().map(|m| m.version.clone()));
        }
        if !newer {
            inner.available = None;
            self.publish(&inner);
            return Ok(None);
        }
        let version = manifest.version.clone();
        let changed = inner.available.as_ref() != Some(&manifest);
        inner.available = Some(manifest);
        if inner.state.should_notify(&version) {
            inner.state.notified = Some(version.clone());
            self.save(&inner);
            self.notifier.notify(&version);
        }
        if changed {
            tracing::info!("update available");
        }
        self.publish(&inner);
        Ok(Some(version))
    }

    /// "Later": hides the banner for this version (a newer one shows it again).
    pub fn dismiss(&self, version: &str) -> UpdateStatus {
        let mut inner = self.inner();
        if inner
            .available
            .as_ref()
            .is_some_and(|m| m.version == version)
        {
            inner.state.dismissed = Some(version.to_owned());
            if matches!(inner.phase, Phase::Failed { .. }) {
                inner.phase = Phase::Idle;
            }
            self.save(&inner);
            self.publish(&inner);
        }
        self.status_of(&inner)
    }

    fn set_phase(&self, phase: Phase) {
        let mut inner = self.inner();
        inner.phase = phase;
        self.publish(&inner);
    }

    /// "Update now": download, verify, install, restart. On failure the installed version is
    /// kept, the work folder removed and the banner shows the error.
    pub async fn install(self: &Arc<Self>) -> Result<(), UpdateError> {
        let manifest = {
            let mut inner = self.inner();
            if matches!(
                inner.phase,
                Phase::Downloading { .. } | Phase::Installing | Phase::Restarting
            ) {
                return Err(UpdateError::new(
                    codes::BUSY,
                    "An update is already running",
                ));
            }
            let Some(manifest) = inner.available.clone().filter(|_| self.enabled()) else {
                return Err(UpdateError::new(
                    codes::NOT_AVAILABLE,
                    "No update is available",
                ));
            };
            if !self.installer.can_install() {
                return Err(UpdateError::new(
                    codes::NOT_INSTALLED,
                    "This copy was not installed with the installer; run it again to update",
                ));
            }
            inner.phase = Phase::Downloading {
                received: 0,
                total: manifest.size,
            };
            self.publish(&inner);
            manifest
        };
        let result = self.download_and_install(&manifest).await;
        match result {
            Ok(()) => {
                self.set_phase(Phase::Restarting);
                tracing::info!("update installed, restarting");
                self.installer.restart().inspect_err(|e| self.fail(e))
            }
            Err(error) => {
                self.clean_up();
                self.fail(&error);
                Err(error)
            }
        }
    }

    fn fail(&self, error: &UpdateError) {
        tracing::info!(code = error.code, "update failed");
        self.set_phase(Phase::Failed {
            code: error.code,
            message: error.message.clone(),
        });
    }

    async fn download_and_install(
        self: &Arc<Self>,
        manifest: &Manifest,
    ) -> Result<(), UpdateError> {
        let url = self
            .config
            .manifest_url
            .as_ref()
            .ok_or_else(|| UpdateError::new(codes::NOT_AVAILABLE, "No update address"))?;
        let zip_url = manifest.download_url(url)?;
        let work = self.work_dir();
        let _ = std::fs::remove_dir_all(&work);
        let zip = work.join(&manifest.file);
        let total = manifest.size;
        // Progress at most every 1 % (and at the end), not per network chunk.
        let mut last_percent = 0;
        let this = self.clone();
        download_verified(
            self.fetcher.as_ref(),
            &zip_url,
            manifest,
            &zip,
            &mut |received| {
                let percent = received * 100 / total.max(1);
                if percent != last_percent || received == total {
                    last_percent = percent;
                    this.set_phase(Phase::Downloading { received, total });
                }
            },
        )
        .await?;
        self.set_phase(Phase::Installing);
        let installer = self.installer.clone();
        let version = manifest.version.clone();
        let staged = work.join("staged");
        tokio::task::spawn_blocking(move || installer.install(&zip, &staged, &version))
            .await
            .map_err(|_| UpdateError::new(codes::INSTALL_FAILED, "The installation stopped"))?
    }

    /// Checks after [`FIRST_CHECK_AFTER`], then every [`CHECK_EVERY`], on `runtime`. Does
    /// nothing in builds that never check.
    pub fn start_schedule(self: &Arc<Self>, runtime: &Handle, first: Duration, every: Duration) {
        if !self.enabled() {
            return;
        }
        let this = Arc::downgrade(self);
        runtime.spawn(async move {
            tokio::time::sleep(first).await;
            loop {
                let Some(updater) = this.upgrade() else {
                    return;
                };
                let _ = updater.check().await;
                drop(updater);
                tokio::time::sleep(every).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sha2::{Digest, Sha256};

    use super::*;
    use crate::update::download::hex;
    use crate::update::download::tests::FakeFetcher;
    use crate::update::state::STATE_FILE;

    const MANIFEST_URL: &str = "https://tabellarius.example.com/downloads/desktop.json";
    const ZIP_URL: &str = "https://tabellarius.example.com/downloads/tabellarius-0.4.0-win-x64.zip";

    #[derive(Default)]
    struct Recorder {
        notified: Mutex<Vec<String>>,
        statuses: Mutex<Vec<UpdateStatus>>,
        installed: Mutex<Vec<(Vec<u8>, String)>>,
        restarts: Mutex<u32>,
        cannot_install: bool,
        install_error: Option<UpdateError>,
    }

    impl Notifier for Recorder {
        fn notify(&self, version: &str) {
            self.notified.lock().unwrap().push(version.to_owned());
        }
    }

    impl StatusSink for Recorder {
        fn status_changed(&self, status: &UpdateStatus) {
            self.statuses.lock().unwrap().push(status.clone());
        }
    }

    impl Installer for Recorder {
        fn can_install(&self) -> bool {
            !self.cannot_install
        }
        fn install(&self, zip: &Path, _work: &Path, version: &str) -> Result<(), UpdateError> {
            if let Some(error) = &self.install_error {
                return Err(error.clone());
            }
            self.installed
                .lock()
                .unwrap()
                .push((std::fs::read(zip).unwrap(), version.to_owned()));
            Ok(())
        }
        fn restart(&self) -> Result<(), UpdateError> {
            *self.restarts.lock().unwrap() += 1;
            Ok(())
        }
    }

    fn manifest_json(version: &str, body: &[u8]) -> Vec<u8> {
        format!(
            r#"{{"version":"{version}","file":"tabellarius-{version}-win-x64.zip","sha256":"{}","size":{},"date":"2026-01-15T09:00:00Z"}}"#,
            hex(&Sha256::digest(body)),
            body.len()
        )
        .into_bytes()
    }

    struct Setup {
        _dir: tempfile::TempDir,
        dir: PathBuf,
        fetcher: Arc<FakeFetcher>,
        recorder: Arc<Recorder>,
    }

    fn setup(recorder: Recorder) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        Setup {
            dir: dir.path().to_owned(),
            _dir: dir,
            fetcher: Arc::new(FakeFetcher::default()),
            recorder: Arc::new(recorder),
        }
    }

    fn updater(s: &Setup, current: &str, url: Option<&str>, packaged: bool) -> Arc<Updater> {
        Updater::new(
            UpdaterConfig {
                data_dir: s.dir.clone(),
                manifest_url: url.map(|u| Url::parse(u).unwrap()),
                current_version: current.into(),
                packaged,
            },
            s.fetcher.clone(),
            s.recorder.clone(),
            s.recorder.clone(),
            s.recorder.clone(),
        )
    }

    #[tokio::test]
    async fn announces_a_newer_version_once() {
        let s = setup(Recorder::default());
        s.fetcher
            .serve(MANIFEST_URL, Ok(manifest_json("0.4.0", b"zip")));
        let first = updater(&s, "0.3.0", Some(MANIFEST_URL), false);
        assert_eq!(first.check().await.unwrap().as_deref(), Some("0.4.0"));
        assert_eq!(first.check().await.unwrap().as_deref(), Some("0.4.0"));
        let status = first.status();
        assert_eq!(status.available.as_deref(), Some("0.4.0"));
        assert!(status.enabled && status.can_install && !status.dismissed);
        assert_eq!(*s.recorder.notified.lock().unwrap(), ["0.4.0"]);

        // A restart remembers the notification: no second one for the same version.
        let second = updater(&s, "0.3.0", Some(MANIFEST_URL), false);
        second.check().await.unwrap();
        assert_eq!(*s.recorder.notified.lock().unwrap(), ["0.4.0"]);
        assert_eq!(second.status().available.as_deref(), Some("0.4.0"));
        assert!(s.dir.join(STATE_FILE).exists());
        // The request is a plain GET of the manifest: no query, nothing else.
        assert!(s.fetcher.requests().iter().all(|r| r == MANIFEST_URL));
    }

    #[tokio::test]
    async fn the_same_or_an_older_version_shows_nothing() {
        for published in ["0.3.0", "0.2.9", "0.4.0-beta.1"] {
            let s = setup(Recorder::default());
            s.fetcher
                .serve(MANIFEST_URL, Ok(manifest_json(published, b"zip")));
            let updater = updater(&s, "0.3.0", Some(MANIFEST_URL), false);
            assert_eq!(updater.check().await.unwrap(), None, "{published}");
            assert_eq!(updater.status().available, None);
            assert!(s.recorder.notified.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn store_packages_and_builds_without_an_address_never_check() {
        let s = setup(Recorder::default());
        s.fetcher
            .serve(MANIFEST_URL, Ok(manifest_json("9.0.0", b"zip")));
        let packaged = updater(&s, "0.3.0", Some(MANIFEST_URL), true);
        assert_eq!(packaged.check().await.unwrap(), None);
        assert!(!packaged.status().enabled && !packaged.status().can_install);
        let unconfigured = updater(&s, "0.3.0", None, false);
        assert_eq!(unconfigured.check().await.unwrap(), None);
        assert!(s.fetcher.requests().is_empty(), "no request at all");
        assert!(packaged.install().await.is_err());
        assert!(s.recorder.notified.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn failures_are_quiet_and_change_nothing() {
        let s = setup(Recorder::default());
        s.fetcher
            .serve(MANIFEST_URL, Ok(b"<html>oops</html>".to_vec()));
        let updater = updater(&s, "0.3.0", Some(MANIFEST_URL), false);
        assert_eq!(updater.check().await.unwrap_err().code, codes::MALFORMED);
        assert_eq!(updater.status().available, None);
        assert!(s.recorder.notified.lock().unwrap().is_empty());
        assert!(s.recorder.statuses.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn later_hides_the_banner_for_that_version_only() {
        let s = setup(Recorder::default());
        s.fetcher
            .serve(MANIFEST_URL, Ok(manifest_json("0.4.0", b"zip")));
        let updater = updater(&s, "0.3.0", Some(MANIFEST_URL), false);
        updater.check().await.unwrap();
        assert!(updater.dismiss("0.4.0").dismissed);
        assert!(UpdateState::load(&s.dir).is_dismissed("0.4.0"));

        let s2 = Setup {
            fetcher: Arc::new(FakeFetcher::default()),
            ..s
        };
        s2.fetcher
            .serve(MANIFEST_URL, Ok(manifest_json("0.5.0", b"zip")));
        let updater = super::tests::updater(&s2, "0.3.0", Some(MANIFEST_URL), false);
        updater.check().await.unwrap();
        let status = updater.status();
        assert_eq!(status.available.as_deref(), Some("0.5.0"));
        assert!(!status.dismissed, "a newer version shows again");
    }

    #[tokio::test]
    async fn update_now_downloads_verifies_installs_and_restarts() {
        let s = setup(Recorder::default());
        let zip = b"the portable build".to_vec();
        s.fetcher
            .serve(MANIFEST_URL, Ok(manifest_json("0.4.0", &zip)));
        s.fetcher.serve(ZIP_URL, Ok(zip.clone()));
        let updater = updater(&s, "0.3.0", Some(MANIFEST_URL), false);
        updater.check().await.unwrap();
        updater.install().await.unwrap();
        assert_eq!(
            *s.recorder.installed.lock().unwrap(),
            [(zip.clone(), "0.4.0".to_owned())]
        );
        assert_eq!(*s.recorder.restarts.lock().unwrap(), 1);
        let phases: Vec<_> = s
            .recorder
            .statuses
            .lock()
            .unwrap()
            .iter()
            .map(|st| st.phase.clone())
            .collect();
        assert!(phases.contains(&Phase::Downloading {
            received: zip.len() as u64,
            total: zip.len() as u64
        }));
        assert!(phases.contains(&Phase::Installing));
        assert_eq!(phases.last(), Some(&Phase::Restarting));
    }

    #[tokio::test]
    async fn a_tampered_download_is_refused_and_nothing_is_installed() {
        let s = setup(Recorder::default());
        let genuine = b"the portable build".to_vec();
        let tampered = b"the portable bu1ld".to_vec();
        s.fetcher
            .serve(MANIFEST_URL, Ok(manifest_json("0.4.0", &genuine)));
        s.fetcher.serve(ZIP_URL, Ok(tampered));
        let updater = updater(&s, "0.3.0", Some(MANIFEST_URL), false);
        updater.check().await.unwrap();
        let error = updater.install().await.unwrap_err();
        assert_eq!(error.code, codes::HASH_MISMATCH);
        assert!(s.recorder.installed.lock().unwrap().is_empty());
        assert_eq!(*s.recorder.restarts.lock().unwrap(), 0);
        assert!(matches!(
            updater.status().phase,
            Phase::Failed {
                code: codes::HASH_MISMATCH,
                ..
            }
        ));
        assert!(!s.dir.join(WORK_DIR).exists(), "the download is discarded");
    }

    #[tokio::test]
    async fn install_failures_keep_the_installed_version() {
        let s = setup(Recorder {
            install_error: Some(UpdateError::new(codes::INSTALL_FAILED, "locked")),
            ..Default::default()
        });
        let zip = b"build".to_vec();
        s.fetcher
            .serve(MANIFEST_URL, Ok(manifest_json("0.4.0", &zip)));
        s.fetcher.serve(ZIP_URL, Ok(zip));
        let updater = updater(&s, "0.3.0", Some(MANIFEST_URL), false);
        updater.check().await.unwrap();
        assert_eq!(
            updater.install().await.unwrap_err().code,
            codes::INSTALL_FAILED
        );
        assert_eq!(*s.recorder.restarts.lock().unwrap(), 0);
        // "Later" clears the error and hides the banner.
        let status = updater.dismiss("0.4.0");
        assert_eq!(status.phase, Phase::Idle);
    }

    #[tokio::test]
    async fn a_copy_not_installed_by_the_installer_is_not_replaced() {
        let s = setup(Recorder {
            cannot_install: true,
            ..Default::default()
        });
        s.fetcher
            .serve(MANIFEST_URL, Ok(manifest_json("0.4.0", b"zip")));
        let updater = updater(&s, "0.3.0", Some(MANIFEST_URL), false);
        updater.check().await.unwrap();
        let status = updater.status();
        assert!(status.available.is_some() && !status.can_install);
        assert_eq!(
            updater.install().await.unwrap_err().code,
            codes::NOT_INSTALLED
        );
        assert_eq!(
            s.fetcher.requests(),
            [MANIFEST_URL],
            "nothing was downloaded"
        );
    }

    #[test]
    fn status_serializes_for_the_ui() {
        let status = UpdateStatus {
            enabled: true,
            current: "0.3.0".into(),
            available: Some("0.4.0".into()),
            dismissed: false,
            can_install: true,
            phase: Phase::Downloading {
                received: 5,
                total: 10,
            },
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({
                "enabled": true, "current": "0.3.0", "available": "0.4.0", "dismissed": false,
                "canInstall": true, "phase": { "state": "downloading", "received": 5, "total": 10 }
            })
        );
    }
}
