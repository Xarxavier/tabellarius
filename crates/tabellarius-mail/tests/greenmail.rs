//! End to end against a real IMAP/SMTP server (GreenMail in a container). Runs only when
//! `TABELLARIUS_TEST_GREENMAIL` is set, for example:
//!
//! ```sh
//! docker run -d --rm --name tab-greenmail -p 3025:3025 -p 3143:3143 \
//!   -e GREENMAIL_OPTS="-Dgreenmail.setup.test.smtp -Dgreenmail.setup.test.imap -Dgreenmail.users=you:secret@example.com,ana:secret@example.org -Dgreenmail.hostname=0.0.0.0" \
//!   greenmail/standalone:2.1.2
//! TABELLARIUS_TEST_GREENMAIL=1 cargo test -p tabellarius-mail --test greenmail -- --nocapture
//! ```

mod support;

use std::sync::Arc;

use tabellarius_mail::credentials::MemorySecretStore;
use tabellarius_mail::model::{
    AccountSyncProgress, DraftInput, FolderKey, FolderRole, ImapAccountInput, Security,
    ServerSettings,
};
use tabellarius_mail::{Engine, EngineConfig, EngineEvents};

struct Quiet;
impl EngineEvents for Quiet {
    fn sync_progress(&self, _: &[AccountSyncProgress]) {}
    fn mail_changed(&self) {}
}

fn server(port: u16) -> ServerSettings {
    ServerSettings {
        host: "127.0.0.1".into(),
        port,
        security: Security::None,
    }
}

async fn engine(dir: &std::path::Path) -> Arc<Engine> {
    Engine::new(
        EngineConfig {
            data_dir: dir.to_path_buf(),
            graph_base: "http://127.0.0.1:9".into(),
            oauth: None,
            open_browser: Arc::new(|_| Ok(())),
            broker: None,
            key_protector: support::protector::protector(),
        },
        Arc::new(MemorySecretStore::default()),
        Arc::new(Quiet),
    )
    .unwrap()
}

fn account(email: &str, user: &str) -> ImapAccountInput {
    ImapAccountInput {
        email: email.into(),
        display_name: user.into(),
        label: String::new(),
        username: user.into(),
        password: String::from("secret").into(),
        imap: server(3143),
        smtp: Some(server(3025)),
        preset_id: None,
    }
}

#[tokio::test]
async fn greenmail_end_to_end() {
    if std::env::var("TABELLARIUS_TEST_GREENMAIL").is_err() {
        return;
    }
    // GreenMail starts with INBOX only: create the special folders once.
    let mut session = tabellarius_mail::imap::login(&server(3143), "you", "secret")
        .await
        .unwrap();
    for name in ["Sent", "Archive", "Trash"] {
        let _ = session.create(name).await;
    }
    let _ = session.logout().await;

    let dir_you = tempfile::tempdir().unwrap();
    let dir_ana = tempfile::tempdir().unwrap();
    let you = engine(dir_you.path()).await;
    let ana = engine(dir_ana.path()).await;
    let you_account = you
        .add_imap_account(account("you@example.com", "you"))
        .await
        .unwrap();
    let ana_account = ana
        .add_imap_account(account("ana@example.org", "ana"))
        .await
        .unwrap();
    println!(
        "added accounts: {} and {}",
        you_account.email, ana_account.email
    );

    // Ana sends real mail to you over SMTP.
    let subject = format!("E2E {}", uuid::Uuid::new_v4());
    ana.send(&DraftInput {
        draft_id: None,
        account_id: ana_account.id.clone(),
        to: "you@example.com".into(),
        cc: String::new(),
        subject: subject.clone(),
        text: "Hello over SMTP.\n\nSecond paragraph.".into(),
        ..DraftInput::default()
    })
    .await
    .unwrap();
    println!("sent: {subject}");

    you.sync_all().await.unwrap();
    let m = you
        .messages()
        .unwrap()
        .into_iter()
        .find(|m| m.subject == subject)
        .expect("delivered");
    assert_eq!(m.folder, FolderRole::Inbox);
    assert!(m.unread && m.body_loaded, "scanned without marking read");
    let body = serde_json::to_string(&you.message_body(&m.id).await.unwrap().body).unwrap();
    assert!(body.contains("Hello over SMTP."));
    println!("synced and read: {}", m.id);

    you.mark_read(std::slice::from_ref(&m.id), true)
        .await
        .unwrap();
    you.move_messages(
        std::slice::from_ref(&m.id),
        FolderKey::Role(FolderRole::Archive),
    )
    .await
    .unwrap();
    you.sync_all().await.unwrap();
    let archived = you
        .messages()
        .unwrap()
        .into_iter()
        .find(|x| x.id == m.id)
        .unwrap();
    assert_eq!(
        (archived.folder, archived.unread),
        (FolderKey::Role(FolderRole::Archive), false)
    );
    println!("marked read and archived");

    you.move_messages(
        std::slice::from_ref(&m.id),
        FolderKey::Role(FolderRole::Trash),
    )
    .await
    .unwrap();
    you.sync_all().await.unwrap();
    let trashed = you
        .messages()
        .unwrap()
        .into_iter()
        .find(|x| x.id == m.id)
        .unwrap();
    println!("in trash: {:?}", trashed.folder);
    you.delete_permanently(std::slice::from_ref(&m.id))
        .await
        .unwrap();
    you.sync_all().await.unwrap();
    assert!(you.messages().unwrap().iter().all(|x| x.subject != subject));
    let mut check = tabellarius_mail::imap::login(&server(3143), "you", "secret")
        .await
        .unwrap();
    check.select("Trash").await.unwrap();
    let left = check
        .uid_search(format!("HEADER Subject \"{subject}\""))
        .await
        .unwrap();
    let _ = check.logout().await;
    assert!(left.is_empty(), "gone on the server too");
    println!("deleted permanently");
}
