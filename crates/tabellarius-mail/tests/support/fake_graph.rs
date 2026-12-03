//! A mocked Microsoft identity platform + Graph (axum on loopback) for tests.

#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::Digest;

#[derive(Default)]
pub struct GraphState {
    pub base: String,
    /// PKCE challenge the "browser" saw; the token endpoint checks the verifier against it.
    pub challenge: Option<String>,
    pub access_token: String,
    pub refresh_count: usize,
    pub scope: String,
    pub delta_round: usize,
    pub events: Vec<Value>,
    pub requests: Vec<String>,
    /// Top-level folders of `/me/mailFolders`, and child folders by parent id.
    pub folders: Vec<Value>,
    pub children: HashMap<String, Vec<Value>>,
    /// Messages of other folders than the inbox (first delta round; later rounds are empty).
    pub folder_messages: HashMap<String, Vec<Value>>,
    /// `sendMail` request bodies.
    pub sent_mail: Vec<Value>,
    /// Drafts created with `POST /me/messages` (id, body, attachments added, sent).
    pub drafts: Vec<FakeDraft>,
    /// Upload-session chunks: (draft id, Content-Range, bytes, bearer header present).
    pub uploads: Vec<(String, String, usize, bool)>,
    /// Status `sendMail` answers instead of 202 (and how many times it was called).
    pub fail_send_mail: Option<u16>,
    pub send_mail_calls: usize,
    /// Status `POST …/send` answers instead of 202.
    pub fail_send_draft: Option<u16>,
}

#[derive(Default, Clone, Debug)]
pub struct FakeDraft {
    pub id: String,
    /// `createReply`/`createReplyAll`/`createForward` and the original's id, when made so.
    pub created_from: Option<(String, String)>,
    /// PATCH bodies applied to the draft.
    pub patches: Vec<Value>,
    pub message: Value,
    pub attachments: Vec<Value>,
    pub sessions: Vec<Value>,
    pub sent: bool,
    pub deleted: bool,
}

fn mail_folder(id: &str, name: &str, parent: &str, children: u32, unread: u32) -> Value {
    json!({
        "id": id, "displayName": name, "parentFolderId": parent, "childFolderCount": children,
        "unreadItemCount": unread, "totalItemCount": unread + 3
    })
}

/// The mailbox: the well-known folders plus Inbox/Receipts and Projects/Alpha.
fn default_folders() -> (Vec<Value>, HashMap<String, Vec<Value>>) {
    let top = vec![
        mail_folder("f-inbox", "Inbox", "root", 1, 1),
        mail_folder("f-sentitems", "Sent Items", "root", 0, 0),
        mail_folder("f-drafts", "Drafts", "root", 0, 0),
        mail_folder("f-deleteditems", "Deleted Items", "root", 0, 0),
        mail_folder("f-archive", "Archive", "root", 0, 0),
        mail_folder("c-projects", "Projects", "root", 1, 0),
    ];
    let children = HashMap::from([
        (
            "f-inbox".to_string(),
            vec![mail_folder("c-receipts", "Receipts", "f-inbox", 0, 0)],
        ),
        (
            "c-projects".to_string(),
            vec![mail_folder("c-alpha", "Alpha", "c-projects", 0, 2)],
        ),
    ]);
    (top, children)
}

async fn list_folders(State(state): State<Shared>, headers: HeaderMap) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    s.requests.push("folders".into());
    axum::Json(json!({ "value": s.folders })).into_response()
}

async fn child_folders(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    s.requests.push(format!("children {id}"));
    let value = s.children.get(&id).cloned().unwrap_or_default();
    axum::Json(json!({ "value": value })).into_response()
}

pub type Shared = Arc<Mutex<GraphState>>;

pub const RAW_INBOX_1: &str = "From: Ana <ana@example.org>\r\nTo: you@example.com\r\nSubject: Graph hello\r\nMessage-ID: <g1@example.org>\r\nContent-Type: text/plain\r\n\r\nHello from Graph.\r\n";

fn authorized(state: &Shared, headers: &HeaderMap) -> bool {
    let expected = format!("Bearer {}", state.lock().unwrap().access_token);
    headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(expected.as_str())
}

async fn token(State(state): State<Shared>, body: String) -> Response {
    let form: HashMap<String, String> = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    let mut s = state.lock().unwrap();
    assert!(
        !form.contains_key("client_secret"),
        "public client: no secret"
    );
    match form.get("grant_type").map(String::as_str) {
        Some("authorization_code") => {
            let verifier = form.get("code_verifier").cloned().unwrap_or_default();
            let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(sha2::Sha256::digest(verifier.as_bytes()));
            if form.get("code").map(String::as_str) != Some("test-code")
                || s.challenge.as_deref() != Some(challenge.as_str())
            {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({ "error": "invalid_grant" })),
                )
                    .into_response();
            }
            s.access_token = "at-1".into();
            axum::Json(json!({ "access_token": "at-1", "refresh_token": "rt-1", "expires_in": 3600, "scope": s.scope })).into_response()
        }
        Some("refresh_token") => {
            s.refresh_count += 1;
            s.access_token = format!("at-r{}", s.refresh_count);
            axum::Json(json!({ "access_token": s.access_token, "refresh_token": format!("rt-r{}", s.refresh_count), "expires_in": 3600, "scope": s.scope })).into_response()
        }
        _ => (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({ "error": "unsupported_grant_type" })),
        )
            .into_response(),
    }
}

async fn me(State(state): State<Shared>, headers: HeaderMap) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(json!({ "displayName": "You", "mail": "you@example.com", "userPrincipalName": "you@example.com" })).into_response()
}

async fn folder(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match name.as_str() {
        "inbox" | "sentitems" | "deleteditems" | "archive" | "drafts" => {
            axum::Json(json!({ "id": format!("f-{name}") })).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

pub fn message(id: &str, subject: &str, read: bool) -> Value {
    json!({
        "id": id, "subject": subject,
        "from": { "emailAddress": { "name": "Ana", "address": "ana@example.org" } },
        "toRecipients": [{ "emailAddress": { "address": "you@example.com" } }],
        "ccRecipients": [], "receivedDateTime": "2026-12-01T09:00:00Z", "isRead": read,
        "flag": { "flagStatus": "notFlagged" }, "internetMessageId": format!("<{id}@example.org>"), "bodyPreview": "Hello from Graph."
    })
}

async fn delta(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(folder): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    let base = s.base.clone();
    s.requests.push(format!("delta {folder} {q:?}"));
    if let Some(messages) = s.folder_messages.get(&folder).cloned() {
        let link = format!("{base}/me/mailFolders/{folder}/messages/delta?$deltatoken=c");
        let value = if q.contains_key("$deltatoken") {
            json!([])
        } else {
            json!(messages)
        };
        return axum::Json(json!({ "value": value, "@odata.deltaLink": link })).into_response();
    }
    if folder != "f-inbox" {
        return axum::Json(json!({ "value": [], "@odata.deltaLink": format!("{base}/me/mailFolders/{folder}/messages/delta?$deltatoken=0") })).into_response();
    }
    if q.contains_key("$skiptoken") {
        return axum::Json(json!({ "value": [message("m2", "Second", true)], "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?$deltatoken=1") })).into_response();
    }
    if q.contains_key("$deltatoken") {
        s.delta_round += 1;
        let value = if s.delta_round == 1 {
            json!([message("m3", "Third", false), { "id": "m2", "@removed": { "reason": "deleted" } }])
        } else {
            json!([])
        };
        return axum::Json(json!({ "value": value, "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?$deltatoken=2") })).into_response();
    }
    assert!(
        q.get("$filter")
            .is_some_and(|f| f.starts_with("receivedDateTime ge ")),
        "first round is time-bounded: {q:?}"
    );
    axum::Json(json!({ "value": [message("m1", "Graph hello", false)], "@odata.nextLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?$skiptoken=1") })).into_response()
}

async fn mime(State(state): State<Shared>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let id = id.trim_end_matches("/$value").to_string();
    let _ = id;
    RAW_INBOX_1.into_response()
}

async fn calendars(State(state): State<Shared>, headers: HeaderMap) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(json!({ "value": [{ "id": "cal1", "name": "Calendar", "hexColor": "#7aa2ff", "isDefaultCalendar": true, "canEdit": true }] })).into_response()
}

async fn calendar_view(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(_cal): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    assert!(q.contains_key("startDateTime") && q.contains_key("endDateTime"));
    assert!(
        headers
            .get("prefer")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|p| p.contains("outlook.timezone=\"UTC\""))
    );
    let s = state.lock().unwrap();
    axum::Json(json!({ "value": s.events })).into_response()
}

async fn create_event(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(_cal): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    let id = format!("ev{}", s.events.len() + 1);
    let mut event = body.clone();
    event["id"] = json!(id);
    event["start"] = json!({ "dateTime": format!("{}.0000000", body["start"]["dateTime"].as_str().unwrap()), "timeZone": "UTC" });
    event["end"] = json!({ "dateTime": format!("{}.0000000", body["end"]["dateTime"].as_str().unwrap()), "timeZone": "UTC" });
    event["isOrganizer"] = json!(true);
    s.events.push(event.clone());
    (StatusCode::CREATED, axum::Json(event)).into_response()
}

async fn update_event(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    axum::Json(patch): axum::Json<Value>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    let Some(event) = s.events.iter_mut().find(|e| e["id"] == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    for (k, v) in patch.as_object().unwrap() {
        event[k] = v.clone();
    }
    axum::Json(event.clone()).into_response()
}

async fn delete_event(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    state.lock().unwrap().events.retain(|e| e["id"] != id);
    StatusCode::NO_CONTENT.into_response()
}

async fn patch_message(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Option<axum::Json<Value>>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    if let (Some(draft), Some(axum::Json(body))) =
        (s.drafts.iter_mut().find(|d| d.id == id), body)
    {
        draft.message = body.clone();
        draft.patches.push(body);
        return axum::Json(json!({ "id": id })).into_response();
    }
    // Messages other than our drafts: the registration has Mail.Read only.
    StatusCode::FORBIDDEN.into_response()
}

async fn create_reply(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path((id, action)): Path<(String, String)>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !["createReply", "createReplyAll", "createForward"].contains(&action.as_str()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut s = state.lock().unwrap();
    let draft_id = format!("draft{}", s.drafts.len() + 1);
    // Graph prefills a quote of the original; a forward also copies its files.
    let attachments = if action == "createForward" {
        vec![json!({ "id": "copied-1", "name": "original.pdf" })]
    } else {
        Vec::new()
    };
    s.drafts.push(FakeDraft {
        id: draft_id.clone(),
        created_from: Some((action, id)),
        message: json!({ "body": { "contentType": "HTML", "content": "<div>graph quote</div>" } }),
        attachments,
        ..FakeDraft::default()
    });
    (StatusCode::CREATED, axum::Json(json!({ "id": draft_id }))).into_response()
}

async fn list_attachments(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let s = state.lock().unwrap();
    let Some(draft) = s.drafts.iter().find(|d| d.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let value: Vec<Value> = draft
        .attachments
        .iter()
        .filter_map(|a| a.get("id").map(|id| json!({ "id": id })))
        .collect();
    axum::Json(json!({ "value": value })).into_response()
}

async fn delete_attachment(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path((id, attachment)): Path<(String, String)>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    let Some(draft) = s.drafts.iter_mut().find(|d| d.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    draft
        .attachments
        .retain(|a| a.get("id").and_then(Value::as_str) != Some(attachment.as_str()));
    StatusCode::NO_CONTENT.into_response()
}

async fn send_mail(
    State(state): State<Shared>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    s.send_mail_calls += 1;
    if let Some(status) = s.fail_send_mail {
        return StatusCode::from_u16(status).unwrap().into_response();
    }
    s.sent_mail.push(body);
    StatusCode::ACCEPTED.into_response()
}

async fn create_message(
    State(state): State<Shared>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    let id = format!("draft{}", s.drafts.len() + 1);
    s.drafts.push(FakeDraft {
        id: id.clone(),
        message: body,
        ..FakeDraft::default()
    });
    (StatusCode::CREATED, axum::Json(json!({ "id": id }))).into_response()
}

async fn add_attachment(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    let Some(draft) = s.drafts.iter_mut().find(|d| d.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    draft.attachments.push(body);
    StatusCode::CREATED.into_response()
}

async fn upload_session(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    let origin = s.base.trim_end_matches("/v1.0").to_string();
    let Some(draft) = s.drafts.iter_mut().find(|d| d.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    draft.sessions.push(body);
    axum::Json(json!({ "uploadUrl": format!("{origin}/upload/{id}?authtoken=opaque") }))
        .into_response()
}

async fn upload_chunk(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    let range = headers
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bearer = headers.contains_key("authorization");
    state
        .lock()
        .unwrap()
        .uploads
        .push((id, range, body.len(), bearer));
    StatusCode::OK.into_response()
}

async fn send_draft(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    if let Some(status) = s.fail_send_draft {
        return StatusCode::from_u16(status).unwrap().into_response();
    }
    let Some(draft) = s.drafts.iter_mut().find(|d| d.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    draft.sent = true;
    StatusCode::ACCEPTED.into_response()
}

async fn delete_message(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = state.lock().unwrap();
    if let Some(draft) = s.drafts.iter_mut().find(|d| d.id == id) {
        draft.deleted = true;
    }
    StatusCode::NO_CONTENT.into_response()
}

pub struct FakeGraph {
    pub origin: String,
    pub state: Shared,
}

impl FakeGraph {
    pub async fn start(scope: &str) -> FakeGraph {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let state: Shared = Arc::new(Mutex::new(GraphState {
            base: format!("{origin}/v1.0"),
            scope: scope.into(),
            folders: default_folders().0,
            children: default_folders().1,
            ..GraphState::default()
        }));
        let app = Router::new()
            .route("/oauth2/v2.0/token", post(token))
            .route("/v1.0/me", get(me))
            .route("/v1.0/me/mailFolders", get(list_folders))
            .route("/v1.0/me/mailFolders/{name}", get(folder))
            .route(
                "/v1.0/me/mailFolders/{name}/childFolders",
                get(child_folders),
            )
            .route("/v1.0/me/mailFolders/{folder}/messages/delta", get(delta))
            .route("/v1.0/me/messages/{id}/$value", get(mime))
            .route(
                "/v1.0/me/messages/{id}",
                patch(patch_message).delete(delete_message),
            )
            .route("/v1.0/me/sendMail", post(send_mail))
            .route("/v1.0/me/messages", post(create_message))
            .route(
                "/v1.0/me/messages/{id}/attachments",
                post(add_attachment).get(list_attachments),
            )
            .route(
                "/v1.0/me/messages/{id}/attachments/{attachment}",
                axum::routing::delete(delete_attachment),
            )
            .route("/v1.0/me/messages/{id}/{action}", post(create_reply))
            .route(
                "/v1.0/me/messages/{id}/attachments/createUploadSession",
                post(upload_session),
            )
            .route("/v1.0/me/messages/{id}/send", post(send_draft))
            .route("/upload/{id}", put(upload_chunk))
            .route("/v1.0/me/calendars", get(calendars))
            .route("/v1.0/me/calendars/{cal}/calendarView", get(calendar_view))
            .route("/v1.0/me/calendars/{cal}/events", post(create_event))
            .route(
                "/v1.0/me/events/{id}",
                patch(update_event).delete(delete_event),
            )
            .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
            .with_state(state.clone());
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        FakeGraph { origin, state }
    }
}
