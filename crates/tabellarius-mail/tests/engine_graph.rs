//! Microsoft account end to end against a mocked identity platform and Graph (loopback only):
//! PKCE sign-in through the loopback redirect, delta sync, bodies, read-only enforcement,
//! token refresh and the calendar.

mod support;

use std::sync::Arc;

use support::fake_graph::FakeGraph;
use tabellarius_mail::calendar::{EventDraftInput, EventMoveInput};
use tabellarius_mail::credentials::{MemorySecretStore, SecretStore, refresh_token_key};
use tabellarius_mail::model::{AccountSyncProgress, DraftInput, FolderRole, ReplyKind, ReplyRef};
use tabellarius_mail::oauth::OAuthConfig;
use tabellarius_mail::{Engine, EngineConfig, EngineEvents, codes};

struct Quiet;
impl EngineEvents for Quiet {
    fn sync_progress(&self, _: &[AccountSyncProgress]) {}
    fn mail_changed(&self) {}
}

async fn engine(
    graph: &FakeGraph,
    dir: &std::path::Path,
    secrets: Arc<MemorySecretStore>,
) -> Arc<Engine> {
    let state = graph.state.clone();
    Engine::new(
        EngineConfig {
            data_dir: dir.to_path_buf(),
            graph_base: format!("{}/v1.0", graph.origin),
            oauth: Some(OAuthConfig {
                client_id: "00000000-0000-0000-0000-000000000001".into(),
                authority: graph.origin.clone(),
                scopes: "offline_access User.Read Mail.Read Calendars.ReadWrite".into(),
            }),
            // The "system browser": consents and follows the loopback redirect.
            open_browser: Arc::new(move |authorize: &str| {
                let url = url::Url::parse(authorize).unwrap();
                let q: std::collections::HashMap<String, String> =
                    url.query_pairs().into_owned().collect();
                assert_eq!(q["code_challenge_method"], "S256");
                assert_eq!(q["response_type"], "code");
                assert!(q["redirect_uri"].starts_with("http://localhost:"));
                state.lock().unwrap().challenge = Some(q["code_challenge"].clone());
                let callback = format!("{}?code=test-code&state={}", q["redirect_uri"], q["state"]);
                tokio::spawn(async move { reqwest::get(callback).await.map(drop) });
                Ok(())
            }),
            broker: None,
            key_protector: support::protector::protector(),
        },
        secrets,
        Arc::new(Quiet),
    )
    .unwrap()
}

#[tokio::test]
async fn microsoft_sign_in_sync_and_read_only_actions() {
    let graph = FakeGraph::start("User.Read Mail.Read Calendars.ReadWrite offline_access").await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let engine = engine(&graph, dir.path(), secrets.clone()).await;

    let account = engine.add_microsoft_account(None).await.unwrap();
    assert_eq!(account.email, "you@example.com");
    assert_eq!(account.provider, "microsoft");
    assert!(!account.can_modify && !account.can_send, "Mail.Read only");
    assert_eq!(
        secrets
            .get(&refresh_token_key(&account.id))
            .unwrap()
            .as_ref()
            .map(|s| s.as_str()),
        Some("rt-1")
    );
    assert!(!support::protector::stored_accounts(dir.path()).contains("rt-1"));

    // First delta round (two pages).
    engine.sync_all().await.unwrap();
    let inbox: Vec<_> = engine
        .messages()
        .unwrap()
        .into_iter()
        .filter(|m| m.folder == FolderRole::Inbox)
        .collect();
    assert_eq!(inbox.len(), 2);
    assert!(
        inbox.iter().all(|m| !m.body_loaded),
        "a full sync does not wait for the scan"
    );

    // Next round from the delta link: one new, one removed.
    let outcome = engine.sync_all().await.unwrap();
    assert_eq!(outcome.added, 1);
    let subjects: Vec<String> = engine
        .messages()
        .unwrap()
        .into_iter()
        .filter(|m| m.folder == FolderRole::Inbox)
        .map(|m| m.subject)
        .collect();
    assert!(
        subjects.contains(&"Third".to_string()) && !subjects.contains(&"Second".to_string()),
        "{subjects:?}"
    );

    // The background sync scans the bodies through $value (they stay unread).
    engine.scan_inboxes_now().await;
    let first = engine
        .messages()
        .unwrap()
        .into_iter()
        .find(|m| m.subject == "Graph hello")
        .unwrap();
    assert!(first.body_loaded && first.unread);
    let body = serde_json::to_string(&engine.message_body(&first.id).await.unwrap().body).unwrap();
    assert!(body.contains("Hello from Graph."));

    // Read-only: refused locally, nothing sent to Graph.
    let err = engine
        .mark_read(std::slice::from_ref(&first.id), true)
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::READ_ONLY);
    let err = engine
        .send(&DraftInput {
            draft_id: None,
            account_id: account.id.clone(),
            to: "a@example.org".into(),
            cc: String::new(),
            subject: "x".into(),
            text: "y".into(),
            ..DraftInput::default()
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::READ_ONLY);

    // A restarted app refreshes the access token with the stored refresh token (rotated).
    drop(engine);
    let engine = self::engine(&graph, dir.path(), secrets.clone()).await;
    engine.sync_all().await.unwrap();
    assert_eq!(graph.state.lock().unwrap().refresh_count, 1);
    assert_eq!(
        secrets
            .get(&refresh_token_key(&account.id))
            .unwrap()
            .as_ref()
            .map(|s| s.as_str()),
        Some("rt-r1")
    );

    // Calendar: create, move, list, delete (Calendars.ReadWrite is granted).
    let cal_id = format!("{}|cal1", account.id);
    let draft: tabellarius_mail::calendar::EventDraftInput = serde_json::from_value(serde_json::json!({
        "calendarId": cal_id, "title": "Review", "allDay": false, "start": "2026-12-03T10:00", "end": "2026-12-03T11:00", "tzid": "UTC",
        "rrule": null, "location": "Room 2", "attendees": [], "reminders": [15], "notes": ""
    }))
    .unwrap();
    let created = engine.calendar_create(&cal_id, &draft).await.unwrap();
    assert_eq!(created["title"], "Review");
    assert_eq!(created["calendarId"], cal_id);
    let uid = created["uid"].as_str().unwrap().to_string();
    let moved = engine
        .calendar_move(
            &uid,
            &EventMoveInput {
                start: "2026-12-03T12:00".into(),
                end: "2026-12-03T13:00".into(),
                tzid: Some("UTC".into()),
                calendar_id: cal_id.clone(),
                ..EventMoveInput::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(moved["start"], "2026-12-03T12:00");
    let data = engine
        .calendar_load("2026-11-01T00:00:00Z", "2027-01-01T00:00:00Z")
        .await
        .unwrap();
    assert_eq!(data.calendars.len(), 1);
    assert_eq!(data.events.len(), 1);
    engine.calendar_delete(&uid).await.unwrap();
    assert!(
        engine
            .calendar_load("2026-11-01T00:00:00Z", "2027-01-01T00:00:00Z")
            .await
            .unwrap()
            .events
            .is_empty()
    );

    engine.remove_account(&account.id).await.unwrap();
    assert!(secrets.keys().is_empty());
}

#[tokio::test]
async fn without_a_client_id_microsoft_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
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
        Arc::new(Quiet),
    )
    .unwrap();
    assert!(!engine.capabilities().microsoft_available);
    assert_eq!(
        engine.add_microsoft_account(None).await.unwrap_err().code,
        codes::SIGN_IN_UNAVAILABLE
    );
}

#[tokio::test]
async fn graph_folders_are_listed_with_counts_but_only_role_folders_sync() {
    let graph = FakeGraph::start("User.Read Mail.ReadWrite offline_access").await;
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(&graph, dir.path(), Arc::new(MemorySecretStore::default())).await;
    engine.add_microsoft_account(None).await.unwrap();
    engine.sync_all().await.unwrap();

    let folders = engine.folders().unwrap();
    let find = |name: &str| folders.iter().find(|f| f.name == name).unwrap();
    let alpha = find("Alpha");
    assert_eq!(alpha.parent_key, Some(find("Projects").key));
    assert_eq!((alpha.unread, alpha.total), (Some(2), Some(5)));
    assert!(!alpha.synced);
    assert_eq!(find("Receipts").parent_key, Some(find("Inbox").key));
    assert_eq!(find("Inbox").key, FolderRole::Inbox);
    assert_eq!(find("Deleted Items").key, FolderRole::Trash);
    assert!(find("Inbox").synced);

    let requests = graph.state.lock().unwrap().requests.clone();
    assert!(
        !requests.iter().any(|r| r.starts_with("delta c-")),
        "custom folders sync when opened: {requests:?}"
    );
}

#[tokio::test]
async fn a_graph_custom_folder_syncs_the_last_90_days_when_opened() {
    let graph = FakeGraph::start("User.Read Mail.ReadWrite offline_access").await;
    graph.state.lock().unwrap().folder_messages.insert(
        "c-alpha".into(),
        vec![support::fake_graph::message("a1", "Alpha news", false)],
    );
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(&graph, dir.path(), Arc::new(MemorySecretStore::default())).await;
    engine.add_microsoft_account(None).await.unwrap();
    engine.sync_all().await.unwrap();
    let alpha = engine
        .folders()
        .unwrap()
        .into_iter()
        .find(|f| f.name == "Alpha")
        .unwrap()
        .key;
    assert!(engine.messages().unwrap().iter().all(|m| m.folder != alpha));

    let before = chrono::Utc::now();
    assert_eq!(engine.sync_folder(alpha).await.unwrap().added, 0);
    let listed: Vec<_> = engine
        .messages()
        .unwrap()
        .into_iter()
        .filter(|m| m.folder == alpha)
        .collect();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].body_loaded, "scanned like the inbox");

    let after = chrono::Utc::now();
    let requests = graph.state.lock().unwrap().requests.clone();
    let first = requests
        .iter()
        .find(|r| r.starts_with("delta c-alpha"))
        .unwrap();
    // The window starts 90 days before the sync ran (compared as instants, not dates, so a
    // run across UTC midnight cannot fail).
    let since = first
        .split("receivedDateTime ge ")
        .nth(1)
        .and_then(|rest| rest.get(..20))
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .unwrap_or_else(|| panic!("no window in {first}"));
    let days = chrono::Duration::days(90);
    assert!(
        since >= before - days - chrono::Duration::seconds(1) && since <= after - days,
        "{first}"
    );

    // Next open: from the delta link.
    engine.sync_folder(alpha).await.unwrap();
    let requests = graph.state.lock().unwrap().requests.clone();
    assert!(
        requests
            .iter()
            .filter(|r| r.starts_with("delta c-alpha"))
            .nth(1)
            .is_some_and(|r| r.contains("deltatoken"))
    );
}

#[tokio::test]
async fn a_folder_tree_deeper_than_the_limit_is_reported_as_truncated() {
    let graph = FakeGraph::start("User.Read Mail.Read offline_access").await;
    let client = tabellarius_mail::graph::GraphClient::new(
        reqwest::Client::new(),
        format!("{}/v1.0", graph.origin),
    );
    graph.state.lock().unwrap().access_token = "at-test".into();

    let complete = client.mail_folders("at-test").await.unwrap();
    assert!(!complete.truncated);

    // A chain of nested folders one level deeper than the walk follows.
    {
        let mut s = graph.state.lock().unwrap();
        let mut parent = "c-projects".to_string();
        for level in 0..tabellarius_mail::graph::MAX_FOLDER_DEPTH {
            let id = format!("c-deep{level}");
            s.children.insert(
                parent.clone(),
                vec![serde_json::json!({
                    "id": id, "displayName": format!("Level {level}"), "parentFolderId": parent,
                    "childFolderCount": 1, "unreadItemCount": 0, "totalItemCount": 0
                })],
            );
            parent = id;
        }
    }
    let cut = client.mail_folders("at-test").await.unwrap();
    assert!(
        cut.truncated,
        "children below the depth limit were not read"
    );
}

#[tokio::test]
async fn microsoft_sends_html_and_files_inline_or_through_upload_sessions() {
    let graph = FakeGraph::start(
        "User.Read Mail.Read Mail.ReadWrite Mail.Send Calendars.ReadWrite offline_access",
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(&graph, dir.path(), Arc::new(MemorySecretStore::default())).await;
    let account = engine.add_microsoft_account(None).await.unwrap();
    assert!(account.can_send && account.can_modify);

    // Small files: one sendMail request with the HTML, the inline image and the file.
    let small = engine
        .stage_attachment(&account.id, "notes.txt", "text/plain", b"hello")
        .unwrap();
    let draft = DraftInput {
        account_id: account.id.clone(),
        to: "a@example.org".into(),
        bcc: "b@example.net".into(),
        subject: "Hi".into(),
        text: "Hi there".into(),
        html: Some(
            "<p>Hi <em>there</em> <img src=\"data:image/png;base64,iVBORw0KGgo=\"></p>".into(),
        ),
        attachments: vec![small.id.clone()],
        ..DraftInput::default()
    };
    engine.send(&draft).await.unwrap();
    let sent = graph.state.lock().unwrap().sent_mail.clone();
    assert_eq!(sent.len(), 1);
    let message = &sent[0]["message"];
    assert_eq!(message["body"]["contentType"], "HTML");
    let html = message["body"]["content"].as_str().unwrap();
    assert!(html.contains("<em>there</em>") && html.contains("src=\"cid:"));
    assert_eq!(
        message["bccRecipients"][0]["emailAddress"]["address"],
        "b@example.net"
    );
    let files = message["attachments"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["isInline"], true);
    assert!(html.contains(files[0]["contentId"].as_str().unwrap()));
    assert_eq!(files[1]["name"], "notes.txt");
    assert_eq!(files[1]["contentBytes"], "aGVsbG8=");

    // Over 3 MB: a draft, the small file posted, the large one uploaded in chunks, then sent.
    let large_bytes = vec![7u8; 4 * 1024 * 1024];
    let large = engine
        .stage_attachment(&account.id, "video.mp4", "video/mp4", &large_bytes)
        .unwrap();
    let small = engine
        .stage_attachment(&account.id, "notes.txt", "text/plain", b"hello")
        .unwrap();
    engine
        .send(&DraftInput {
            attachments: vec![small.id, large.id],
            html: None,
            ..draft.clone()
        })
        .await
        .unwrap();
    let s = graph.state.lock().unwrap();
    assert_eq!(s.sent_mail.len(), 1, "not through sendMail");
    let created = &s.drafts[0];
    assert!(created.sent && !created.deleted);
    assert_eq!(created.message["body"]["contentType"], "Text");
    assert!(created.message.get("attachments").is_none());
    assert_eq!(created.attachments.len(), 1);
    assert_eq!(created.sessions[0]["AttachmentItem"]["name"], "video.mp4");
    assert_eq!(
        created.sessions[0]["AttachmentItem"]["size"],
        4 * 1024 * 1024
    );
    let total: usize = s.uploads.iter().map(|u| u.2).sum();
    assert_eq!(total, large_bytes.len());
    assert_eq!(s.uploads[0].1, "bytes 0-3276799/4194304");
    assert!(
        s.uploads.iter().all(|u| !u.3),
        "no bearer token to the upload URL"
    );
}

#[tokio::test]
async fn large_files_need_mail_read_write() {
    let graph = FakeGraph::start("User.Read Mail.Read Mail.Send offline_access").await;
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(&graph, dir.path(), Arc::new(MemorySecretStore::default())).await;
    let account = engine.add_microsoft_account(None).await.unwrap();
    assert!(account.can_send && !account.can_modify);
    let large = engine
        .stage_attachment(
            &account.id,
            "big.zip",
            "application/zip",
            &vec![1u8; 3 * 1024 * 1024 + 1],
        )
        .unwrap();
    let err = engine
        .send(&DraftInput {
            account_id: account.id.clone(),
            to: "a@example.org".into(),
            text: "x".into(),
            attachments: vec![large.id],
            ..DraftInput::default()
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::READ_ONLY);
    assert!(graph.state.lock().unwrap().drafts.is_empty());
}

const READ_WRITE: &str =
    "User.Read Mail.Read Mail.ReadWrite Mail.Send Calendars.ReadWrite offline_access";

/// A signed-in Microsoft account with synced mail.
async fn synced(
    graph: &FakeGraph,
    dir: &std::path::Path,
) -> (Arc<Engine>, tabellarius_mail::model::AccountDto) {
    let engine = engine(graph, dir, Arc::new(MemorySecretStore::default())).await;
    let account = engine.add_microsoft_account(None).await.unwrap();
    engine.sync_all().await.unwrap();
    (engine, account)
}

fn plain(account: &str) -> DraftInput {
    DraftInput {
        account_id: account.into(),
        to: "a@example.org".into(),
        subject: "Re: Graph hello".into(),
        text: "Thanks".into(),
        html: Some("<p>Thanks</p>".into()),
        ..DraftInput::default()
    }
}

#[tokio::test]
async fn graph_replies_and_forwards_stay_in_the_thread() {
    let graph = FakeGraph::start(READ_WRITE).await;
    let dir = tempfile::tempdir().unwrap();
    let (engine, account) = synced(&graph, dir.path()).await;
    let original = engine
        .messages()
        .unwrap()
        .into_iter()
        .find(|m| m.subject == "Graph hello")
        .unwrap();

    for (n, kind) in [ReplyKind::Reply, ReplyKind::ReplyAll, ReplyKind::Forward]
        .into_iter()
        .enumerate()
    {
        engine
            .send(&DraftInput {
                reply_to: Some(ReplyRef {
                    message_id: original.id.clone(),
                    kind,
                }),
                ..plain(&account.id)
            })
            .await
            .unwrap();
        let s = graph.state.lock().unwrap();
        assert!(s.sent_mail.is_empty(), "not a new message through sendMail");
        let draft = &s.drafts[n];
        let action = match kind {
            ReplyKind::Reply => "createReply",
            ReplyKind::ReplyAll => "createReplyAll",
            ReplyKind::Forward => "createForward",
        };
        assert_eq!(
            draft.created_from,
            Some((action.to_string(), "m1".to_string()))
        );
        assert!(draft.sent && !draft.deleted);
        // Our body and recipients replace Graph's prefilled quote.
        assert_eq!(draft.patches.len(), 1);
        let body = draft.message["body"]["content"].as_str().unwrap();
        assert!(body.contains("<p>Thanks</p>") && !body.contains("graph quote"));
        assert_eq!(
            draft.message["toRecipients"][0]["emailAddress"]["address"],
            "a@example.org"
        );
        // A forward sends only the files kept in the composer, not Graph's copies.
        assert!(draft.attachments.is_empty(), "{:?}", draft.attachments);
    }
}

#[tokio::test]
async fn without_mail_read_write_a_reply_is_sent_as_a_new_message() {
    let graph = FakeGraph::start("User.Read Mail.Read Mail.Send offline_access").await;
    let dir = tempfile::tempdir().unwrap();
    let (engine, account) = synced(&graph, dir.path()).await;
    let original = engine.messages().unwrap()[0].id.clone();
    engine
        .send(&DraftInput {
            reply_to: Some(ReplyRef {
                message_id: original,
                kind: ReplyKind::Reply,
            }),
            ..plain(&account.id)
        })
        .await
        .unwrap();
    let s = graph.state.lock().unwrap();
    assert_eq!(s.sent_mail.len(), 1);
    assert!(s.drafts.is_empty());
}

#[tokio::test]
async fn files_whose_base64_does_not_fit_one_request_go_through_a_draft() {
    let graph = FakeGraph::start(READ_WRITE).await;
    let dir = tempfile::tempdir().unwrap();
    let (engine, account) = synced(&graph, dir.path()).await;
    // 2.5 MiB fits one sendMail; 2.9 MiB (3.9 MB of base64) does not.
    let fits = engine
        .stage_attachment(
            &account.id,
            "a.bin",
            "application/octet-stream",
            &vec![1u8; 2_621_440],
        )
        .unwrap();
    engine
        .send(&DraftInput {
            attachments: vec![fits.id],
            ..plain(&account.id)
        })
        .await
        .unwrap();
    {
        let s = graph.state.lock().unwrap();
        assert_eq!(s.sent_mail.len(), 1);
        assert!(s.drafts.is_empty());
    }
    let over = engine
        .stage_attachment(
            &account.id,
            "b.bin",
            "application/octet-stream",
            &vec![1u8; 3_040_870],
        )
        .unwrap();
    engine
        .send(&DraftInput {
            attachments: vec![over.id],
            ..plain(&account.id)
        })
        .await
        .unwrap();
    let s = graph.state.lock().unwrap();
    assert_eq!(s.sent_mail.len(), 1, "not through sendMail");
    assert_eq!(s.drafts.len(), 1);
    assert!(s.drafts[0].sent);
    assert_eq!(
        s.drafts[0].sessions.len(),
        1,
        "the file does not fit one attachment request either"
    );
}

#[tokio::test]
async fn send_mail_is_not_retried_on_503() {
    let graph = FakeGraph::start(READ_WRITE).await;
    let dir = tempfile::tempdir().unwrap();
    let (engine, account) = synced(&graph, dir.path()).await;
    graph.state.lock().unwrap().fail_send_mail = Some(503);
    let err = engine.send(&plain(&account.id)).await.unwrap_err();
    assert_eq!(err.code, codes::SERVER_ERROR);
    assert_eq!(graph.state.lock().unwrap().send_mail_calls, 1);
}

#[tokio::test]
async fn an_unconfirmed_draft_send_keeps_the_draft() {
    let graph = FakeGraph::start(READ_WRITE).await;
    let dir = tempfile::tempdir().unwrap();
    let (engine, account) = synced(&graph, dir.path()).await;
    let original = engine.messages().unwrap()[0].id.clone();
    let reply = DraftInput {
        reply_to: Some(ReplyRef {
            message_id: original,
            kind: ReplyKind::Reply,
        }),
        ..plain(&account.id)
    };

    graph.state.lock().unwrap().fail_send_draft = Some(503);
    let err = engine.send(&reply).await.unwrap_err();
    assert_eq!(err.code, codes::SEND_FAILED);
    {
        let s = graph.state.lock().unwrap();
        assert!(
            !s.drafts[0].deleted,
            "it may have been sent: never deleted blindly"
        );
    }

    // A clear refusal removes the half-built draft.
    graph.state.lock().unwrap().fail_send_draft = Some(400);
    let err = engine.send(&reply).await.unwrap_err();
    assert_eq!(err.code, codes::SERVER_ERROR);
    assert!(graph.state.lock().unwrap().drafts[1].deleted);
}

fn madrid_draft(
    cal_id: &str,
    start: &str,
    end: &str,
    start_utc: &str,
    end_utc: &str,
) -> EventDraftInput {
    serde_json::from_value(serde_json::json!({
        "calendarId": cal_id, "title": "Planning", "allDay": false, "start": start, "end": end,
        "tzid": "Europe/Madrid", "startUtc": start_utc, "endUtc": end_utc, "rrule": null,
        "location": "Room 2",
        "attendees": [
            { "email": "ana@example.com", "partstat": "NEEDS-ACTION" },
            { "email": "room@example.com", "partstat": "NEEDS-ACTION", "role": "resource" }
        ],
        "reminders": [15], "notes": "Agenda"
    }))
    .unwrap()
}

/// Requests recorded by the fake since the last call (and forgets them).
fn take_requests(graph: &FakeGraph) -> Vec<support::fake_graph::EventRequest> {
    std::mem::take(&mut graph.state.lock().unwrap().event_requests)
}

fn asks_for_utc(r: &support::fake_graph::EventRequest) -> bool {
    r.prefer
        .as_deref()
        .is_some_and(|p| p.contains("outlook.timezone=\"UTC\""))
}

#[tokio::test]
async fn madrid_events_are_stored_and_shown_at_the_right_time() {
    let graph = FakeGraph::start("User.Read Mail.Read Calendars.ReadWrite offline_access").await;
    let dir = tempfile::tempdir().unwrap();
    let (engine, account) = synced(&graph, dir.path()).await;
    let cal_id = format!("{}|cal1", account.id);
    take_requests(&graph);

    // Create 10:00–11:00 Madrid in winter (UTC+1): sent with the Windows zone name, answered in UTC.
    let draft = madrid_draft(
        &cal_id,
        "2026-12-01T10:00",
        "2026-12-01T11:00",
        "2026-12-01T09:00:00.000Z",
        "2026-12-01T10:00:00.000Z",
    );
    let created = engine.calendar_create(&cal_id, &draft).await.unwrap();
    let requests = take_requests(&graph);
    let post = requests.iter().find(|r| r.method == "POST").unwrap();
    assert!(asks_for_utc(post), "create asks for UTC times");
    let body = post.body.as_ref().unwrap();
    assert_eq!(
        body["start"],
        serde_json::json!({ "dateTime": "2026-12-01T10:00:00", "timeZone": "Romance Standard Time" })
    );
    assert_eq!(body["attendees"][1]["type"], "resource");
    assert_eq!(
        (created["start"].as_str(), created["tzid"].as_str()),
        (Some("2026-12-01T09:00"), Some("UTC"))
    );
    assert_eq!(created["originalTimeZone"], "Romance Standard Time");
    assert_eq!(created["calendarId"], cal_id);
    let uid = created["uid"].as_str().unwrap().to_string();

    // The organizer adds a Teams link in Outlook (HTML body); a time-only edit keeps it.
    {
        let mut s = graph.state.lock().unwrap();
        s.events[0]["body"] =
            serde_json::json!({ "contentType": "html", "content": "<p>Agenda</p>" });
    }
    let mut later = madrid_draft(
        &cal_id,
        "2026-12-01T12:00",
        "2026-12-01T13:00",
        "2026-12-01T11:00:00.000Z",
        "2026-12-01T12:00:00.000Z",
    );
    later.attendees[0].role = None;
    let updated = engine.calendar_update(&uid, &later).await.unwrap();
    let requests = take_requests(&graph);
    assert!(
        requests.iter().all(asks_for_utc),
        "every event request asks for UTC: {requests:?}"
    );
    let patch = requests
        .iter()
        .find(|r| r.method == "PATCH")
        .unwrap()
        .body
        .clone()
        .unwrap();
    assert_eq!(
        patch,
        serde_json::json!({
            "isAllDay": false,
            "start": { "dateTime": "2026-12-01T12:00:00", "timeZone": "Romance Standard Time" },
            "end": { "dateTime": "2026-12-01T13:00:00", "timeZone": "Romance Standard Time" },
        }),
        "only the times are sent: notes, attendees and location are left as they are"
    );
    assert_eq!(updated["start"], "2026-12-01T11:00");
    assert_eq!(updated["notes"], "Agenda");
    {
        let s = graph.state.lock().unwrap();
        assert_eq!(
            s.events[0]["body"]["content"], "<p>Agenda</p>",
            "HTML body untouched"
        );
        assert_eq!(s.events[0]["attendees"][1]["type"], "resource");
    }

    // Move across the DST change (2026-03-29, UTC+2): no calendar id given, the event keeps its own.
    let moved = engine
        .calendar_move(
            &uid,
            &EventMoveInput {
                start: "2026-03-29T09:00".into(),
                end: "2026-03-29T10:00".into(),
                tzid: Some("Europe/Madrid".into()),
                start_utc: Some("2026-03-29T07:00:00.000Z".into()),
                end_utc: Some("2026-03-29T08:00:00.000Z".into()),
                calendar_id: String::new(),
            },
        )
        .await
        .unwrap();
    let requests = take_requests(&graph);
    assert!(requests.iter().all(asks_for_utc));
    let patch = requests
        .iter()
        .find(|r| r.method == "PATCH")
        .unwrap()
        .body
        .clone()
        .unwrap();
    assert_eq!(
        patch["start"],
        serde_json::json!({ "dateTime": "2026-03-29T09:00:00", "timeZone": "Romance Standard Time" })
    );
    assert!(patch.get("body").is_none() && patch.get("attendees").is_none());
    assert_eq!(moved["start"], "2026-03-29T07:00");
    assert_eq!(moved["calendarId"], cal_id, "never an empty calendar id");

    // All-day 24–25 December in Madrid: midnights in the zone, dates exact when read back in UTC.
    let all_day: EventDraftInput = serde_json::from_value(serde_json::json!({
        "calendarId": cal_id, "title": "Holiday", "allDay": true, "start": "2026-12-24T00:00",
        "end": "2026-12-26T00:00", "tzid": "Europe/Madrid", "attendees": [], "reminders": [], "notes": ""
    }))
    .unwrap();
    let holiday = engine.calendar_create(&cal_id, &all_day).await.unwrap();
    assert_eq!(
        (holiday["start"].as_str(), holiday["end"].as_str()),
        (Some("2026-12-24T00:00"), Some("2026-12-26T00:00"))
    );
    let data = engine
        .calendar_load("2026-11-01T00:00:00Z", "2027-01-01T00:00:00Z")
        .await
        .unwrap();
    let listed = data
        .events
        .iter()
        .find(|e| e["title"] == "Holiday")
        .unwrap();
    assert_eq!(
        (listed["start"].as_str(), listed["end"].as_str()),
        (Some("2026-12-24T00:00"), Some("2026-12-26T00:00"))
    );
    assert_eq!(listed["allDay"], true);

    // Invitees cannot change or move an event: refused before anything is sent.
    {
        let mut s = graph.state.lock().unwrap();
        s.events[0]["isOrganizer"] = serde_json::json!(false);
    }
    take_requests(&graph);
    let refused = engine.calendar_update(&uid, &later).await.unwrap_err();
    assert_eq!(refused.code, codes::READ_ONLY);
    let refused = engine
        .calendar_move(
            &uid,
            &EventMoveInput {
                start: "2026-12-02T10:00".into(),
                end: "2026-12-02T11:00".into(),
                tzid: Some("Europe/Madrid".into()),
                calendar_id: cal_id.clone(),
                ..EventMoveInput::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, codes::READ_ONLY);
    assert!(take_requests(&graph).iter().all(|r| r.method == "GET"));
}

#[tokio::test]
async fn an_event_changed_elsewhere_is_never_overwritten() {
    let graph = FakeGraph::start("User.Read Mail.Read Calendars.ReadWrite offline_access").await;
    let dir = tempfile::tempdir().unwrap();
    let (engine, account) = synced(&graph, dir.path()).await;
    let cal_id = format!("{}|cal1", account.id);
    let draft = madrid_draft(
        &cal_id,
        "2026-12-01T10:00",
        "2026-12-01T11:00",
        "2026-12-01T09:00:00.000Z",
        "2026-12-01T10:00:00.000Z",
    );
    let uid = engine.calendar_create(&cal_id, &draft).await.unwrap()["uid"]
        .as_str()
        .unwrap()
        .to_string();
    let later = madrid_draft(
        &cal_id,
        "2026-12-01T12:00",
        "2026-12-01T13:00",
        "2026-12-01T11:00:00.000Z",
        "2026-12-01T12:00:00.000Z",
    );

    // Someone edits the event in Outlook between our read and our write: 412, nothing written.
    graph.state.lock().unwrap().edit_after_get = true;
    take_requests(&graph);
    let err = engine.calendar_update(&uid, &later).await.unwrap_err();
    assert_eq!(err.code, codes::CONFLICT);
    let patch = take_requests(&graph)
        .into_iter()
        .find(|r| r.method == "PATCH")
        .unwrap();
    assert!(patch.body.is_some());
    {
        let s = graph.state.lock().unwrap();
        assert_eq!(s.events[0]["subject"], "Changed in Outlook");
        assert_eq!(
            s.events[0]["start"]["dateTime"], "2026-12-01T09:00:00.0000000",
            "times untouched"
        );
    }
    let err = engine
        .calendar_move(
            &uid,
            &EventMoveInput {
                start: "2026-12-02T10:00".into(),
                end: "2026-12-02T11:00".into(),
                tzid: Some("Europe/Madrid".into()),
                calendar_id: cal_id.clone(),
                ..EventMoveInput::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::CONFLICT);

    // A failed read writes nothing.
    {
        let mut s = graph.state.lock().unwrap();
        s.edit_after_get = false;
        s.fail_get_event = Some(403);
    }
    take_requests(&graph);
    assert!(engine.calendar_update(&uid, &later).await.is_err());
    assert!(
        engine
            .calendar_move(
                &uid,
                &EventMoveInput {
                    start: "2026-12-02T10:00".into(),
                    end: "2026-12-02T11:00".into(),
                    tzid: Some("Europe/Madrid".into()),
                    calendar_id: cal_id.clone(),
                    ..EventMoveInput::default()
                }
            )
            .await
            .is_err()
    );
    assert!(
        take_requests(&graph).iter().all(|r| r.method == "GET"),
        "no write after a failed read"
    );

    // Unchanged, the update goes through with the ETag read.
    graph.state.lock().unwrap().fail_get_event = None;
    take_requests(&graph);
    let updated = engine.calendar_update(&uid, &later).await.unwrap();
    assert_eq!(updated["start"], "2026-12-01T11:00");
}
