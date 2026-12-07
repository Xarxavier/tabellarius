//! Microsoft Graph adapter: well-known mail folders, per-folder delta sync, MIME bodies
//! (`$value`, fed to the same detector as IMAP), user actions, sendMail and calendars.

use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use std::collections::{HashMap, HashSet};

use crate::error::{MailError, MailResult, codes};
use crate::model::{DiscoveredFolder, FolderListing, FolderRole, ReplyKind};
use crate::outgoing::{
    GRAPH_REQUEST_BUDGET_BYTES, OutgoingBody, OutgoingPart, base64_len, fits_graph_request,
};

pub const GRAPH_BASE: &str = "https://graph.microsoft.com/v1.0";
/// First sync window for mail (delta only returns messages received since).
pub const FIRST_SYNC_DAYS: i64 = 180;
const PAGE_SIZE: &str = "odata.maxpagesize=100";
/// Folder tree limits: nesting levels followed and folders kept per account.
pub const MAX_FOLDER_DEPTH: usize = 10;
pub const MAX_FOLDERS: usize = 2000;
const FOLDER_SELECT: &str = "$select=id,displayName,parentFolderId,childFolderCount,unreadItemCount,totalItemCount&$top=100";

pub fn well_known_name(role: FolderRole) -> &'static str {
    match role {
        FolderRole::Inbox => "inbox",
        FolderRole::Sent => "sentitems",
        FolderRole::Drafts => "drafts",
        FolderRole::Archive => "archive",
        FolderRole::Spam => "junkemail",
        FolderRole::Trash => "deleteditems",
    }
}

/// Upload-session chunk: a multiple of 320 KiB, under Graph's 4 MB per request.
const UPLOAD_CHUNK_BYTES: usize = 10 * 320 * 1024;
/// Hosts Graph's attachment upload sessions point at.
const UPLOAD_HOSTS: [&str; 3] = [
    "outlook.office.com",
    "outlook.office365.com",
    "graph.microsoft.com",
];

/// An outgoing message as Graph takes it: plain addresses and the body.
pub struct OutgoingGraphMessage<'a> {
    pub to: &'a [String],
    pub cc: &'a [String],
    pub bcc: &'a [String],
    pub subject: &'a str,
    pub body: &'a OutgoingBody,
    /// A reply or forward: the kind and the original's Graph id (same mailbox). Sent through
    /// `createReply`/`createReplyAll`/`createForward` so the thread stays together.
    pub reply: Option<(ReplyKind, &'a str)>,
}

/// JSON bytes of a request body.
fn json_bytes(value: &Value) -> MailResult<Vec<u8>> {
    serde_json::to_vec(value).map_err(MailError::protocol)
}

/// Room for the JSON around a file's base64 (name, type, content id).
fn file_json_overhead(part: &OutgoingPart) -> usize {
    512 + 6 * (part.name.len() + part.content_type.len())
        + part.content_id.as_ref().map_or(0, |c| 6 * c.len())
}

impl OutgoingGraphMessage<'_> {
    fn json(&self, with_files: bool) -> Value {
        let recipients = |list: &[String]| -> Vec<Value> {
            list.iter()
                .map(|a| json!({ "emailAddress": { "address": a } }))
                .collect()
        };
        let body = match &self.body.html {
            Some(html) => json!({ "contentType": "HTML", "content": html }),
            None => json!({ "contentType": "Text", "content": self.body.text }),
        };
        let mut message = json!({
            "subject": self.subject,
            "body": body,
            "toRecipients": recipients(self.to),
            "ccRecipients": recipients(self.cc),
            "bccRecipients": recipients(self.bcc),
        });
        if with_files {
            let files: Vec<Value> = self
                .body
                .inline
                .iter()
                .chain(&self.body.attachments)
                .map(file_attachment)
                .collect();
            if !files.is_empty() {
                message["attachments"] = json!(files);
            }
        }
        message
    }
}

fn file_attachment(part: &OutgoingPart) -> Value {
    use base64::Engine as _;
    let mut value = json!({
        "@odata.type": "#microsoft.graph.fileAttachment",
        "name": part.name,
        "contentType": part.content_type,
        "contentBytes": base64::engine::general_purpose::STANDARD.encode(&part.data),
    });
    if let Some(cid) = &part.content_id {
        value["isInline"] = json!(true);
        value["contentId"] = json!(cid);
    }
    value
}

#[derive(Clone)]
pub struct GraphClient {
    http: reqwest::Client,
    base: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub mail: Option<String>,
    #[serde(default)]
    pub user_principal_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EmailAddress {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Recipient {
    #[serde(rename = "emailAddress")]
    pub email_address: EmailAddress,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flag {
    #[serde(default)]
    pub flag_status: Option<String>,
}

/// A message in a delta page (removed ones carry `@removed`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphMessage {
    pub id: String,
    #[serde(rename = "@removed", default)]
    pub removed: Option<Value>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub from: Option<Recipient>,
    #[serde(default)]
    pub to_recipients: Vec<Recipient>,
    #[serde(default)]
    pub cc_recipients: Vec<Recipient>,
    #[serde(default)]
    pub received_date_time: Option<String>,
    #[serde(default)]
    pub is_read: Option<bool>,
    #[serde(default)]
    pub flag: Option<Flag>,
    #[serde(default)]
    pub internet_message_id: Option<String>,
    #[serde(default)]
    pub body_preview: Option<String>,
}

/// A mail folder as `/me/mailFolders` lists it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphFolder {
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
    #[serde(default)]
    pub child_folder_count: Option<u32>,
    #[serde(default)]
    pub unread_item_count: Option<u32>,
    #[serde(default)]
    pub total_item_count: Option<u32>,
}

/// Every mail folder as `GraphClient::mail_folders` read it.
#[derive(Debug, Clone, Default)]
pub struct GraphFolderTree {
    pub folders: Vec<GraphFolder>,
    /// The tree was cut at `MAX_FOLDERS` or `MAX_FOLDER_DEPTH`: folders may be missing from it.
    pub truncated: bool,
}

/// The folders of a Graph listing. `roles`: the ids of the well-known folders (inbox, …); a
/// role folder the listing left out is added. Top-level folders have no parent (their parent is
/// the hidden mailbox root). The listing is complete only when the tree was not cut and Graph
/// itself listed the inbox.
pub fn discover(tree: &GraphFolderTree, roles: &HashMap<FolderRole, String>) -> FolderListing {
    let folders = &tree.folders;
    let ids: HashSet<&str> = folders.iter().map(|f| f.id.as_str()).collect();
    let role_of = |id: &str| {
        FolderRole::ALL
            .into_iter()
            .find(|r| roles.get(r).is_some_and(|known| known == id))
    };
    let mut seen = HashSet::new();
    let mut out: Vec<DiscoveredFolder> = folders
        .iter()
        .filter(|f| !f.id.is_empty() && seen.insert(f.id.as_str()))
        .map(|f| DiscoveredFolder {
            remote_id: f.id.clone(),
            parent_remote_id: f
                .parent_folder_id
                .clone()
                .filter(|p| ids.contains(p.as_str()) && *p != f.id),
            name: crate::headers::display_name(f.display_name.as_deref().unwrap_or(""), 200),
            delimiter: None,
            role: role_of(&f.id),
            selectable: true,
            subscribed: true,
            unread: f.unread_item_count,
            total: f.total_item_count,
        })
        .collect();
    for role in FolderRole::ALL {
        if let Some(id) = roles.get(&role)
            && !ids.contains(id.as_str())
        {
            out.push(DiscoveredFolder {
                remote_id: id.clone(),
                name: role.as_str().to_string(),
                role: Some(role),
                selectable: true,
                subscribed: true,
                ..DiscoveredFolder::default()
            });
        }
    }
    let inbox_listed = roles
        .get(&FolderRole::Inbox)
        .is_some_and(|inbox| ids.contains(inbox.as_str()));
    FolderListing {
        folders: out,
        complete: inbox_listed && !tree.truncated,
        subscriptions_known: true,
    }
}

#[derive(Debug, Deserialize)]
struct Page<T> {
    #[serde(default = "Vec::new")]
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink", default)]
    next_link: Option<String>,
    #[serde(rename = "@odata.deltaLink", default)]
    delta_link: Option<String>,
}

/// One page of a delta round.
pub struct DeltaPage {
    pub messages: Vec<GraphMessage>,
    pub next_link: Option<String>,
    pub delta_link: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphCalendar {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub hex_color: Option<String>,
    #[serde(default)]
    pub is_default_calendar: Option<bool>,
    #[serde(default)]
    pub can_edit: Option<bool>,
}

fn status_error(status: reqwest::StatusCode, what: &str) -> MailError {
    match status.as_u16() {
        401 => MailError::new(
            codes::SIGN_IN_REQUIRED,
            "Sign in to this Microsoft account again.",
        ),
        403 => MailError::new(
            codes::PERMISSION_MISSING,
            format!("Microsoft did not allow {what}: the app registration lacks the permission."),
        ),
        404 => MailError::not_found("The item"),
        412 => MailError::new(
            codes::CONFLICT,
            "The item changed elsewhere in the meantime; it was reloaded, try again.",
        ),
        _ => MailError::protocol(format!("Graph {what}: HTTP {status}")),
    }
}

/// A request that failed in transport. Once a non-idempotent request may have reached the server
/// (anything but a failed connection: a timeout, a dropped answer), it may have been processed:
/// it is reported as unconfirmed, never as plainly failed, so it is not repeated blindly.
fn transport_error(error: reqwest::Error, what: &str, idempotent: bool) -> MailError {
    if idempotent || error.is_connect() {
        return MailError::http_connect(error);
    }
    tracing::warn!(
        "Graph {what} ended without an answer: {}",
        crate::error::http_detail(error)
    );
    if what == SENDING_MAIL {
        MailError::new(
            codes::SEND_FAILED,
            "The server did not confirm the message. Check Sent Items before sending it again.",
        )
    } else {
        MailError::new(
            codes::CONNECT_FAILED,
            format!(
                "Microsoft did not answer while {what}; it may have been done. Check before trying again."
            ),
        )
    }
}

/// What sending is called in requests and errors.
const SENDING_MAIL: &str = "sending mail";

impl GraphClient {
    pub fn new(http: reqwest::Client, base: impl Into<String>) -> Self {
        Self {
            http,
            base: base.into().trim_end_matches('/').to_string(),
        }
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with("https://") || path.starts_with("http://") {
            path.to_string()
        } else {
            format!("{}{path}", self.base)
        }
    }

    /// Absolute links from Graph (nextLink/deltaLink) must stay on the Graph host.
    fn checked_link(&self, link: &str) -> MailResult<String> {
        if link.starts_with(&format!("{}/", self.base)) {
            Ok(link.to_string())
        } else {
            Err(MailError::protocol("Graph returned a link to another host"))
        }
    }

    /// Sends a request. Throttled requests (429: not processed) are retried; 503 is retried only
    /// for idempotent requests, since a POST may have been processed before the server failed.
    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        what: &str,
        idempotent: bool,
    ) -> MailResult<reqwest::Response> {
        let mut attempt = 0;
        loop {
            let response = request
                .try_clone()
                .expect("cloneable request")
                .timeout(Duration::from_secs(60))
                .send()
                .await
                .map_err(|e| transport_error(e, what, idempotent))?;
            let status = response.status();
            let retry = status.as_u16() == 429 || (idempotent && status.as_u16() == 503);
            if retry && attempt < 2 {
                attempt += 1;
                let wait = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(2)
                    .min(30);
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }
            if !status.is_success() {
                return Err(status_error(status, what));
            }
            return Ok(response);
        }
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        token: &str,
        path: &str,
        what: &str,
    ) -> MailResult<T> {
        let request = self
            .http
            .get(self.url(path))
            .bearer_auth(token)
            .header("Prefer", PAGE_SIZE);
        self.send(request, what, true)
            .await?
            .json()
            .await
            .map_err(MailError::http_protocol)
    }

    pub async fn me(&self, token: &str) -> MailResult<Me> {
        self.get_json(
            token,
            "/me?$select=displayName,mail,userPrincipalName",
            "reading your profile",
        )
        .await
    }

    /// Id of a well-known folder; `None` when the mailbox has none (for example no Archive).
    pub async fn folder_id(&self, token: &str, role: FolderRole) -> MailResult<Option<String>> {
        #[derive(Deserialize)]
        struct Folder {
            id: String,
        }
        match self
            .get_json::<Folder>(
                token,
                &format!("/me/mailFolders/{}?$select=id", well_known_name(role)),
                "reading folders",
            )
            .await
        {
            Ok(f) => Ok(Some(f.id)),
            Err(e) if e.code == codes::NOT_FOUND => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Every mail folder, child folders included (breadth first, at most `MAX_FOLDER_DEPTH`
    /// levels and `MAX_FOLDERS` folders; a tree cut at either limit is marked `truncated`).
    pub async fn mail_folders(&self, token: &str) -> MailResult<GraphFolderTree> {
        let mut out: Vec<GraphFolder> = Vec::new();
        let mut truncated = false;
        let mut queue: std::collections::VecDeque<(Option<String>, usize)> =
            std::collections::VecDeque::from([(None, 0)]);
        while let Some((parent, depth)) = queue.pop_front() {
            let mut url = Some(match &parent {
                None => format!("{}/me/mailFolders?{FOLDER_SELECT}", self.base),
                Some(id) => format!(
                    "{}/me/mailFolders/{}/childFolders?{FOLDER_SELECT}",
                    self.base,
                    enc(id)
                ),
            });
            while let Some(next) = url.take() {
                let page: Page<GraphFolder> = self
                    .get_json(token, &self.checked_link(&next)?, "reading folders")
                    .await?;
                for folder in page.value {
                    if out.len() >= MAX_FOLDERS {
                        return Ok(GraphFolderTree {
                            folders: out,
                            truncated: true,
                        });
                    }
                    if folder.child_folder_count.unwrap_or(0) > 0 {
                        if depth + 1 < MAX_FOLDER_DEPTH {
                            queue.push_back((Some(folder.id.clone()), depth + 1));
                        } else {
                            truncated = true;
                        }
                    }
                    out.push(folder);
                }
                url = page.next_link;
            }
        }
        Ok(GraphFolderTree {
            folders: out,
            truncated,
        })
    }

    /// First page of a delta round: from the stored delta link, or a new round limited to
    /// messages received since `since` (RFC 3339).
    pub async fn delta(
        &self,
        token: &str,
        folder_id: &str,
        link: Option<&str>,
        since: &str,
    ) -> MailResult<DeltaPage> {
        let url = match link {
            Some(link) => self.checked_link(link)?,
            None => format!(
                "{}/me/mailFolders/{folder_id}/messages/delta?$select=subject,from,toRecipients,ccRecipients,receivedDateTime,isRead,flag,internetMessageId,bodyPreview&$filter=receivedDateTime+ge+{since}",
                self.base
            ),
        };
        let page: Page<GraphMessage> = self.get_json(token, &url, "syncing mail").await?;
        Ok(DeltaPage {
            messages: page.value,
            next_link: page.next_link.map(|l| self.checked_link(&l)).transpose()?,
            delta_link: page.delta_link.map(|l| self.checked_link(&l)).transpose()?,
        })
    }

    /// The message as MIME.
    pub async fn mime(&self, token: &str, id: &str) -> MailResult<Vec<u8>> {
        let request = self
            .http
            .get(self.url(&format!("/me/messages/{}/$value", enc(id))))
            .bearer_auth(token);
        let mut response = self.send(request, "reading the message", true).await?;
        let max = tabellarius_mail_security::MAX_MESSAGE_BYTES;
        let too_large = || {
            MailError::new(
                codes::TOO_LARGE,
                "This message is too large to download safely.",
            )
        };
        if response
            .content_length()
            .is_some_and(|len| len > max as u64)
        {
            return Err(too_large());
        }
        // Streamed with a cap: a missing or wrong Content-Length cannot make us buffer more.
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(MailError::http_connect)? {
            if bytes.len() + chunk.len() > max {
                return Err(too_large());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    async fn write(
        &self,
        method: reqwest::Method,
        token: &str,
        path: &str,
        body: Option<Value>,
        what: &str,
    ) -> MailResult<Option<Value>> {
        let body = body.as_ref().map(json_bytes).transpose()?;
        self.write_bytes(method, token, path, body, what).await
    }

    /// `write` for requests answered with an event: times in UTC, body as text (`EVENT_PREFER`);
    /// with `if_match` (the ETag read before), only while the event is unchanged (else 412).
    async fn write_event(
        &self,
        method: reqwest::Method,
        token: &str,
        path: &str,
        body: Value,
        what: &str,
        if_match: Option<&str>,
    ) -> MailResult<Option<Value>> {
        let body = json_bytes(&body)?;
        self.write_bytes_with(
            method,
            token,
            path,
            Some(body),
            what,
            WriteHeaders {
                prefer: Some(crate::calendar::EVENT_PREFER),
                if_match,
            },
        )
        .await
    }

    /// `write` with a body already serialized (measured against the request limit).
    async fn write_bytes(
        &self,
        method: reqwest::Method,
        token: &str,
        path: &str,
        body: Option<Vec<u8>>,
        what: &str,
    ) -> MailResult<Option<Value>> {
        self.write_bytes_with(method, token, path, body, what, WriteHeaders::default())
            .await
    }

    async fn write_bytes_with(
        &self,
        method: reqwest::Method,
        token: &str,
        path: &str,
        body: Option<Vec<u8>>,
        what: &str,
        headers: WriteHeaders<'_>,
    ) -> MailResult<Option<Value>> {
        let idempotent = method != reqwest::Method::POST;
        let mut request = self.http.request(method, self.url(path)).bearer_auth(token);
        if let Some(prefer) = headers.prefer {
            request = request.header("Prefer", prefer);
        }
        if let Some(etag) = headers.if_match {
            request = request.header(reqwest::header::IF_MATCH, etag);
        }
        if let Some(body) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        let response = self.send(request, what, idempotent).await?;
        if response.status().as_u16() == 204 || response.status().as_u16() == 202 {
            return Ok(None);
        }
        let text = response.text().await.map_err(MailError::http_connect)?;
        if text.trim().is_empty() {
            return Ok(None);
        }
        serde_json::from_str(&text)
            .map(Some)
            .map_err(MailError::protocol)
    }

    pub async fn set_read(&self, token: &str, id: &str, read: bool) -> MailResult<()> {
        self.write(
            reqwest::Method::PATCH,
            token,
            &format!("/me/messages/{}", enc(id)),
            Some(json!({ "isRead": read })),
            "changing the message",
        )
        .await
        .map(drop)
    }

    pub async fn set_flag(&self, token: &str, id: &str, flagged: bool) -> MailResult<()> {
        let status = if flagged { "flagged" } else { "notFlagged" };
        self.write(
            reqwest::Method::PATCH,
            token,
            &format!("/me/messages/{}", enc(id)),
            Some(json!({ "flag": { "flagStatus": status } })),
            "changing the message",
        )
        .await
        .map(drop)
    }

    /// Moves a message; returns its new id (Graph ids change on move).
    pub async fn move_message(
        &self,
        token: &str,
        id: &str,
        destination: &str,
    ) -> MailResult<String> {
        let moved = self
            .write(
                reqwest::Method::POST,
                token,
                &format!("/me/messages/{}/move", enc(id)),
                Some(json!({ "destinationId": destination })),
                "moving the message",
            )
            .await?;
        moved
            .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_string))
            .ok_or_else(|| MailError::protocol("move answered without an id"))
    }

    pub async fn delete_message(&self, token: &str, id: &str) -> MailResult<()> {
        self.write(
            reqwest::Method::DELETE,
            token,
            &format!("/me/messages/{}", enc(id)),
            None,
            "deleting the message",
        )
        .await
        .map(drop)
    }

    /// Sends a message; Graph files the copy in Sent Items. A new message whose JSON (files as
    /// base64 included) fits one request goes in one `sendMail`. Replies and forwards (with
    /// `Mail.ReadWrite`), and larger messages, are built as a draft — `createReply`/…, or a new
    /// message — their files added one by one (upload sessions for the large ones) and the draft
    /// sent; that needs `Mail.ReadWrite` (`can_modify`). Without it a reply goes as a new
    /// message (`sendMail`), outside the original's thread.
    pub async fn send_mail(
        &self,
        token: &str,
        message: &OutgoingGraphMessage<'_>,
        can_modify: bool,
    ) -> MailResult<()> {
        let reply = message.reply.filter(|_| can_modify);
        if reply.is_none() && base64_len(message.body.file_bytes()) <= GRAPH_REQUEST_BUDGET_BYTES {
            let body =
                json_bytes(&json!({ "message": message.json(true), "saveToSentItems": true }))?;
            if fits_graph_request(body.len()) {
                // Not retried on 503 or a timeout: sendMail may have gone through.
                return self
                    .write_bytes(
                        reqwest::Method::POST,
                        token,
                        "/me/sendMail",
                        Some(body),
                        SENDING_MAIL,
                    )
                    .await
                    .map(drop);
            }
        }
        if !can_modify {
            return Err(MailError::new(
                codes::READ_ONLY,
                "Attachments over about 2.5 MB need the Mail.ReadWrite permission, which the Microsoft app registration does not grant yet.",
            ));
        }
        let draft = self.create_draft(token, message, reply).await?;
        let built = async {
            for part in message.body.inline.iter().chain(&message.body.attachments) {
                self.add_attachment(token, &draft, part).await?;
            }
            Ok::<_, MailError>(())
        }
        .await;
        if let Err(e) = built {
            self.remove_draft(token, &draft).await;
            return Err(e);
        }
        // Sent once, never retried: a lost answer or a server error leaves it unknown whether the
        // message went out, so the draft is kept (moved to Sent Items if it was sent) rather than
        // deleted blindly.
        let unconfirmed = |detail: String| {
            tracing::warn!("sending the Graph draft ended without a clear answer: {detail}");
            MailError::new(
                codes::SEND_FAILED,
                "The server did not confirm the message. Check Sent Items before sending it again; if it is not there, it is in Drafts.",
            )
        };
        let request = self
            .http
            .post(self.url(&format!("{draft}/send")))
            .bearer_auth(token)
            .header(reqwest::header::CONTENT_LENGTH, 0)
            .timeout(Duration::from_secs(60));
        match request.send().await {
            Err(e) => Err(unconfirmed(crate::error::http_detail(e).to_string())),
            Ok(response) if response.status().is_success() => Ok(()),
            Ok(response) if response.status().is_server_error() => {
                Err(unconfirmed(format!("HTTP {}", response.status().as_u16())))
            }
            Ok(response) => {
                self.remove_draft(token, &draft).await;
                Err(status_error(response.status(), SENDING_MAIL))
            }
        }
    }

    /// The draft a message is built in (its path, `/me/messages/{id}`): a reply or forward of
    /// the original (Graph threads it and sets In-Reply-To/References), or a new message.
    async fn create_draft(
        &self,
        token: &str,
        message: &OutgoingGraphMessage<'_>,
        reply: Option<(ReplyKind, &str)>,
    ) -> MailResult<String> {
        let id_of = |created: Option<Value>| {
            created
                .and_then(|v| v["id"].as_str().map(str::to_string))
                .ok_or_else(|| MailError::protocol("Graph created a draft without an id"))
        };
        let Some((kind, original)) = reply else {
            let created = self
                .write(
                    reqwest::Method::POST,
                    token,
                    "/me/messages",
                    Some(message.json(false)),
                    "preparing the message",
                )
                .await?;
            return Ok(format!("/me/messages/{}", enc(&id_of(created)?)));
        };
        let action = match kind {
            ReplyKind::Reply => "createReply",
            ReplyKind::ReplyAll => "createReplyAll",
            ReplyKind::Forward => "createForward",
        };
        let created = self
            .write(
                reqwest::Method::POST,
                token,
                &format!("/me/messages/{}/{action}", enc(original)),
                Some(json!({})),
                "preparing the message",
            )
            .await?;
        let draft = format!("/me/messages/{}", enc(&id_of(created)?));
        let prepared = async {
            // Our subject, recipients and body replace what Graph prefilled (its quote of the
            // original's HTML included).
            self.write(
                reqwest::Method::PATCH,
                token,
                &draft,
                Some(message.json(false)),
                "preparing the message",
            )
            .await?;
            if kind == ReplyKind::Forward {
                // createForward copies the original's files; only the ones the user kept (staged
                // in the composer) are sent.
                self.remove_attachments(token, &draft).await?;
            }
            Ok::<_, MailError>(())
        }
        .await;
        if let Err(e) = prepared {
            self.remove_draft(token, &draft).await;
            return Err(e);
        }
        Ok(draft)
    }

    async fn remove_attachments(&self, token: &str, draft: &str) -> MailResult<()> {
        let page: Page<Value> = self
            .get_json(
                token,
                &format!("{draft}/attachments?$select=id"),
                "preparing the message",
            )
            .await?;
        for attachment in page.value {
            if let Some(id) = attachment["id"].as_str() {
                self.write(
                    reqwest::Method::DELETE,
                    token,
                    &format!("{draft}/attachments/{}", enc(id)),
                    None,
                    "preparing the message",
                )
                .await?;
            }
        }
        Ok(())
    }

    /// Best effort: do not leave a half-built message in the user's Drafts. A failure is logged
    /// (its code only) and the draft stays.
    async fn remove_draft(&self, token: &str, draft: &str) {
        if let Err(e) = self
            .write(
                reqwest::Method::DELETE,
                token,
                draft,
                None,
                "removing the unsent draft",
            )
            .await
        {
            tracing::warn!("could not remove an unsent Graph draft: {}", e.code);
        }
    }

    async fn add_attachment(
        &self,
        token: &str,
        draft: &str,
        part: &OutgoingPart,
    ) -> MailResult<()> {
        if base64_len(part.data.len()) + file_json_overhead(part) <= GRAPH_REQUEST_BUDGET_BYTES {
            let body = json_bytes(&file_attachment(part))?;
            if fits_graph_request(body.len()) {
                return self
                    .write_bytes(
                        reqwest::Method::POST,
                        token,
                        &format!("{draft}/attachments"),
                        Some(body),
                        "attaching a file",
                    )
                    .await
                    .map(drop);
            }
        }
        let mut item = json!({
            "attachmentType": "file",
            "name": part.name,
            "size": part.data.len(),
            "contentType": part.content_type,
        });
        if let Some(cid) = &part.content_id {
            item["isInline"] = json!(true);
            item["contentId"] = json!(cid);
        }
        let session = self
            .write(
                reqwest::Method::POST,
                token,
                &format!("{draft}/attachments/createUploadSession"),
                Some(json!({ "AttachmentItem": item })),
                "attaching a file",
            )
            .await?
            .and_then(|v| v["uploadUrl"].as_str().map(str::to_string))
            .ok_or_else(|| MailError::protocol("Graph gave no upload URL"))?;
        let upload = self.checked_upload_url(&session)?;
        let total = part.data.len();
        let mut start = 0;
        while start < total {
            let end = (start + UPLOAD_CHUNK_BYTES).min(total);
            // The upload URL carries its own authorization: no bearer token is sent to it (and it
            // is never logged). Chunks share the file's buffer (no copies).
            let request = self
                .http
                .put(&upload)
                .header(
                    "Content-Range",
                    format!("bytes {start}-{}/{total}", end - 1),
                )
                .header("Content-Type", "application/octet-stream")
                .body(part.data.slice(start..end));
            self.send(request, "uploading an attachment", true).await?;
            start = end;
        }
        Ok(())
    }

    /// Upload sessions point at the Outlook service, not Graph: only HTTPS URLs on Microsoft's
    /// Outlook hosts (or the configured Graph origin, for tests) are followed.
    fn checked_upload_url(&self, link: &str) -> MailResult<String> {
        let refuse = || MailError::protocol("Graph returned an upload URL on another host");
        let url = url::Url::parse(link).map_err(|_| refuse())?;
        let base = url::Url::parse(&self.base).map_err(|_| refuse())?;
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        let outlook = url.scheme() == "https"
            && UPLOAD_HOSTS
                .iter()
                .any(|h| host == *h || host.ends_with(&format!(".{h}")));
        if outlook || url.origin() == base.origin() {
            Ok(url.to_string())
        } else {
            Err(refuse())
        }
    }

    // ---- calendar --------------------------------------------------------------------------

    pub async fn calendars(&self, token: &str) -> MailResult<Vec<GraphCalendar>> {
        let page: Page<GraphCalendar> = self
            .get_json(
                token,
                "/me/calendars?$select=id,name,hexColor,isDefaultCalendar,canEdit&$top=50",
                "reading calendars",
            )
            .await?;
        Ok(page.value)
    }

    /// Event instances (recurrences expanded) between two instants, times in UTC.
    pub async fn calendar_view(
        &self,
        token: &str,
        calendar_id: &str,
        start: &str,
        end: &str,
    ) -> MailResult<Vec<Value>> {
        let mut url = Some(format!(
            "{}/me/calendars/{}/calendarView?startDateTime={start}&endDateTime={end}&$top=200&$select={}",
            self.base,
            enc(calendar_id),
            crate::calendar::EVENT_FIELDS
        ));
        let mut out = Vec::new();
        while let Some(next) = url.take() {
            let request = self
                .http
                .get(self.checked_link(&next)?)
                .bearer_auth(token)
                .header("Prefer", crate::calendar::EVENT_PREFER);
            let page: Page<Value> = self
                .send(request, "reading events", true)
                .await?
                .json()
                .await
                .map_err(MailError::http_protocol)?;
            out.extend(page.value);
            if out.len() >= 5000 {
                break;
            }
            url = page.next_link;
        }
        Ok(out)
    }

    pub async fn create_event(
        &self,
        token: &str,
        calendar_id: &str,
        event: Value,
    ) -> MailResult<Value> {
        self.write_event(
            reqwest::Method::POST,
            token,
            &format!("/me/calendars/{}/events", enc(calendar_id)),
            event,
            "creating the event",
            None,
        )
        .await?
        .ok_or_else(|| MailError::protocol("create answered without the event"))
    }

    /// One event as it is now (times in UTC, body as text); with `with_calendar`, also the id of
    /// the calendar holding it (`calendar.id`).
    pub async fn get_event(&self, token: &str, id: &str, with_calendar: bool) -> MailResult<Value> {
        let mut url = url::Url::parse(&format!("{}/me/events/{}", self.base, enc(id)))
            .map_err(MailError::protocol)?;
        url.query_pairs_mut()
            .append_pair("$select", crate::calendar::EVENT_FIELDS);
        if with_calendar {
            url.query_pairs_mut()
                .append_pair("$expand", "calendar($select=id)");
        }
        let request = self
            .http
            .get(url.as_str())
            .bearer_auth(token)
            .header("Prefer", crate::calendar::EVENT_PREFER);
        self.send(request, "reading the event", true)
            .await?
            .json()
            .await
            .map_err(MailError::http_protocol)
    }

    /// PATCHes an event; with `if_match` only if it is still the version read (else
    /// `tabMailConflict`).
    pub async fn update_event(
        &self,
        token: &str,
        id: &str,
        patch: Value,
        if_match: Option<&str>,
    ) -> MailResult<Value> {
        self.write_event(
            reqwest::Method::PATCH,
            token,
            &format!("/me/events/{}", enc(id)),
            patch,
            "changing the event",
            if_match,
        )
        .await?
        .ok_or_else(|| MailError::protocol("update answered without the event"))
    }

    pub async fn delete_event(&self, token: &str, id: &str) -> MailResult<()> {
        self.write(
            reqwest::Method::DELETE,
            token,
            &format!("/me/events/{}", enc(id)),
            None,
            "deleting the event",
        )
        .await
        .map(drop)
    }

    /// Finds an event by its iCalendar UID (invitations).
    pub async fn event_by_ical_uid(
        &self,
        token: &str,
        ical_uid: &str,
    ) -> MailResult<Option<String>> {
        #[derive(Deserialize)]
        struct Id {
            id: String,
        }
        let filter = format!("iCalUId eq '{}'", ical_uid.replace('\'', "''"));
        let mut url =
            url::Url::parse(&format!("{}/me/events", self.base)).map_err(MailError::protocol)?;
        url.query_pairs_mut()
            .append_pair("$filter", &filter)
            .append_pair("$select", "id")
            .append_pair("$top", "1");
        let page: Page<Id> = self
            .get_json(token, url.as_str(), "finding the invitation")
            .await?;
        Ok(page.value.into_iter().next().map(|e| e.id))
    }

    /// accept / tentativelyAccept / decline.
    pub async fn respond(&self, token: &str, event_id: &str, action: &str) -> MailResult<()> {
        self.write(
            reqwest::Method::POST,
            token,
            &format!("/me/events/{}/{action}", enc(event_id)),
            Some(json!({ "sendResponse": true })),
            "answering the invitation",
        )
        .await
        .map(drop)
    }
}

/// Optional headers of a write: `Prefer` and a conditional `If-Match` (ETag).
#[derive(Default, Clone, Copy)]
struct WriteHeaders<'a> {
    prefer: Option<&'static str>,
    if_match: Option<&'a str>,
}

/// Graph ids are URL-safe base64 but may contain `=`, `+` or `/`; escape for a path segment.
fn enc(id: &str) -> String {
    url::form_urlencoded::byte_serialize(id.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// Payload of a Graph `dateTimeTimeZone` in UTC.
#[derive(Debug, Serialize, Deserialize)]
pub struct DateTimeZone {
    #[serde(rename = "dateTime")]
    pub date_time: String,
    #[serde(rename = "timeZone")]
    pub time_zone: String,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn folder(id: &str, name: &str, parent: &str) -> GraphFolder {
        GraphFolder {
            id: id.into(),
            display_name: Some(name.into()),
            parent_folder_id: Some(parent.into()),
            unread_item_count: Some(2),
            total_item_count: Some(9),
            ..GraphFolder::default()
        }
    }

    #[test]
    fn graph_folders_keep_their_tree_roles_and_counts() {
        let roles: HashMap<FolderRole, String> = [
            (FolderRole::Inbox, "in".to_string()),
            (FolderRole::Archive, "arch".to_string()),
        ]
        .into();
        let listing = discover(
            &GraphFolderTree {
                folders: vec![
                    folder("in", "Inbox", "root"),
                    folder("p", "Projects", "root"),
                    folder("a", "Alpha", "p"),
                    folder("r", "Receipts", "in"),
                    folder("a", "Alpha again", "p"),
                ],
                truncated: false,
            },
            &roles,
        );
        assert!(listing.complete);
        let found = listing.folders;
        let by = |id: &str| found.iter().find(|f| f.remote_id == id).unwrap();
        assert_eq!(found.iter().filter(|f| f.remote_id == "a").count(), 1);
        assert_eq!(by("in").role, Some(FolderRole::Inbox));
        assert_eq!(by("in").parent_remote_id, None, "the root is not listed");
        assert_eq!(by("a").parent_remote_id.as_deref(), Some("p"));
        assert_eq!(by("r").parent_remote_id.as_deref(), Some("in"));
        assert_eq!((by("a").unread, by("a").total), (Some(2), Some(9)));
        assert_eq!(by("p").role, None);
        // A well-known folder missing from the listing is still known.
        assert_eq!(by("arch").role, Some(FolderRole::Archive));
    }

    /// A server that accepts each connection and closes it without answering, counting them.
    async fn silent_server() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&accepted);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut buf).await;
                drop(socket);
            }
        });
        (base, accepted)
    }

    #[tokio::test]
    async fn a_post_without_an_answer_is_unconfirmed_and_not_retried() {
        let (base, accepted) = silent_server().await;
        let client = GraphClient::new(reqwest::Client::new(), base);
        let err = client
            .write(
                reqwest::Method::POST,
                "token",
                "/me/sendMail",
                Some(json!({})),
                "sending mail",
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, codes::SEND_FAILED);
        assert!(err.message.contains("Sent Items"), "{}", err.message);
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 1);

        let err = client
            .write(
                reqwest::Method::POST,
                "token",
                "/me/messages/x/move",
                Some(json!({})),
                "moving the message",
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, codes::CONNECT_FAILED);
        assert!(err.message.contains("may have"), "{}", err.message);
    }

    #[test]
    fn graph_folder_names_lose_bidi_zero_width_and_line_breaks() {
        let roles: HashMap<FolderRole, String> = [(FolderRole::Inbox, "in".to_string())].into();
        let tree = GraphFolderTree {
            folders: vec![
                folder("in", "Inbox", "root"),
                folder("x", "Invoice\u{202E}fdp.exe\u{2066}", "root"),
                folder("y", "Pay\u{200B}Pal\u{2028}\nTeam", "root"),
            ],
            truncated: false,
        };
        let found = discover(&tree, &roles).folders;
        let name = |id: &str| {
            found
                .iter()
                .find(|f| f.remote_id == id)
                .unwrap()
                .name
                .clone()
        };
        assert_eq!(name("x"), "Invoicefdp.exe");
        assert_eq!(name("y"), "PayPalTeam");
    }

    #[test]
    fn a_cut_tree_or_one_without_the_inbox_is_incomplete() {
        let roles: HashMap<FolderRole, String> = [(FolderRole::Inbox, "in".to_string())].into();
        let tree = |folders: Vec<GraphFolder>, truncated| GraphFolderTree { folders, truncated };
        let cut = discover(&tree(vec![folder("in", "Inbox", "root")], true), &roles);
        assert!(!cut.complete);
        // The inbox is added from the well-known id, but Graph did not list it.
        let empty = discover(&tree(Vec::new(), false), &roles);
        assert!(!empty.complete);
        assert_eq!(empty.folders.len(), 1);
        assert_eq!(empty.folders[0].role, Some(FolderRole::Inbox));
    }
}
