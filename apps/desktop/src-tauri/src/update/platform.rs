//! The Windows side of the updater: package identity (Store installs), the Windows notification,
//! the file swap into the `/install.ps1` folder and the restart. Other platforms never update
//! themselves.

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Emitter, Manager};

use super::error::{UpdateError, codes};
use super::install::{self, EXE_NAME};
use super::service::{Installer, Notifier};

/// Passed to the new version after an update, so it first waits for this one to exit.
pub const UPDATED_ARG: &str = "--updated";
/// Asks the UI to bring the update banner into view (the notification was clicked).
pub const EVENT_FOCUS: &str = "update://focus";
/// Uninstall entry written by `/install.ps1` (Settings > Apps).
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Tabellarius";

/// True when the app runs with a package identity (installed from the Microsoft Store as MSIX):
/// the Store updates it, so the app never checks or replaces itself.
#[cfg(windows)]
pub fn is_packaged() -> bool {
    windows::ApplicationModel::Package::Current().is_ok()
}

#[cfg(not(windows))]
pub fn is_packaged() -> bool {
    false
}

/// `%LOCALAPPDATA%\Programs\Tabellarius` (Windows only).
pub fn installer_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| install::install_dir(&p))
}

/// Brings the main window to the front and tells the UI to show the banner.
pub fn focus_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    let _ = app.emit(EVENT_FOCUS, ());
}

/// Runs a system tool without a console window; returns whether it succeeded.
#[cfg(windows)]
fn run_quietly(program: &str, args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The copy installed by `/install.ps1` replacing itself (see `install.rs`).
pub struct PortableInstaller {
    pub app: AppHandle,
    /// `None` off Windows or without `%LOCALAPPDATA%`.
    pub install_dir: Option<PathBuf>,
    pub current_exe: Option<PathBuf>,
}

impl PortableInstaller {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            install_dir: installer_dir(),
            current_exe: std::env::current_exe().ok(),
        }
    }

    fn dir(&self) -> Option<&Path> {
        self.install_dir.as_deref().filter(|dir| {
            self.current_exe
                .as_deref()
                .is_some_and(|exe| install::is_installed_copy(exe, dir))
        })
    }

    /// Removes the files the previous update replaced. With `after_update`, first waits (up to
    /// 15 s) for the previous process to exit.
    pub fn clean_up(&self, after_update: bool) {
        let Some(dir) = self.dir() else {
            return;
        };
        if after_update {
            install::wait_for_previous_process(dir, std::time::Duration::from_secs(15));
        } else {
            install::remove_old_files(dir);
        }
    }

    /// Keeps Settings > Apps showing the installed version, as `/install.ps1` does (only when its
    /// entry exists; best effort). `version` passed SemVer validation, so it is a plain token.
    #[cfg(windows)]
    fn update_uninstall_entry(&self, version: &str, dir: &Path) {
        if !run_quietly("reg.exe", &["query", UNINSTALL_KEY]) {
            return;
        }
        let _ = run_quietly(
            "reg.exe",
            &[
                "add",
                UNINSTALL_KEY,
                "/v",
                "DisplayVersion",
                "/t",
                "REG_SZ",
                "/d",
                version,
                "/f",
            ],
        );
        if let Ok(meta) = std::fs::metadata(dir.join(EXE_NAME)) {
            let kib = meta.len().div_ceil(1024).to_string();
            let _ = run_quietly(
                "reg.exe",
                &[
                    "add",
                    UNINSTALL_KEY,
                    "/v",
                    "EstimatedSize",
                    "/t",
                    "REG_DWORD",
                    "/d",
                    &kib,
                    "/f",
                ],
            );
        }
    }

    #[cfg(not(windows))]
    fn update_uninstall_entry(&self, _version: &str, _dir: &Path) {
        let _ = UNINSTALL_KEY;
    }
}

impl Installer for PortableInstaller {
    fn can_install(&self) -> bool {
        self.dir().is_some()
    }

    fn install(&self, zip: &Path, work: &Path, version: &str) -> Result<(), UpdateError> {
        let dir = self.dir().ok_or_else(|| {
            UpdateError::new(codes::NOT_INSTALLED, "This copy cannot update itself")
        })?;
        let files = install::extract(zip, work)?;
        install::swap_in(dir, work, &files)?;
        self.update_uninstall_entry(version, dir);
        Ok(())
    }

    fn restart(&self) -> Result<(), UpdateError> {
        let dir = self.dir().ok_or_else(|| {
            UpdateError::new(codes::NOT_INSTALLED, "This copy cannot update itself")
        })?;
        std::process::Command::new(dir.join(EXE_NAME))
            .arg(UPDATED_ARG)
            .current_dir(dir)
            .spawn()
            .map_err(|_| {
                UpdateError::new(
                    codes::RESTART_FAILED,
                    "The new version is installed; start Tabellarius again to use it",
                )
            })?;
        // Runs the normal exit (statistics `close`, mail engine shutdown); the new process
        // waits for it before opening the mail store.
        self.app.exit(0);
        Ok(())
    }
}

/// The Windows notification ("toast"). Unpackaged apps need their notification id registered
/// for the current user (`HKCU\Software\Classes\AppUserModelId\<id>`, display name only, as the
/// Windows App SDK does); clicking the notification while the app runs brings it to the front.
pub struct ToastNotifier {
    pub app: AppHandle,
    /// The app identifier from tauri.conf.json.
    pub app_id: String,
    pub spanish: bool,
}

/// The notification text (the UI language follows the OS by default; the notification uses the
/// OS language).
pub fn toast_text(version: &str, spanish: bool) -> (String, String) {
    if spanish {
        (
            format!("Tabellarius {version} está disponible"),
            "Abra Tabellarius para actualizar.".to_owned(),
        )
    } else {
        (
            format!("Tabellarius {version} is available"),
            "Open Tabellarius to update.".to_owned(),
        )
    }
}

pub fn xml_escape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '&' => "&amp;".to_owned(),
            '<' => "&lt;".to_owned(),
            '>' => "&gt;".to_owned(),
            '"' => "&quot;".to_owned(),
            '\'' => "&apos;".to_owned(),
            c => c.to_string(),
        })
        .collect()
}

pub fn toast_xml(version: &str, spanish: bool) -> String {
    let (title, body) = toast_text(version, spanish);
    format!(
        "<toast launch=\"update\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        xml_escape(&title),
        xml_escape(&body)
    )
}

#[cfg(windows)]
mod toast {
    use std::sync::Mutex;

    use tauri::AppHandle;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::{HSTRING, IInspectable};

    /// The last notification shown, kept alive so its click handler stays registered.
    static SHOWN: Mutex<Option<ToastNotification>> = Mutex::new(None);

    pub fn show(app: &AppHandle, app_id: &str, xml: &str) -> windows::core::Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        let app = app.clone();
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, _| {
                super::focus_main_window(&app);
                Ok(())
            },
        ))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?
            .Show(&toast)?;
        *SHOWN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(toast);
        Ok(())
    }
}

impl Notifier for ToastNotifier {
    #[cfg(windows)]
    fn notify(&self, version: &str) {
        // The id is the fixed app identifier (letters, digits and dots).
        if !self
            .app_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.')
        {
            return;
        }
        let key = format!(r"HKCU\Software\Classes\AppUserModelId\{}", self.app_id);
        let _ = run_quietly(
            "reg.exe",
            &[
                "add",
                &key,
                "/v",
                "DisplayName",
                "/t",
                "REG_SZ",
                "/d",
                "Tabellarius",
                "/f",
            ],
        );
        if toast::show(&self.app, &self.app_id, &toast_xml(version, self.spanish)).is_err() {
            tracing::info!(
                code = "tabUpdateNotificationFailed",
                "update notification not shown"
            );
        }
    }

    #[cfg(not(windows))]
    fn notify(&self, _version: &str) {
        let _ = (&self.app, &self.app_id, self.spanish);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_text_in_both_languages() {
        let xml = toast_xml("0.4.0", false);
        assert!(xml.contains("<text>Tabellarius 0.4.0 is available</text>"));
        assert!(toast_xml("0.4.0", true).contains("está disponible"));
        assert_eq!(xml_escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&apos;");
    }

    #[test]
    fn a_development_or_test_run_is_not_a_store_package() {
        assert!(!is_packaged());
    }
}
