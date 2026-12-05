//! Trusted senders end to end against the scripted IMAP server (loopback only): trust applies to
//! every existing and future message whose From address matches exactly, never to look-alikes or
//! display names, and never when the receiving server says authentication failed.

mod support;

use std::sync::{Arc, Mutex};

use support::fake_imap::FakeImap;
use tabellarius_mail::cache::Cache;
use tabellarius_mail::credentials::MemorySecretStore;
use tabellarius_mail::model::{AccountSyncProgress, ImapAccountInput, MessageDto};
use tabellarius_mail::{Engine, EngineConfig, EngineEvents, codes};
use tabellarius_mail_security::{AuthMethod, Finding, Severity, Verdict};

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

/// The receiving server's verdict, as the account's provider (Gmail preset) stamps it.
const AUTH_PASS: &str = "Authentication-Results: mx.google.com; spf=pass; dkim=pass; dmarc=pass header.from=example.com";
const AUTH_FAIL: &str =
    "Authentication-Results: mx.google.com; spf=fail; dkim=none; dmarc=fail (p=REJECT)";

/// Hidden text and a link that shows another domain than it opens: flagged when untrusted.
fn newsletter(from: &str, subject: &str, auth: &str) -> String {
    format!(
        "From: {from}\nTo: you@example.com\nSubject: {subject}\nMessage-ID: <{id}@example.com>\nDate: Tue, 1 Dec 2026 09:00:00 +0000\n{auth}\nMIME-Version: 1.0\nContent-Type: text/html; charset=utf-8\n\n<html><body><p>Monthly news. <a href=\"https://tracker.example.net/c/1\">https://example.com/news</a></p><p style=\"font-size:0\">preheader text that nobody sees in the message at all</p></body></html>\n",
        id = subject.replace(' ', "-").to_lowercase(),
    )
}

struct Setup {
    engine: Arc<Engine>,
    imap: FakeImap,
    events: Arc<Recorder>,
    dir: tempfile::TempDir,
    account: String,
}

async fn setup(messages: &[String]) -> Setup {
    let imap = FakeImap::start("you@example.com", "app-password").await;
    {
        let mut state = imap.state.lock().unwrap();
        for raw in messages {
            state.add("INBOX", raw, false);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Recorder::default());
    let engine = Engine::new(
        EngineConfig {
            data_dir: dir.path().to_path_buf(),
            graph_base: "http://127.0.0.1:9".into(),
            oauth: None,
            open_browser: Arc::new(|_| Ok(())),
            broker: None,
            key_protector: support::protector::protector(),
        },
        Arc::new(MemorySecretStore::default()),
        events.clone(),
    )
    .unwrap();
    let input: ImapAccountInput = serde_json::from_value(serde_json::json!({
        "email": "you@example.com",
        "displayName": "You",
        "label": "Mail",
        "username": "you@example.com",
        "password": "app-password",
        "imap": { "host": "127.0.0.1", "port": imap.port, "security": "none" },
        "smtp": null,
        // Trusts mx.google.com's Authentication-Results.
        "presetId": "gmail"
    }))
    .unwrap();
    let account = engine.add_imap_account(input).await.unwrap().id;
    engine.sync_all().await.unwrap();
    engine.scan_inboxes_now().await;
    Setup {
        engine,
        imap,
        events,
        dir,
        account,
    }
}

fn by_subject(s: &Setup, subject: &str) -> MessageDto {
    s.engine
        .messages()
        .unwrap()
        .into_iter()
        .find(|m| m.subject == subject)
        .unwrap_or_else(|| panic!("no message {subject}"))
}

fn verdict(m: &MessageDto) -> Option<Verdict> {
    m.security.as_ref().map(|a| a.verdict)
}

#[tokio::test]
async fn trust_covers_existing_and_future_messages_from_the_exact_address() {
    let s = setup(&[
        newsletter("Billing <billing@example.com>", "News one", AUTH_PASS),
        newsletter("Billing Team <BILLING@example.com>", "News two", AUTH_PASS),
        // Only the display name carries the trusted address.
        newsletter(
            "billing@example.com <billing@example.net>",
            "Display name",
            AUTH_PASS,
        ),
        // Cyrillic "а" in the domain.
        newsletter(
            "Billing <billing@ex\u{0430}mple.com>",
            "Look alike",
            AUTH_PASS,
        ),
    ])
    .await;
    for subject in ["News one", "News two", "Display name", "Look alike"] {
        let m = by_subject(&s, subject);
        assert_eq!(Some(Verdict::Suspicious), verdict(&m), "{subject}");
        assert!(!m.trusted_sender);
    }

    let changed = *s.events.changed.lock().unwrap();
    s.engine
        .trust_sender(&s.account, "  <Billing@example.com> ")
        .unwrap();
    assert!(*s.events.changed.lock().unwrap() > changed);
    let listed = s.engine.trusted_senders().unwrap();
    assert_eq!(1, listed.len());
    assert_eq!(
        (s.account.as_str(), "billing@example.com"),
        (listed[0].account_id.as_str(), listed[0].address.as_str())
    );

    for subject in ["News one", "News two"] {
        let m = by_subject(&s, subject);
        assert!(m.trusted_sender, "{subject}");
        let security = m.security.expect("informational findings stay listed");
        assert_eq!(Verdict::Informational, security.verdict);
        assert!(
            security
                .findings
                .iter()
                .all(|f| f.severity() == Severity::Info)
        );
        assert!(
            !security.hidden_layers.is_empty(),
            "the hidden text can still be shown"
        );
    }
    for subject in ["Display name", "Look alike"] {
        let m = by_subject(&s, subject);
        assert!(!m.trusted_sender, "{subject}");
        assert_eq!(Some(Verdict::Suspicious), verdict(&m), "{subject}");
    }

    // The opened body says the same.
    let id = by_subject(&s, "News one").id;
    let body = s.engine.message_body(&id).await.unwrap();
    assert!(body.trusted_sender);
    assert_eq!(
        Some(Verdict::Informational),
        body.security.map(|a| a.verdict)
    );

    // A future message from the same address.
    s.imap.state.lock().unwrap().add(
        "INBOX",
        &newsletter("Billing <billing@example.com>", "News three", AUTH_PASS),
        false,
    );
    s.engine.sync_all().await.unwrap();
    s.engine.scan_inboxes_now().await;
    let m = by_subject(&s, "News three");
    assert!(m.trusted_sender);
    assert_eq!(Some(Verdict::Informational), verdict(&m));

    // Untrusting flags them again; nothing was rescanned or lost.
    s.engine
        .untrust_sender(&s.account, "billing@example.com")
        .unwrap();
    assert!(s.engine.trusted_senders().unwrap().is_empty());
    for subject in ["News one", "News two", "News three"] {
        let m = by_subject(&s, subject);
        assert!(!m.trusted_sender);
        assert_eq!(Some(Verdict::Suspicious), verdict(&m), "{subject}");
    }
}

#[tokio::test]
async fn a_trusted_address_failing_authentication_stays_suspicious() {
    let s = setup(&[format!(
        "From: Billing <billing@example.com>\nTo: you@example.com\nSubject: Spoofed\nMessage-ID: <spoofed@example.com>\nDate: Tue, 1 Dec 2026 09:00:00 +0000\n{AUTH_FAIL}\nContent-Type: text/plain\n\nPlease pay the new account today.\n"
    )])
    .await;
    assert_eq!(None, verdict(&by_subject(&s, "Spoofed")));

    s.engine
        .trust_sender(&s.account, "billing@example.com")
        .unwrap();
    let m = by_subject(&s, "Spoofed");
    assert!(m.trusted_sender);
    let security = m.security.expect("flagged");
    assert_eq!(Verdict::Suspicious, security.verdict);
    assert_eq!(
        vec![Finding::TrustedSenderAuthFailed {
            severity: Severity::Critical,
            failed: vec![AuthMethod::Spf, AuthMethod::Dmarc],
        }],
        security.findings
    );
}

#[tokio::test]
async fn results_stored_before_auth_was_read_are_rescanned_for_trusted_senders() {
    let s = setup(&[format!(
        "From: Billing <billing@example.com>\nTo: you@example.com\nSubject: Old spoof\nMessage-ID: <old-spoof@example.com>\nDate: Tue, 1 Dec 2026 09:00:00 +0000\n{AUTH_FAIL}\nContent-Type: text/plain\n\nPay now.\n"
    )])
    .await;
    // As an older version stored it: no `auth`, no `authChecked`.
    let (db, _) = Cache::open(s.dir.path(), &support::protector::FakeProtector).unwrap();
    for m in db.list().unwrap() {
        let raw = db.raw(m.id).unwrap().unwrap_or_default();
        db.store_body(
            m.id,
            &raw,
            r#"{"body":[],"preview":"Pay now.","assessment":null,"attachments":[],"images":[],"invite":null,"verified":false}"#,
            &m.preview,
        )
        .unwrap();
    }
    drop(db);

    s.engine
        .trust_sender(&s.account, "billing@example.com")
        .unwrap();
    let m = by_subject(&s, "Old spoof");
    assert_eq!(Some(Verdict::Suspicious), verdict(&m));
    assert!(
        m.security
            .unwrap()
            .findings
            .iter()
            .any(|f| matches!(f, Finding::TrustedSenderAuthFailed { .. }))
    );
}

#[tokio::test]
async fn risky_attachments_from_a_trusted_sender_stay_blocked() {
    let raw = format!(
        "From: Billing <billing@example.com>\nSubject: Invoice\nMessage-ID: <inv@example.com>\n{AUTH_PASS}\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: text/plain\n\nSee attached.\n--b\nContent-Type: application/octet-stream\nContent-Disposition: attachment; filename=\"invoice.pdf.exe\"\nContent-Transfer-Encoding: base64\n\nTVqQAAMAAAAEAAAA\n--b--\n"
    );
    let s = setup(&[raw]).await;
    s.engine
        .trust_sender(&s.account, "billing@example.com")
        .unwrap();
    let m = by_subject(&s, "Invoice");
    assert!(m.trusted_sender);
    let security = m.security.clone().expect("flagged");
    assert_eq!(Verdict::Suspicious, security.verdict);
    assert!(matches!(
        security.findings[0],
        Finding::RiskyAttachment {
            severity: Severity::Critical,
            ..
        }
    ));
    let blocked = &m.attachments[0];
    assert!(blocked.blocked_reason.is_some());
    let out = tempfile::tempdir().unwrap();
    let err = s
        .engine
        .save_attachment(&m.id, blocked.index, out.path())
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::ATTACHMENT_BLOCKED);
}

#[tokio::test]
async fn bad_input_is_refused_and_removing_the_account_clears_its_list() {
    let s = setup(&[]).await;
    for bad in [
        "",
        "Billing",
        "Billing <billing@example.com>",
        "a b@example.com",
    ] {
        assert_eq!(
            s.engine.trust_sender(&s.account, bad).unwrap_err().code,
            codes::INVALID_INPUT,
            "{bad:?}"
        );
    }
    assert_eq!(
        s.engine
            .trust_sender("no-such-account", "billing@example.com")
            .unwrap_err()
            .code,
        codes::NOT_FOUND
    );

    s.engine
        .trust_sender(&s.account, "billing@example.com")
        .unwrap();
    s.engine
        .trust_sender(&s.account, "news@example.org")
        .unwrap();
    assert_eq!(2, s.engine.trusted_senders().unwrap().len());
    s.engine.remove_account(&s.account).await.unwrap();
    assert!(s.engine.trusted_senders().unwrap().is_empty());
}
