//! Microsoft accounts connected to Windows, through a fake system account broker and the mocked
//! Graph: listing, adding silently or with the broker's dialog, background sync that never shows
//! UI, no secrets stored, removal, and the browser fallback when Windows fails.

mod support;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use support::fake_graph::FakeGraph;
use tabellarius_mail::broker::{AccountBroker, BrokerAccount, BrokerAccountKind, BrokerToken};
use tabellarius_mail::credentials::{MemorySecretStore, SecretStore, refresh_token_key};
use tabellarius_mail::model::{AccountStatus, AccountSyncProgress, FolderRole};
use tabellarius_mail::oauth::OAuthConfig;
use tabellarius_mail::{Engine, EngineConfig, EngineEvents, MailError, MailResult, codes};

struct Quiet;
impl EngineEvents for Quiet {
    fn sync_progress(&self, _: &[AccountSyncProgress]) {}
    fn mail_changed(&self) {}
}

/// Counts the "continuing in your browser" notices.
struct Events(Arc<FakeBroker>);
impl EngineEvents for Events {
    fn sync_progress(&self, _: &[AccountSyncProgress]) {}
    fn mail_changed(&self) {}
    fn sign_in_fallback(&self) {
        self.0.log.lock().unwrap().fallbacks += 1;
    }
}

const WORK_ID: &str = "organizations|work-1";
const PERSONAL_ID: &str = "consumers|personal-1";
const SCOPES: &str = "offline_access User.Read Mail.Read Calendars.ReadWrite";

#[derive(Default)]
struct BrokerLog {
    silent: usize,
    interactive: Vec<Option<String>>,
    scopes: Vec<String>,
    fallbacks: usize,
    /// Authorization URLs the "system browser" opened (fallbacks).
    browser: Vec<String>,
}

/// Hands out tokens the fake Graph accepts. `silent_fails`: Windows wants the user;
/// `interactive_error`: the Windows dialog fails with that code.
struct FakeBroker {
    graph: support::fake_graph::Shared,
    silent_fails: Mutex<bool>,
    interactive_error: Mutex<Option<&'static str>>,
    log: Mutex<BrokerLog>,
}

impl FakeBroker {
    fn new(graph: &FakeGraph) -> Arc<Self> {
        Arc::new(Self {
            graph: graph.state.clone(),
            silent_fails: Mutex::new(false),
            interactive_error: Mutex::new(None),
            log: Mutex::new(BrokerLog::default()),
        })
    }

    fn issue(&self, label: &str) -> BrokerToken {
        let token = {
            let log = self.log.lock().unwrap();
            format!("wam-{label}-{}", log.silent + log.interactive.len())
        };
        self.graph.lock().unwrap().access_token = token.clone();
        BrokerToken {
            access_token: token.into(),
            expires_in: Some(3600),
            granted_scopes: Vec::new(),
        }
    }

    fn work_account() -> BrokerAccount {
        BrokerAccount {
            id: WORK_ID.into(),
            email: "you@example.com".into(),
            display_name: "You".into(),
            kind: BrokerAccountKind::WorkOrSchool,
        }
    }
}

#[async_trait::async_trait]
impl AccountBroker for FakeBroker {
    async fn accounts(&self) -> MailResult<Vec<BrokerAccount>> {
        Ok(vec![Self::work_account()])
    }

    async fn token_silent(&self, account_id: &str, scopes: &str) -> MailResult<BrokerToken> {
        assert!(account_id == WORK_ID || account_id == PERSONAL_ID);
        {
            let mut log = self.log.lock().unwrap();
            log.silent += 1;
            log.scopes.push(scopes.to_string());
        }
        if *self.silent_fails.lock().unwrap() {
            return Err(MailError::new(
                codes::SIGN_IN_REQUIRED,
                "Need user interaction.",
            ));
        }
        Ok(self.issue("silent"))
    }

    async fn token_interactive(
        &self,
        account_id: Option<&str>,
        _scopes: &str,
    ) -> MailResult<(BrokerAccount, BrokerToken)> {
        self.log
            .lock()
            .unwrap()
            .interactive
            .push(account_id.map(str::to_string));
        if let Some(code) = *self.interactive_error.lock().unwrap() {
            return Err(MailError::new(code, "The Windows dialog failed."));
        }
        let account = match account_id {
            Some(_) => Self::work_account(),
            None => BrokerAccount {
                id: PERSONAL_ID.into(),
                email: "you@example.com".into(),
                display_name: "You".into(),
                kind: BrokerAccountKind::Personal,
            },
        };
        Ok((account, self.issue("ui")))
    }
}

/// The "system browser" of a fallback: records the URL, consents and follows the loopback
/// redirect (PKCE against the mocked identity platform).
fn browser(
    graph: &FakeGraph,
    broker: Option<Arc<FakeBroker>>,
) -> tabellarius_mail::engine::BrowserOpener {
    let state = graph.state.clone();
    Arc::new(move |authorize: &str| {
        let broker = broker
            .as_ref()
            .expect("no browser without a broker in these tests");
        broker
            .log
            .lock()
            .unwrap()
            .browser
            .push(authorize.to_string());
        let url = url::Url::parse(authorize).unwrap();
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        state.lock().unwrap().challenge = Some(q["code_challenge"].clone());
        let callback = format!("{}?code=test-code&state={}", q["redirect_uri"], q["state"]);
        tokio::spawn(async move { reqwest::get(callback).await.map(drop) });
        Ok(())
    })
}

fn query(url: &str) -> HashMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

fn engine(
    graph: &FakeGraph,
    dir: &std::path::Path,
    secrets: Arc<MemorySecretStore>,
    broker: Option<Arc<FakeBroker>>,
) -> Arc<Engine> {
    Engine::new(
        EngineConfig {
            data_dir: dir.to_path_buf(),
            graph_base: format!("{}/v1.0", graph.origin),
            oauth: Some(OAuthConfig {
                client_id: "00000000-0000-0000-0000-000000000001".into(),
                authority: graph.origin.clone(),
                scopes: SCOPES.into(),
            }),
            open_browser: browser(graph, broker.clone()),
            broker: broker.clone().map(|b| b as Arc<dyn AccountBroker>),
            key_protector: support::protector::protector(),
        },
        secrets,
        match broker {
            Some(b) => Arc::new(Events(b)) as Arc<dyn EngineEvents>,
            None => Arc::new(Quiet),
        },
    )
    .unwrap()
}

#[tokio::test]
async fn adds_a_windows_account_silently_syncs_and_stores_no_secret() {
    let graph = FakeGraph::start("unused").await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let broker = FakeBroker::new(&graph);
    let engine = engine(&graph, dir.path(), secrets.clone(), Some(broker.clone()));

    assert!(engine.capabilities().windows_accounts_available);
    let listed = engine.windows_accounts().await;
    assert_eq!(listed, vec![FakeBroker::work_account()]);

    let account = engine.add_windows_account(Some(WORK_ID)).await.unwrap();
    assert_eq!(account.email, "you@example.com");
    assert_eq!(account.provider, "microsoft");
    assert!(!account.can_modify && !account.can_send, "Mail.Read only");
    {
        let log = broker.log.lock().unwrap();
        assert_eq!(log.silent, 1);
        assert!(
            log.interactive.is_empty(),
            "no dialog when Windows can sign in"
        );
        assert_eq!(log.scopes, vec![SCOPES.to_string()]);
    }
    assert!(secrets.keys().is_empty(), "Windows keeps the credentials");
    let saved = support::protector::stored_accounts(dir.path());
    assert!(saved.contains(WORK_ID) && !saved.contains("wam-"));

    // The access token is reused while valid.
    engine.sync_all().await.unwrap();
    engine.sync_all().await.unwrap();
    assert_eq!(broker.log.lock().unwrap().silent, 1);
    let inbox = engine
        .messages()
        .unwrap()
        .into_iter()
        .filter(|m| m.folder == FolderRole::Inbox)
        .count();
    assert!(inbox >= 2, "{inbox}");
    assert_eq!(engine.accounts()[0].status, AccountStatus::Connected);

    // A restarted app asks Windows again, silently.
    drop(engine);
    let engine = self::engine(&graph, dir.path(), secrets.clone(), Some(broker.clone()));
    engine.sync_all().await.unwrap();
    assert_eq!(broker.log.lock().unwrap().silent, 2);
    assert!(broker.log.lock().unwrap().interactive.is_empty());
    assert_eq!(engine.accounts()[0].status, AccountStatus::Connected);

    engine.remove_account(&account.id).await.unwrap();
    assert!(engine.accounts().is_empty());
    assert!(secrets.keys().is_empty());
    let log = broker.log.lock().unwrap();
    assert!(log.browser.is_empty() && log.fallbacks == 0);
}

#[tokio::test]
async fn background_sync_never_shows_ui_and_the_user_signs_in_again() {
    let graph = FakeGraph::start("unused").await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let broker = FakeBroker::new(&graph);
    let engine = engine(&graph, dir.path(), secrets.clone(), Some(broker.clone()));
    let account = engine.add_windows_account(Some(WORK_ID)).await.unwrap();

    // Windows now needs the user: background sync marks the account, without any dialog.
    *broker.silent_fails.lock().unwrap() = true;
    drop(engine);
    let engine = self::engine(&graph, dir.path(), secrets.clone(), Some(broker.clone()));
    engine.sync_all().await.unwrap();
    let dto = engine.accounts().into_iter().next().unwrap();
    assert_eq!(dto.status, AccountStatus::SignInRequired);
    assert!(broker.log.lock().unwrap().interactive.is_empty());

    // The user signs in again from Add account: the Windows dialog, same account.
    let again = engine.add_windows_account(Some(WORK_ID)).await.unwrap();
    assert_eq!(again.id, account.id);
    assert_eq!(again.status, AccountStatus::Connected);
    assert_eq!(
        broker.log.lock().unwrap().interactive,
        vec![Some(WORK_ID.to_string())]
    );
    assert_eq!(engine.accounts().len(), 1);
    assert!(secrets.keys().is_empty());
}

#[tokio::test]
async fn a_personal_account_comes_from_the_windows_dialog() {
    let graph = FakeGraph::start("unused").await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let broker = FakeBroker::new(&graph);
    let engine = engine(&graph, dir.path(), secrets.clone(), Some(broker.clone()));

    let account = engine.add_windows_account(None).await.unwrap();
    assert_eq!(account.email, "you@example.com");
    assert_eq!(broker.log.lock().unwrap().interactive, vec![None]);
    assert_eq!(broker.log.lock().unwrap().silent, 0);
    let saved = support::protector::stored_accounts(dir.path());
    assert!(saved.contains("consumers|personal-1"));
    assert!(secrets.keys().is_empty());
    assert_eq!(
        engine
            .add_windows_account(Some("  "))
            .await
            .unwrap_err()
            .code,
        codes::INVALID_INPUT
    );
}

#[tokio::test]
async fn without_a_broker_windows_accounts_are_unavailable() {
    let graph = FakeGraph::start("unused").await;
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(
        &graph,
        dir.path(),
        Arc::new(MemorySecretStore::default()),
        None,
    );
    assert!(!engine.capabilities().windows_accounts_available);
    assert!(engine.capabilities().microsoft_available);
    assert!(engine.windows_accounts().await.is_empty());
    assert_eq!(
        engine
            .add_windows_account(Some(WORK_ID))
            .await
            .unwrap_err()
            .code,
        codes::SIGN_IN_UNAVAILABLE
    );
}

#[tokio::test]
async fn a_personal_account_windows_cannot_sign_in_continues_in_the_browser_with_a_hint() {
    let graph = FakeGraph::start("User.Read Mail.Read offline_access").await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let broker = FakeBroker::new(&graph);
    let engine = engine(&graph, dir.path(), secrets.clone(), Some(broker.clone()));
    let added = engine.add_windows_account(None).await.unwrap();

    // Signing in again: the silent request fails; a personal account skips the Windows dialog
    // (0x80048820 on some machines) and goes to the browser at that address.
    *broker.silent_fails.lock().unwrap() = true;
    let again = engine.add_windows_account(Some(PERSONAL_ID)).await.unwrap();
    assert_eq!(again.id, added.id);
    let log = broker.log.lock().unwrap();
    assert_eq!(log.interactive, vec![None], "no second Windows dialog");
    assert_eq!(log.fallbacks, 1);
    assert_eq!(log.browser.len(), 1);
    let q = query(&log.browser[0]);
    assert_eq!(q["login_hint"], "you@example.com");
    assert!(!q.contains_key("prompt"));
    drop(log);
    // Now a browser account: refresh token stored, no broker id.
    assert_eq!(
        secrets
            .get(&refresh_token_key(&added.id))
            .unwrap()
            .as_deref()
            .map(String::as_str),
        Some("rt-1")
    );
    let saved = support::protector::stored_accounts(dir.path());
    assert!(!saved.contains(PERSONAL_ID));
}

#[tokio::test]
async fn the_personal_account_dialog_failing_continues_in_the_browser() {
    let graph = FakeGraph::start("User.Read Mail.Read offline_access").await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let broker = FakeBroker::new(&graph);
    *broker.interactive_error.lock().unwrap() = Some(codes::SIGN_IN_FAILED);
    let engine = engine(&graph, dir.path(), secrets.clone(), Some(broker.clone()));

    let account = engine.add_windows_account(None).await.unwrap();
    assert_eq!(account.email, "you@example.com");
    let log = broker.log.lock().unwrap();
    assert_eq!(log.fallbacks, 1);
    let q = query(&log.browser[0]);
    assert!(!q.contains_key("login_hint"), "address unknown");
    assert_eq!(q["prompt"], "select_account");
}

#[tokio::test]
async fn cancelling_the_windows_dialog_does_not_open_the_browser() {
    let graph = FakeGraph::start("unused").await;
    let dir = tempfile::tempdir().unwrap();
    let broker = FakeBroker::new(&graph);
    *broker.interactive_error.lock().unwrap() = Some(codes::SIGN_IN_CANCELLED);
    let engine = engine(
        &graph,
        dir.path(),
        Arc::new(MemorySecretStore::default()),
        Some(broker.clone()),
    );
    assert_eq!(
        engine.add_windows_account(None).await.unwrap_err().code,
        codes::SIGN_IN_CANCELLED
    );
    *broker.silent_fails.lock().unwrap() = true;
    assert_eq!(
        engine
            .add_windows_account(Some(WORK_ID))
            .await
            .unwrap_err()
            .code,
        codes::SIGN_IN_CANCELLED
    );
    let log = broker.log.lock().unwrap();
    assert_eq!(log.interactive.len(), 2);
    assert!(log.browser.is_empty() && log.fallbacks == 0);
    assert!(engine.accounts().is_empty());
}

#[tokio::test]
async fn a_work_account_tries_the_windows_dialog_then_the_browser() {
    let graph = FakeGraph::start("User.Read Mail.Read offline_access").await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let broker = FakeBroker::new(&graph);
    *broker.silent_fails.lock().unwrap() = true;
    *broker.interactive_error.lock().unwrap() = Some(codes::SIGN_IN_FAILED);
    let engine = engine(&graph, dir.path(), secrets.clone(), Some(broker.clone()));

    let account = engine.add_windows_account(Some(WORK_ID)).await.unwrap();
    assert_eq!(account.email, "you@example.com");
    let log = broker.log.lock().unwrap();
    assert_eq!(
        log.interactive,
        vec![Some(WORK_ID.to_string())],
        "WAM first"
    );
    assert_eq!(log.fallbacks, 1);
    assert_eq!(query(&log.browser[0])["login_hint"], "you@example.com");
    drop(log);
    assert_eq!(secrets.keys(), vec![refresh_token_key(&account.id)]);
}
