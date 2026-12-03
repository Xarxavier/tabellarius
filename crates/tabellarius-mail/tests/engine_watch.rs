//! Background sync end to end (loopback fakes, short intervals): new mail arrives without the
//! user pressing sync, for IMAP accounts with IDLE and for Microsoft accounts; the window
//! regaining focus syncs; watchers follow accounts being added and removed.
//! The scheduling itself (intervals, backoff, hung connections, resume) is tested with paused
//! time in `src/watch.rs`.

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use support::fake_graph::FakeGraph;
use support::fake_imap::FakeImap;
use tabellarius_mail::credentials::MemorySecretStore;
use tabellarius_mail::model::{AccountSyncProgress, FolderRole, ImapAccountInput};
use tabellarius_mail::oauth::OAuthConfig;
use tabellarius_mail::watch::WatchTiming;
use tabellarius_mail::{Engine, EngineConfig, EngineEvents};

#[derive(Default)]
struct Recorder {
    changed: Mutex<usize>,
}

impl EngineEvents for Recorder {
    fn sync_progress(&self, _: &[AccountSyncProgress]) {}
    fn mail_changed(&self) {
        *self.changed.lock().unwrap() += 1;
    }
}

const NEW: &str = "From: Ana <ana@example.org>\nTo: you@example.com\nSubject: Arrived by itself\nMessage-ID: <new@example.org>\nDate: Wed, 2 Dec 2026 09:00:00 +0000\nContent-Type: text/plain\n\nHello.\n";

/// Background work every few hundred milliseconds; `sync_every` as given.
fn fast(sync_every: Duration) -> WatchTiming {
    WatchTiming {
        sync_every,
        busy_retry: Duration::from_millis(50),
        idle_round: Duration::from_millis(200),
        stall_grace: Duration::from_secs(2),
        reconnect_first: Duration::from_millis(50),
        reconnect_max: Duration::from_millis(500),
        ..WatchTiming::default()
    }
}

fn engine(dir: &std::path::Path, graph: Option<&FakeGraph>, events: Arc<Recorder>) -> Arc<Engine> {
    let oauth = graph.map(|g| OAuthConfig {
        client_id: "00000000-0000-0000-0000-000000000001".into(),
        authority: g.origin.clone(),
        scopes: "offline_access User.Read Mail.Read".into(),
    });
    let graph_state = graph.map(|g| g.state.clone());
    Engine::new(
        EngineConfig {
            data_dir: dir.to_path_buf(),
            graph_base: graph
                .map(|g| format!("{}/v1.0", g.origin))
                .unwrap_or_else(|| "http://127.0.0.1:9".into()),
            oauth,
            // The "system browser" consents at once and follows the loopback redirect.
            open_browser: Arc::new(move |authorize: &str| {
                let url = url::Url::parse(authorize).unwrap();
                let q: std::collections::HashMap<String, String> =
                    url.query_pairs().into_owned().collect();
                if let Some(state) = &graph_state {
                    state.lock().unwrap().challenge = Some(q["code_challenge"].clone());
                }
                let callback = format!("{}?code=test-code&state={}", q["redirect_uri"], q["state"]);
                tokio::spawn(async move { reqwest::get(callback).await.map(drop) });
                Ok(())
            }),
            broker: None,
            key_protector: support::protector::protector(),
        },
        Arc::new(MemorySecretStore::default()),
        events,
    )
    .unwrap()
}

fn imap_input(imap: &FakeImap) -> ImapAccountInput {
    serde_json::from_value(serde_json::json!({
        "email": "you@example.com",
        "displayName": "You",
        "label": "Club",
        "username": "you@example.com",
        "password": "app-password",
        "imap": { "host": "127.0.0.1", "port": imap.port, "security": "none" },
        "smtp": { "host": "127.0.0.1", "port": 2525, "security": "none" },
        "presetId": null
    }))
    .unwrap()
}

fn inbox_subjects(engine: &Engine) -> Vec<String> {
    engine
        .messages()
        .unwrap()
        .into_iter()
        .filter(|m| m.folder == FolderRole::Inbox)
        .map(|m| m.subject)
        .collect()
}

/// Waits (up to 15 s) until `done` holds.
async fn eventually(done: impl Fn() -> bool) -> bool {
    for _ in 0..300 {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// Waits until the inbox shows `subject`.
async fn arrives(engine: &Engine, subject: &str) -> bool {
    eventually(|| inbox_subjects(engine).iter().any(|s| s == subject)).await
}

#[tokio::test]
async fn new_imap_mail_arrives_without_pressing_sync_even_with_idle() {
    let imap = FakeImap::start("you@example.com", "app-password").await;
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Recorder::default());
    let engine = engine(dir.path(), None, events.clone());
    engine.set_watch_timing(fast(Duration::from_millis(300)));
    engine.add_imap_account(imap_input(&imap)).await.unwrap();

    // The fake server IDLEs but never pushes: only the periodic background sync brings it.
    imap.state.lock().unwrap().add("INBOX", NEW, false);
    assert!(arrives(&engine, "Arrived by itself").await);
    // The sync that stored it tells the UI to reload once it ends.
    assert!(
        eventually(|| *events.changed.lock().unwrap() > 0).await,
        "the UI is told to reload"
    );
    assert!(
        imap.state
            .lock()
            .unwrap()
            .log
            .iter()
            .any(|c| c.starts_with("IDLE")),
        "the inbox is watched with IDLE as well"
    );
}

#[tokio::test]
async fn microsoft_mail_arrives_without_pressing_sync() {
    let graph = FakeGraph::start("User.Read Mail.Read offline_access").await;
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), Some(&graph), Arc::default());
    engine.set_watch_timing(fast(Duration::from_millis(300)));
    engine.add_microsoft_account(None).await.unwrap();
    assert!(arrives(&engine, "Graph hello").await);
}

#[tokio::test]
async fn the_window_regaining_focus_syncs_an_account_not_synced_lately() {
    let imap = FakeImap::start("you@example.com", "app-password").await;
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), None, Arc::default());
    // No periodic sync within the test: only the focus can bring the message.
    engine.set_watch_timing(fast(Duration::from_secs(3600)));
    engine.add_imap_account(imap_input(&imap)).await.unwrap();
    imap.state.lock().unwrap().add("INBOX", NEW, false);
    engine.window_focused();
    assert!(arrives(&engine, "Arrived by itself").await);
}

#[tokio::test]
async fn watchers_follow_accounts_being_added_and_removed() {
    let imap = FakeImap::start("you@example.com", "app-password").await;
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), None, Arc::default());
    engine.set_watch_timing(fast(Duration::from_secs(3600)));
    assert!(engine.watching().is_empty());

    let account = engine.add_imap_account(imap_input(&imap)).await.unwrap();
    assert_eq!(engine.watching(), vec![account.id.clone()]);

    engine.remove_account(&account.id).await.unwrap();
    assert!(engine.watching().is_empty());

    // Watchers of accounts loaded at startup start with the engine.
    let again = engine.add_imap_account(imap_input(&imap)).await.unwrap();
    engine.shutdown();
    assert!(engine.watching().is_empty());
    engine.start_watchers();
    assert_eq!(engine.watching(), vec![again.id]);
    engine.shutdown();
}
