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
use tabellarius_mail::model::{
    AccountSyncProgress, FolderRole, ImapAccountInput, NewMessage, Screening,
};
use tabellarius_mail::oauth::OAuthConfig;
use tabellarius_mail::watch::WatchTiming;
use tabellarius_mail::{Engine, EngineConfig, EngineEvents};

#[derive(Default)]
struct Recorder {
    changed: Mutex<usize>,
    arrived: Mutex<Vec<NewMessage>>,
}

impl EngineEvents for Recorder {
    fn sync_progress(&self, _: &[AccountSyncProgress]) {}
    fn mail_changed(&self) {
        *self.changed.lock().unwrap() += 1;
    }
    fn new_mail(&self, arrivals: &[NewMessage]) {
        self.arrived.lock().unwrap().extend_from_slice(arrivals);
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

fn raw(from: &str, subject: &str, id: &str) -> String {
    format!(
        "From: {from}
To: you@example.com
Subject: {subject}
Message-ID: <{id}@example.org>
Date: Wed, 2 Dec 2026 09:00:00 +0000
Content-Type: text/plain

Hello.
"
    )
}

#[tokio::test]
async fn only_new_unread_inbox_mail_of_a_background_sync_is_announced() {
    let imap = FakeImap::start("you@example.com", "app-password").await;
    // Already there at the first sync: never announced.
    imap.state.lock().unwrap().add(
        "INBOX",
        &raw("Old <old@example.org>", "Before", "old"),
        false,
    );
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Recorder::default());
    let engine = engine(dir.path(), None, events.clone());
    engine.set_watch_timing(fast(Duration::from_millis(300)));
    let account = engine.add_imap_account(imap_input(&imap)).await.unwrap();
    assert!(arrives(&engine, "Before").await);

    {
        let mut state = imap.state.lock().unwrap();
        state.add(
            "INBOX",
            &raw("Ana <ana@example.org>", "Lunch", "new"),
            false,
        );
        // Read on another device before it reached this one.
        state.add("INBOX", &raw("Bo <bo@example.org>", "Seen", "seen"), true);
        // Impersonation: the display name claims another address.
        state.add(
            "INBOX",
            &raw(
                "\"security@bank.example.com\" <alerts@attacker.example.net>",
                "Verify now",
                "spoof",
            ),
            false,
        );
    }
    assert!(
        eventually(|| events.arrived.lock().unwrap().len() >= 2).await,
        "announced"
    );
    // Let any further background sync run: nothing more is announced.
    tokio::time::sleep(Duration::from_millis(900)).await;
    let arrived = events.arrived.lock().unwrap().clone();
    let subjects: Vec<&str> = arrived.iter().map(|m| m.subject.as_str()).collect();
    assert_eq!(subjects.len(), 2, "{subjects:?}");
    assert!(subjects.contains(&"Lunch") && subjects.contains(&"Verify now"));
    let lunch = arrived.iter().find(|m| m.subject == "Lunch").unwrap();
    assert_eq!(lunch.account_id, account.id);
    assert_eq!(lunch.account_label, "Club");
    assert_eq!(lunch.from_name, "Ana");
    assert_eq!(lunch.screening, Screening::Clean);
    let spoof = arrived.iter().find(|m| m.subject == "Verify now").unwrap();
    assert_ne!(
        spoof.screening,
        Screening::Clean,
        "flagged mail is not clean"
    );
    // The id opens the message.
    assert!(
        engine
            .messages()
            .unwrap()
            .iter()
            .any(|m| m.id == lunch.id && m.subject == "Lunch")
    );
}

#[tokio::test]
async fn mail_in_other_folders_is_not_announced() {
    let imap = FakeImap::start("you@example.com", "app-password").await;
    imap.state.lock().unwrap().add(
        "INBOX",
        &raw("Old <old@example.org>", "Before", "old"),
        false,
    );
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Recorder::default());
    let engine = engine(dir.path(), None, events.clone());
    engine.set_watch_timing(fast(Duration::from_millis(300)));
    engine.add_imap_account(imap_input(&imap)).await.unwrap();
    // The inbox's first sync is done (it announces nothing).
    assert!(arrives(&engine, "Before").await);
    let folders: Vec<String> = imap.state.lock().unwrap().folders.keys().cloned().collect();
    let other = folders
        .iter()
        .find(|f| f.as_str() != "INBOX")
        .expect("another folder")
        .clone();
    imap.state.lock().unwrap().add(
        &other,
        &raw("Ana <ana@example.org>", "Elsewhere", "else"),
        false,
    );
    imap.state.lock().unwrap().add(
        "INBOX",
        &raw("Ana <ana@example.org>", "Here", "here"),
        false,
    );
    assert!(eventually(|| !events.arrived.lock().unwrap().is_empty()).await);
    tokio::time::sleep(Duration::from_millis(900)).await;
    let subjects: Vec<String> = events
        .arrived
        .lock()
        .unwrap()
        .iter()
        .map(|m| m.subject.clone())
        .collect();
    assert_eq!(subjects, ["Here"]);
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

/// Commands the fake server received so far that start with `prefix`.
fn commands(imap: &FakeImap, prefix: &str) -> usize {
    imap.state
        .lock()
        .unwrap()
        .log
        .iter()
        .filter(|c| c.to_ascii_uppercase().starts_with(prefix))
        .count()
}

/// Waits until the server has seen no command for `quiet` (the running sync ended).
async fn settled(imap: &FakeImap, quiet: Duration) {
    let mut seen = usize::MAX;
    for _ in 0..50 {
        let now = imap.state.lock().unwrap().log.len();
        if now == seen {
            return;
        }
        seen = now;
        tokio::time::sleep(quiet).await;
    }
    panic!("the server never went quiet");
}

/// The password was changed elsewhere and the server dropped every session.
fn change_password(imap: &FakeImap, password: &str) {
    let mut state = imap.state.lock().unwrap();
    state.password = password.into();
    state.generation += 1;
}

/// The update handoff pauses the engine: every background task stops (periodic syncs, busy
/// retries, IDLE, the resume detector), nothing starts again (not even for an account a
/// command still running adds), and restarting replaces the watchers without leaving the old
/// tasks running.
#[tokio::test]
async fn shutdown_stops_every_background_sync_and_restarting_does_not_duplicate_them() {
    let imap = FakeImap::start("you@example.com", "app-password").await;
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), None, Arc::default());
    engine.set_watch_timing(fast(Duration::from_millis(100)));
    let account = engine.add_imap_account(imap_input(&imap)).await.unwrap();
    assert!(eventually(|| commands(&imap, "IDLE") > 0).await);

    engine.shutdown();
    settled(&imap, Duration::from_millis(400)).await;
    let before = imap.state.lock().unwrap().log.len();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        imap.state.lock().unwrap().log.len(),
        before,
        "no sync after shutdown"
    );

    // An account added while paused gets no watcher until the engine starts again.
    let mut other = imap_input(&imap);
    other.email = "other@example.com".into();
    let added = engine.add_imap_account(other).await.unwrap();
    assert!(engine.watching().is_empty());

    engine.start_watchers();
    engine.start_watchers();
    let mut both = vec![account.id.clone(), added.id.clone()];
    both.sort();
    assert_eq!(engine.watching(), both);
    assert!(eventually(|| imap.state.lock().unwrap().log.len() > before).await);

    // Only the latest watchers ran: after a shutdown nothing keeps syncing.
    engine.shutdown();
    settled(&imap, Duration::from_millis(400)).await;
    let before = imap.state.lock().unwrap().log.len();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        imap.state.lock().unwrap().log.len(),
        before,
        "old watchers stopped"
    );
}

/// A background sync that changes nothing does not make the UI reload; a changed flag or a
/// changed account status does.
#[tokio::test]
async fn the_ui_reloads_only_when_a_background_sync_changed_something() {
    let imap = FakeImap::start("you@example.com", "app-password").await;
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Recorder::default());
    let engine = engine(dir.path(), None, events.clone());
    // Only the focus syncs; IDLE rounds are long enough to keep the server quiet.
    engine.set_watch_timing(WatchTiming {
        focus_stale: Duration::ZERO,
        idle_round: Duration::from_secs(3600),
        ..fast(Duration::from_secs(3600))
    });
    engine.add_imap_account(imap_input(&imap)).await.unwrap();
    let uid = imap.state.lock().unwrap().add("INBOX", NEW, false);
    engine.window_focused();
    assert!(arrives(&engine, "Arrived by itself").await);
    settled(&imap, Duration::from_millis(300)).await;
    let changed = *events.changed.lock().unwrap();
    assert!(changed > 0);

    // Nothing new on the server.
    let selects = commands(&imap, "SELECT") + commands(&imap, "EXAMINE");
    engine.window_focused();
    assert!(eventually(|| commands(&imap, "SELECT") + commands(&imap, "EXAMINE") > selects).await);
    settled(&imap, Duration::from_millis(300)).await;
    assert_eq!(*events.changed.lock().unwrap(), changed, "nothing changed");

    // The message was read elsewhere.
    imap.state
        .lock()
        .unwrap()
        .folders
        .get_mut("INBOX")
        .unwrap()
        .messages
        .iter_mut()
        .find(|m| m.uid == uid)
        .unwrap()
        .flags
        .insert(r"\Seen".into());
    engine.window_focused();
    assert!(
        eventually(|| *events.changed.lock().unwrap() > changed).await,
        "flag change"
    );
    settled(&imap, Duration::from_millis(300)).await;
    let changed = *events.changed.lock().unwrap();

    // The password was changed elsewhere: the account now needs signing in.
    change_password(&imap, "changed");
    engine.window_focused();
    assert!(
        eventually(|| *events.changed.lock().unwrap() > changed).await,
        "status change"
    );
}

/// A refused sign-in stops the background sign-in attempts (periodic syncs and IDLE
/// reconnects), which could get the account locked; a manual sync that signs in again
/// restarts them.
#[tokio::test]
async fn a_refused_sign_in_stops_background_attempts_until_the_user_acts() {
    let imap = FakeImap::start("you@example.com", "app-password").await;
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), None, Arc::default());
    engine.set_watch_timing(fast(Duration::from_millis(100)));
    engine.add_imap_account(imap_input(&imap)).await.unwrap();
    assert!(eventually(|| commands(&imap, "IDLE") > 0).await);

    change_password(&imap, "changed");
    let signed_in_required = || {
        engine
            .accounts()
            .iter()
            .any(|a| a.status == tabellarius_mail::model::AccountStatus::SignInRequired)
    };
    assert!(eventually(signed_in_required).await);
    // Let the IDLE listener notice too (one more refused attempt at most, after its
    // reconnect delay), then no more sign-ins however long it waits.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let logins = commands(&imap, "LOGIN");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        commands(&imap, "LOGIN"),
        logins,
        "no background sign-in attempts"
    );
    engine.window_focused();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(commands(&imap, "LOGIN"), logins, "not even on focus");

    // The password is right again and the user syncs: background work resumes.
    imap.state.lock().unwrap().password = "app-password".into();
    engine.sync_all().await.unwrap();
    assert!(!signed_in_required());
    let (idles, selects) = (commands(&imap, "IDLE"), commands(&imap, "SELECT"));
    assert!(
        eventually(|| commands(&imap, "IDLE") > idles).await,
        "IDLE again"
    );
    assert!(
        eventually(|| commands(&imap, "SELECT") > selects + 1).await,
        "periodic syncs again"
    );
    engine.shutdown();
}
