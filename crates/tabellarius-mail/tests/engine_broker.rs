//! Microsoft accounts connected to Windows, through a fake system account broker and the mocked
//! Graph: listing, adding silently or with the broker's dialog, background sync that never shows
//! UI, no secrets stored, removal.

mod support;

use std::sync::{Arc, Mutex};

use support::fake_graph::FakeGraph;
use tabellarius_mail::broker::{AccountBroker, BrokerAccount, BrokerAccountKind, BrokerToken};
use tabellarius_mail::credentials::MemorySecretStore;
use tabellarius_mail::model::{AccountStatus, AccountSyncProgress, FolderRole};
use tabellarius_mail::oauth::OAuthConfig;
use tabellarius_mail::{Engine, EngineConfig, EngineEvents, MailError, MailResult, codes};

struct Quiet;
impl EngineEvents for Quiet {
    fn sync_progress(&self, _: &[AccountSyncProgress]) {}
    fn mail_changed(&self) {}
}

const WORK_ID: &str = "organizations|work-1";
const SCOPES: &str = "offline_access User.Read Mail.Read Calendars.ReadWrite";

#[derive(Default)]
struct BrokerLog {
    silent: usize,
    interactive: Vec<Option<String>>,
    scopes: Vec<String>,
}

/// Hands out tokens the fake Graph accepts. `silent_fails`: Windows wants the user.
struct FakeBroker {
    graph: support::fake_graph::Shared,
    silent_fails: Mutex<bool>,
    log: Mutex<BrokerLog>,
}

impl FakeBroker {
    fn new(graph: &FakeGraph) -> Arc<Self> {
        Arc::new(Self {
            graph: graph.state.clone(),
            silent_fails: Mutex::new(false),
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
        assert_eq!(account_id, WORK_ID);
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
        let account = match account_id {
            Some(_) => Self::work_account(),
            None => BrokerAccount {
                id: "consumers|personal-1".into(),
                email: "you@example.com".into(),
                display_name: "You".into(),
                kind: BrokerAccountKind::Personal,
            },
        };
        Ok((account, self.issue("ui")))
    }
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
            open_browser: Arc::new(|_| panic!("the browser is not used for Windows accounts")),
            broker: broker.map(|b| b as Arc<dyn AccountBroker>),
            key_protector: support::protector::protector(),
        },
        secrets,
        Arc::new(Quiet),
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
