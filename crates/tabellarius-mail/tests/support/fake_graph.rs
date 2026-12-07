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
    /// Calendar events as Graph keeps them (start/end in UTC, `originalStartTimeZone`); the
    /// calendar id under `_calendar` (default `cal1`).
    pub events: Vec<Value>,
    /// Every calendar request: method, path, `Prefer` header and JSON body.
    pub event_requests: Vec<EventRequest>,
    /// Status `GET /me/events/{id}` answers instead of the event.
    pub fail_get_event: Option<u16>,
    /// Someone else changes the event right after each single-event read (new ETag).
    pub edit_after_get: bool,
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

// ---- calendar: events are kept the way Graph keeps them (instants in UTC plus the zone they
// were written in) and answered in UTC only when asked to (`Prefer: outlook.timezone="UTC"`),
// else in the event's own zone, like Graph. Supported zones: UTC and "Romance Standard Time"
// (Madrid/Paris, EU daylight saving rule).

const MADRID: &str = "Romance Standard Time";

fn last_sunday(year: i32, month: u32) -> chrono::NaiveDateTime {
    use chrono::Datelike;
    let mut day = chrono::NaiveDate::from_ymd_opt(year, month, 31).unwrap();
    while day.weekday() != chrono::Weekday::Sun {
        day = day.pred_opt().unwrap();
    }
    day.and_hms_opt(1, 0, 0).unwrap()
}

/// Offset east of UTC (hours) of a zone at a UTC instant.
fn offset_at(utc: chrono::NaiveDateTime, zone: &str) -> i64 {
    use chrono::Datelike;
    match zone {
        "UTC" => 0,
        MADRID => {
            if utc >= last_sunday(utc.year(), 3) && utc < last_sunday(utc.year(), 10) {
                2
            } else {
                1
            }
        }
        other => panic!("the fake Graph does not know the zone {other:?}"),
    }
}

fn parse_wall(value: &str) -> chrono::NaiveDateTime {
    chrono::NaiveDateTime::parse_from_str(&value[..19], "%Y-%m-%dT%H:%M:%S").unwrap()
}

fn format_wall(value: chrono::NaiveDateTime) -> String {
    format!("{}.0000000", value.format("%Y-%m-%dT%H:%M:%S"))
}

fn wall_to_utc(wall: &str, zone: &str) -> String {
    let naive = parse_wall(wall);
    let utc = [2, 1, 0]
        .into_iter()
        .map(|h| naive - chrono::Duration::hours(h))
        .find(|u| *u + chrono::Duration::hours(offset_at(*u, zone)) == naive)
        .unwrap_or(naive);
    format_wall(utc)
}

fn utc_to_wall(utc: &str, zone: &str) -> String {
    let utc = parse_wall(utc);
    format_wall(utc + chrono::Duration::hours(offset_at(utc, zone)))
}

/// Stores a start/end written by a client: in UTC, remembering the zone it was written in.
fn store_times(event: &mut Value, body: &Value) {
    for key in ["start", "end"] {
        if let Some(at) = body.get(key) {
            let zone = at["timeZone"].as_str().unwrap().to_string();
            let utc = wall_to_utc(at["dateTime"].as_str().unwrap(), &zone);
            event[key] = json!({ "dateTime": utc, "timeZone": "UTC" });
            if key == "start" {
                event["originalStartTimeZone"] = json!(zone);
            }
        }
    }
}

/// The event as Graph answers it for a request's `Prefer` header.
fn render(event: &Value, headers: &HeaderMap, expand_calendar: bool) -> Value {
    let prefer = headers
        .get("prefer")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut out = event.clone();
    let calendar = out
        .as_object_mut()
        .unwrap()
        .remove("_calendar")
        .unwrap_or(json!("cal1"));
    if expand_calendar {
        out["calendar"] = json!({ "id": calendar });
    }
    if !prefer.contains("outlook.timezone=\"UTC\"") {
        let zone = out["originalStartTimeZone"]
            .as_str()
            .unwrap_or("UTC")
            .to_string();
        for key in ["start", "end"] {
            let wall = utc_to_wall(out[key]["dateTime"].as_str().unwrap(), &zone);
            out[key] = json!({ "dateTime": wall, "timeZone": zone });
        }
    }
    let html = out
        .pointer("/body/contentType")
        .and_then(Value::as_str)
        .is_some_and(|t| t == "html");
    if html && prefer.contains("outlook.body-content-type=\"text\"") {
        let mut text = String::new();
        let mut in_tag = false;
        for c in out["body"]["content"].as_str().unwrap().chars() {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                c if !in_tag => text.push(c),
                _ => {}
            }
        }
        out["body"] = json!({ "contentType": "text", "content": text });
    }
    out
}

fn record(state: &Shared, method: &str, path: String, headers: &HeaderMap, body: Option<&Value>) {
    let prefer = headers
        .get("prefer")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    state.lock().unwrap().event_requests.push(EventRequest {
        method: method.into(),
        path,
        prefer,
        body: body.cloned(),
    });
}

async fn calendar_view(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(cal): Path<String>,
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
    record(&state, "GET", format!("calendarView/{cal}"), &headers, None);
    let s = state.lock().unwrap();
    let events: Vec<Value> = s
        .events
        .iter()
        .filter(|e| e.get("_calendar").and_then(Value::as_str).unwrap_or("cal1") == cal)
        .map(|e| render(e, &headers, false))
        .collect();
    axum::Json(json!({ "value": events })).into_response()
}

async fn create_event(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(cal): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    record(
        &state,
        "POST",
        format!("calendars/{cal}/events"),
        &headers,
        Some(&body),
    );
    let mut s = state.lock().unwrap();
    let id = format!("ev{}", s.events.len() + 1);
    let mut event = body.clone();
    event["id"] = json!(id);
    event["_calendar"] = json!(cal);
    event["type"] = json!(if body.get("recurrence").is_some() {
        "seriesMaster"
    } else {
        "singleInstance"
    });
    store_times(&mut event, &body);
    event["isOrganizer"] = json!(true);
    event["@odata.etag"] = json!(format!("W/\"{id}-1\""));
    s.events.push(event.clone());
    drop(s);
    (
        StatusCode::CREATED,
        axum::Json(render(&event, &headers, false)),
    )
        .into_response()
}

async fn get_event(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    record(&state, "GET", format!("events/{id}"), &headers, None);
    let mut s = state.lock().unwrap();
    if let Some(status) = s.fail_get_event {
        return StatusCode::from_u16(status).unwrap().into_response();
    }
    let edit_after_get = s.edit_after_get;
    let Some(event) = s.events.iter_mut().find(|e| e["id"] == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let expand = q.get("$expand").is_some_and(|x| x.starts_with("calendar"));
    let answer = render(event, &headers, expand);
    if edit_after_get {
        event["subject"] = json!("Changed in Outlook");
        let previous = event["@odata.etag"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        event["@odata.etag"] = json!(format!("{previous}+outlook"));
    }
    axum::Json(answer).into_response()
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
    record(
        &state,
        "PATCH",
        format!("events/{id}"),
        &headers,
        Some(&patch),
    );
    let mut s = state.lock().unwrap();
    let Some(event) = s.events.iter_mut().find(|e| e["id"] == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if event["isOrganizer"] == json!(false) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(wanted) = headers.get("if-match").and_then(|v| v.to_str().ok())
        && event.get("@odata.etag").and_then(Value::as_str) != Some(wanted)
    {
        return StatusCode::PRECONDITION_FAILED.into_response();
    }
    let Some(event) = s.events.iter_mut().find(|e| e["id"] == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let previous = event["@odata.etag"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    event["@odata.etag"] = json!(format!("{previous}+patch"));
    for (k, v) in patch.as_object().unwrap() {
        if k != "start" && k != "end" {
            event[k] = v.clone();
        }
    }
    store_times(event, &patch);
    let event = event.clone();
    drop(s);
    axum::Json(render(&event, &headers, false)).into_response()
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
    if let (Some(draft), Some(axum::Json(body))) = (s.drafts.iter_mut().find(|d| d.id == id), body)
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
                get(get_event).patch(update_event).delete(delete_event),
            )
            .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
            .with_state(state.clone());
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        FakeGraph { origin, state }
    }
}

#[derive(Clone, Debug)]
pub struct EventRequest {
    pub method: String,
    pub path: String,
    pub prefer: Option<String>,
    pub body: Option<Value>,
}
