//! Tabellarius desktop app: a Tauri shell around the Angular desktop UI.
//!
//! Mail access (IMAP / Microsoft, read-only, encrypted credential vault) and the real sign-in
//! come later; see "Desktop app" in docs/ARCHITECTURE.md.

pub mod auth;
pub mod privacy;
pub mod stats;

use std::sync::Arc;

use tauri::{Manager, RunEvent, State};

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

/// Starts the desktop app.
pub fn run() {
    let app = tauri::Builder::default()
        .setup(|app| {
            // %LOCALAPPDATA%\<identifier> on Windows: per machine (an install id must not roam)
            // and writable when packaged as MSIX, where it is redirected into the package's
            // private storage and removed on uninstall. Never the install directory.
            let dir = app.path().app_local_data_dir()?;
            let transport: Option<Arc<dyn stats::Transport>> = stats::compiled_endpoint()
                .and_then(|url| stats::HttpTransport::new(url).ok())
                .map(|t| Arc::new(t) as Arc<dyn stats::Transport>);
            let runtime =
                tauri::async_runtime::block_on(async { tokio::runtime::Handle::current() });
            let usage = stats::Stats::new(dir, transport, runtime);
            usage.start_if_enabled();
            app.manage(usage);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            auth::sign_in,
            privacy::privacy_policy_url,
            privacy::open_privacy_policy,
            stats_info,
            stats_set_enabled
        ])
        .build(tauri::generate_context!())
        .expect("error while building the Tabellarius desktop app");
    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            handle.state::<stats::Stats>().shutdown();
        }
    });
}
