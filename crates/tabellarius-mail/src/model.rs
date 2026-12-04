//! Account configuration (non-secret, kept in the encrypted local store) and the DTOs the
//! desktop UI receives (camelCase JSON, see "Mail engine" in docs/ARCHITECTURE.md).

use serde::{Deserialize, Serialize};
use tabellarius_mail_security::{AttachmentInfo, BodyParagraph, ExternalImage, SecurityAssessment};

/// Transport security of a mail server connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// Implicit TLS (IMAPS 993, SMTPS 465).
    Tls,
    /// Plain connection upgraded with STARTTLS (IMAP 143, submission 587). Required, never optional.
    StartTls,
    /// No encryption. Accepted only for loopback hosts (local test servers).
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSettings {
    pub host: String,
    pub port: u16,
    pub security: Security,
}

/// True for `localhost` and loopback IP literals.
pub fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

impl ServerSettings {
    /// Host name syntax, port range and the "no plaintext except loopback" rule.
    pub fn validate(&self, what: &str) -> Result<(), crate::MailError> {
        let host = self.host.trim();
        let valid_host = !host.is_empty()
            && host.len() <= 253
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'));
        if !valid_host {
            return Err(crate::MailError::invalid(format!(
                "The {what} server name is not valid."
            )));
        }
        if self.port == 0 {
            return Err(crate::MailError::invalid(format!(
                "The {what} port is not valid."
            )));
        }
        if self.security == Security::None && !is_loopback_host(host) {
            return Err(crate::MailError::invalid(format!(
                "The {what} server must use TLS or STARTTLS; unencrypted connections are only allowed to this computer."
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapAccountSettings {
    pub imap: ServerSettings,
    pub smtp: Option<ServerSettings>,
    pub username: String,
    /// Append a copy of sent mail to the Sent folder (off for servers that do it themselves).
    pub save_sent_copy: bool,
    /// Preset the account was created from, for the provider description ("Gmail").
    #[serde(default)]
    pub preset_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum AccountKind {
    Imap(ImapAccountSettings),
    /// Microsoft Graph (Outlook.com, Hotmail, Microsoft 365). Signed in either in the browser
    /// (the refresh token is a secret in the credential store) or through the system account
    /// broker (`broker_account_id` set; the broker keeps the credentials, nothing is stored).
    Microsoft {
        /// Scopes the user actually granted (from the token response).
        granted_scopes: Vec<String>,
        /// The broker's opaque id of the account connected to Windows (see `broker.rs`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        broker_account_id: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountConfig {
    pub id: String,
    pub label: String,
    pub email: String,
    pub display_name: String,
    pub color: String,
    pub kind: AccountKind,
}

impl AccountConfig {
    pub fn can_modify(&self) -> bool {
        match &self.kind {
            AccountKind::Imap(_) => true,
            AccountKind::Microsoft { granted_scopes, .. } => {
                has_scope(granted_scopes, "Mail.ReadWrite")
            }
        }
    }

    pub fn can_send(&self) -> bool {
        match &self.kind {
            AccountKind::Imap(settings) => settings.smtp.is_some(),
            AccountKind::Microsoft { granted_scopes, .. } => has_scope(granted_scopes, "Mail.Send"),
        }
    }

    pub fn can_write_calendar(&self) -> bool {
        match &self.kind {
            AccountKind::Imap(_) => false,
            AccountKind::Microsoft { granted_scopes, .. } => {
                has_scope(granted_scopes, "Calendars.ReadWrite")
            }
        }
    }

    /// Provider description shown next to the address ("Gmail", "IMAP", "Microsoft").
    pub fn kind_label(&self) -> String {
        match &self.kind {
            AccountKind::Imap(settings) => settings
                .preset_id
                .as_deref()
                .and_then(crate::presets::by_id)
                .map(|p| p.label.to_string())
                .unwrap_or_else(|| "IMAP".to_string()),
            AccountKind::Microsoft { .. } => "Microsoft".to_string(),
        }
    }
}

/// Scope names in token responses may come fully qualified
/// (`https://graph.microsoft.com/Mail.Read`).
pub fn has_scope(granted: &[String], scope: &str) -> bool {
    granted.iter().any(|g| {
        g.eq_ignore_ascii_case(scope)
            || g.rsplit('/')
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case(scope))
    })
}

/// The folders the UI shows. Mapped from IMAP SPECIAL-USE / names and Graph well-known folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderRole {
    Inbox,
    Sent,
    Drafts,
    Archive,
    Spam,
    Trash,
}

impl FolderRole {
    pub const ALL: [FolderRole; 6] = [
        FolderRole::Inbox,
        FolderRole::Sent,
        FolderRole::Drafts,
        FolderRole::Archive,
        FolderRole::Spam,
        FolderRole::Trash,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            FolderRole::Inbox => "inbox",
            FolderRole::Sent => "sent",
            FolderRole::Drafts => "drafts",
            FolderRole::Archive => "archive",
            FolderRole::Spam => "spam",
            FolderRole::Trash => "trash",
        }
    }

    pub fn parse(value: &str) -> Option<FolderRole> {
        Self::ALL.into_iter().find(|r| r.as_str() == value)
    }
}

/// Local id of a mail folder (a row of the local store; never reused).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FolderId(pub i64);

/// How the UI names a folder: the role (`"inbox"`, …) for role folders, so every account's inbox
/// shares one key, and `"f<id>"` for any other folder (one account's folder).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FolderKey {
    Role(FolderRole),
    Custom(FolderId),
}

impl FolderKey {
    pub fn parse(value: &str) -> Option<FolderKey> {
        if let Some(role) = FolderRole::parse(value) {
            return Some(FolderKey::Role(role));
        }
        let digits = value.strip_prefix('f')?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .map(|id| FolderKey::Custom(FolderId(id)))
    }
}

impl std::fmt::Display for FolderKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FolderKey::Role(role) => f.write_str(role.as_str()),
            FolderKey::Custom(FolderId(id)) => write!(f, "f{id}"),
        }
    }
}

impl PartialEq<FolderRole> for FolderKey {
    fn eq(&self, other: &FolderRole) -> bool {
        *self == FolderKey::Role(*other)
    }
}

impl Serialize for FolderKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for FolderKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        FolderKey::parse(&value).ok_or_else(|| serde::de::Error::custom("unknown folder"))
    }
}

/// A folder of one account as the local store keeps it. `remote_id` is the IMAP mailbox path
/// (as on the wire, modified UTF-7) or the Graph folder id; `None` for a folder that exists only
/// on this PC (local drafts of an account without a server Drafts folder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: FolderId,
    pub account_id: String,
    pub role: Option<FolderRole>,
    pub remote_id: Option<String>,
    pub parent: Option<FolderId>,
    /// Display name (decoded leaf name).
    pub name: String,
    /// IMAP hierarchy delimiter.
    pub delimiter: Option<String>,
    /// False for IMAP `\Noselect` parents: a tree node without messages.
    pub selectable: bool,
    pub subscribed: bool,
    /// Last counts the server reported (`None` until known).
    pub unread: Option<u32>,
    pub total: Option<u32>,
    /// Unix seconds of the last header sync (`None`: never synced).
    pub last_synced_at: Option<i64>,
}

impl Folder {
    pub fn key(&self) -> FolderKey {
        match self.role {
            Some(role) => FolderKey::Role(role),
            None => FolderKey::Custom(self.id),
        }
    }
}

/// A folder as a server lists it (input of `Cache::reconcile_folders`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiscoveredFolder {
    pub remote_id: String,
    pub parent_remote_id: Option<String>,
    pub name: String,
    pub delimiter: Option<String>,
    pub role: Option<FolderRole>,
    pub selectable: bool,
    pub subscribed: bool,
    pub unread: Option<u32>,
    pub total: Option<u32>,
}

/// A server's folder listing (input of `Cache::reconcile_folders`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderListing {
    pub folders: Vec<DiscoveredFolder>,
    /// True only when the server's own answer named the inbox and was not cut at a limit: an
    /// incomplete listing adds and updates folders but never marks any as gone.
    pub complete: bool,
    /// False when the server did not say which folders are subscribed (IMAP without an LSUB
    /// answer): every folder then counts as subscribed.
    pub subscriptions_known: bool,
}

/// What one `Cache::reconcile_folders` did (counts only, for the diagnostic log).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReconcileReport {
    pub listed: usize,
    /// Folders absent from this listing for the first time (kept, with their mail).
    pub newly_missing: usize,
    /// Folders deleted for good (absent long enough).
    pub deleted: usize,
    /// The listing was incomplete or dropped too many folders at once: nothing was marked gone.
    pub deletion_skipped: bool,
}

/// A folder for the UI (see "Mail engine" in docs/ARCHITECTURE.md). `parentKey` is resolved
/// within the same account (role keys are shared by every account).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderDto {
    pub key: FolderKey,
    pub account_id: String,
    pub role: Option<FolderRole>,
    pub name: String,
    pub parent_key: Option<FolderKey>,
    pub selectable: bool,
    pub subscribed: bool,
    pub unread: Option<u32>,
    pub total: Option<u32>,
    /// Headers were synced at least once (custom folders sync when opened).
    pub synced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountStatus {
    Connected,
    Error,
    SignInRequired,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountDto {
    pub id: String,
    pub label: String,
    pub email: String,
    pub kind: String,
    pub color: String,
    pub provider: &'static str,
    pub can_modify: bool,
    pub can_send: bool,
    pub status: AccountStatus,
    pub status_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressDto {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageDto {
    pub id: String,
    pub account_id: String,
    pub folder: FolderKey,
    /// RFC 3339.
    pub date: String,
    pub from: AddressDto,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub preview: String,
    /// The body is known: stored inspection, or a local message (its own text).
    pub body_loaded: bool,
    /// A stored inspection backs the verdict, attachments and images (false for a local message
    /// that was never inspected, whose list item says nothing about them).
    pub inspected: bool,
    pub unread: bool,
    pub flagged: bool,
    pub verified: bool,
    pub attachments: Vec<AttachmentInfo>,
    pub images: Vec<ExternalImage>,
    pub security: Option<SecurityAssessment>,
    pub invite: Option<String>,
    /// The From address is on the account's trusted-senders list; `security` already reflects it.
    pub trusted_sender: bool,
    pub draft_text: Option<String>,
}

/// What the detector says about a newly arrived message, for its notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Screening {
    /// Checked: nothing found, or only informational findings (a trusted sender).
    Clean,
    /// Checked: findings that call for caution.
    Caution,
    /// Checked: flagged as suspicious.
    Suspicious,
    /// Not checked (yet): too large, or its body could not be fetched in that sync.
    Unchecked,
}

/// A message that just arrived in an account's inbox during a background sync (see
/// `EngineEvents::new_mail`). Never a first sync, a backfill or mail already read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewMessage {
    pub id: String,
    pub account_id: String,
    pub account_label: String,
    /// As received (untrusted); empty when the message has none.
    pub from_name: String,
    pub from_email: String,
    /// As received (untrusted); empty when the message has none.
    pub subject: String,
    pub screening: Screening,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageBodyDto {
    pub body: Vec<BodyParagraph>,
    pub security: Option<SecurityAssessment>,
    pub attachments: Vec<AttachmentInfo>,
    pub images: Vec<ExternalImage>,
    pub invite: Option<String>,
    pub verified: bool,
    pub trusted_sender: bool,
}

/// A From address the user trusts for one account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedSenderDto {
    pub account_id: String,
    /// Normalized: lower-case ASCII, punycode domain.
    pub address: String,
    /// RFC 3339.
    pub added_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncStage {
    Connecting,
    Headers,
    Scanning,
    Done,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSyncProgress {
    pub account_id: String,
    pub fraction: f64,
    pub stage: SyncStage,
    pub fetched: u64,
    pub total: u64,
}

/// How a message answers another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplyKind {
    Reply,
    ReplyAll,
    Forward,
}

impl ReplyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reply => "reply",
            Self::ReplyAll => "replyAll",
            Self::Forward => "forward",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Reply, Self::ReplyAll, Self::Forward]
            .into_iter()
            .find(|k| k.as_str() == value)
    }
}

/// The message a reply or forward answers (its local id), so it is sent in the same thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyRef {
    pub message_id: String,
    pub kind: ReplyKind,
}

/// What the compose window produces (mirrors the TS `Draft`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftInput {
    #[serde(default)]
    pub draft_id: Option<String>,
    pub account_id: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub bcc: String,
    #[serde(default)]
    pub subject: String,
    /// The plain-text body, or the plain-text alternative of `html`.
    #[serde(default)]
    pub text: String,
    /// HTML fragment serialized by the composer from its editor model (never pasted HTML);
    /// inline images are `data:` URLs, sent as `cid:` parts. `None`: plain text only.
    #[serde(default)]
    pub html: Option<String>,
    /// Staged attachments (`Engine::stage_attachment`) kept with the draft and sent with it.
    #[serde(default)]
    pub attachments: Vec<String>,
    /// A reply or forward: the original (kept with the draft).
    #[serde(default)]
    pub reply_to: Option<ReplyRef>,
}

/// A file attached in the composer and kept in the local store until it is sent or discarded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedAttachmentDto {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub content_type: String,
}

/// What a local draft keeps besides its headers and plain text (`mail_draft`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftContentDto {
    pub bcc: String,
    pub html: Option<String>,
    pub attachments: Vec<StagedAttachmentDto>,
    pub reply_to: Option<ReplyRef>,
}

/// A signature (`mail_signatures`, `mail_save_signature`): sanitized HTML, inline images kept
/// as embedded `data:` URLs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureDto {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub html: String,
}

/// An account's default signatures (`None`: no signature).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureDefaultsDto {
    pub account_id: String,
    #[serde(default)]
    pub new_id: Option<String>,
    #[serde(default)]
    pub reply_id: Option<String>,
}

/// `mail_signatures`: every signature and every account's defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignaturesDto {
    pub signatures: Vec<SignatureDto>,
    pub defaults: Vec<SignatureDefaultsDto>,
}

/// Input of `mail_save_signature` (no `id`: a new signature).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureInput {
    #[serde(default)]
    pub id: Option<String>,
    pub account_id: String,
    pub name: String,
    pub html: String,
}

/// Input of `mail_add_imap_account`. The password is used once and goes to the credential store.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapAccountInput {
    pub email: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub username: String,
    /// Zeroed when dropped.
    pub password: zeroize::Zeroizing<String>,
    pub imap: ServerSettings,
    pub smtp: Option<ServerSettings>,
    #[serde(default)]
    pub preset_id: Option<String>,
}

impl std::fmt::Debug for ImapAccountInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImapAccountInput")
            .field("email", &self.email)
            .field("imap", &self.imap)
            .field("smtp", &self.smtp)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// Basic `local@domain` shape check (not RFC 5322; servers decide the rest).
pub fn looks_like_email(value: &str) -> bool {
    let value = value.trim();
    let Some((local, domain)) = value.rsplit_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && value.len() <= 254
        && !value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | ',' | ';'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plaintext_is_only_allowed_to_loopback() {
        let plain = |host: &str| ServerSettings {
            host: host.into(),
            port: 143,
            security: Security::None,
        };
        assert!(plain("localhost").validate("IMAP").is_ok());
        assert!(plain("127.0.0.1").validate("IMAP").is_ok());
        assert!(plain("::1").validate("IMAP").is_ok());
        assert!(plain("imap.example.com").validate("IMAP").is_err());
        assert!(
            ServerSettings {
                host: "imap.example.com".into(),
                port: 993,
                security: Security::Tls
            }
            .validate("IMAP")
            .is_ok()
        );
        assert!(
            ServerSettings {
                host: "bad host".into(),
                port: 993,
                security: Security::Tls
            }
            .validate("IMAP")
            .is_err()
        );
    }

    #[test]
    fn scopes_match_short_and_qualified_names() {
        let granted = vec![
            "https://graph.microsoft.com/Mail.Read".to_string(),
            "User.Read".to_string(),
        ];
        assert!(has_scope(&granted, "Mail.Read"));
        assert!(has_scope(&granted, "user.read"));
        assert!(!has_scope(&granted, "Mail.ReadWrite"));
    }

    #[test]
    fn folder_keys_are_roles_or_local_ids() {
        assert_eq!(
            FolderKey::parse("inbox"),
            Some(FolderKey::Role(FolderRole::Inbox))
        );
        assert_eq!(
            FolderKey::parse("f12"),
            Some(FolderKey::Custom(FolderId(12)))
        );
        for bad in ["", "f", "f0", "f-1", "f1a", "F12", "12", "outbox", "f+1"] {
            assert_eq!(FolderKey::parse(bad), None, "{bad}");
        }
        assert_eq!(FolderKey::Custom(FolderId(7)).to_string(), "f7");
        assert_eq!(
            serde_json::to_value(FolderKey::Role(FolderRole::Spam)).unwrap(),
            "spam"
        );
        assert_eq!(
            serde_json::from_value::<FolderKey>(serde_json::json!("f3")).unwrap(),
            FolderKey::Custom(FolderId(3))
        );
        assert!(serde_json::from_value::<FolderKey>(serde_json::json!("nope")).is_err());
        assert!(FolderKey::Role(FolderRole::Sent) == FolderRole::Sent);
    }

    #[test]
    fn email_shape() {
        assert!(looks_like_email("you@example.com"));
        assert!(!looks_like_email("you@example"));
        assert!(!looks_like_email("you example@example.com"));
        assert!(!looks_like_email("@example.com"));
    }

    #[test]
    fn the_input_debug_never_prints_the_password() {
        let input = ImapAccountInput {
            email: "you@example.com".into(),
            display_name: String::new(),
            label: String::new(),
            username: String::new(),
            password: zeroize::Zeroizing::new("hunter2".into()),
            imap: ServerSettings {
                host: "imap.example.com".into(),
                port: 993,
                security: Security::Tls,
            },
            smtp: None,
            preset_id: None,
        };
        assert!(!format!("{input:?}").contains("hunter2"));
    }
}
