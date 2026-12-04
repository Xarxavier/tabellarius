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

/// Opens the mail engine once this process holds the mail store lock (see `store_lock.rs`).
/// Free (the usual case): at once. Held by another copy (the previous version finishing an
/// update, or a second start): waits for it on a background thread, bounded, while mail
/// commands answer "starting"; then opens the store or reports it as in use. Either way the UI
/// is told to reload (`mail://changed`).
fn open_mail_when_free(app: &tauri::AppHandle, dir: std::path::PathBuf, after_update: bool) {
    if let Some(lock) = store_lock::try_acquire(&dir) {
        app.state::<mail::MailState>()
            .opened(open_mail_engine(app, dir), lock);
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let limit = if after_update {
            store_lock::WAIT_AFTER_UPDATE
        } else {
            store_lock::WAIT_ON_START
        };
        let state = app.state::<mail::MailState>();
        match store_lock::acquire(&dir, limit) {
            Some(lock) => state.opened(open_mail_engine(&app, dir), lock),
            None => {
                tracing::info!(code = mail::codes::STORE_IN_USE, "mail store in use");
                state.store_in_use();
            }
        }
        let _ = app.emit(mail::EVENT_MAIL_CHANGED, ());
    });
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
    let updated_tag = update::launched_by_update();
    let app = tauri::Builder::default()
        .on_page_load(|webview, payload| {
            if webview.label() == "main"
                && payload.event() == tauri::webview::PageLoadEvent::Finished
            {
                update::window_loaded(webview.app_handle());
            }
        })
        .setup(move |app| {
            // %LOCALAPPDATA%\<identifier> on Windows: per machine (an install id must not roam)
            // and writable when packaged as MSIX, where it is redirected into the package's
            // private storage and removed on uninstall. Never the install directory.
            let dir = app.path().app_local_data_dir()?;
            // Diagnostic log (codes only, no personal data): logs/tabellarius.log.
            diagnostics::init(&dir);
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
            app.manage(update::init(app.handle(), dir.clone(), updated_tag.clone()));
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
            open_mail_when_free(app.handle(), dir, after_update);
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
