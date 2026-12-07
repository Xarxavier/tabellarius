//! Tabellarius desktop app: a Tauri shell around the Angular desktop UI.
//!
//! Mail and calendar run in the mail engine (`tabellarius-mail`, see `mail.rs`); see "Desktop
//! app" and "Mail engine" in docs/ARCHITECTURE.md.

pub mod auth;
pub mod diagnostics;
pub mod dpapi;
pub mod locale;
pub mod mail;
pub mod notify;
pub mod privacy;
pub mod stats;
pub mod store_lock;
pub mod toast;
pub mod update;
pub mod wam;
pub mod window_snap;

use std::sync::Arc;

use tauri::{Emitter, Manager, RunEvent, State, WindowEvent};

/// `stats_info`: whether this build sends statistics, the current setting and what is sent.
#[tauri::command]
fn stats_info(stats: State<'_, stats::Stats>) -> stats::StatsInfo {
    stats.info()
}

/// `stats_set_enabled`: the Settings switch; applied immediately.
#[tauri::command]
fn stats_set_enabled(enabled: bool, stats: State<'_, stats::Stats>) -> stats::StatsInfo {
    stats.set_enabled(enabled)
}

/// Opens the mail engine in the local data folder with the Windows Credential Manager, the
/// Windows account broker (`wam.rs`) and DPAPI for the local store key (`dpapi.rs`); starts the
/// background sync of every account. Failure is kept and reported by every mail command.
fn open_mail_engine(
    app: &tauri::AppHandle,
    dir: std::path::PathBuf,
) -> Result<Arc<tabellarius_mail::Engine>, tabellarius_mail::MailError> {
    let secrets = tabellarius_mail::credentials::platform_store()?;
    let oauth = tabellarius_mail::oauth::OAuthConfig::compiled();
    let broker = wam::platform_broker(app, oauth.as_ref());
    let engine = tabellarius_mail::Engine::new(
        tabellarius_mail::EngineConfig {
            data_dir: dir,
            graph_base: tabellarius_mail::graph::GRAPH_BASE.to_string(),
            oauth,
            broker,
            key_protector: dpapi::platform_protector(),
            open_browser: Arc::new(|url: &str| {
                // Only the identity provider's https authorization endpoint is ever opened.
                if !is_sign_in_url(url) {
                    return Err(tabellarius_mail::MailError::invalid(
                        "Unexpected sign-in URL.",
                    ));
                }
                privacy::open_in_browser(url).map_err(|e| {
                    tabellarius_mail::MailError::new(
                        tabellarius_mail::codes::SIGN_IN_FAILED,
                        format!("Could not open the browser: {e}"),
                    )
                })
            }),
        },
        secrets,
        Arc::new(mail::TauriEvents(app.clone())),
    )?;
    // Its background work starts once it is in place (`MailState::opened`).
    Ok(engine)
}

/// How long after the engine opened the once-per-build recheck of failed inspections waits, so
/// its full table scan never competes with the first screens of mail.
const RECHECK_FAILED_AFTER: std::time::Duration = std::time::Duration::from_secs(20);

/// Opens the mail engine on a background thread once this process holds the mail store lock
/// (see `store_lock.rs`), so the window and the UI never wait for the store (key unwrap,
/// SQLCipher open, schema checks). Until then mail commands answer "starting". Free (the usual
/// case): at once. Held by another copy (the previous version finishing an update, or a second
/// start): waits for it, bounded; then opens the store or reports it as in use. A fault while
/// opening, or no answer within `mail::OPEN_DEADLINE` once the lock is held, is reported as
/// `tabMailOpenFailed` (`mail_retry_open` tries again). Every outcome tells the UI to reload
/// (`mail://changed`). Does nothing while an attempt is already running or the store is open.
fn open_mail_in_background(app: &tauri::AppHandle, dir: std::path::PathBuf, after_update: bool) {
    let Some(attempt) = app.state::<mail::MailState>().begin_open() else {
        return;
    };
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("mail-open".into())
        .spawn(move || {
            let run = std::panic::AssertUnwindSafe(|| {
                open_mail_when_free(&handle, dir, after_update, attempt)
            });
            if std::panic::catch_unwind(run).is_err() {
                tracing::info!(code = mail::codes::OPEN_FAILED, "mail store open stopped");
                handle.state::<mail::MailState>().open_failed(attempt);
                let _ = handle.emit(mail::EVENT_MAIL_CHANGED, ());
            }
        });
    if spawned.is_err() {
        // No thread could be started (resources exhausted): say so instead of "starting" forever.
        tracing::info!(
            code = mail::codes::OPEN_FAILED,
            "no thread to open the mail store"
        );
        app.state::<mail::MailState>().open_failed(attempt);
        let _ = app.emit(mail::EVENT_MAIL_CHANGED, ());
    }
}

/// The body of [`open_mail_in_background`] (its own thread).
fn open_mail_when_free(
    app: &tauri::AppHandle,
    dir: std::path::PathBuf,
    after_update: bool,
    attempt: u64,
) {
    let started = std::time::Instant::now();
    let limit = if after_update {
        store_lock::WAIT_AFTER_UPDATE
    } else {
        store_lock::WAIT_ON_START
    };
    let state = app.state::<mail::MailState>();
    let mut opened = None;
    match store_lock::try_acquire(&dir).or_else(|| store_lock::acquire(&dir, limit)) {
        Some(lock) => {
            // The deadline counts from here: waiting for the lock has its own bound.
            watch_open_deadline(app, attempt);
            opened = state.open_with(lock, || open_mail_engine(app, dir));
            tracing::info!(
                ok = opened.is_some(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                since_start_ms = diagnostics::since_start_ms(),
                "startup: mail engine open"
            );
        }
        None => {
            tracing::info!(code = mail::codes::STORE_IN_USE, "mail store in use");
            state.store_in_use();
        }
    }
    let _ = app.emit(mail::EVENT_MAIL_CHANGED, ());
    if let Some(engine) = opened {
        std::thread::sleep(RECHECK_FAILED_AFTER);
        engine.recheck_failed_inspections(env!("CARGO_PKG_VERSION"));
    }
}

/// After `mail::OPEN_DEADLINE`, an attempt still opening is reported as failed (the UI stops
/// waiting and offers to retry).
fn watch_open_deadline(app: &tauri::AppHandle, attempt: u64) {
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("mail-open-deadline".into())
        .spawn(move || {
            std::thread::sleep(mail::OPEN_DEADLINE);
            if app.state::<mail::MailState>().open_timed_out(attempt) {
                tracing::info!(code = mail::codes::OPEN_FAILED, "mail store open timed out");
                let _ = app.emit(mail::EVENT_MAIL_CHANGED, ());
            }
        });
}

/// `mail_retry_open`: tries to open the mail store again after it failed to open (nothing while
/// it is open or an attempt is running). The UI reloads on `mail://changed`.
#[tauri::command]
fn mail_retry_open(app: tauri::AppHandle) -> Result<(), tabellarius_mail::MailError> {
    let dir = app.path().app_local_data_dir().map_err(|_| {
        tabellarius_mail::MailError::new(
            mail::codes::OPEN_FAILED,
            "The local data folder is not available.",
        )
    })?;
    open_mail_in_background(&app, dir, false);
    Ok(())
}

/// True only for `https://login.microsoftonline.com/<tenant>/oauth2/v2.0/authorize?…` (parsed,
/// scheme/host/port/path compared exactly; no credentials).
fn is_sign_in_url(candidate: &str) -> bool {
    let (Ok(url), Ok(authority)) = (
        url::Url::parse(candidate),
        url::Url::parse(tabellarius_mail::oauth::MICROSOFT_AUTHORITY),
    ) else {
        return false;
    };
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.host() == authority.host()
        && url.port_or_known_default() == Some(443)
        && url.path() == format!("{}/oauth2/v2.0/authorize", authority.path())
}

/// Starts the desktop app.
pub fn run() {
    diagnostics::mark_process_start();
    let updated_tag = update::launched_by_update();
    let app = tauri::Builder::default()
        .on_page_load(|webview, payload| {
            if webview.label() == "main"
                && payload.event() == tauri::webview::PageLoadEvent::Finished
            {
                tracing::info!(
                    since_start_ms = diagnostics::since_start_ms(),
                    "startup: window loaded"
                );
                update::window_loaded(webview.app_handle());
            }
        })
        .setup(move |app| {
            let setup_started = std::time::Instant::now();
            // %LOCALAPPDATA%\<identifier> on Windows: per machine (an install id must not roam)
            // and writable when packaged as MSIX, where it is redirected into the package's
            // private storage and removed on uninstall. Never the install directory.
            let dir = app.path().app_local_data_dir()?;
            // Diagnostic log (codes only, no personal data): logs/tabellarius.log.
            diagnostics::init(&dir);
            tracing::info!(
                since_start_ms = diagnostics::since_start_ms(),
                "startup: setup began"
            );
            let transport: Option<Arc<dyn stats::Transport>> = stats::compiled_endpoint()
                .and_then(|url| stats::HttpTransport::new(url).ok())
                .map(|t| Arc::new(t) as Arc<dyn stats::Transport>);
            let runtime =
                tauri::async_runtime::block_on(async { tokio::runtime::Handle::current() });
            let usage = stats::Stats::new(dir.clone(), transport, runtime);
            usage.start_if_enabled();
            app.manage(usage);
            // Before the mail engine: finishes or undoes an interrupted update (never waits).
            let after_update = updated_tag.is_some();
            let update_started = std::time::Instant::now();
            app.manage(update::init(app.handle(), dir.clone(), updated_tag.clone()));
            let update_ms = update_started.elapsed().as_millis() as u64;
            let spanish = sys_locale::get_locale()
                .is_some_and(|tag| tag.to_ascii_lowercase().starts_with("es"));
            // Windows sends no focus event for the state the window starts in.
            let focused = app
                .get_webview_window("main")
                .and_then(|window| window.is_focused().ok())
                .unwrap_or(false);
            app.manage(notify::NotifyCenter::new(
                dir.clone(),
                Arc::new(notify::WindowsToaster {
                    app: app.handle().clone(),
                    app_id: app.config().identifier.clone(),
                }),
                spanish,
                focused,
            ));
            app.manage(mail::MailState::starting());
            open_mail_in_background(app.handle(), dir, after_update);
            tracing::info!(
                update_ms,
                elapsed_ms = setup_started.elapsed().as_millis() as u64,
                since_start_ms = diagnostics::since_start_ms(),
                "startup: setup done"
            );
            Ok(())
        })
        // The window coming back to the front syncs accounts not synced in the last minute.
        // New-mail notifications stay quiet for the inbox on screen only while focused.
        .on_window_event(|window, event| {
            if let WindowEvent::Focused(focused) = event {
                if window.label() == "main"
                    && let Some(center) = window.try_state::<notify::NotifyCenter>()
                {
                    center.set_focused(*focused);
                }
                if *focused && let Some(state) = window.try_state::<mail::MailState>() {
                    state.window_focused();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            auth::sign_in,
            locale::app_locale,
            privacy::privacy_policy_url,
            privacy::open_privacy_policy,
            stats_info,
            stats_set_enabled,
            update::update_status,
            update::update_dismiss,
            update::update_install,
            notify::notifications_settings,
            notify::notifications_set_do_not_disturb,
            notify::notifications_set_account,
            notify::notifications_view,
            mail_retry_open,
            mail::mail_capabilities,
            mail::mail_accounts,
            mail::mail_add_imap_account,
            mail::mail_add_microsoft_account,
            mail::mail_windows_accounts,
            mail::mail_cancel_sign_in,
            mail::mail_remove_account,
            mail::mail_sync,
            mail::mail_messages,
            mail::mail_folders,
            mail::mail_sync_folder,
            mail::mail_message_body,
            mail::mail_mark_read,
            mail::mail_set_flag,
            mail::mail_move,
            mail::mail_delete_permanently,
            mail::mail_trust_sender,
            mail::mail_untrust_sender,
            mail::mail_trusted_senders,
            mail::mail_save_draft,
            mail::mail_discard_draft,
            mail::mail_send,
            mail::mail_draft,
            mail::mail_signatures,
            mail::mail_save_signature,
            mail::mail_delete_signature,
            mail::mail_set_signature_defaults,
            mail::mail_stage_attachment,
            mail::mail_stage_forward_attachments,
            mail::mail_save_attachment,
            mail::calendar_load,
            mail::calendar_create,
            mail::calendar_update,
            mail::calendar_delete,
            mail::calendar_move,
            mail::calendar_respond,
            window_snap::window_caption_layout
        ])
        .build(tauri::generate_context!())
        .expect("error while building the Tabellarius desktop app");
    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            handle.state::<stats::Stats>().shutdown();
            handle.state::<mail::MailState>().shutdown();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::is_sign_in_url;

    /// The version shown, compared by the update check and sent with statistics is the same
    /// everywhere: the crate, tauri.conf.json (the packaging scripts read it), package.json and
    /// its lock file.
    #[test]
    fn the_app_version_is_the_same_everywhere() {
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let version = env!("CARGO_PKG_VERSION");
        let conf = json(include_str!("../tauri.conf.json"));
        assert_eq!(conf["version"], version, "tauri.conf.json");
        let npm = json(include_str!("../../package.json"));
        assert_eq!(npm["version"], version, "package.json");
        let lock = json(include_str!("../../package-lock.json"));
        assert_eq!(lock["version"], version, "package-lock.json");
        assert_eq!(
            lock["packages"][""]["version"], version,
            "package-lock.json root package"
        );
    }

    #[test]
    fn only_the_microsoft_authorize_endpoint_is_opened() {
        assert!(is_sign_in_url(
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize?client_id=x"
        ));
        for bad in [
            "https://login.microsoftonline.com.example.com/common/oauth2/v2.0/authorize",
            "https://login.microsoftonline.com@example.com/common/oauth2/v2.0/authorize",
            "http://login.microsoftonline.com/common/oauth2/v2.0/authorize",
            "https://login.microsoftonline.com:8443/common/oauth2/v2.0/authorize",
            "https://login.microsoftonline.com/common/oauth2/v2.0/logout",
            "file:///c:/x",
        ] {
            assert!(!is_sign_in_url(bad), "{bad}");
        }
    }
}
