//! The Windows side of the updater: package identity (Store installs), free disk space, the
//! Windows notification, and the [`Installer`] that updates the `/install.ps1` copy (staging and
//! swap in `install.rs`, handoff to the new version in `handoff.rs`). Other platforms never
//! update themselves.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};

use super::error::{UpdateError, codes};
use super::handoff::{self, HandoffHost, Launched};
use super::install::{self, EXE_NAME, RealFs, Recovery, UpdateLock};
use super::service::{Installer, Notifier};
use crate::mail::MailState;

/// Passed to the new version after an update, followed by the update's tag.
pub const UPDATED_ARG: &str = "--updated";
/// Asks the UI to bring the update banner into view (the notification was clicked).
pub const EVENT_FOCUS: &str = "update://focus";
/// Uninstall entry written by `/install.ps1` (Settings > Apps).
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Tabellarius";
/// How long the new version keeps trying to remove the replaced files while the previous
/// version exits.
const CLEAN_UP_WITHIN: Duration = Duration::from_secs(60);
const CLEAN_UP_EVERY: Duration = Duration::from_millis(500);
const BYTES_PER_KIB: u64 = 1024;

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

/// The tag after `--updated`, when this run was started by an update.
pub fn updated_tag(args: impl IntoIterator<Item = std::ffi::OsString>) -> Option<String> {
    let mut args = args.into_iter().skip(1);
    while let Some(arg) = args.next() {
        if arg == UPDATED_ARG {
            return args
                .next()
                .and_then(|tag| tag.into_string().ok())
                .filter(|tag| install::is_tag(tag));
        }
    }
    None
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

/// Free bytes for the current user on the volume of `dir`.
#[cfg(windows)]
pub fn free_bytes(dir: &Path) -> Option<u64> {
    native::free_bytes(dir)
}

#[cfg(not(windows))]
pub fn free_bytes(_dir: &Path) -> Option<u64> {
    None
}

/// One rename that replaces `to` and returns only once it is on disk (`MoveFileExW` with
/// `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH` on Windows).
#[cfg(windows)]
pub fn rename_write_through(from: &Path, to: &Path) -> std::io::Result<()> {
    native::rename_write_through(from, to)
}

#[cfg(not(windows))]
pub fn rename_write_through(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod native {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn rename_write_through(from: &Path, to: &Path) -> std::io::Result<()> {
        let (from, to) = (wide(from), wide(to));
        // SAFETY: both are NUL-terminated UTF-16 strings that outlive the call.
        unsafe {
            MoveFileExW(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xFFFF))
    }

    pub fn free_bytes(dir: &Path) -> Option<u64> {
        let wide = wide(dir);
        let mut free = 0u64;
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call, and `free`
        // is a valid u64 the call writes to; the other outputs are not requested.
        unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), None, None) }.ok()?;
        Some(free)
    }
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

/// Sets one value under `key` in the current user's registry (best effort).
#[cfg(windows)]
fn reg_set(key: &str, name: &str, kind: &str, data: &str) -> bool {
    run_quietly(
        "reg.exe",
        &["add", key, "/v", name, "/t", kind, "/d", data, "/f"],
    )
}

/// A swapped update waiting for the handoff.
struct Pending {
    tag: String,
    to: String,
    /// Held until the update is committed or rolled back.
    _lock: UpdateLock,
}

/// The copy installed by `/install.ps1` replacing itself.
pub struct PortableInstaller {
    pub app: AppHandle,
    /// `None` off Windows or without `%LOCALAPPDATA%`.
    pub install_dir: Option<PathBuf>,
    pub current_exe: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub current_version: String,
    pending: Mutex<Option<Pending>>,
}

impl PortableInstaller {
    pub fn new(app: AppHandle, data_dir: PathBuf, current_version: String) -> Self {
        Self {
            app,
            install_dir: installer_dir(),
            current_exe: std::env::current_exe().ok(),
            data_dir,
            current_version,
            pending: Mutex::new(None),
        }
    }

    fn dir(&self) -> Option<&Path> {
        self.install_dir.as_deref().filter(|dir| {
            self.current_exe
                .as_deref()
                .is_some_and(|exe| install::is_installed_copy(exe, dir))
        })
    }

    fn not_installed() -> UpdateError {
        UpdateError::new(codes::NOT_INSTALLED, "This copy cannot update itself")
    }

    /// On every start: finishes an interrupted update and removes leftovers (never waits).
    /// `updated_tag`: this run was started by that update; its replaced files are removed in the
    /// background once the previous version has committed it and exited.
    pub fn recover(&self, updated_tag: Option<&str>) -> Recovery {
        let Some(dir) = self.dir() else {
            return Recovery::Clean;
        };
        let recovery = install::recover(dir, updated_tag, &self.current_version, &RealFs);
        if updated_tag.is_some() {
            let dir = dir.to_owned();
            std::thread::spawn(move || {
                let started = Instant::now();
                while started.elapsed() < CLEAN_UP_WITHIN {
                    if !dir.join(install::JOURNAL).exists() && install::sweep(&dir) == 0 {
                        return;
                    }
                    std::thread::sleep(CLEAN_UP_EVERY);
                }
            });
        }
        recovery
    }

    /// Keeps Settings > Apps showing the installed version, as `/install.ps1` does (only when its
    /// entry exists; best effort). `version` passed SemVer validation, so it is a plain token.
    #[cfg(windows)]
    fn update_uninstall_entry(&self, version: &str, dir: &Path) {
        if !run_quietly("reg.exe", &["query", UNINSTALL_KEY]) {
            return;
        }
        reg_set(UNINSTALL_KEY, "DisplayVersion", "REG_SZ", version);
        if let Ok(meta) = std::fs::metadata(dir.join(EXE_NAME)) {
            let kib = meta.len().div_ceil(BYTES_PER_KIB).to_string();
            reg_set(UNINSTALL_KEY, "EstimatedSize", "REG_DWORD", &kib);
        }
    }

    #[cfg(not(windows))]
    fn update_uninstall_entry(&self, _version: &str, _dir: &Path) {
        let _ = (UNINSTALL_KEY, BYTES_PER_KIB);
    }
}

/// The running app as the handoff sees it.
struct AppHost<'a> {
    app: &'a AppHandle,
    dir: &'a Path,
}

impl HandoffHost for AppHost<'_> {
    fn pause_mail(&self) {
        self.app.state::<MailState>().pause();
    }
    fn resume_mail(&self) {
        self.app.state::<MailState>().resume();
    }
    fn launch(&self, tag: &str) -> std::io::Result<Box<dyn Launched>> {
        let child = std::process::Command::new(self.dir.join(EXE_NAME))
            .arg(UPDATED_ARG)
            .arg(tag)
            .current_dir(self.dir)
            .spawn()?;
        Ok(Box::new(child))
    }
}

impl Installer for PortableInstaller {
    fn can_install(&self) -> bool {
        self.dir().is_some()
    }

    fn free_bytes(&self, dir: &Path) -> Option<u64> {
        free_bytes(dir)
    }

    fn install(&self, zip: &Path, version: &str) -> Result<(), UpdateError> {
        let dir = self.dir().ok_or_else(Self::not_installed)?;
        let lock = install::try_update_lock(dir)
            .ok_or_else(|| UpdateError::new(codes::BUSY, "An update is already running"))?;
        let staged = install::stage(zip, dir, &free_bytes)?;
        let journal = install::swap(dir, &staged, &self.current_version, version, &RealFs)?;
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some(Pending {
            tag: journal.tag,
            to: version.to_owned(),
            _lock: lock,
        });
        Ok(())
    }

    fn hand_over(&self) -> Result<(), UpdateError> {
        let dir = self.dir().ok_or_else(Self::not_installed)?;
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or_else(|| UpdateError::new(codes::NOT_AVAILABLE, "No update is installed"))?;
        let host = AppHost {
            app: &self.app,
            dir,
        };
        handoff::hand_over(
            dir,
            &self.data_dir,
            &pending.tag,
            handoff::CONFIRM_WITHIN,
            &host,
            &RealFs,
        )?;
        self.update_uninstall_entry(&pending.to, dir);
        drop(pending);
        // The normal exit (statistics `close`, mail engine shutdown); exiting releases the mail
        // store lock the new version is waiting for.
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
    fn notify(&self, version: &str) -> bool {
        // The id is the fixed app identifier (letters, digits and dots).
        if !self
            .app_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.')
        {
            return false;
        }
        let key = format!(r"HKCU\Software\Classes\AppUserModelId\{}", self.app_id);
        reg_set(&key, "DisplayName", "REG_SZ", "Tabellarius");
        let shown = toast::show(&self.app, &self.app_id, &toast_xml(version, self.spanish)).is_ok();
        if !shown {
            tracing::info!(
                code = "tabUpdateNotificationFailed",
                "update notification not shown"
            );
        }
        shown
    }

    #[cfg(not(windows))]
    fn notify(&self, _version: &str) -> bool {
        let _ = (&self.app, &self.app_id, self.spanish);
        false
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
    fn the_update_tag_is_read_from_the_arguments() {
        let tag = "0123456789abcdef0123456789abcdef";
        let args = |list: &[&str]| {
            list.iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            updated_tag(args(&["Tabellarius.exe", UPDATED_ARG, tag])).as_deref(),
            Some(tag)
        );
        for bad in [
            args(&["Tabellarius.exe"]),
            args(&["Tabellarius.exe", UPDATED_ARG]),
            args(&["Tabellarius.exe", UPDATED_ARG, "..\\x"]),
            args(&[UPDATED_ARG, tag]),
        ] {
            assert_eq!(updated_tag(bad.clone()), None, "{bad:?}");
        }
    }

    #[test]
    fn a_development_or_test_run_is_not_a_store_package() {
        assert!(!is_packaged());
    }
}
